mod idle;
mod page;
pub(super) const NEW: &str = "@secret/New secret note";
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
    restore: Option<(EdKey, SharedString)>,
    created: Option<(EdKey, SecretString)>,
    form: Option<page::Form>,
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
        self.form = None;
        self.created = None;
        self.restore = None;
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
            self.finish_closed(path, note, cx);
        }
        self.focus_note = true;
        cx.notify();
    }

    fn finish_closed(&mut self, path: String, note: Open, cx: &mut Context<Self>) {
        if note.view.read(cx).is_dirty() {
            let view = note.view.clone();
            self.secrets
                .finishing
                .insert(view.entity_id(), (path, note));
            view.update(cx, |e, cx| e.flush_secret(cx));
        }
    }

    pub(super) fn sweep_secrets(&mut self, cx: &mut Context<Self>) {
        let open = |(pane, path): &EdKey| {
            self.layout
                .pane(*pane)
                .is_some_and(|p| p.tabs.contains(path))
        };
        if !self
            .layout
            .panes
            .iter()
            .any(|p| p.tabs.iter().any(|t| t == NEW))
        {
            self.secrets.form = None;
        }
        if self.secrets.created.as_ref().is_some_and(|(k, _)| !open(k)) {
            self.secrets.created = None;
        }
        if self.secrets.restore.as_ref().is_some_and(|(k, _)| !open(k)) {
            self.secrets.restore = None;
        }
        self.secrets.prompts.retain(|k, _| open(k));
        let closed = self
            .secrets
            .open
            .keys()
            .filter(|k| !open(k))
            .cloned()
            .collect::<Vec<_>>();
        for key in closed {
            let Some(note) = self.secrets.open.remove(&key) else {
                continue;
            };
            if let Some(pane) = self.layout.panes.iter().find(|p| {
                p.tabs.contains(&key.1) && !self.secrets.open.contains_key(&(p.id, key.1.clone()))
            }) {
                self.secrets.open.insert((pane.id, key.1), note);
            } else {
                self.finish_closed(key.1, note, cx);
            }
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
        if history_view::is_history_tab(&key.1) {
            return self.restore_secret(key, password, cx);
        }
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
                if automatic && !is_main && !w.secrets.open.keys().any(|k| k.1 == key.1) {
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
                        if automatic {
                            p.input.update(cx, |i, cx| {
                                i.set_placeholder("Password for this note", window, cx)
                            });
                        }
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
                let events = cx.subscribe(&view, move |w, view, ev: &EditorEvent, cx| {
                    let path = w
                        .secrets
                        .open
                        .iter()
                        .find(|(_, n)| n.view == view)
                        .map(|(k, _)| k.1.clone())
                        .or_else(|| {
                            w.secrets
                                .finishing
                                .get(&view.entity_id())
                                .map(|(p, _)| p.clone())
                        });
                    if let Some(path) = path {
                        w.secret_event(&path, view, ev, cx)
                    }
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

    fn password_prompt(&mut self, key: &EdKey, window: &mut Window, cx: &mut Context<Self>) {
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
            let text_w = page.text_w.min(392.);
            let page = Page {
                text_w,
                text_x: (v.width - text_w) / 2.,
            };
            let view = note.view.clone();
            let images = note.images.clone();
            let query = self.query_provider(cx);
            let root = PathBuf::from(&self.vault.read(cx).path);
            let blocks = BlockConfig {
                config_blocks: self.ext.blocks.config_blocks.clone(),
                ..Default::default()
            };
            view.update(cx, |e, cx| {
                let title = sidebar::tree::title(&key.1).to_string();
                let p = f.p;
                e.set_decor(
                    Some(Rc::new(move |_, _| {
                        page::heading(title.clone(), p)
                            .pt(px(44.))
                            .pb(px(22.))
                            .into_any_element()
                    })),
                    None,
                );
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
        self.password_prompt(&key, window, cx);
        if matches!(v.body, Some(NoteBody::Sealed(..)))
            && self
                .secrets
                .created
                .as_ref()
                .is_some_and(|(k, _)| k == &key)
            && let Some((_, password)) = self.secrets.created.take()
        {
            self.unlock(key.clone(), password, false, window, cx);
        }
        if matches!(v.body, Some(NoteBody::Sealed(..)))
            && self.secrets.prompts.get(&key).is_some_and(|p| {
                !p.busy && p.error.is_none() && p.input.read(cx).value().is_empty()
            })
            && let Some(password) = self
                .secrets
                .open
                .iter()
                .find(|(k, _)| k.1 == key.1)
                .map(|(_, n)| n.password.clone())
                .or_else(|| self.secrets.main(Path::new(&self.vault.read(cx).path)))
        {
            self.unlock(key.clone(), password, true, window, cx);
        }
        let prompt = &self.secrets.prompts[&key];
        let input = prompt.input.clone();
        if v.focused && self.focus_note {
            input.update(cx, |i, cx| i.focus(window, cx));
            self.focus_note = false;
        }
        self.locked_page(key, v, f.p, window, cx)
    }
}

pub(crate) fn lock_icon(open: bool, p: Palette) -> gpui_kit::Div {
    let stroke = fill(p.muted);
    div()
        .relative()
        .flex_none()
        .size(px(13.))
        .child(
            div()
                .absolute()
                .left(px(3.5))
                .top(px(1.))
                .w(px(6.))
                .h(px(6.))
                .border_1()
                .border_color(stroke)
                .rounded_t(px(3.)),
        )
        .when(open, |d| {
            d.child(
                div()
                    .absolute()
                    .left(px(7.))
                    .top(px(3.5))
                    .size(px(3.))
                    .bg(fill(p.paper)),
            )
        })
        .child(
            div()
                .absolute()
                .left(px(2.))
                .top(px(5.5))
                .w(px(9.))
                .h(px(6.))
                .rounded(px(1.5))
                .border_1()
                .border_color(stroke),
        )
}

impl Workspace {
    pub(crate) fn is_unlocked(&self, path: &str) -> bool {
        self.secrets.open.keys().any(|k| k.1 == path)
    }

    pub(super) fn rekey_secrets(&mut self, from: &str, to: &str, cx: &mut Context<Self>) {
        for ((pane, path), note) in std::mem::take(&mut self.secrets.open) {
            let next = layout::renamed(&path, from, to).unwrap_or(path);
            if let Some(old) = self.secrets.open.insert((pane, next.clone()), note) {
                self.finish_closed(next, old, cx);
            }
        }
    }
}

impl Workspace {
    pub(super) fn ask_restore(
        &mut self,
        pane: PaneId,
        note: &str,
        armor: SharedString,
        cx: &mut Context<Self>,
    ) {
        let key = (pane, history_view::history_path(note));
        self.start_idle(cx);
        self.secrets.prompts.remove(&key);
        self.secrets.restore = Some((key, armor));
        self.focus_note = true;
        cx.notify();
    }

    pub(super) fn restore_page(
        &mut self,
        v: &PaneView,
        note: &str,
        p: Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let key = (v.id, history_view::history_path(note));
        self.secrets.restore.as_ref().filter(|(k, _)| k == &key)?;
        self.password_prompt(&key, window, cx);
        if v.focused && self.focus_note {
            self.secrets.prompts[&key]
                .input
                .update(cx, |i, cx| i.focus(window, cx));
            self.focus_note = false;
        }
        Some(self.locked_page(key, v, p, window, cx))
    }

    fn restore_secret(&mut self, key: EdKey, password: SecretString, cx: &mut Context<Self>) {
        let Some((_, armor)) = self.secrets.restore.as_ref().filter(|(k, _)| k == &key) else {
            return;
        };
        let Some(path) = history_view::note_path_of(&key.1).map(str::to_string) else {
            return;
        };
        let Some(prompt) = self.secrets.prompts.get_mut(&key).filter(|p| !p.busy) else {
            return;
        };
        let Some(NoteBody::Sealed(_, base)) = self.vault.read(cx).notes.get(&path) else {
            prompt.error = Some("Open the current note first.");
            cx.notify();
            return;
        };
        let base = base.to_string();
        let armor = armor.to_string();
        let id = prompt.input.entity_id();
        prompt.busy = true;
        cx.notify();
        let job = cx.background_executor().spawn(async move {
            serial(|| {
                let text = rnote_seal::open(&armor, &password)?;
                seal(&text, &password)
            })
        });
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let Ok(Some(save)) = this.update(cx, |w, cx| {
                if w.expire_secrets(cx) {
                    return None;
                }
                let p = w
                    .secrets
                    .prompts
                    .get_mut(&key)
                    .filter(|p| p.input.entity_id() == id)?;
                let Ok(armor) = result else {
                    p.busy = false;
                    p.error = Some("That is not the password. Try again.");
                    cx.notify();
                    return None;
                };
                if w.secrets
                    .open
                    .iter()
                    .any(|(k, n)| k.1 == path && n.view.read(cx).is_dirty())
                    || w.secrets.finishing.values().any(|(name, _)| name == &path)
                {
                    let p = w.secrets.prompts.get_mut(&key)?;
                    p.busy = false;
                    p.error = Some("Wait for the note to save first.");
                    cx.notify();
                    return None;
                }
                Some(w.vault.read(cx).save(&path, armor, base))
            }) else {
                return;
            };
            let reply = save.await;
            this.update(cx, |w, cx| {
                w.vault.update(cx, |v, cx| v.read_note(&path, true, cx));
                let Some(p) = w
                    .secrets
                    .prompts
                    .get_mut(&key)
                    .filter(|p| p.input.entity_id() == id)
                else {
                    return;
                };
                if matches!(reply, Save::Saved(_)) {
                    w.secrets.prompts.remove(&key);
                    w.secrets.restore = None;
                    w.set_notice("Restored as a new version.".into(), cx);
                } else {
                    p.error = Some("Could not restore. Check the current version.");
                    p.busy = false;
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }
}
