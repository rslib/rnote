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

pub(super) const PART_PASSWORD: &str = "A part did not open with that password.";
pub(super) const PARTLY_CHANGED: &str =
    "Partly changed. A part did not open. rnote kept older versions.";
pub(super) const OTHER_PASSWORD: &str = "It has another password.";
pub(super) const SAME_PASSWORD: &str =
    "It has the main password already. Older versions can still use the old one.";

pub(super) async fn wait_for_resume(
    paused: &mut Option<watch::Receiver<bool>>,
) -> Result<(), &'static str> {
    if let Some(paused) = paused {
        let stopped = "The change stopped.";
        paused
            .wait_for(|paused| !*paused)
            .await
            .map_err(|_| stopped)?;
        if paused.is_closed() {
            return Err(stopped);
        }
    }
    Ok(())
}

impl Workspace {
    pub(crate) fn replace_clear_note(&mut self, path: &str, target: &str, cx: &mut Context<Self>) {
        for tab in NoteTab::ALL {
            self.history.remove(&tab.path(path));
            self.layout.remove_path(&tab.path(path));
        }
        self.drop_pages(cx);
        self.history.remove(path);
        if path != target {
            self.layout.rename_path(path, target);
        }
        self.diffs.remove(path);
        self.props_cache.remove(path);
        self.collapsed_props.remove(path);
        self.raw_yaml.remove(path);
        self.query.reset();
        self.highlights.clear();
        for view in self.editor_views() {
            view.update(cx, |e, _| e.forget_previews());
        }
        for board in self.boards.values() {
            board.view.update(cx, |b, _| b.forget_previews());
        }
        cx.emit(WorkspaceEvent::Sealed);
        self.completions = None;
        self.away = None;
        self.drop_peek(cx);
        self.focus_note = true;
        cx.notify();
    }

    pub(in crate::workspace) fn editor_views(&self) -> impl Iterator<Item = &Entity<EditorView>> {
        let clear = self.eds.open.values().chain(&self.eds.retiring);
        let clear = clear.map(|e| &e.view);
        clear
            .chain(self.secrets.open.values().map(|n| &n.view))
            .chain(self.secrets.part.iter().map(|p| &p.note.view))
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
        let mut ids = HashSet::new();
        for editor in self.editors_of(path) {
            ids.insert(editor.entity_id());
            editor.update(cx, |e, _| e.discard_for_seal());
        }
        self.held.retain(|v| !ids.contains(&v.entity_id()));
        self.collab.retain(|id, _| !ids.contains(id));
        self.checks.retain(|id, _| !ids.contains(id));
        self.eds.open.retain(|k, _| k.1 != path);
        self.eds.retiring.retain(|e| e.key.1 != path);
        self.eds.late.retain(|k| k.1 != path);
        self.eds.stuck.retain(|k| k.1 != path);
        self.eds.shown.retain(|k, _| k.1 != path);
        if self.secrets.offered().is_some_and(|(key, _)| key.1 == path) {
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
                    || w.secrets.drafts(cx).any(|draft| draft.name == path)
                    || w.secrets.finishing.values().any(|(p, _)| p == path)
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
                .filter(|ed| match path {
                    Some(path) => path == ed.key.1,
                    None => ed.view.read(cx).has_parts(),
                })
                .map(|ed| ed.view.clone())
                .collect::<Vec<_>>();
            let secrets = w
                .secrets
                .open
                .iter()
                .filter(|(k, _)| path.is_none_or(|p| p == k.1))
                .map(|(_, n)| n.view.clone())
                .chain(
                    w.secrets
                        .part
                        .iter()
                        .filter(|p| path.is_none_or(|name| name == p.key.1))
                        .map(|p| p.note.view.clone()),
                )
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

    pub(in crate::workspace) fn save_before_lock(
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
            let (base, all) = this
                .update(cx, |v, cx| {
                    v.rekey_file(path.clone(), old, new, main, None, cx)
                })
                .map_err(|_| "Vault closed.")?
                .await?;
            if purge && !all {
                this.update(cx, |v, cx| v.set_notice(PARTLY_CHANGED.into(), cx))
                    .ok();
            } else if purge && let Some(base) = base {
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
        mut paused: Option<watch::Receiver<bool>>,
        cx: &mut Context<Self>,
    ) -> Task<Result<(Option<String>, bool), &'static str>> {
        #[cfg(test)]
        let pause_after_part = self.secrets.pause_after_part.clone();
        let sealed = rnote_core::is_sealed_path(&path);
        let read = self.call::<crate::engine::NoteText>(Op::Read { path: path.clone() });
        let root = PathBuf::from(&self.path);
        let lifetime = Rc::downgrade(&self.secrets.lifetime);
        cx.spawn(async move |this, cx| {
            let disk = read.await.map_err(|_| "Could not read this file.")?;
            let base = disk.hash;
            let pass = new.clone();
            let own = main.is_none();
            let mut parts = paused.clone();
            let (armor, all) = cx
                .background_executor()
                .spawn(async move {
                    let mut current = false;
                    let mut text = if !sealed {
                        rnote_seal::Zeroizing::new(disk.text)
                    } else {
                        match serial(|| rnote_seal::open(&disk.text, &old)) {
                            Ok(text) => text,
                            Err(rnote_seal::Error::WrongPassphrase) => {
                                if own {
                                    return Err(OTHER_PASSWORD);
                                }
                                current = true;
                                serial(|| rnote_seal::open(&disk.text, &pass))
                                    .map_err(|_| OTHER_PASSWORD)?
                            }
                            Err(_) => return Err("Damaged or unsupported file."),
                        }
                    };
                    let mut all = true;
                    let mut replacements = vec![];
                    for part in rnote_core::secret_parts(&text) {
                        wait_for_resume(&mut parts).await?;
                        let open = |password: &SecretString| {
                            match serial(|| rnote_seal::open(part.armor, password)) {
                                Ok(text) => Ok(Some(text)),
                                Err(rnote_seal::Error::WrongPassphrase) => Ok(None),
                                Err(_) => Err("A secret part is damaged or unsupported. rnote kept older versions."),
                            }
                        };
                        if let Some(clear) = open(&old)? {
                            let armor = verified(&clear, &pass)?;
                            replacements.push((part.range, make::fence(&armor, "")));
                        } else {
                            // A stopped change can have moved this part before.
                            let moved = open(&pass)?.is_some();
                            all &= moved;
                            current |= moved && !sealed;
                        }
                        #[cfg(test)]
                        if let Some(pause) = &pause_after_part {
                            pause.send_replace(true);
                        }
                    }
                    if replacements.is_empty() && (current || !sealed) {
                        return if current && all {
                            Err(SAME_PASSWORD)
                        } else {
                            Ok((None, all))
                        };
                    }
                    for (range, fence) in replacements.into_iter().rev() {
                        text.replace_range(range, &fence);
                    }
                    let armor = if sealed {
                        verified(&text, &pass)?
                    } else {
                        std::mem::take(&mut *text)
                    };
                    Ok((Some(armor), all))
                })
                .await?;
            let Some(armor) = armor else {
                return Ok((None, all));
            };
            loop {
                wait_for_resume(&mut paused).await?;
                let Some(main) = main.clone() else { break };
                let root = root.clone();
                let current = cx.background_executor().spawn(async move {
                    main.current(&root).is_some()
                }).await;
                if !current {
                    return Err("The main password changed.");
                }
                // A pause during the check makes the answer stale too.
                if paused.as_ref().is_none_or(|p| matches!(p.has_changed(), Ok(false))) {
                    break;
                }
            }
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
                if sealed && lifetime.upgrade().is_some() {
                    if own {
                        v.secrets.own.insert(path.clone(), new);
                    } else {
                        v.secrets.own.remove(&path);
                    }
                }
                if v.notes.contains_key(&path) {
                    v.took_save(&path, armor);
                }
                cx.notify();
                Ok((Some(hash), all))
            })
            .map_err(|_| closed)?
        })
    }
}
