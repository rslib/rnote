use super::*;
use rnote_seal::Zeroizing;
use std::ops::Range;

pub(super) struct Make {
    pub(super) parent: Entity<EditorView>,
    generation: u64,
    range: Range<usize>,
    /// The note that `range` belongs to.
    text: Zeroizing<String>,
    pub(super) own: bool,
    pub(super) pass: Entity<InputState>,
    pub(super) again: Entity<InputState>,
    hint: Entity<InputState>,
    show_hint: bool,
    pub(super) old: Option<SecretString>,
    pub(super) busy: bool,
    _events: Vec<Subscription>,
}

pub(super) struct Reopen {
    pub(super) key: EdKey,
    at: usize,
    armor: String,
    text: Zeroizing<String>,
    pass: SecretString,
}

pub(super) fn fence(armor: &str, hint: &str) -> String {
    let hint = hint.replace('\\', "\\\\").replace('"', "\\\"");
    let info = if hint.is_empty() {
        String::new()
    } else {
        format!(" hint=\"{hint}\"")
    };
    format!("```secret{info}\n{}\n```", armor.trim_end())
}

const CHANGED: &str = "The note changed. Try again.";

/// Where `range` of `old` stands in `new`. `None` when the change touches it or the
/// line end beside it.
pub(super) fn moved(old: &str, new: &str, range: &Range<usize>) -> Option<Range<usize>> {
    let (cut, len) = rnote_editor::changed_range(old, new);
    let above = usize::from(old[..range.start].ends_with('\n'));
    let below = usize::from(old[range.end..].starts_with('\n'));
    if range.end + below < cut.start || (cut.is_empty() && len == 0) {
        return Some(range.clone());
    }
    let shift = |at: usize| at - cut.end + cut.start + len;
    (cut.end + above < range.start).then(|| shift(range.start)..shift(range.end))
}

impl Workspace {
    /// Moves the form with its text after an edit elsewhere in the note, such as the save
    /// of a part.
    pub(super) fn follow_make(&mut self, cx: &mut Context<Self>) {
        let Some(f) = &mut self.secrets.make else {
            return;
        };
        let generation = f.parent.read(cx).edit_gen();
        if f.generation == generation {
            return;
        }
        f.generation = generation;
        let text = Zeroizing::new(f.parent.read(cx).text());
        let Some(range) = moved(&f.text, &text, &f.range) else {
            self.cancel_make(cx);
            return self.set_notice(CHANGED.into(), cx);
        };
        (f.text, f.range) = (text, range);
        let end = f.range.end;
        f.parent.update(cx, |e, cx| {
            let line = e.editor().buffer().byte_to_line(end);
            if let Some(make) = &mut e.make_line {
                make.0 = line;
            }
            cx.notify();
        });
    }

    pub(crate) fn encrypts(&self, cx: &App) -> bool {
        self.vault.read(cx).config.lock_after_ms.is_some()
    }

    pub(crate) fn make_secret(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.encrypts(cx) {
            return;
        }
        let Some(path) = self.current() else { return };
        if let Some(parent) = self
            .focused_editor()
            .or_else(|| self.secrets.view(&(self.layout.focused, path.into())))
        {
            let at = parent.read(cx).caret();
            self.make_at(parent, at, window, cx);
        }
    }

    pub(crate) fn make_at(
        &mut self,
        parent: Entity<EditorView>,
        at: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let e = parent.read(cx);
        let text = Zeroizing::new(e.text());
        let range = e
            .selection_range()
            .filter(|r| !r.is_empty() && (r.start..=r.end).contains(&at))
            .or_else(|| {
                rnote_core::parse(&text)
                    .blocks
                    .into_iter()
                    .map(|b| b.range)
                    .find(|r| (r.start..=r.end).contains(&at))
            });
        let Some(range) = range else { return };
        if rnote_core::secret_parts(&text)
            .iter()
            .any(|p| range.start < p.range.end && p.range.start < range.end)
        {
            return self.set_notice(
                "A secret part cannot contain another secret part.".into(),
                cx,
            );
        }
        self.begin_make(parent, range, window, cx);
    }

    pub(crate) fn begin_make(
        &mut self,
        parent: Entity<EditorView>,
        range: Range<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.cancel_make(cx);
        self.close_part(cx);
        self.close_other_parts(cx);
        self.dismiss_part_prompt(cx);
        let text = Zeroizing::new(parent.read(cx).text());
        let Some(key) = self.part_key(&parent) else {
            return;
        };
        let own = !self.secrets.open.contains_key(&key)
            && self.vault.read(cx).secrets.main.is_none()
            && crate::secret::read_check(std::path::Path::new(&self.vault.read(cx).path)).is_none();
        self.start_idle(cx);
        let pass = cx.new(|cx| {
            InputState::new(window, cx)
                .masked(true)
                .placeholder("Password")
        });
        let again = cx.new(|cx| {
            InputState::new(window, cx)
                .masked(true)
                .placeholder("Again")
        });
        let hint = cx.new(|cx| InputState::new(window, cx).placeholder("Hint"));
        let events = [&pass, &again, &hint]
            .into_iter()
            .map(|input| {
                cx.subscribe_in(input, window, |w, _, ev: &InputEvent, window, cx| {
                    if matches!(ev, InputEvent::PressEnter { .. }) {
                        w.submit_make(window, cx);
                    }
                })
            })
            .collect();
        let host = cx.weak_entity();
        let e = parent.read(cx);
        let generation = e.edit_gen();
        let line = e.editor().buffer().byte_to_line(range.end);
        parent.update(cx, |e, cx| {
            e.make_line = Some((
                line,
                104,
                Rc::new(move |_, cx| {
                    host.update(cx, |w, cx| w.make_row(cx))
                        .unwrap_or_else(|_| div().into_any_element())
                }),
            ));
            cx.notify();
        });
        if !own
            && (self.secrets.open.contains_key(&key) || self.vault.read(cx).secrets.main.is_some())
        {
            window.focus(&parent.focus_handle(cx), cx);
        } else {
            pass.update(cx, |i, cx| i.focus(window, cx));
        }
        self.secrets.make = Some(Make {
            old: None,
            parent,
            generation,
            range,
            text,
            own,
            pass,
            again,
            hint,
            show_hint: false,
            busy: false,
            _events: events,
        });
        cx.notify();
    }

    pub(super) fn cancel_make(&mut self, cx: &mut Context<Self>) {
        if let Some(f) = self.secrets.make.take() {
            f.parent.update(cx, |e, cx| {
                e.make_line = None;
                cx.notify();
            });
        }
        cx.notify();
    }

    fn make_row(&self, cx: &Context<Self>) -> AnyElement {
        let Some(f) = &self.secrets.make else {
            return div().into_any_element();
        };
        let p = cx.global::<Look>().skin();
        let note = self
            .part_key(&f.parent)
            .is_some_and(|k| self.secrets.open.contains_key(&k));
        let main = self.vault.read(cx).secrets.main.is_some();
        let pick = |own: bool, label: &'static str| {
            let me = cx.weak_entity();
            page::action(
                label,
                p,
                div()
                    .text_size(px(p.sizes.ui(13.)))
                    .when(own == f.own, |d| d.underline().text_color(fill(p.text)))
                    .child(label),
                move |window, cx| {
                    me.update(cx, |w, cx| {
                        if let Some(f) = &mut w.secrets.make {
                            f.own = own;
                            f.pass.update(cx, |i, cx| {
                                i.replace_all(String::new(), window, cx);
                                i.focus(window, cx);
                            });
                            cx.notify();
                        }
                    })
                    .ok();
                },
            )
        };
        let me = cx.weak_entity();
        let cancel = cx.weak_entity();
        let hint = cx.weak_entity();
        let label = if f.busy {
            "Saving..."
        } else if f.old.is_some() {
            "Change password"
        } else {
            "Make secret"
        };
        let row = h_flex()
            .w_full()
            .text_size(px(p.sizes.ui(13.)))
            .gap(px(12.))
            .h(px(48.))
            .px(px(12.))
            .border_1()
            .rounded(px(p.sizes.corner(7.)))
            .border_color(fill(p.line))
            .child(pick(
                false,
                if note {
                    "Note password"
                } else {
                    "Main password"
                },
            ))
            .child(pick(true, "Its own"))
            .when(f.own || !(note || main), |r| {
                r.child(
                    crate::editor::password_clipboard(div().flex_1(), &f.pass)
                        .child(page::bare(&f.pass, 13.)),
                )
            })
            .when(f.own, |r| {
                r.child(
                    crate::editor::password_clipboard(div().flex_1(), &f.again)
                        .child(page::bare(&f.again, 13.)),
                )
            })
            .when(!f.own && (note || main), |r| r.child(div().flex_1()))
            .child(page::action(
                "make-part",
                p,
                page::button_body(label, p, !f.busy).h(px(28.)).px(px(12.)),
                move |win, cx| {
                    me.update(cx, |w, cx| w.submit_make(win, cx)).ok();
                },
            ))
            .child(page::action("cancel-part", p, "Cancel", move |_, cx| {
                cancel.update(cx, |w, cx| w.cancel_make(cx)).ok();
            }));
        v_flex()
            .w_full()
            .gap(px(5.))
            .text_size(px(p.sizes.ui(12.)))
            .text_color(fill(p.muted))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(row)
            .child(
                h_flex()
                    .gap(px(10.))
                    .child("This deletes older versions of the whole note.")
                    .when(!f.show_hint, |r| {
                        r.child(page::action(
                            "part-hint",
                            p,
                            "Add a hint",
                            move |win, cx| {
                                hint.update(cx, |w, cx| {
                                    if let Some(f) = &mut w.secrets.make {
                                        f.show_hint = true;
                                        f.hint.update(cx, |i, cx| i.focus(win, cx));
                                        cx.notify();
                                    }
                                })
                                .ok();
                            },
                        ))
                    }),
            )
            .when(f.show_hint, |d| {
                d.child(
                    h_flex()
                        .gap(px(8.))
                        .child(div().w(px(160.)).child(page::bare(&f.hint, 13.)))
                        .child("Not secret. Anyone who has your notes can read it."),
                )
            })
            .into_any_element()
    }

    pub(crate) fn submit_make(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(f) = &self.secrets.make else { return };
        if f.busy {
            return;
        }
        let Some(key) = self.part_key(&f.parent) else {
            return self.cancel_make(cx);
        };
        let outer = self.secrets.open.get(&key).map(|n| n.password.clone());
        let main = self.vault.read(cx).secrets.main.clone();
        let root = PathBuf::from(&self.vault.read(cx).path);
        let pass: SecretString = f.pass.read(cx).value().to_string().into();
        let hint = f.hint.read(cx).value().to_string();
        let own = f.own;
        let old = f.old.clone();
        if own
            && (page::score(pass.expose_secret()) != zxcvbn::Score::Four
                || pass.expose_secret() != f.again.read(cx).value().as_ref())
        {
            return self.set_notice("Use a strong password and enter it twice.".into(), cx);
        }
        let parent = f.parent.clone();
        let id = f.pass.entity_id();
        let lifetime = Rc::downgrade(&self.vault.read(cx).secrets.lifetime);
        if let Some(f) = self.secrets.make.as_mut() {
            f.busy = true;
        }
        let vault = self.vault.clone();
        let path = key.1.clone();
        let save = vault.update(cx, |v, cx| v.save_before_lock(Some(path.clone()), cx));
        cx.spawn_in(window, async move |this, cx| {
            let result = async {
                save.await?;
                let changed = CHANGED;
                // After the save of a part, each editor takes the new note in its own time.
                let late = |w: &Self, cx: &App| {
                    let hash = match w.vault.read(cx).notes.get(&path) {
                        Some(NoteBody::Text(_, hash) | NoteBody::Sealed(_, hash)) => hash.clone(),
                        _ => return false,
                    };
                    parent.read(cx).secret_base() != hash.as_ref()
                };
                let mut tries = 0;
                while this
                    .read_with(cx, |w, cx| {
                        let saves = w.part_saves(&path, None, cx);
                        tries = if saves { 0 } else { tries + 1 };
                        saves || (tries < 100 && late(w, cx))
                    })
                    .unwrap_or(false)
                {
                    cx.background_executor()
                        .timer(Duration::from_millis(50))
                        .await;
                }
                let range = this
                    .update(cx, |w, cx| {
                        w.follow_make(cx);
                        let f = w.secrets.make.as_ref();
                        f.filter(|f| f.pass.entity_id() == id)
                            .map(|f| f.range.clone())
                    })
                    .ok()
                    .flatten()
                    .ok_or(changed)?;
                let (mut text, base) = parent
                    .read_with(cx, |e, _| {
                        (!e.is_dirty())
                            .then(|| (Zeroizing::new(e.text()), e.secret_base().to_owned()))
                    })
                    .ok_or(changed)?;
                let outer_pass = outer.clone();
                let (wire, part, typed) = cx
                    .background_executor()
                    .spawn(async move {
                        let mut typed = None;
                        let password = if own {
                            pass
                        } else if let Some(p) = outer_pass.as_ref() {
                            p.clone()
                        } else {
                            main.or_else(|| {
                                typed = MainPassword::verify(&root, pass);
                                typed.clone()
                            })
                            .and_then(|m| m.current(&root))
                            .ok_or("Check the main password.")?
                        };
                        if hint.contains('`')
                            || !crate::secret::valid_hint(password.expose_secret(), &hint)
                        {
                            return Err("Use a hint that does not reveal the password.");
                        }
                        let selected = text.get(range.clone()).ok_or(changed)?;
                        let clear = if let Some(old) = old {
                            let part = rnote_core::secret_parts(selected)
                                .into_iter()
                                .next()
                                .ok_or(changed)?;
                            serial(|| rnote_seal::open(part.armor, &old)).map_err(|_| changed)?
                        } else {
                            Zeroizing::new(selected.to_owned())
                        };
                        let armor = convert::verified(&clear, &password)?;
                        let before = if range.start > 0 && !text[..range.start].ends_with('\n') {
                            "\n"
                        } else {
                            ""
                        };
                        let after = if range.end < text.len()
                            && !text[range.end..].starts_with(['\r', '\n'])
                        {
                            "\n"
                        } else {
                            ""
                        };
                        let at = range.start + before.len();
                        text.replace_range(
                            range,
                            &format!("{before}{}{after}", fence(&armor, &hint)),
                        );
                        if !rnote_core::secret_parts(&text)
                            .iter()
                            .any(|p| p.range.start == at && p.armor == armor)
                        {
                            return Err("Select a whole top-level block.");
                        }
                        let wire = if let Some(p) = outer_pass {
                            convert::verified(&text, &p)?
                        } else {
                            std::mem::take(&mut *text)
                        };
                        Ok((
                            wire,
                            Reopen {
                                key,
                                at,
                                armor,
                                text: clear,
                                pass: password,
                            },
                            typed,
                        ))
                    })
                    .await?;
                if let Some(main) = typed
                    && lifetime.upgrade().is_some()
                {
                    vault.update(cx, |v, cx| v.typed_main(&main, cx));
                }
                if lifetime.upgrade().is_none()
                    || !this
                        .read_with(cx, |w, _| {
                            w.secrets
                                .make
                                .as_ref()
                                .is_some_and(|f| f.pass.entity_id() == id)
                        })
                        .unwrap_or(false)
                {
                    return Err(changed);
                }
                let write = vault
                    .update(cx, |v, cx| {
                        if !v.reserve_note(&path, &base, cx) {
                            return None;
                        }
                        Some(
                            v.call::<crate::engine::Written>(rnote_client::proto::Op::SealPart {
                                path: path.clone(),
                                text: wire.clone().into(),
                                base,
                            }),
                        )
                    })
                    .ok_or(changed)?;
                let reply = write.await;
                let hash = vault.update(cx, |v, cx| {
                    v.sealing.remove(&path);
                    cx.refresh_windows();
                    let Some(hash) = reply
                        .ok()
                        .and_then(|r| r.hash)
                        .filter(|h| *h == text_hash(&wire))
                    else {
                        v.read_note(&path, true, cx);
                        return Err(changed);
                    };
                    for win in v.windows().collect::<Vec<_>>() {
                        win.update(cx, |w, cx| w.replace_clear_note(&path, &path, cx));
                    }
                    v.clear_versions(&path);
                    v.took_save(&path, wire);
                    v.refresh_tasks(cx);
                    cx.notify();
                    Ok(hash)
                })?;
                vault
                    .update(cx, |v, cx| v.purge(vec![(path.clone(), hash)], cx))
                    .await;
                Ok(part)
            }
            .await;
            this.update_in(cx, |w, window, cx| {
                if w.secrets
                    .make
                    .as_ref()
                    .is_none_or(|f| f.pass.entity_id() != id)
                {
                    return;
                }
                w.cancel_make(cx);
                match result {
                    Ok(part) if lifetime.upgrade().is_some() => {
                        let key = part.key.clone();
                        if !w
                            .layout
                            .pane(key.0)
                            .is_some_and(|p| p.tabs.contains(&key.1))
                        {
                            return;
                        }
                        w.secrets.reopening = Some(part);
                        if let Some(password) = outer {
                            w.password_prompt(&key, window, cx);
                            w.unlock(key, password, true, window, cx);
                        } else {
                            if let Some(NoteBody::Text(text, hash)) =
                                w.vault.read(cx).notes.get(&path).cloned()
                            {
                                let look = cx.global::<Look>();
                                let (style, column) = (EditorStyle::new(look), look.sizes.column());
                                w.editor(&key, (&text, &hash), &style, column, window, cx);
                            }
                            w.reopen_part(&key, window, cx);
                        }
                    }
                    Err(msg) => w.set_notice(msg.into(), cx),
                    _ => {}
                }
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    pub(super) fn reopen_part(&mut self, key: &EdKey, window: &mut Window, cx: &mut Context<Self>) {
        let Some(part) = self.secrets.reopening.take_if(|p| p.key == *key) else {
            return;
        };
        if let Some(parent) = self
            .eds
            .open
            .get(key)
            .map(|e| e.view.clone())
            .or_else(|| self.secrets.view(key))
        {
            self.open_part(
                parent,
                part.at,
                &part.armor,
                (&part.text, part.pass),
                window,
                cx,
            );
        }
    }
}
