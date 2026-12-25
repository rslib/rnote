use super::*;

pub(super) struct Ask {
    parent: Entity<EditorView>,
    at: usize,
    armor: String,
    hint: Option<String>,
    pub(super) prompt: Prompt,
}

impl Workspace {
    pub(super) fn dismiss_part_prompt(&mut self, cx: &mut Context<Self>) {
        if let Some(ask) = self.secrets.part_prompt.take() {
            ask.parent.update(cx, |e, cx| {
                e.part_room = None;
                cx.notify();
            });
        }
    }

    pub(super) fn ask_part(
        &mut self,
        parent: Entity<EditorView>,
        at: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let text = parent.read(cx).text();
        let Some(part) = rnote_core::secret_parts(&text)
            .into_iter()
            .find(|p| p.range.start == at)
        else {
            return;
        };
        self.close_part(cx);
        self.dismiss_part_prompt(cx);
        let input = cx.new(|cx| {
            InputState::new(window, cx)
                .masked(true)
                .placeholder("Password")
        });
        let submit = cx.subscribe_in(&input, window, |w, _, ev: &InputEvent, window, cx| {
            if matches!(ev, InputEvent::PressEnter { .. }) {
                w.unlock_part(window, cx);
            }
        });
        input.update(cx, |i, cx| i.focus(window, cx));
        self.secrets.part_prompt = Some(Ask {
            parent,
            at,
            armor: part.armor.into(),
            hint: part.hint,
            prompt: Prompt {
                input,
                _submit: submit,
                state: PromptState::Locked,
            },
        });
        cx.notify();
    }

    pub(super) fn unlock_part(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(ask) = self.secrets.part_prompt.as_mut() else {
            return;
        };
        if matches!(ask.prompt.state, PromptState::Opening) {
            return;
        }
        let id = ask.prompt.input.entity_id();
        let password: SecretString = ask.prompt.input.read(cx).value().to_string().into();
        ask.prompt
            .input
            .update(cx, |i, cx| i.replace_all(String::new(), window, cx));
        ask.prompt.state = PromptState::Opening;
        let armor = ask.armor.clone();
        let job = cx
            .background_executor()
            .spawn(async move { (serial(|| rnote_seal::open(&armor, &password)), password) });
        cx.spawn_in(window, async move |this, cx| {
            let (result, password) = job.await;
            this.update_in(cx, |w, window, cx| {
                if w.expire_secrets(cx) {
                    return;
                }
                let Some(ask) = w
                    .secrets
                    .part_prompt
                    .as_mut()
                    .filter(|a| a.prompt.input.entity_id() == id)
                else {
                    return;
                };
                if let Ok(text) = result {
                    let parent = ask.parent.clone();
                    let at = ask.at;
                    let armor = ask.armor.clone();
                    w.dismiss_part_prompt(cx);
                    w.open_part(parent, at, &armor, (&text, password), window, cx);
                } else {
                    ask.prompt.state = PromptState::WrongPassword(ask.hint.clone());
                    ask.parent.update(cx, |e, cx| {
                        e.part_room = Some((ask.at, 90));
                        cx.notify();
                    });
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    pub(crate) fn part_row(
        &mut self,
        parent: Entity<EditorView>,
        at: usize,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let host = cx.weak_entity();
        if let Some(part) = self
            .secrets
            .part
            .as_ref()
            .filter(|part| part.parent == parent && part.at == at)
        {
            let view = part.note.view.clone();
            let state = if view.read(cx).is_dirty() {
                "Saving..."
            } else {
                "Saved"
            };
            let close = page::action("part-close", p, "Close", move |_, cx| {
                host.update(cx, |w, cx| w.close_part(cx)).ok();
            });
            let height = parent.read(cx).part_room.map_or(80, |(_, h)| h);
            let change = cx.weak_entity();
            let change = page::action("change-part", p, "Change password", move |window, cx| {
                change
                    .update(cx, |w, cx| {
                        let Some(part) = &w.secrets.part else { return };
                        if part.note.view.read(cx).is_dirty() {
                            part.note.view.update(cx, |e, cx| e.flush_secret(cx));
                            return w.set_notice("Wait for the part to save.".into(), cx);
                        }
                        let text = part.parent.read(cx).text();
                        let Some(old) = part.anchor.find(&text) else {
                            return;
                        };
                        let password = part.note.password.clone();
                        w.begin_make(part.parent.clone(), old.range, window, cx);
                        if let Some(f) = &mut w.secrets.make {
                            f.own = true;
                            f.old = Some(password);
                        }
                    })
                    .ok();
            });
            let remove = cx.weak_entity();
            let unlock = page::action("remove-part", p, "Remove the lock", move |_, cx| {
                remove.update(cx, |w, cx| w.remove_part(cx)).ok();
            });
            let row = h_flex()
                .h(px(24.))
                .mb(px(8.))
                .gap(px(8.))
                .text_size(px(12.))
                .text_color(fill(p.muted))
                .child(lock_icon(true, p))
                .child(
                    div()
                        .font_weight(MEDIUM)
                        .text_color(fill(p.ink))
                        .child("Secret"),
                )
                .child(state)
                .child(div().flex_1())
                .child(change)
                .child(unlock)
                .child(close);
            return v_flex()
                .w_full()
                .pl(px(16.))
                .border_l_2()
                .border_color(fill(p.ink))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .child(row)
                .child(
                    gpui_kit::image_cache(part.note.images.clone())
                        .w_full()
                        .h(px(height.saturating_sub(42) as f32))
                        .child(view),
                )
                .into_any_element();
        }
        let row = h_flex()
            .w_full()
            .gap(px(9.))
            .px(px(12.))
            .h(px(38.))
            .text_size(px(13.))
            .text_color(fill(p.ink))
            .child(lock_icon(false, p))
            .child(div().font_weight(MEDIUM).child("Secret"));
        let body = v_flex()
            .w_full()
            .border_1()
            .border_color(fill(p.hairline))
            .rounded(px(7.))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation());
        if let Some(a) = self
            .secrets
            .part_prompt
            .as_ref()
            .filter(|a| a.parent == parent && a.at == at)
        {
            let input = div().flex_1().child(page::bare(&a.prompt.input, 14.));
            let open = if matches!(a.prompt.state, PromptState::Opening) {
                "Opening..."
            } else {
                "Open"
            };
            let submit = page::action("part-open", p, open, move |window, cx| {
                host.update(cx, |w, cx| w.unlock_part(window, cx)).ok();
            });
            let cancel = cx.weak_entity();
            let close = page::action("part-cancel", p, "Cancel", move |_, cx| {
                cancel.update(cx, |w, cx| w.dismiss_part_prompt(cx)).ok();
            });
            let mut body = body.child(row.child(input).child(submit).child(close));
            if let PromptState::WrongPassword(hint) = &a.prompt.state {
                body = body.child(
                    div()
                        .px(px(12.))
                        .text_size(px(12.))
                        .text_color(fill(p.rule))
                        .child("That is not the password."),
                );
                if let Some(hint) = hint {
                    body = body.child(
                        div()
                            .px(px(12.))
                            .pb(px(6.))
                            .text_size(px(12.))
                            .text_color(fill(p.muted))
                            .child(format!("Hint: {hint}")),
                    );
                }
            }
            return body.into_any_element();
        }
        body.id(("secret-part", at))
            .cursor_pointer()
            .child(
                row.child(div().flex_1()).child(
                    div()
                        .text_size(px(12.))
                        .text_color(fill(p.muted))
                        .child("Click to open"),
                ),
            )
            .on_click(move |_, window, cx| {
                host.update(cx, |w, cx| w.ask_part(parent.clone(), at, window, cx))
                    .ok();
            })
            .into_any_element()
    }
}

#[cfg(test)]
mod tests;

#[derive(Clone)]
struct Anchor {
    armor: String,
    index: usize,
    copies: usize,
}

impl Anchor {
    fn new(text: &str, at: usize, armor: &str) -> Option<Self> {
        let parts = rnote_core::secret_parts(text);
        let mut matches = parts.iter().filter(|p| p.armor == armor);
        let copies = matches.clone().count();
        let index = matches.position(|p| p.range.start == at)?;
        Some(Self {
            armor: armor.into(),
            index,
            copies,
        })
    }

    fn find<'a>(&self, text: &'a str) -> Option<rnote_core::SecretPart<'a>> {
        let parts = rnote_core::secret_parts(text);
        let matches = parts.into_iter().filter(|p| p.armor == self.armor);
        let mut matches = matches.collect::<Vec<_>>();
        if matches.len() != self.copies {
            return None;
        }
        Some(matches.swap_remove(self.index))
    }
}

pub(super) struct Live {
    pub(super) key: EdKey,
    pub(super) note: Open,
    parent: Entity<EditorView>,
    outer: Option<SecretString>,
    at: usize,
    anchor: Anchor,
    generation: u64,
}

impl Workspace {
    pub(super) fn part_key(&self, parent: &Entity<EditorView>) -> Option<EdKey> {
        self.eds.open_key(parent).or_else(|| {
            self.secrets
                .open
                .iter()
                .find(|(_, n)| n.view == *parent)
                .map(|(k, _)| k.clone())
        })
    }

    pub(super) fn open_part(
        &mut self,
        parent: Entity<EditorView>,
        at: usize,
        armor: &str,
        opened: (&str, SecretString),
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(key) = self.part_key(&parent) else {
            return;
        };
        let Some(anchor) = Anchor::new(&parent.read(cx).text(), at, armor) else {
            return;
        };
        self.close_part(cx);
        for other in self
            .vault
            .read(cx)
            .windows()
            .filter(|w| w.entity_id() != self.id)
            .collect::<Vec<_>>()
        {
            other.update(cx, |w, cx| w.close_part(cx));
        }
        self.start_idle(cx);
        let outer = self.secrets.open.get(&key).map(|n| n.password.clone());
        let (text, password) = opened;
        let root = PathBuf::from(&self.vault.read(cx).path);
        let style = note_view::editor_style(cx.global::<Look>());
        let query = self.query_provider(cx);
        let blocks = BlockConfig {
            config_blocks: self.ext.blocks.config_blocks.clone(),
            ..Default::default()
        };
        let view = cx.new(|cx| {
            let mut e = EditorView::new(
                text,
                text_hash(armor),
                style,
                px(crate::style::COLUMN),
                window,
                cx,
            );
            e.make_secret();
            e.inside_part = true;
            e.set_embed_context(Some(root), key.1.clone(), None);
            e.set_query_provider(Some(query));
            e.set_block_config(blocks);
            e
        });
        let events = cx.subscribe(&view, |w, view, ev: &EditorEvent, cx| {
            if matches!(ev, EditorEvent::SecretSave) {
                w.save_part(view, cx);
            }
        });
        let state = cx.observe(&view, |_, _, cx| cx.notify());
        parent.update(cx, |e, cx| {
            e.live_part = Some(view.clone());
            e.part_room = Some((at, 80));
            cx.notify();
        });
        window.focus(&view.focus_handle(cx), cx);
        self.secrets.part = Some(Live {
            key,
            at,
            anchor,
            generation: parent.read(cx).edit_gen(),
            parent,
            outer,
            note: Open {
                view,
                password,
                _events: [events, state],
                late: false,
                recovering: false,
                images: gpui_kit::RetainAllImageCache::new(cx),
            },
        });
        cx.notify();
    }

    pub(super) fn sweep_parts(&mut self, cx: &mut Context<Self>) {
        let visible = |parent: &Entity<EditorView>| {
            self.part_key(parent)
                .filter(|k| self.layout.pane(k.0).is_some_and(|p| p.tabs.contains(&k.1)))
        };
        let ask_closed = self
            .secrets
            .part_prompt
            .as_ref()
            .is_some_and(|a| visible(&a.parent).is_none());
        let make_closed = self
            .secrets
            .make
            .as_ref()
            .is_some_and(|m| !m.busy && visible(&m.parent).is_none());
        let key = self.secrets.part.as_ref().and_then(|p| visible(&p.parent));
        if make_closed {
            self.cancel_make(cx);
        }
        if ask_closed {
            self.dismiss_part_prompt(cx);
        }
        let Some(p) = self.secrets.part.as_mut() else {
            return;
        };
        let Some(key) = key else {
            return self.close_part(cx);
        };
        p.key = key;
        let generation = p.parent.read(cx).edit_gen();
        if generation != p.generation {
            p.generation = generation;
            let text = p.parent.read(cx).text();
            let Some(part) = p.anchor.find(&text) else {
                return self.close_part(cx);
            };
            p.at = part.range.start;
            p.parent.update(cx, |e, cx| {
                if let Some((at, _)) = &mut e.part_room {
                    *at = p.at;
                }
                cx.notify();
            });
        }
    }

    pub(super) fn close_part(&mut self, cx: &mut Context<Self>) {
        let Some(part) = self.secrets.part.take() else {
            return;
        };
        part.parent.update(cx, |e, cx| {
            e.live_part = None;
            e.part_room = None;
            cx.notify();
        });
        let view = part.note.view.clone();
        if view.read(cx).is_dirty() {
            self.secrets.closing_parts.insert(view.entity_id(), part);
            view.update(cx, |e, cx| e.flush_secret(cx));
        }
        cx.notify();
    }

    fn remove_part(&mut self, cx: &mut Context<Self>) {
        let Some(part) = self.secrets.part.as_ref() else {
            return;
        };
        let view = part.note.view.read(cx);
        if view.secret_save().is_some() {
            return self.set_notice("Wait for the part to save.".into(), cx);
        }
        let parent = part.parent.clone();
        let mut note = parent.read(cx).text();
        let Some(old) = part.anchor.find(&note) else {
            return;
        };
        note.replace_range(old.range, &view.text());
        if let Some(part) = self.secrets.part.take() {
            part.parent.update(cx, |e, cx| {
                e.live_part = None;
                e.part_room = None;
                e.set_text_in_place(&note, cx);
                e.flush(cx);
            });
        }
        cx.notify();
    }

    fn save_part(&mut self, view: Entity<EditorView>, cx: &mut Context<Self>) {
        let id = view.entity_id();
        let Some(p) = self
            .secrets
            .part
            .as_ref()
            .filter(|p| p.note.view == view)
            .or_else(|| self.secrets.closing_parts.get(&id))
        else {
            return;
        };
        let Some((text, _)) = view.read(cx).secret_save() else {
            return;
        };
        let parent = p.parent.clone();
        let original = p.anchor.clone();
        let (anchor, pass, outer, path) = (
            p.anchor.clone(),
            p.note.password.clone(),
            p.outer.clone(),
            p.key.1.clone(),
        );
        let vault = self.vault.clone();
        let read = vault
            .read(cx)
            .call::<crate::engine::NoteText>(rnote_client::proto::Op::Read { path: path.clone() });
        cx.spawn(async move |this, cx| {
            let work = async {
                let disk = read.await.ok()?;
                let base = disk.hash;
                let (updated, wire, next) = cx
                    .background_executor()
                    .spawn(async move {
                        let mut note = match outer.as_ref() {
                            Some(password) => {
                                serial(|| rnote_seal::open(&disk.text, password)).ok()?
                            }
                            None => rnote_seal::Zeroizing::new(disk.text),
                        };
                        let part = anchor.find(&note)?;
                        let start = part.range.start;
                        let from = start + note[part.range].find(&anchor.armor)?;
                        let armor = convert::verified(&text, &pass).ok()?;
                        note.replace_range(from..from + anchor.armor.len(), &armor);
                        let next = Anchor::new(&note, start, &armor)?;
                        let wire = match outer {
                            Some(password) => convert::verified(&note, &password).ok()?,
                            None => note.to_string(),
                        };
                        Some((note, wire, next))
                    })
                    .await?;
                if !parent.read_with(cx, |e, _| original.find(&e.text()).is_some()) {
                    return None;
                }
                let save = vault.read_with(cx, |v, _| v.save(&path, wire.clone(), base));
                let Save::Saved(hash) = save.await else {
                    return None;
                };
                Some((updated, wire, next, hash))
            };
            let reply = tokio::select! {
                result = work => result,
                _ = cx.background_executor().timer(Duration::from_secs(30)) => None,
            };
            this.update(cx, |w, cx| {
                let active = w.secrets.part.as_ref().is_some_and(|p| p.note.view == view);
                if let Some((mut updated, wire, next, hash)) = reply {
                    let p = if active {
                        w.secrets.part.as_mut()
                    } else {
                        w.secrets.closing_parts.get_mut(&id)
                    };
                    let Some(p) = p else { return };
                    let part_hash = text_hash(&next.armor);
                    p.anchor = next;
                    p.parent.update(cx, |e, cx| {
                        e.disk_changed(std::mem::take(&mut updated), hash, cx)
                    });
                    view.update(cx, |e, cx| e.saved(part_hash, cx));
                    if !view.read(cx).is_dirty() {
                        w.secrets.closing_parts.remove(&id);
                    }
                    vault.update(cx, |v, cx| {
                        v.took_save(&path, wire);
                        v.read_note(&path, true, cx);
                    });
                } else {
                    if active {
                        w.close_part(cx);
                    }
                    if let Some(p) = w.secrets.closing_parts.remove(&id) {
                        w.secrets.finishing.insert(id, (path.clone(), p.note));
                        w.recover_secret(&path, view, None, cx);
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }
}
