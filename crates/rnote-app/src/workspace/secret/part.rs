use super::*;

pub(super) struct Ask {
    parent: Entity<EditorView>,
    pub(super) path: String,
    spot: Spot,
    hint: Option<String>,
    pub(super) prompt: Prompt,
}

const PART_WAITS: &str = "Wait for the note to save.";
const PART_CHANGED: &str = "The secret part changed. Open it again.";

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
        let generation = parent.read(cx).edit_gen();
        let (Some(spot), Some(key)) = (
            Spot::new(&text, at, part.armor, generation),
            self.part_key(&parent),
        ) else {
            return;
        };
        self.close_part(cx);
        self.close_other_parts(cx);
        self.dismiss_part_prompt(cx);
        self.start_idle(cx);
        let path = key.1.clone();
        let input = self.password_input_at(key, "Password", window, cx);
        let submit = cx.subscribe_in(&input, window, |w, _, ev: &InputEvent, window, cx| {
            if matches!(ev, InputEvent::PressEnter { .. }) {
                w.unlock_part(window, cx);
            }
        });
        input.update(cx, |i, cx| i.focus(window, cx));
        self.secrets.part_prompt = Some(Ask {
            parent,
            path,
            spot,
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
        let root = PathBuf::from(&self.vault.read(cx).path);
        cx.spawn_in(window, async move |this, cx| {
            let mut tries = 0;
            loop {
                let ready = this.read_with(cx, |w, cx| w.part_to_open(id, cx));
                let Ok(Some(ready)) = ready else { return };
                let Some(armor) = ready else {
                    let stop = this.update(cx, |w, cx| w.prompt_waits(&mut tries, cx));
                    if stop.unwrap_or(true) {
                        return;
                    }
                    cx.background_executor()
                        .timer(Duration::from_millis(50))
                        .await;
                    continue;
                };
                let (sealed, pass) = (armor.clone(), password.clone());
                let folder = root.clone();
                let opened = cx
                    .background_executor()
                    .spawn(async move {
                        let text = serial(|| rnote_seal::open(&sealed, &pass)).ok()?;
                        let main = crate::secret::read_check(&folder)
                            .map(|check| MainPassword::checked(check, pass));
                        Some((text, main))
                    })
                    .await;
                let done = this.update_in(cx, |w, window, cx| {
                    if w.expire_secrets(cx) {
                        return true;
                    }
                    // A save of this part can land while its password opens.
                    if w.part_to_open(id, cx) != Some(Some(armor.clone())) {
                        return false;
                    }
                    let Some(ask) = w.secrets.part_prompt.as_mut() else {
                        return true;
                    };
                    ask.spot.follow(&ask.parent, cx);
                    let (parent, at) = (ask.parent.clone(), ask.spot.at);
                    if let Some((text, main)) = opened {
                        w.dismiss_part_prompt(cx);
                        w.open_part(parent, at, &armor, (&text, password.clone()), window, cx);
                        match main {
                            Some(Ok(main)) => w.vault.update(cx, |v, cx| v.typed_main(&main, cx)),
                            Some(Err(rnote_seal::Error::WrongPassphrase)) => {
                                if let Some(part) = &w.secrets.part {
                                    let id = part.note.view.entity_id();
                                    w.offer_move(id, &password, cx);
                                }
                            }
                            _ => {}
                        }
                    } else {
                        ask.prompt.state = PromptState::WrongPassword(ask.hint.clone());
                        parent.update(cx, |e, cx| {
                            e.part_room = Some((at, 90));
                            cx.notify();
                        });
                    }
                    cx.notify();
                    true
                });
                if done.unwrap_or(true) {
                    return;
                }
            }
        })
        .detach();
        cx.notify();
    }

    /// The armor that prompt `id` asks for, or an inner `None` while a save of it is on the
    /// way. `None` when the prompt closed.
    fn part_to_open(&self, id: EntityId, cx: &App) -> Option<Option<String>> {
        let ask = self.secrets.part_prompt.as_ref()?;
        if ask.prompt.input.entity_id() != id {
            return None;
        }
        let armor = &ask.spot.anchor.armor;
        let saving = self.part_saves(&ask.path, Some(armor), cx);
        let there = ask.spot.anchor.find(&ask.parent.read(cx).text()).is_some();
        Some((!saving && there).then(|| armor.clone()))
    }

    /// Stops a prompt whose note does not take the saved part, such as one in a conflict.
    fn prompt_waits(&mut self, tries: &mut u32, cx: &mut Context<Self>) -> bool {
        let Some(ask) = &self.secrets.part_prompt else {
            return true;
        };
        if self.part_saves(&ask.path, None, cx) {
            *tries = 0;
            return false;
        }
        *tries += 1;
        if *tries < 100 {
            return false;
        }
        if let Some(ask) = &mut self.secrets.part_prompt {
            ask.prompt.state = PromptState::Locked;
        }
        self.set_notice(PART_WAITS.into(), cx);
        cx.notify();
        true
    }

    pub(crate) fn part_row(
        &mut self,
        parent: Entity<EditorView>,
        at: usize,
        p: Skin,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let host = cx.weak_entity();
        if let Some(part) = self
            .secrets
            .part
            .as_ref()
            .filter(|part| part.parent == parent && part.spot.at == at)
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
                            return w.set_notice(PART_WAITS.into(), cx);
                        }
                        let text = part.parent.read(cx).text();
                        let Some(old) = part.spot.anchor.find(&text) else {
                            return w.set_notice(PART_WAITS.into(), cx);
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
                .text_size(px(p.sizes.ui(12.)))
                .text_color(fill(p.muted))
                .child(lock_icon(true, p))
                .child(
                    div()
                        .font_weight(MEDIUM)
                        .text_color(fill(p.text))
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
                .border_color(fill(p.text))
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
            .text_size(px(p.sizes.ui(13.)))
            .text_color(fill(p.text))
            .child(lock_icon(false, p))
            .child(div().font_weight(MEDIUM).child("Secret"));
        let body = v_flex()
            .w_full()
            .border_1()
            .border_color(fill(p.line))
            .rounded(px(p.sizes.corner(7.)))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation());
        if let Some(a) = self
            .secrets
            .part_prompt
            .as_ref()
            .filter(|a| a.parent == parent && a.spot.at == at)
        {
            let input = crate::editor::password_clipboard(div().flex_1(), &a.prompt.input)
                .child(page::bare(&a.prompt.input, 14.));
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
                        .text_size(px(p.sizes.ui(12.)))
                        .text_color(fill(p.error))
                        .child("That is not the password."),
                );
                if let Some(hint) = hint {
                    body = body.child(
                        div()
                            .px(px(12.))
                            .pb(px(6.))
                            .text_size(px(p.sizes.ui(12.)))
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
                        .text_size(px(p.sizes.ui(12.)))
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
        if matches.len() != self.copies || self.index >= self.copies {
            return None;
        }
        Some(matches.swap_remove(self.index))
    }
}

/// Where a part stands in its note, followed through edits and saves.
struct Spot {
    anchor: Anchor,
    /// Older armor of the same part, which an editor can hold until it takes the save.
    seen: Vec<Anchor>,
    at: usize,
    generation: u64,
}

impl Spot {
    fn new(text: &str, at: usize, armor: &str, generation: u64) -> Option<Self> {
        Some(Self {
            anchor: Anchor::new(text, at, armor)?,
            seen: vec![],
            at,
            generation,
        })
    }

    fn find(&self, text: &str) -> Option<usize> {
        std::iter::once(&self.anchor)
            .chain(&self.seen)
            .find_map(|a| a.find(text))
            .map(|p| p.range.start)
    }

    /// Follows the edits of the note. False when the part is gone.
    fn follow(&mut self, parent: &Entity<EditorView>, cx: &mut App) -> bool {
        let generation = parent.read(cx).edit_gen();
        if generation == self.generation {
            return true;
        }
        self.generation = generation;
        let text = parent.read(cx).text();
        let Some(at) = self.find(&text) else {
            return false;
        };
        if self.anchor.find(&text).is_some() {
            self.seen.clear();
        }
        let old = std::mem::replace(&mut self.at, at);
        parent.update(cx, |e, cx| {
            if let Some((room, _)) = e.part_room.as_mut().filter(|(room, _)| *room == old) {
                *room = at;
            }
            cx.notify();
        });
        true
    }

    fn saved_as(&mut self, old: &Anchor, next: &Anchor) {
        if self.anchor.armor != old.armor || self.anchor.copies != old.copies {
            return;
        }
        self.seen.push(self.anchor.clone());
        if self.anchor.index == old.index {
            self.anchor = next.clone();
        } else {
            // One copy less of the same armor.
            self.anchor.copies -= 1;
            self.anchor.index -= usize::from(self.anchor.index > old.index);
        }
    }
}

enum Put {
    Saved(rnote_seal::Zeroizing<String>, String, Anchor, String),
    Failed,
    Lost,
}

pub(super) struct Live {
    pub(super) key: EdKey,
    pub(super) note: Open,
    parent: Entity<EditorView>,
    outer: Option<SecretString>,
    spot: Spot,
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
        let generation = parent.read(cx).edit_gen();
        let Some(spot) = Spot::new(&parent.read(cx).text(), at, armor, generation) else {
            return self.set_notice(PART_CHANGED.into(), cx);
        };
        self.close_part(cx);
        self.close_other_parts(cx);
        self.start_idle(cx);
        let outer = self.secrets.open.get(&key).map(|n| n.password.clone());
        let (text, password) = opened;
        let root = PathBuf::from(&self.vault.read(cx).path);
        let look = cx.global::<Look>();
        let (style, column) = (EditorStyle::new(look), look.sizes.column());
        let query = self.query_provider(cx);
        let blocks = BlockConfig {
            config_blocks: self.ext.blocks.config_blocks.clone(),
            ..Default::default()
        };
        let view = cx.new(|cx| {
            let mut e = EditorView::new(text, text_hash(armor), style, px(column), window, cx);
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
        self.focus_uncovered(view.focus_handle(cx), window, cx);
        self.secrets.part = Some(Live {
            key,
            spot,
            parent,
            outer,
            note: Open {
                view,
                full_width: Cell::default(),
                password,
                _events: [events, state],
                late: false,
                recovering: false,
                images: gpui_kit::RetainAllImageCache::new(cx),
            },
        });
        cx.notify();
    }

    /// Gives the live part the newest notes for its tables, as the page does for its editor.
    pub(in crate::workspace) fn follow_part_query(&mut self, cx: &mut Context<Self>) {
        if let Some(view) = self.secrets.part.as_ref().map(|p| p.note.view.clone()) {
            let query = self.query_provider(cx);
            view.update(cx, |e, _| e.set_query_provider(Some(query)));
        }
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
        // A running "Make secret" clears the note itself.
        if self.secrets.make.as_ref().is_some_and(|m| !m.busy) {
            self.follow_make(cx);
        }
        if let Some(ask) = &mut self.secrets.part_prompt
            && !ask.spot.follow(&ask.parent, cx)
        {
            self.dismiss_part_prompt(cx);
            self.set_notice(PART_CHANGED.into(), cx);
        }
        let Some(p) = self.secrets.part.as_mut() else {
            return;
        };
        let Some(key) = key else {
            return self.close_part(cx);
        };
        p.key = key;
        if !p.spot.follow(&p.parent, cx) {
            self.close_part(cx);
        }
    }

    pub(super) fn close_other_parts(&self, cx: &mut Context<Self>) {
        for other in self.other_windows(cx) {
            other.update(cx, |w, cx| w.close_part(cx));
        }
    }

    fn other_windows(&self, cx: &App) -> Vec<Entity<Self>> {
        let windows = self.vault.read(cx).windows();
        windows.filter(|w| w.entity_id() != self.id).collect()
    }

    /// Whether a part of `path` still has edits on the way to the disk in any window.
    pub(super) fn part_saves(&self, path: &str, armor: Option<&str>, cx: &App) -> bool {
        let here = |w: &Self| {
            w.secrets
                .closing_parts
                .values()
                .chain(&w.secrets.part)
                .any(|p| {
                    p.key.1 == path
                        && armor.is_none_or(|a| p.spot.anchor.armor == a)
                        && p.note.view.read(cx).is_dirty()
                })
        };
        here(self) || self.other_windows(cx).iter().any(|w| here(w.read(cx)))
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
            return self.set_notice(PART_WAITS.into(), cx);
        }
        let parent = part.parent.clone();
        let mut note = parent.read(cx).text();
        let Some(old) = part.spot.anchor.find(&note) else {
            return self.set_notice(PART_WAITS.into(), cx);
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

    fn is_live(&self, view: &Entity<EditorView>) -> bool {
        self.secrets
            .part
            .as_ref()
            .is_some_and(|p| p.note.view == *view)
    }

    fn live_part(&mut self, view: &Entity<EditorView>) -> Option<&mut Live> {
        if self.is_live(view) {
            self.secrets.part.as_mut()
        } else {
            self.secrets.closing_parts.get_mut(&view.entity_id())
        }
    }

    fn save_part(&mut self, view: Entity<EditorView>, cx: &mut Context<Self>) {
        let Some((text, _)) = view.read(cx).secret_save() else {
            return;
        };
        let Some(password) = self.live_part(&view).map(|p| p.note.password.clone()) else {
            return;
        };
        let job = cx
            .background_executor()
            .spawn(async move { convert::verified(&text, &password) });
        cx.spawn(async move |this, cx| {
            let mut put = Put::Lost;
            if let Ok(armor) = job.await {
                // The note can change between the read and the write, so a few tries.
                for _ in 0..8 {
                    match put_part(&this, &view, &armor, cx).await {
                        Some(done) => {
                            put = done;
                            break;
                        }
                        None => put = Put::Failed,
                    }
                }
            }
            this.update(cx, |w, cx| w.part_put(view, put, cx)).ok();
        })
        .detach();
    }

    fn part_put(&mut self, view: Entity<EditorView>, put: Put, cx: &mut Context<Self>) {
        let id = view.entity_id();
        let live = self.is_live(&view);
        let Some(p) = self.live_part(&view) else {
            return;
        };
        let path = p.key.1.clone();
        match put {
            Put::Saved(mut updated, wire, next, hash) => {
                let old = p.spot.anchor.clone();
                p.spot.saved_as(&old, &next);
                p.parent.update(cx, |e, cx| {
                    e.disk_changed(std::mem::take(&mut updated), hash, cx)
                });
                let follow = |w: &mut Self| {
                    if let Some(ask) = &mut w.secrets.part_prompt
                        && ask.path == path
                    {
                        ask.spot.saved_as(&old, &next);
                    }
                };
                follow(self);
                for other in self.other_windows(cx) {
                    other.update(cx, |w, _| follow(w));
                }
                view.update(cx, |e, cx| e.saved(text_hash(&next.armor), cx));
                if !view.read(cx).is_dirty() && self.secrets.closing_parts.remove(&id).is_some() {
                    self.vault.update(cx, |v, cx| v.trim_later(cx));
                }
                self.vault.update(cx, |v, cx| {
                    v.took_save(&path, wire);
                    v.read_note(&path, true, cx);
                });
            }
            Put::Failed if live => {
                view.update(cx, |e, cx| e.save_failed(cx));
                self.set_notice("Could not save this secret part. Trying again.".into(), cx);
            }
            _ => {
                if live {
                    self.close_part(cx);
                }
                if let Some(p) = self.secrets.closing_parts.remove(&id) {
                    self.secrets.finishing.insert(id, (path.clone(), p.note));
                    self.recover_secret(&path, view, None, cx);
                }
            }
        }
        cx.notify();
    }
}

/// Waits for `work`. `None` when it takes over 2 s and the part is not open any more.
async fn while_live<T>(
    this: &WeakEntity<Workspace>,
    view: &Entity<EditorView>,
    cx: &mut gpui::AsyncApp,
    work: impl Future<Output = T>,
) -> Option<T> {
    let mut work = std::pin::pin!(work);
    loop {
        tokio::select! {
            r = &mut work => return Some(r),
            _ = cx.background_executor().timer(Duration::from_secs(2)) => {}
        }
        if !this.read_with(cx, |w, _| w.is_live(view)).unwrap_or(false) {
            return None;
        }
    }
}

/// One try to write `armor` in the place of the part. `None` when the note changed or
/// moved meanwhile.
async fn put_part(
    this: &WeakEntity<Workspace>,
    view: &Entity<EditorView>,
    armor: &str,
    cx: &mut gpui::AsyncApp,
) -> Option<Put> {
    let spot = this.update(cx, |w, cx| {
        let p = w.live_part(view)?;
        let key = p.key.1.clone();
        let (anchor, outer) = (p.spot.anchor.clone(), p.outer.clone());
        p.spot.find(&p.parent.read(cx).text())?;
        Some((key, anchor, outer, w.vault.clone()))
    });
    let Ok(Some((path, anchor, outer, vault))) = spot else {
        return Some(Put::Lost);
    };
    let timer = cx.background_executor().clone();
    let held = vault.clone();
    let check = cx.clone();
    let at = path.clone();
    let free = async move {
        while held.read_with(&check, |v, _| v.holds_saves(&at)) {
            timer.timer(Duration::from_millis(50)).await;
        }
    };
    if while_live(this, view, cx, free).await.is_none() {
        return Some(Put::Failed);
    }
    let moved = |cx: &mut gpui::AsyncApp| {
        this.update(cx, |w, cx| {
            w.live_part(view).is_some_and(|p| p.key.1 != path)
                || w.vault.read(cx).holds_saves(&path)
        })
        .unwrap_or(false)
    };
    let failed = |cx: &mut gpui::AsyncApp| (!moved(cx)).then_some(Put::Failed);
    let read = vault.read_with(cx, |v, _| {
        v.call::<crate::engine::NoteText>(rnote_client::proto::Op::Read { path: path.clone() })
    });
    let Some(Ok(disk)) = while_live(this, view, cx, read).await else {
        return failed(cx);
    };
    let base = disk.hash;
    let armor = armor.to_owned();
    let spliced = cx
        .background_executor()
        .spawn(async move {
            let mut note = match outer.as_ref() {
                Some(password) => serial(|| rnote_seal::open(&disk.text, password)).ok()?,
                None => rnote_seal::Zeroizing::new(disk.text),
            };
            let part = anchor.find(&note)?;
            let start = part.range.start;
            let from = start + note[part.range].find(&anchor.armor)?;
            note.replace_range(from..from + anchor.armor.len(), &armor);
            let next = Anchor::new(&note, start, &armor)?;
            let wire = match outer {
                Some(password) => convert::verified(&note, &password).ok()?,
                None => note.to_string(),
            };
            Some((note, wire, next))
        })
        .await;
    let Some((updated, wire, next)) = spliced else {
        return Some(Put::Lost);
    };
    let save = vault.read_with(cx, |v, _| v.save(&path, wire.clone(), base));
    match while_live(this, view, cx, save).await {
        Some(Save::Saved(hash)) => Some(Put::Saved(updated, wire, next, hash)),
        Some(Save::Conflict(..)) => None,
        _ => failed(cx),
    }
}
