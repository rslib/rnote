use super::*;
use rnote_seal::Zeroizing;

pub(super) fn recovery_copies(
    mut text: &str,
    password: &SecretString,
    limit: usize,
) -> Result<Vec<String>, rnote_seal::Error> {
    let mut copies = Vec::new();
    while text.len() > limit {
        let end = text.floor_char_boundary(limit);
        if end == 0 {
            return Err(rnote_seal::Error::TooLarge);
        }
        copies.push(serial(|| seal(&text[..end], password))?);
        text = &text[end..];
    }
    copies.push(serial(|| seal(text, password))?);
    Ok(copies)
}

impl Keys {
    pub(in crate::workspace) fn path_of(&self, view: &Entity<EditorView>) -> Option<String> {
        self.open
            .iter()
            .find(|(_, n)| n.view == *view)
            .map(|(k, _)| k.1.clone())
            .or_else(|| {
                self.finishing
                    .get(&view.entity_id())
                    .map(|(p, _)| p.clone())
            })
    }

    fn note(&self, view: &Entity<EditorView>) -> Option<&Open> {
        self.open
            .values()
            .find(|n| n.view == *view)
            .or_else(|| self.finishing.get(&view.entity_id()).map(|(_, n)| n))
    }

    pub(in crate::workspace) fn drafts(&self, cx: &App) -> impl Iterator<Item = Draft> {
        self.open
            .iter()
            .map(|(k, n)| (&k.1, n))
            .chain(self.finishing.values().map(|(path, n)| (path, n)))
            .filter(|(_, n)| n.view.read(cx).is_dirty())
            .map(|(path, n)| Draft {
                id: (n.view.entity_id(), n.view.read(cx).edit_gen()),
                name: path.clone(),
            })
            .chain(
                self.part
                    .iter()
                    .chain(self.closing_parts.values())
                    .filter(|p| p.note.view.read(cx).is_dirty())
                    .map(|p| Draft {
                        id: (p.note.view.entity_id(), p.note.view.read(cx).edit_gen()),
                        name: p.key.1.clone(),
                    }),
            )
            .chain(self.pending.values().cloned())
    }

    pub(in crate::workspace) fn dirty(&self, cx: &App) -> bool {
        self.drafts(cx).next().is_some()
    }
}

impl Workspace {
    /// Sends the unsaved edits of tab `key` now.
    pub fn flush_tab(&mut self, key: &EdKey, cx: &mut Context<Self>) {
        if let Some(part) = self.secrets.part.as_ref().filter(|p| p.key == *key) {
            let view = part.note.view.clone();
            view.update(cx, |e, cx| e.flush_secret(cx));
        }
        if let Some(view) = self.secrets.view(key) {
            view.update(cx, |e, cx| e.flush_secret(cx));
        } else if let Some(ed) = self.eds.open.get(key) {
            ed.view.update(cx, |e, cx| e.flush(cx));
        }
        if let Some(b) = self.boards.get(key) {
            b.view.update(cx, |b, cx| b.flush(cx));
        }
    }

    /// Whether tab `key` has edits not on disk, and whether they can still reach it
    /// without the user. None when the tab closed or took another path.
    pub fn tab_state(&self, key: &EdKey, cx: &App) -> Option<(bool, bool)> {
        let (dirty, saving) = self.note_state(key, cx)?;
        let mut parts = self
            .secrets
            .part
            .iter()
            .chain(self.secrets.closing_parts.values())
            .filter(|p| p.key.1 == key.1 && p.note.view.read(cx).is_dirty());
        Some(match parts.next() {
            Some(_) => (true, saving || !dirty),
            None => (dirty, saving),
        })
    }

    fn note_state(&self, key: &EdKey, cx: &App) -> Option<(bool, bool)> {
        self.move_target(Some(key.clone()))?;
        if rnote_pdf::is_pdf_path(&key.1) {
            if self.moving.get(key) == Some(&true) {
                return None;
            }
            let saving = self
                .pdf_saves
                .contains_key(&rnote_pdf::sidecar_path(&key.1));
            return Some((saving, saving));
        }
        if let Some(note) = self.secrets.open.get(key) {
            let e = note.view.read(cx);
            return Some((
                e.is_dirty(),
                e.is_dirty()
                    && !e.needs_attention()
                    && !e.is_stopped()
                    && (e.secret_save().is_some() || !e.is_save_late(cx)),
            ));
        }
        let mut leaving = self.secrets.finishing.values().map(|(p, _)| p);
        if leaving.any(|p| *p == key.1) || self.secrets.pending.values().any(|d| d.name == key.1) {
            return Some((true, false));
        }
        if let Some(b) = self.boards.get(key) {
            let b = b.view.read(cx);
            return Some((b.is_dirty(), b.is_saving()));
        }
        Some(self.eds.open.get(key).map_or((false, false), |ed| {
            (ed.view.read(cx).is_dirty(), saves_alone(ed, cx))
        }))
    }

    pub(in crate::workspace) fn hold_editor_save(
        &mut self,
        view: Entity<EditorView>,
        cx: &mut Context<Self>,
    ) {
        view.update(cx, |e, cx| e.hold_save(cx));
        if !self.held.contains(&view) {
            self.held.push(view);
        }
    }

    /// Sends each held save whose path no longer waits, at the editor's path now.
    pub(in crate::workspace) fn release_held(&mut self, cx: &mut Context<Self>) {
        let held = std::mem::take(&mut self.held);
        for view in held {
            let Some(path) = self
                .key_of(&view)
                .map(|k| k.1)
                .or_else(|| self.secrets.path_of(&view))
            else {
                continue;
            };
            if self.vault.read(cx).holds_saves(&path) {
                self.held.push(view);
            } else {
                view.update(cx, |e, cx| e.flush(cx));
            }
        }
    }

    pub(super) fn secret_event(
        &mut self,
        path: &str,
        view: Entity<EditorView>,
        event: &EditorEvent,
        cx: &mut Context<Self>,
    ) {
        let Some(note) = self.secrets.note(&view).filter(|n| !n.recovering) else {
            return;
        };
        match event {
            EditorEvent::SecretSave => {}
            EditorEvent::PasteImage { .. } | EditorEvent::DropFiles { .. } => {
                let why = "You cannot paste images or drop files in a secret note. The file would be unencrypted.";
                return self.set_notice(why.into(), cx);
            }
            EditorEvent::ConflictShown => return self.recover_secret(path, view, None, cx),
            EditorEvent::RereadWanted => {
                return self.vault.update(cx, |v, cx| v.read_note(path, true, cx));
            }
            EditorEvent::OpenLink { .. }
            | EditorEvent::OpenCitation { .. }
            | EditorEvent::HoverLink
            | EditorEvent::SetCell { .. } => {
                if let Some((key, _)) = self.secrets.open.iter().find(|(_, n)| n.view == view) {
                    self.on_editor_event(&key.clone(), view, event, cx);
                }
                return;
            }
            _ => return,
        }
        if self.vault.read(cx).holds_saves(path) {
            self.hold_editor_save(view, cx);
            return;
        }
        let Some((text, base)) = view.read(cx).secret_save() else {
            return;
        };
        let password = note.password.clone();
        let job = cx
            .background_executor()
            .spawn(async move { serial(|| seal(&text, &password)) });
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let Ok(Some((sent, armor, save))) = this.update(cx, |w, cx| {
                w.secrets.note(&view).filter(|n| !n.recovering)?;
                let path = w.secrets.path_of(&view)?;
                if w.vault.read(cx).holds_saves(&path) {
                    w.hold_editor_save(view.clone(), cx);
                    return None;
                }
                let Ok(armor) = result else {
                    w.recover_secret(&path, view.clone(), None, cx);
                    return None;
                };
                let save = w.vault.read(cx).save(&path, armor.clone(), base.clone());
                Some((path, armor, save))
            }) else {
                return;
            };
            let mut save = std::pin::pin!(save);
            let reply = loop {
                tokio::select! {
                    r = &mut save => break r,
                    _ = cx.background_executor().timer(Duration::from_secs(2)) => {}
                }
                // An open editor keeps its text, so only a closing one stops the wait.
                if !this
                    .read_with(cx, |w, _| w.secrets.open.values().any(|n| n.view == view))
                    .unwrap_or(false)
                {
                    break Save::Failed;
                }
            };
            this.update(cx, |w, cx| {
                if w.secrets.note(&view).is_none_or(|n| n.recovering) {
                    return;
                }
                let Some(path) = w.secrets.path_of(&view) else { return };
                match reply {
                    Save::Gone | Save::Conflict(..) if path != sent || w.vault.read(cx).holds_saves(&path) => {
                        view.update(cx, |e, cx| {
                            e.hold_save(cx);
                            e.flush(cx);
                        });
                    }
                    Save::Saved(hash) => {
                        view.update(cx, |e, cx| e.saved(hash, cx));
                        w.finish_secret(&view, cx);
                        w.vault.update(cx, |v, cx| {
                            if matches!(v.notes.get(&path), Some(NoteBody::Sealed(_, h)) if **h == base) {
                                v.took_save(&path, armor);
                            }
                            v.read_note(&path, true, cx);
                        });
                    }
                    Save::Conflict(other, hash) => {
                        w.merge_secret(path, view, other, hash, true, cx)
                    }
                    Save::Failed if !w.secrets.finishing.contains_key(&view.entity_id()) => {
                        view.update(cx, |e, cx| e.save_failed(cx));
                        w.set_notice("Could not save this secret note. Trying again.".into(), cx);
                    }
                    _ => w.recover_secret(&path, view, Some(armor), cx),
                }
            })
            .ok();
        })
        .detach();
    }

    fn finish_secret(&mut self, view: &Entity<EditorView>, cx: &mut Context<Self>) {
        if !view.read(cx).is_dirty() && self.secrets.finishing.remove(&view.entity_id()).is_some() {
            self.vault.update(cx, |v, cx| v.trim_later(cx));
            cx.notify();
        }
    }

    pub(in crate::workspace) fn secret_disk(
        &mut self,
        path: &str,
        armor: &str,
        hash: &str,
        cx: &mut Context<Self>,
    ) {
        if self.vault.read(cx).secrets.main.is_some() {
            self.load_check(false, cx);
        }
        let views = self
            .secrets
            .open
            .iter()
            .filter(|(k, n)| k.1 == path && n.view.read(cx).secret_base() != hash)
            .map(|(_, n)| n.view.clone())
            .collect::<Vec<_>>();
        for view in views {
            self.merge_secret(path.into(), view, armor.into(), hash.into(), false, cx);
        }
    }

    fn merge_secret(
        &mut self,
        path: String,
        view: Entity<EditorView>,
        armor: String,
        hash: String,
        conflict: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(note) = self.secrets.note(&view) else {
            return;
        };
        let password = note.password.clone();
        let job = cx
            .background_executor()
            .spawn(async move { serial(|| rnote_seal::open(&armor, &password)) });
        let base = view.read(cx).secret_base().to_owned();
        let view = view.downgrade();
        cx.spawn(async move |this, cx| {
            let text = job.await;
            let Some(view) = view.upgrade() else { return };
            this.update(cx, |w, cx| {
                if w.secrets.note(&view).is_none_or(|n| n.recovering) {
                    return;
                }
                let Some(current) = w.secrets.path_of(&view) else {
                    return;
                };
                if conflict && current != path {
                    view.update(cx, |e, cx| {
                        e.hold_save(cx);
                        e.flush(cx);
                    });
                    return;
                }
                let path = current;
                if !conflict {
                    let disk = w.vault.read(cx).notes.get(&path);
                    if view.read(cx).secret_base() != base
                        || !matches!(disk, Some(NoteBody::Sealed(_,h)) if **h == hash)
                    {
                        return;
                    }
                }
                match text {
                    Ok(mut t) => {
                        let text = std::mem::take(&mut *t);
                        view.update(cx, |e, cx| {
                            if conflict {
                                e.conflict(text, hash, cx)
                            } else {
                                e.disk_changed(text, hash, cx)
                            }
                        });
                        w.finish_secret(&view, cx);
                    }
                    Err(_) if view.read(cx).is_dirty() => w.recover_secret(&path, view, None, cx),
                    Err(_) => {
                        w.vault
                            .update(cx, |v, cx| v.stop_readers(view.entity_id(), cx));
                        let gone = w.secrets.open.extract_if(|_, n| n.view == view);
                        for (_, note) in gone.collect::<Vec<_>>() {
                            w.vault
                                .update(cx, |v, _| v.secrets.forget_own(&path, &note.password));
                        }
                        if w.layout.current() == Some(path.as_str()) {
                            w.focus_note = true;
                        }
                        cx.notify();
                    }
                }
            })
            .ok();
        })
        .detach();
    }

    pub(super) fn recover_secret(
        &mut self,
        path: &str,
        view: Entity<EditorView>,
        armor: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let id = view.entity_id();
        if self.secrets.note(&view).is_none_or(|n| n.recovering) {
            return;
        }
        if let Some(key) = self
            .secrets
            .open
            .iter()
            .find(|(_, n)| n.view == view)
            .map(|(k, _)| k.clone())
            && let Some(n) = self.secrets.open.remove(&key)
        {
            self.vault.update(cx, |v, cx| v.stop_readers(id, cx));
            self.secrets.finishing.insert(id, (path.into(), n));
        }
        let Some((_, note)) = self.secrets.finishing.get_mut(&id) else {
            return;
        };
        note.recovering = true;
        let text = Zeroizing::new(view.read(cx).text());
        let armor = armor.filter(|_| {
            view.read(cx)
                .secret_save()
                .is_some_and(|(old, _)| old == text)
        });
        let password = note.password.clone();
        let root = PathBuf::from(&self.vault.read(cx).path);
        let draft = Draft {
            id: (id, view.read(cx).edit_gen()),
            name: path.into(),
        };
        let (dir, name) = path.rsplit_once('/').unwrap_or(("", path));
        let dir = dir.to_string();
        let stem = rnote_core::strip_enc(name);
        // Keep space for the part number and any duplicate suffix.
        let stem = if stem.len() > 220 { "Recovered" } else { stem }.to_string();
        cx.notify();
        let job = cx.background_executor().spawn(async move {
            match armor {
                Some(copy) => Ok(vec![copy]),
                // A paste can take the note past the 16 MiB limit of one age file.
                None => recovery_copies(&text, &password, 16 << 20),
            }
        });
        cx.spawn(async move |this, cx| {
            let Ok(copies) = job.await else {
                this.update(cx, |w, cx| {
                    let why = "Cannot encrypt the recovery copy. Trying again.";
                    w.set_notice(why.into(), cx);
                })
                .ok();
                cx.background_executor().timer(Duration::from_secs(3)).await;
                this.update(cx, |w, cx| {
                    if let Some((_, note)) = w.secrets.finishing.get_mut(&id) {
                        note.recovering = false;
                        let view = note.view.clone();
                        w.recover_secret(&draft.name, view, None, cx);
                    }
                })
                .ok();
                return;
            };
            if this
                .update(cx, |w, cx| {
                    w.secrets.finishing.remove(&id);
                    w.secrets.pending.insert(id, draft);
                    cx.notify();
                })
                .is_err()
            {
                return;
            }
            let mut paths = Vec::new();
            let count = copies.len();
            for (i, copy) in copies.into_iter().enumerate() {
                let name = if count == 1 {
                    format!("{stem}.recovered.enc")
                } else {
                    format!("{stem}.recovered-{}-of-{count}.enc", i + 1)
                };
                let copy = Arc::new(copy);
                let mut stored: Option<String> = None;
                loop {
                    let (root, dir) = (root.clone(), dir.clone());
                    let (name, copy) = (name.clone(), copy.clone());
                    let before = stored.take();
                    let synced;
                    (stored, synced) = cx
                        .background_executor()
                        .spawn(async move {
                            // One that is written stays, because it can be the only copy.
                            let path = before
                                .filter(|p| root.join(p).try_exists().unwrap_or(true))
                                .or_else(|| {
                                    vault_files::store_unique(&root, &dir, &name, copy.as_bytes())
                                        .ok()
                                });
                            let synced = (path.as_deref())
                                .is_some_and(|p| vault_files::sync_parent(&root, p).is_ok());
                            (path, synced)
                        })
                        .await;
                    if synced {
                        paths.extend(stored);
                        break;
                    }
                    if this
                        .update(cx, |w, cx| {
                            let why = "Cannot finish the encrypted copy. Trying again.";
                            w.set_notice(why.into(), cx);
                        })
                        .is_err()
                    {
                        return;
                    }
                    cx.background_executor().timer(Duration::from_secs(3)).await;
                }
            }
            this.update(cx, |w, cx| {
                w.secrets.pending.remove(&id);
                w.vault.update(cx, |v, cx| v.trim_later(cx));
                w.set_notice(format!("Saved your edits in {}.", paths.join(", ")), cx);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }
}
