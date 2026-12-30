mod access;
mod convert;
mod idle;
mod make;
mod page;
mod part;
pub(crate) use page::bare;
pub(super) const CHANGE: &str = "@secret/Change main password";
pub(super) const NEW: &str = "@secret/New secret note";
#[cfg(target_os = "macos")]
mod mac;
mod remember;
mod save;
use super::*;
use crate::secret::{MainPassword, seal, serial};
use rnote_seal::{ExposeSecret, SecretString, Zeroizing};
use std::cell::Cell;
#[cfg(test)]
use std::path::Path;

#[cfg(test)]
mod tests;

#[derive(Default)]
pub(super) struct Keys {
    pub(super) card: Option<rnote_core::Hash>,
    restore: Option<(EdKey, SharedString)>,
    offer: Option<EntityId>,
    rotation: Option<page::Rotation>,
    panel: Option<EdKey>,
    form: Option<page::Form>,
    checking: Option<Task<()>>,
    setup_check: Option<Option<String>>,
    part_prompt: Option<part::Ask>,
    part: Option<part::Live>,
    make: Option<make::Make>,
    reopening: Option<make::Reopen>,
    closing_parts: HashMap<EntityId, part::Live>,
    /// Each password field and the tab that it is on.
    passwords: Vec<(gpui_kit::WeakFocusHandle, EdKey)>,
    prompts: HashMap<EdKey, Prompt>,
    wait_for_click: HashSet<EdKey>,
    open: HashMap<EdKey, Open>,
    finishing: HashMap<EntityId, (String, Open)>,
    pending: HashMap<EntityId, Draft>,
}

#[derive(Default)]
pub(crate) struct Session {
    #[cfg(test)]
    pause_after_part: Option<watch::Sender<bool>>,
    changing: bool,
    access: access::Access,
    idle: Option<idle::Idle>,
    lifetime: Rc<()>,
    main: Option<MainPassword>,
    own: HashMap<String, SecretString>,
    /// The keyed hashes of the passwords whose offer to move the user dismissed.
    kept: HashSet<u64>,
    kept_key: std::hash::RandomState,
}

impl Session {
    fn hash_kept(&self, password: &SecretString) -> u64 {
        std::hash::BuildHasher::hash_one(&self.kept_key, password.expose_secret())
    }
}

impl Keys {
    /// True while a form for a new password is over or in a note.
    pub(super) fn is_making(&self) -> bool {
        self.make.is_some() || self.panel.is_some()
    }

    fn offered(&self) -> Option<(&EdKey, &Open)> {
        let id = self.offer?;
        self.part
            .iter()
            .map(|part| (&part.key, &part.note))
            .chain(&self.open)
            .find(|(_, note)| note.view.entity_id() == id)
    }

    pub(super) fn view(&self, key: &EdKey) -> Option<Entity<EditorView>> {
        self.open.get(key).map(|note| note.view.clone())
    }

    pub(super) fn is_late(&self, key: &EdKey) -> bool {
        self.open.get(key).is_some_and(|note| note.late)
    }

    pub(super) fn forget_hover(&self, cx: &mut App) {
        for note in self.open.values() {
            note.view.update(cx, |e, _| e.forget_hover());
        }
    }
}

impl Session {
    pub(crate) fn follow(&mut self, change: &PathChange) {
        self.access.forget(change);
        for (path, password) in std::mem::take(&mut self.own) {
            if let Some(next) = crate::vault::followed(&path, std::slice::from_ref(change)) {
                self.own.insert(next, password);
            }
        }
    }

    fn check_main(&mut self, check: Option<&str>) {
        if self
            .main
            .as_ref()
            .is_some_and(|m| Some(m.check.as_str()) != check)
        {
            self.main = None;
        }
    }

    fn password(&self, path: &str) -> Option<SecretString> {
        self.own
            .get(path)
            .cloned()
            .or_else(|| self.main.as_ref().map(|m| m.password.clone()))
    }

    /// Forgets the own password of `path` if it is still `failed`: another window may hold a newer one.
    fn forget_own(&mut self, path: &str, failed: &SecretString) {
        let same = |p: &SecretString| p.expose_secret() == failed.expose_secret();
        if self.own.get(path).is_some_and(same) {
            self.own.remove(path);
        }
    }
}

impl Vault {
    fn remember_password(
        &mut self,
        path: String,
        password: SecretString,
        main: Option<MainPassword>,
        cx: &mut Context<Self>,
    ) {
        if let Some(main) = main {
            self.secrets.own.retain(|key, pass| {
                key != &path && pass.expose_secret() != main.password.expose_secret()
            });
            self.typed_main(&main, cx);
            self.secrets.main = Some(main);
        } else if self
            .secrets
            .main
            .as_ref()
            .is_none_or(|m| m.password.expose_secret() != password.expose_secret())
        {
            self.secrets.own.insert(path, password);
        }
        cx.refresh_windows();
    }
}

enum PromptState {
    Locked,
    Opening,
    Saving,
    MainRejected,
    WrongPassword(Option<String>),
    Failed(&'static str),
}

struct Prompt {
    input: Entity<InputState>,
    _submit: Subscription,
    state: PromptState,
}

struct Open {
    images: Entity<gpui_kit::RetainAllImageCache>,
    _events: [Subscription; 2],
    late: bool,
    recovering: bool,
    view: Entity<EditorView>,
    password: SecretString,
    /// The edit stamp and whether the note asked for all the room then.
    full_width: Cell<Option<(u64, bool)>>,
}

impl Workspace {
    fn lock(&mut self, cx: &mut Context<Self>) {
        self.vault.update(cx, |v, _| {
            if self.has_secrets() || v.secrets.has_password() {
                v.remember.block();
            } else {
                v.remember.cancel_read();
            }
            v.secrets.lock();
        });
        self.close_secrets(cx);
    }

    /// Offers to move all that `password` opens, unless the user dismissed that before.
    fn offer_move(&mut self, id: EntityId, password: &SecretString, cx: &App) {
        let session = &self.vault.read(cx).secrets;
        if !session.kept.contains(&session.hash_kept(password)) {
            self.secrets.offer = Some(id);
        }
    }

    fn close_secrets(&mut self, cx: &mut Context<Self>) {
        self.vault.update(cx, |v, cx| {
            v.secrets.leave(self.id);
            cx.notify();
        });
        self.drop_peek(cx);
        // It can show what is in a secret note.
        cx.emit(WorkspaceEvent::FullFlame(None));
        self.highlights.clear();
        self.secrets.offer = None;
        self.secrets.rotation = None;
        self.secrets.panel = None;
        self.secrets.form = None;
        self.secrets.checking = None;
        self.secrets.setup_check = None;
        self.secrets.restore = None;
        self.cancel_make(cx);
        self.secrets.reopening = None;
        self.dismiss_part_prompt(cx);
        self.close_part(cx);
        self.secrets.prompts.clear();
        for ((_, path), note) in std::mem::take(&mut self.secrets.open) {
            self.finish_closed(path, note, cx);
        }
        self.lock_pages(cx);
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
        self.sweep_parts(cx);
        let open = |(pane, path): &EdKey| {
            self.layout
                .pane(*pane)
                .is_some_and(|p| p.tabs.contains(path))
        };
        if self
            .secrets
            .panel
            .as_ref()
            .is_some_and(|k| !open(k) || self.layout.current() != Some(&k.1))
        {
            self.secrets.panel = None;
            // The skin can draw the window again.
            Self::draw_next(cx);
        }
        if self.secrets.panel.is_none()
            && !self
                .layout
                .panes
                .iter()
                .any(|p| p.tabs.iter().any(|t| t == NEW || t == CHANGE))
        {
            self.secrets.form = None;
            self.secrets.checking = None;
            self.secrets.setup_check = None;
        }
        if !self.layout.paths().contains(&CHANGE) {
            self.secrets.rotation = None;
        }
        if self.secrets.restore.as_ref().is_some_and(|(k, _)| !open(k)) {
            self.secrets.restore = None;
        }
        self.secrets.prompts.retain(|k, _| open(k));
        self.secrets.wait_for_click.retain(open);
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
            self.vault
                .update(cx, |v, cx| v.stop_readers(note.view.entity_id(), cx));
            if let Some(pane) = self.layout.panes.iter().find(|p| {
                let target = (p.id, key.1.clone());
                p.tabs.contains(&key.1)
                    && !self.secrets.open.contains_key(&target)
                    && !self.secrets.wait_for_click.contains(&target)
            }) {
                let target = (pane.id, key.1);
                self.secrets.prompts.remove(&target);
                self.secrets.open.insert(target, note);
            } else {
                self.finish_closed(key.1, note, cx);
            }
        }
        self.lock_pages(cx);
    }

    pub(super) fn require_click(&mut self) {
        if let Some(path) = self
            .layout
            .current()
            .filter(|p| rnote_core::is_sealed_path(p))
        {
            let key = (self.layout.focused, path.to_owned());
            if !self.secrets.open.contains_key(&key) {
                self.secrets.prompts.remove(&key);
                self.secrets.wait_for_click.insert(key);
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
        if NoteTab::History.note(&key.1).is_some() {
            return self.restore_secret(key, password, cx);
        }
        if !automatic {
            let is_empty = password.expose_secret().is_empty();
            if self.secrets.wait_for_click.remove(&key)
                && is_empty
                && self.vault.read(cx).secrets.password(&key.1).is_some()
            {
                cx.notify();
                return;
            }
            if is_empty && self.vault.read(cx).remember.source_pending() {
                return;
            }
            // Before the scripts are ready, rnote does not know yet if the config gives one.
            let may_open = !*self.ext.ready.borrow() || self.vault.read(cx).can_open_alone();
            if is_empty && may_open {
                if let Some(prompt) = self.secrets.prompts.get_mut(&key) {
                    prompt.state = PromptState::Locked;
                }
                self.try_remembered(&key.1, cx);
                return;
            }
            self.vault.read(cx).remember.cancel_read();
        }
        let Some(prompt) = self.secrets.prompts.get_mut(&key) else {
            return;
        };
        if self.secrets.finishing.values().any(|(p, _)| *p == key.1) {
            if !automatic {
                prompt.state = PromptState::Saving;
                cx.notify();
            }
            return;
        }
        if matches!(prompt.state, PromptState::Opening) {
            return;
        }
        let vault = self.vault.read(cx);
        let Some(NoteBody::Sealed(armor, hash)) = vault.notes.get(&key.1).cloned() else {
            return;
        };
        let root = PathBuf::from(&vault.path);
        let id = prompt.input.entity_id();
        prompt.state = PromptState::Opening;
        let path = key.1.clone();
        cx.notify();
        let job = cx.background_executor().spawn(async move {
            let text = serial(|| rnote_seal::open(&armor, &password));
            let hint = if !automatic && matches!(text, Err(rnote_seal::Error::WrongPassphrase)) {
                crate::secret::hint(&root, &path)
            } else {
                None
            };
            let mut check = crate::secret::read_check(&root);
            let verified = if !automatic
                && text.is_ok()
                && let Some(before) = check.take()
            {
                let result = MainPassword::checked(before.clone(), password.clone());
                check = crate::secret::read_check(&root);
                (check.as_ref() == Some(&before)).then_some(result)
            } else {
                None
            };
            (text, password, check, hint, verified)
        });
        cx.spawn_in(window, async move |this, cx| {
            let (result, password, check, hint, verified) = job.await;
            this.update_in(cx, |w, window, cx| {
                if w.expire_secrets(cx)
                    || w.secrets
                        .prompts
                        .get(&key)
                        .is_none_or(|p| p.input.entity_id() != id)
                {
                    return;
                }
                w.vault
                    .update(cx, |v, _| v.secrets.check_main(check.as_deref()));
                let is_main = w.vault.read(cx).secrets.main.is_some();
                if automatic && !is_main && !w.vault.read(cx).secrets.own.contains_key(&key.1) {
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
                cx.notify();
                let v = w.vault.read(cx);
                let disk = v.notes.get(&key.1);
                if !matches!(disk, Some(NoteBody::Sealed(_,h)) if *h == hash) {
                    p.state = if automatic {
                        PromptState::Locked
                    } else {
                        PromptState::Failed("The file changed. Try again.")
                    };
                    return;
                }
                let text = match result {
                    Ok(t) => t,
                    Err(err) => {
                        let tried_main = w.vault.update(cx, |v, _| {
                            if automatic {
                                v.secrets.forget_own(&key.1, &password);
                            }
                            v.secrets.main.as_ref().is_some_and(|m| {
                                m.password.expose_secret() == password.expose_secret()
                            })
                        });
                        if automatic {
                            p.input.update(cx, |i, cx| {
                                i.set_placeholder("Password for this note", window, cx)
                            });
                        }
                        p.state = if err != rnote_seal::Error::WrongPassphrase {
                            PromptState::Failed("rnote cannot open this file.")
                        } else if automatic && tried_main {
                            PromptState::MainRejected
                        } else if automatic {
                            PromptState::Locked
                        } else {
                            PromptState::WrongPassword(hint)
                        };
                        return;
                    }
                };
                w.secrets.prompts.remove(&key);
                let (style, column) = (w.editor_style(cx), cx.global::<Look>().sizes.column());
                let view = cx.new(|cx| {
                    let mut e =
                        EditorView::new(&text, hash.to_string(), style, px(column), window, cx);
                    e.make_secret();
                    e
                });
                let host = cx.weak_entity();
                view.update(cx, |e, _| e.part_host = Some(host));
                if w.pending_caret
                    .get(&key.0)
                    .is_some_and(|(at, _)| *at == key.1)
                    && let Some((_, caret)) = w.pending_caret.remove(&key.0)
                {
                    w.place_caret(&view, &key.1, &caret, cx);
                }
                if w.layout.focused == key.0 && w.layout.current() == Some(&key.1) {
                    w.focus_note = true;
                }
                let events = cx.subscribe(&view, move |w, view, ev: &EditorEvent, cx| {
                    if let Some(path) = w.secrets.path_of(&view) {
                        w.secret_event(&path, view, ev, cx)
                    }
                });
                let state = cx.observe(&view, |w, view, cx| {
                    let e = view.read(cx);
                    let (dirty, late) = (e.is_dirty(), e.is_save_late(cx));
                    let Some((key, note)) = w.secrets.open.iter_mut().find(|(_, n)| n.view == view)
                    else {
                        return;
                    };
                    let key = key.clone();
                    if std::mem::replace(&mut note.late, late) != late {
                        cx.notify();
                    }
                    if dirty && w.is_preview(key.0, &key.1) {
                        w.keep_tab(key.0, &key.1, cx);
                    }
                });
                if matches!(verified, Some(Err(rnote_seal::Error::WrongPassphrase))) {
                    w.offer_move(view.entity_id(), &password, cx);
                }
                w.secrets.open.insert(
                    key.clone(),
                    Open {
                        view,
                        full_width: Cell::default(),
                        password: password.clone(),
                        _events: [events, state],
                        late: false,
                        recovering: false,
                        images: gpui_kit::RetainAllImageCache::new(cx),
                    },
                );
                w.vault.update(cx, |_, cx| cx.notify());
                w.reopen_part(&key, window, cx);
                if !automatic {
                    let main = verified.and_then(Result::ok);
                    w.vault
                        .update(cx, |v, cx| v.remember_password(key.1, password, main, cx));
                }
            })
            .ok();
        })
        .detach();
    }

    pub(crate) fn password_input(
        &mut self,
        placeholder: &'static str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<InputState> {
        self.password_input_at(self.current_key(), placeholder, window, cx)
    }

    fn current_key(&self) -> EdKey {
        let path = self.layout.current().unwrap_or_default();
        (self.layout.focused, path.into())
    }

    fn password_input_at(
        &mut self,
        key: EdKey,
        placeholder: &'static str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<InputState> {
        let input = cx.new(|cx| {
            InputState::new(window, cx)
                .masked(true)
                .placeholder(placeholder)
        });
        let fields = &mut self.secrets.passwords;
        fields.retain(|(f, _)| f.upgrade().is_some());
        fields.push((input.focus_handle(cx).downgrade(), key));
        input
    }

    pub(super) fn typing_password(&self, cx: &mut App) -> bool {
        !self.secrets.passwords.is_empty()
            && cx
                .with_window(self.id, |window, _| self.password_tab(window).is_some())
                .unwrap_or(true)
    }

    fn password_tab(&self, window: &Window) -> Option<&EdKey> {
        let mut fields = self.secrets.passwords.iter();
        fields
            .find(|(f, _)| f.upgrade().is_some_and(|f| f.is_focused(window)))
            .map(|(_, key)| key)
    }

    /// True while the user types a password on the page that shows.
    pub(super) fn password_focused(&self, window: &Window) -> bool {
        self.password_tab(window) == Some(&self.current_key())
    }

    fn password_prompt(&mut self, key: &EdKey, window: &mut Window, cx: &mut Context<Self>) {
        let remembered = self.vault.read(cx).config.password.is_none()
            && self.vault.read(cx).remember.can_read()
            && NoteTab::History.note(&key.1).is_none();
        const USUAL: [&str; 2] = [
            "Password",
            if cfg!(target_os = "macos") {
                "Press Return, or type the password"
            } else {
                "Press Enter, or type the password"
            },
        ];
        let placeholder = USUAL[usize::from(remembered)];
        if !self.secrets.prompts.contains_key(key) {
            let input = self.password_input_at(key.clone(), placeholder, window, cx);
            let at = key.clone();
            let submit = cx.subscribe_in(
                &input,
                window,
                move |w, input, ev: &InputEvent, window, cx| {
                    if matches!(ev, InputEvent::Change) {
                        w.vault.read(cx).remember.cancel_read();
                    }
                    if matches!(ev, InputEvent::PressEnter { .. }) {
                        let pass = input.read(cx).value().to_string();
                        w.unlock(at.clone(), pass.into(), false, window, cx);
                    }
                },
            );
            self.secrets.prompts.insert(
                key.clone(),
                Prompt {
                    input,
                    _submit: submit,
                    state: PromptState::Locked,
                },
            );
        }
        let prompt = &self.secrets.prompts[key];
        let input = prompt.input.read(cx).presentation();
        let shown = input.placeholder().as_str();
        if matches!(prompt.state, PromptState::Locked)
            && shown != placeholder
            && USUAL.contains(&shown)
        {
            prompt
                .input
                .update(cx, |i, cx| i.set_placeholder(placeholder, window, cx));
        }
    }

    /// The secret note that is open at `key` asks for all the room of its pane.
    pub(super) fn is_secret_full_width(&self, key: &EdKey, cx: &App) -> bool {
        let Some(note) = self.secrets.open.get(key) else {
            return false;
        };
        let view = note.view.read(cx);
        let stamp = view.edit_gen();
        if let Some((_, is_full)) = note.full_width.get().filter(|(at, _)| *at == stamp) {
            return is_full;
        }
        let text = Zeroizing::new(view.front_matter());
        let is_full = props::asks_for_full_width(&rnote_core::parse_front_matter_tree(&text));
        note.full_width.set(Some((stamp, is_full)));
        is_full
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
            let (notes, tags) = self.completion_lists(cx);
            let papers = self.paper_list(cx);
            let root = PathBuf::from(&self.vault.read(cx).path);
            let blocks = BlockConfig {
                config_blocks: self.ext.blocks.config_blocks.clone(),
                ..Default::default()
            };
            view.update(cx, |e, cx| {
                let title = sidebar::tree::title(&key.1).to_string();
                let look = cx.global::<Look>().clone();
                e.set_decor(
                    Some(Rc::new(move |_, _| {
                        page::title(title.clone(), &look)
                            .pt(px(44.))
                            .pb(px(22.))
                            .into_any_element()
                    })),
                    None,
                );
                e.set_completions(notes, tags);
                e.set_papers(papers);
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
            let note = note_view::render(
                &NoteBody::Loading,
                f.p,
                page,
                Some(
                    gpui_kit::image_cache(images)
                        .size_full()
                        .child(view)
                        .into_any_element(),
                ),
            );
            return self.with_margins(v, page, note, f.p, cx);
        }
        self.password_prompt(&key, window, cx);
        if !self.secrets.finishing.values().any(|(p, _)| *p == key.1)
            && let Some(p) = self.secrets.prompts.get_mut(&key)
            && matches!(p.state, PromptState::Saving)
        {
            p.state = PromptState::Locked;
        }
        if !self.secrets.wait_for_click.contains(&key)
            && matches!(v.body, Some(NoteBody::Sealed(..)))
            && self.secrets.prompts.get(&key).is_some_and(|p| {
                (matches!(p.state, PromptState::Locked)
                    || matches!(p.state, PromptState::MainRejected)
                        && self.vault.read(cx).secrets.own.contains_key(&key.1))
                    && p.input.read(cx).value().is_empty()
            })
            && let Some(password) = self.vault.read(cx).secrets.password(&key.1)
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

pub(crate) fn lock_icon(open: bool, p: Skin) -> gpui_kit::Div {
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
                    .bg(fill(p.page)),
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
    /// The editor of the secret note `path` when it is unlocked.
    pub(super) fn secret_editor(&self, path: &str) -> Option<Entity<EditorView>> {
        let mut open = self.secrets.open.iter();
        open.find(|(k, _)| k.1 == path).map(|(_, n)| n.view.clone())
    }

    /// The editor of the secret note `path` while it is not locked.
    pub(super) fn secret_view_of(&self, path: &str) -> Option<Entity<EditorView>> {
        let mut open = self.secrets.open.iter();
        let (_, note) = open.find(|((_, at), _)| at == path)?;
        Some(note.view.clone())
    }

    pub(crate) fn is_unlocked(&self, path: &str) -> bool {
        self.secrets.open.keys().any(|k| k.1 == path)
    }

    pub(super) fn rekey_secrets(&mut self, from: &str, to: &str, cx: &mut Context<Self>) {
        for (path, _) in self.secrets.finishing.values_mut() {
            if let Some(next) = layout::renamed(path, from, to) {
                *path = next;
            }
        }
        let parts = self.secrets.part.iter_mut();
        let paths = parts
            .chain(self.secrets.closing_parts.values_mut())
            .map(|p| &mut p.key.1)
            .chain(self.secrets.part_prompt.iter_mut().map(|a| &mut a.path))
            .chain(self.secrets.reopening.iter_mut().map(|r| &mut r.key.1))
            .chain(self.secrets.passwords.iter_mut().map(|(_, key)| &mut key.1));
        for path in paths {
            if let Some(next) = layout::renamed(path, from, to) {
                *path = next;
            }
        }
        for (pane, path) in std::mem::take(&mut self.secrets.wait_for_click) {
            self.secrets
                .wait_for_click
                .insert((pane, layout::renamed(&path, from, to).unwrap_or(path)));
        }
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
        let key = (pane, NoteTab::History.path(note));
        self.start_idle(cx);
        self.secrets.prompts.remove(&key);
        self.secrets.restore = Some((key, armor));
        self.focus_note = true;
        cx.notify();
    }

    fn saving_secret(&self, path: &str, cx: &App) -> bool {
        self.secrets
            .open
            .iter()
            .any(|(k, n)| k.1 == path && n.view.read(cx).is_dirty())
            || self
                .secrets
                .finishing
                .values()
                .any(|(name, _)| name == path)
    }

    pub(super) fn restore_page(
        &mut self,
        v: &PaneView,
        note: &str,
        p: Skin,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let key = (v.id, NoteTab::History.path(note));
        self.secrets.restore.as_ref().filter(|(k, _)| k == &key)?;
        self.password_prompt(&key, window, cx);
        if !self.saving_secret(note, cx)
            && let Some(prompt) = self.secrets.prompts.get_mut(&key)
            && matches!(prompt.state, PromptState::Saving)
        {
            prompt.state = PromptState::Locked;
        }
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
        let Some(path) = NoteTab::History.note(&key.1).map(str::to_string) else {
            return;
        };
        let Some(prompt) = self
            .secrets
            .prompts
            .get_mut(&key)
            .filter(|p| !matches!(p.state, PromptState::Opening))
        else {
            return;
        };
        let Some(NoteBody::Sealed(_, base)) = self.vault.read(cx).notes.get(&path) else {
            prompt.state = PromptState::Failed("Open the current note first.");
            cx.notify();
            return;
        };
        let base = base.to_string();
        let armor = armor.to_string();
        let typed = password.clone();
        let root = PathBuf::from(&self.vault.read(cx).path);
        let note = path.clone();
        let id = prompt.input.entity_id();
        prompt.state = PromptState::Opening;
        cx.notify();
        let job = cx.background_executor().spawn(async move {
            let result = serial(|| {
                let text = rnote_seal::open(&armor, &password)?;
                seal(&text, &password)
            });
            result.map_err(|err| {
                if err == rnote_seal::Error::WrongPassphrase {
                    PromptState::WrongPassword(crate::secret::hint(&root, &note))
                } else {
                    PromptState::Failed("rnote cannot open this version.")
                }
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
                let armor = match result {
                    Ok(armor) => armor,
                    Err(state) => {
                        p.state = state;
                        cx.notify();
                        return None;
                    }
                };
                w.vault.update(cx, |v, cx| v.typed_password(typed, cx));
                if w.saving_secret(&path, cx) {
                    let p = w.secrets.prompts.get_mut(&key)?;
                    p.state = PromptState::Saving;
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
                    p.state = PromptState::Failed("Could not restore. Check the current version.");
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }
}
