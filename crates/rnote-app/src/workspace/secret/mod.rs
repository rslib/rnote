mod idle;
#[cfg(target_os = "macos")]
mod mac;
mod save;
use super::*;
use crate::secret::{MainPassword, seal, serial};
use rnote_seal::SecretString;
use std::path::Path;

#[cfg(test)]
mod tests;

#[derive(Default)]
pub(super) struct Keys {
    idle: Option<idle::Idle>,
    prompts: HashMap<EdKey, Prompt>,
    open: HashMap<EdKey, Open>,
    finishing: HashMap<EntityId, (String, Open)>,
    pending: HashMap<EntityId, Draft>,
    main: Option<MainPassword>,
}

impl Keys {
    fn main(&mut self, root: &Path) -> Option<SecretString> {
        let pass = self.main.as_ref()?.current(root);
        if pass.is_none() {
            self.main = None;
        }
        pass
    }

    fn lock(&mut self) {
        self.idle = None;
        self.main = None;
        self.prompts.clear();
    }
}

struct Prompt {
    input: Entity<InputState>,
    _submit: Subscription,
    busy: bool,
    error: Option<&'static str>,
}

struct Open {
    images: Entity<gpui_kit::RetainAllImageCache>,
    _events: Subscription,
    recovering: bool,
    view: Entity<EditorView>,
    password: SecretString,
}

impl Workspace {
    pub(crate) fn lock(&mut self, cx: &mut Context<Self>) {
        if self.secrets.idle.is_none()
            && self.secrets.open.is_empty()
            && self.secrets.main.is_none()
            && self.secrets.prompts.is_empty()
        {
            return;
        }
        self.secrets.lock();
        for ((_, path), note) in std::mem::take(&mut self.secrets.open) {
            if note.view.read(cx).is_dirty() {
                let view = note.view.clone();
                self.secrets
                    .finishing
                    .insert(view.entity_id(), (path, note));
                view.update(cx, |e, cx| e.flush_secret(cx));
            }
        }
        self.focus_note = true;
        cx.notify();
    }

    pub(super) fn sweep_secrets(&mut self, cx: &mut Context<Self>) {
        let open = |(pane, path): &EdKey| {
            self.layout
                .pane(*pane)
                .is_some_and(|p| p.tabs.contains(path))
        };
        self.secrets.prompts.retain(|k, _| open(k));
        if self.secrets.open.keys().any(|k| !open(k)) {
            self.lock(cx);
        }
    }

    fn unlock(
        &mut self,
        key: EdKey,
        password: SecretString,
        automatic: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.secrets.finishing.values().any(|(p, _)| *p == key.1) {
            return;
        }
        let Some(prompt) = self.secrets.prompts.get_mut(&key) else {
            return;
        };
        if prompt.busy {
            return;
        }
        let vault = self.vault.read(cx);
        let Some(NoteBody::Sealed(armor, hash)) = vault.notes.get(&key.1).cloned() else {
            return;
        };
        let root = PathBuf::from(&vault.path);
        let id = prompt.input.entity_id();
        prompt.busy = true;
        prompt.error = None;
        cx.notify();
        let job = cx.background_executor().spawn(async move {
            let main = if automatic {
                None
            } else {
                MainPassword::verify(&root, password.clone())
            };
            let text = serial(|| rnote_seal::open(&armor, &password));
            (text, main, password)
        });
        cx.spawn_in(window, async move |this, cx| {
            let (result, main, password) = job.await;
            this.update_in(cx, |w, window, cx| {
                if w.expire_secrets(cx)
                    || w.secrets
                        .prompts
                        .get(&key)
                        .is_none_or(|p| p.input.entity_id() != id)
                {
                    return;
                }
                let is_main = w.secrets.main(Path::new(&w.vault.read(cx).path)).is_some();
                if automatic && !is_main {
                    w.secrets.prompts.remove(&key);
                    cx.notify();
                    return;
                }
                let Some(p) = w.secrets.prompts.get_mut(&key) else {
                    return;
                };
                if !w
                    .layout
                    .panes
                    .iter()
                    .any(|pane| pane.id == key.0 && pane.tabs.contains(&key.1))
                {
                    return;
                }
                p.busy = false;
                cx.notify();
                let v = w.vault.read(cx);
                let disk = v.notes.get(&key.1);
                if !matches!(disk, Some(NoteBody::Sealed(_,h)) if *h == hash) {
                    p.error = Some("The file changed. Try again.");
                    return;
                }
                if let Some(main) = main
                    && main.current(Path::new(&v.path)).is_some()
                {
                    w.secrets.main = Some(main);
                }
                let text = match result {
                    Ok(t) => t,
                    Err(err) => {
                        p.error = Some(if automatic {
                            "Your main password does not open this note."
                        } else if err == rnote_seal::Error::WrongPassphrase {
                            "That is not the password. Try again."
                        } else {
                            "rnote cannot open this file."
                        });
                        return;
                    }
                };
                w.secrets.prompts.remove(&key);
                let style = note_view::editor_style(cx.global::<Look>());
                let view = cx.new(|cx| {
                    let mut e = EditorView::new(
                        &text,
                        hash.to_string(),
                        style,
                        px(crate::style::COLUMN),
                        window,
                        cx,
                    );
                    e.make_secret();
                    e
                });
                if w.layout.focused == key.0 && w.layout.current() == Some(&key.1) {
                    w.focus_note = true;
                }
                let path = key.1.clone();
                let events = cx.subscribe(&view, move |w, view, ev: &EditorEvent, cx| {
                    w.secret_event(&path, view, ev, cx)
                });
                w.secrets.open.insert(
                    key,
                    Open {
                        view,
                        password,
                        _events: events,
                        recovering: false,
                        images: gpui_kit::RetainAllImageCache::new(cx),
                    },
                );
            })
            .ok();
        })
        .detach();
    }

    pub(super) fn secret_page(
        &mut self,
        key: EdKey,
        v: &PaneView,
        f: &Frame,
        page: Page,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        self.start_idle(cx);
        if let Some(note) = self.secrets.open.get(&key) {
            let view = note.view.clone();
            let images = note.images.clone();
            let query = self.query_provider(cx);
            let root = PathBuf::from(&self.vault.read(cx).path);
            let blocks = BlockConfig {
                config_blocks: self.ext.blocks.config_blocks.clone(),
                ..Default::default()
            };
            view.update(cx, |e, cx| {
                e.set_query_provider(Some(query));
                e.set_embed_context(Some(root), key.1.clone(), None);
                e.set_block_config(blocks);
                e.set_style(f.style.clone(), cx);
                e.set_wrap_width(px(page.text_w), cx);
            });
            if v.focused && self.focus_note {
                window.focus(&view.focus_handle(cx), cx);
                self.focus_note = false;
            }
            return v_flex()
                .size_full()
                .child(
                    div()
                        .id(("lock", key.0 as usize))
                        .self_end()
                        .mr(px(page.text_x))
                        .cursor_pointer()
                        .text_color(fill(f.p.ink))
                        .child("Lock now")
                        .on_click(cx.listener(|w, _, _, cx| w.lock_windows(cx))),
                )
                .child(
                    div().flex_1().min_h_0().w_full().child(note_view::render(
                        &NoteBody::Loading,
                        f.p,
                        page,
                        Some(
                            gpui_kit::image_cache(images)
                                .size_full()
                                .child(view)
                                .into_any_element(),
                        ),
                    )),
                )
                .into_any_element();
        }
        self.secrets.prompts.entry(key.clone()).or_insert_with(|| {
            let input = cx.new(|cx| {
                InputState::new(window, cx)
                    .masked(true)
                    .placeholder("Password")
            });
            let at = key.clone();
            let submit = cx.subscribe_in(
                &input,
                window,
                move |w, input, ev: &InputEvent, window, cx| {
                    if matches!(ev, InputEvent::PressEnter { .. }) {
                        let pass = input.read(cx).value().to_string();
                        w.unlock(at.clone(), pass.into(), false, window, cx);
                    }
                },
            );
            Prompt {
                input,
                _submit: submit,
                busy: false,
                error: None,
            }
        });
        if matches!(v.body, Some(NoteBody::Sealed(..)))
            && self.secrets.prompts.get(&key).is_some_and(|p| {
                !p.busy && p.error.is_none() && p.input.read(cx).value().is_empty()
            })
            && let Some(password) = self.secrets.main(Path::new(&self.vault.read(cx).path))
        {
            self.unlock(key.clone(), password, true, window, cx);
        }
        let prompt = &self.secrets.prompts[&key];
        let input = prompt.input.clone();
        if v.focused && self.focus_note {
            input.update(cx, |i, cx| i.focus(window, cx));
            self.focus_note = false;
        }
        let hint = if prompt.busy {
            "Opening..."
        } else if matches!(v.body, Some(NoteBody::Gone)) {
            "rnote cannot open this file."
        } else {
            prompt.error.unwrap_or("This note is locked.")
        };
        v_flex()
            .size_full()
            .px(px(page.text_x))
            .pt(px(PAGE_TOP))
            .gap(px(BUTTON_GAP))
            .text_color(fill(f.p.ink))
            .child(hint)
            .child(Input::new(&input))
            .child(
                div()
                    .id(("unlock", key.0 as usize))
                    .cursor_pointer()
                    .child("Unlock")
                    .on_click(cx.listener(move |w, _, window, cx| {
                        let pass = input.read(cx).value().to_string();
                        w.unlock(key.clone(), pass.into(), false, window, cx)
                    })),
            )
            .into_any_element()
    }
}
