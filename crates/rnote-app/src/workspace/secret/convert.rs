use super::*;
use rnote_client::proto::Op;

pub(super) fn verified(text: &str, password: &SecretString) -> Result<String, &'static str> {
    serial(|| {
        let armor = seal(text, password).map_err(|_| "Could not encrypt the note.")?;
        if !rnote_seal::open(&armor, password).is_ok_and(|t| *t == text) {
            return Err("Could not verify the encrypted note.");
        }
        Ok(armor)
    })
}

pub(super) const OTHER_PASSWORD: &str = "It has another password.";
pub(super) const SAME_PASSWORD: &str =
    "It has the main password already. Older versions can still use the old one.";

impl Workspace {
    pub(crate) fn replace_clear_note(&mut self, path: &str, target: &str, cx: &mut Context<Self>) {
        let history = history_view::history_path(path);
        self.history.remove(&history);
        self.layout.remove_path(&history);
        self.history.remove(path);
        self.layout.rename_path(path, target);
        self.diffs.remove(path);
        self.props_cache.remove(path);
        self.collapsed_props.remove(path);
        self.raw_yaml.remove(path);
        self.query = QueryState::default();
        self.completions = None;
        self.away = None;
        self.drop_peek(cx);
        self.focus_note = true;
        cx.notify();
    }

    fn editors_of<'a>(&'a self, path: &'a str) -> impl Iterator<Item = &'a Entity<EditorView>> {
        self.eds
            .open
            .values()
            .chain(&self.eds.retiring)
            .filter(move |e| e.key.1 == path)
            .map(|e| &e.view)
            .chain(
                self.secrets
                    .open
                    .iter()
                    .filter(move |(k, _)| k.1 == path)
                    .map(|(_, n)| &n.view),
            )
    }

    fn detach_note(&mut self, path: &str, cx: &mut Context<Self>) {
        let ids: HashSet<_> = self.editors_of(path).map(Entity::entity_id).collect();
        self.held.retain(|v| !ids.contains(&v.entity_id()));
        self.collab.retain(|id, _| !ids.contains(id));
        self.checks.retain(|id, _| !ids.contains(id));
        self.eds.open.retain(|k, _| k.1 != path);
        self.eds.retiring.retain(|e| e.key.1 != path);
        self.eds.late.retain(|k| k.1 != path);
        self.eds.stuck.retain(|k| k.1 != path);
        self.eds.shown.retain(|k, _| k.1 != path);
        if self.secrets.offer.as_ref().is_some_and(|key| key.1 == path) {
            self.secrets.offer = None;
        }
        self.secrets.open.retain(|k, _| k.1 != path);
        self.secrets.prompts.retain(|k, _| k.1 != path);
        cx.notify();
    }
}

impl Vault {
    pub(super) fn reserve_note(&mut self, path: &str, base: &str, cx: &mut Context<Self>) -> bool {
        if self.sealing.contains(path)
            || self.holds_saves(path)
            || self.windows().any(|window| {
                let w = window.read(cx);
                w.editing_prop.as_ref().is_some_and(|e| e.path == path)
                    || w.renaming_title.as_ref().is_some_and(|e| e.path == path)
                    || w.secrets.finishing.values().any(|(p, _)| p == path)
                    || w.secrets.pending.values().any(|d| d.name == path)
                    || w.editors_of(path).any(|e| {
                        let e = e.read(cx);
                        e.is_dirty() || e.needs_attention() || e.secret_base() != base
                    })
            })
        {
            return false;
        }
        self.sealing.insert(path.into());
        self.secrets
            .access
            .forget(&PathChange::Deleted(path.into()));
        if is_note_path(path) {
            self.secrets
                .access
                .forget(&PathChange::Deleted(format!("{path}.enc")));
        }
        for window in self.windows().collect::<Vec<_>>() {
            for editor in window
                .read(cx)
                .editors_of(path)
                .map(Entity::entity_id)
                .collect::<Vec<_>>()
            {
                self.stop_readers(editor, cx);
            }
            window.update(cx, |w, cx| w.detach_note(path, cx));
        }
        cx.refresh_windows();
        true
    }

    pub(super) fn flush_for_seal(&self, path: Option<&str>, cx: &mut Context<Self>) -> bool {
        let mut dirty = false;
        for window in self.windows() {
            let w = window.read(cx);
            dirty |= w
                .secrets
                .drafts(cx)
                .any(|draft| path.is_none_or(|p| p == draft.name));
            let clear = w
                .eds
                .open
                .values()
                .chain(&w.eds.retiring)
                .filter(|ed| path == Some(ed.key.1.as_str()))
                .map(|ed| ed.view.clone())
                .collect::<Vec<_>>();
            let secrets = w
                .secrets
                .open
                .iter()
                .filter(|(k, _)| path.is_none_or(|p| p == k.1))
                .map(|(_, n)| n.view.clone())
                .collect::<Vec<_>>();
            for view in secrets {
                if view.read(cx).is_dirty() {
                    view.update(cx, |e, cx| e.flush_secret(cx));
                }
            }
            for view in clear {
                if view.read(cx).is_dirty() {
                    dirty = true;
                    view.update(cx, |e, cx| e.flush(cx));
                }
            }
        }
        dirty
    }

    pub(super) fn convert_note(
        &mut self,
        path: String,
        base: String,
        armor: String,
        cx: &mut Context<Self>,
    ) -> Task<Result<(), &'static str>> {
        if !self.reserve_note(&path, &base, cx) {
            return Task::ready(Err(
                "The note changed while locking. Save it and try again.",
            ));
        }
        let op = self.call::<crate::engine::Written>(Op::SealNote {
            path: path.clone(),
            base,
            armor: armor.clone().into(),
        });
        cx.spawn(async move |this, cx| {
            let result = op.await;
            this.update(cx, |v, cx| {
                if let Ok(r) = result
                    && r.hash == Some(text_hash(&armor))
                {
                    if r.purge_pending {
                        v.set_notice(
                            "Note locked. Older local versions are still here. rnote tries again to delete them."
                                .into(),
                            cx,
                        );
                    }
                    v.finish_conversion(&path, armor, cx);
                    Ok(())
                } else {
                    v.sealing.remove(&path);
                    v.read_note(&path, true, cx);
                    cx.refresh_windows();
                    Err("Could not lock the note. Check for changes or an existing .enc file.")
                }
            })
            .unwrap_or(Err("Vault closed."))
        })
    }

    pub(super) fn save_before_lock(
        &self,
        path: Option<String>,
        cx: &mut Context<Self>,
    ) -> Task<Result<(), &'static str>> {
        cx.spawn(async move |this, cx| {
            for _ in 0..200 {
                if !this
                    .update(cx, |v, cx| v.flush_for_seal(path.as_deref(), cx))
                    .unwrap_or(true)
                {
                    return Ok(());
                }
                cx.background_executor()
                    .timer(Duration::from_millis(50))
                    .await;
            }
            Err("Some edits are not saved. Check them and try again.")
        })
    }

    pub(super) fn encrypt_existing(
        &self,
        path: String,
        password: SecretString,
        main: Option<MainPassword>,
        cx: &mut Context<Self>,
    ) -> Task<Result<(), &'static str>> {
        let root = PathBuf::from(&self.path);
        let lifetime = Rc::downgrade(&self.secrets.lifetime);
        let save = self.save_before_lock(Some(path.clone()), cx);
        cx.spawn(async move |this, cx| {
            save.await?;
            let (text, base) = this
                .read_with(cx, |v, cx| {
                    v.windows().find_map(|window| {
                        let w = window.read(cx);
                        let view = w
                            .eds
                            .open
                            .values()
                            .find(|ed| ed.key.1 == path)?
                            .view
                            .read(cx);
                        Some((
                            rnote_seal::Zeroizing::new(view.text()),
                            view.secret_base().to_owned(),
                        ))
                    })
                })
                .ok()
                .flatten()
                .ok_or("Open the note again before locking it.")?;
            let own = main.is_none().then(|| password.clone());
            let expected = base.clone();
            let armor = cx
                .background_executor()
                .spawn(async move {
                    if text_hash(&text) != expected {
                        return Err("The note changed while locking. Save it and try again.");
                    }
                    let armor = verified(&text, &password)?;
                    if main.is_some_and(|m| m.current(&root).is_none()) {
                        return Err("The main password changed. Open this panel again.");
                    }
                    Ok(armor)
                })
                .await?;
            if lifetime.upgrade().is_none() {
                return Err("The vault was locked.");
            }
            let target = format!("{path}.enc");
            this.update(cx, |v, cx| v.convert_note(path, base, armor, cx))
                .map_err(|_| "Vault closed.")?
                .await?;
            if let Some(password) = own
                && lifetime.upgrade().is_some()
            {
                this.update(cx, |v, cx| {
                    v.secrets.own.insert(target, password);
                    cx.refresh_windows();
                })
                .ok();
            }
            Ok(())
        })
    }

    pub(super) fn change_one(
        &self,
        path: String,
        old: SecretString,
        new: SecretString,
        main: Option<MainPassword>,
        purge: bool,
        cx: &mut Context<Self>,
    ) -> Task<Result<(), &'static str>> {
        let save = self.save_before_lock(Some(path.clone()), cx);
        let lifetime = Rc::downgrade(&self.secrets.lifetime);
        cx.spawn(async move |this, cx| {
            save.await?;
            if lifetime.upgrade().is_none() {
                return Err("The vault was locked.");
            }
            let base = this
                .update(cx, |v, cx| v.rekey_file(path.clone(), old, new, main, cx))
                .map_err(|_| "Vault closed.")?
                .await?;
            if purge {
                this.update(cx, |v, cx| v.purge(vec![(path, base)], cx))
                    .map_err(|_| "Vault closed.")?
                    .await;
            }
            Ok(())
        })
    }

    pub(super) fn rekey_file(
        &self,
        path: String,
        old: SecretString,
        new: SecretString,
        main: Option<MainPassword>,
        cx: &mut Context<Self>,
    ) -> Task<Result<String, &'static str>> {
        let read = self.call::<crate::engine::NoteText>(Op::Read { path: path.clone() });
        let root = PathBuf::from(&self.path);
        let lifetime = Rc::downgrade(&self.secrets.lifetime);
        cx.spawn(async move |this, cx| {
            let disk = read.await.map_err(|_| "Could not read this file.")?;
            let base = disk.hash;
            let pass = new.clone();
            let own = main.is_none();
            let armor = cx
                .background_executor()
                .spawn(async move {
                    let text = match serial(|| rnote_seal::open(&disk.text, &old)) {
                        Ok(text) => text,
                        Err(rnote_seal::Error::WrongPassphrase) => {
                            let new = main.is_some()
                                && serial(|| rnote_seal::open(&disk.text, &pass)).is_ok();
                            return Err(if new { SAME_PASSWORD } else { OTHER_PASSWORD });
                        }
                        Err(_) => return Err("Damaged or unsupported file."),
                    };
                    let armor = verified(&text, &pass)?;
                    if main.is_some_and(|m| m.current(&root).is_none()) {
                        return Err("The main password changed.");
                    }
                    Ok(armor)
                })
                .await?;
            let closed = "Vault closed.";
            if lifetime.upgrade().is_none() {
                return Err("The vault was locked.");
            }
            let write = this
                .update(cx, |v, cx| {
                    if !v.reserve_note(&path, &base, cx) {
                        return None;
                    }
                    Some(v.save(&path, armor.clone(), base))
                })
                .map_err(|_| closed)?
                .ok_or("The note changed. Save it and try again.")?;
            let result = write.await;
            this.update(cx, |v, cx| {
                v.sealing.remove(&path);
                cx.refresh_windows();
                let Save::Saved(hash) = result else {
                    if v.notes.contains_key(&path) {
                        v.read_note(&path, true, cx);
                    }
                    return Err("File changed or could not be saved.");
                };
                if lifetime.upgrade().is_some() {
                    if own {
                        v.secrets.own.insert(path.clone(), new);
                    } else {
                        v.secrets.own.remove(&path);
                    }
                }
                if let Some(body) = v.notes.get_mut(&path) {
                    *body = NoteBody::Sealed(armor.into(), hash.clone().into());
                }
                cx.notify();
                Ok(hash)
            })
            .map_err(|_| closed)?
        })
    }
}
