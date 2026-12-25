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
            .chain(self.pending.values().cloned())
    }

    pub(in crate::workspace) fn dirty(&self, cx: &App) -> bool {
        self.drafts(cx).next().is_some()
    }
}

impl Workspace {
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
            _ => return,
        }
        let Some((text, base)) = view.read(cx).secret_save() else {
            return;
        };
        let password = note.password.clone();
        let path = path.to_string();
        let job = cx
            .background_executor()
            .spawn(async move { serial(|| seal(&text, &password)) });
        cx.spawn(async move |this, cx| {
            let Ok(armor) = job.await else {
                this.update(cx, |w, cx| w.recover_secret(&path, view, None, cx))
                    .ok();
                return;
            };
            let Ok(Some(save)) = this.update(cx, |w, cx| {
                w.secrets.note(&view).filter(|n| !n.recovering)?;
                Some(w.vault.read(cx).save(&path, armor.clone(), base.clone()))
            }) else {
                return;
            };
            let reply = tokio::select! {
                r = save => r,
                _ = cx.background_executor().timer(Duration::from_secs(2)) => Save::Failed,
            };
            this.update(cx, |w, cx| {
                if w.secrets.note(&view).is_none_or(|n| n.recovering) {
                    return;
                }
                match reply {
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
                    Err(_) => w.lock(cx),
                }
            })
            .ok();
        })
        .detach();
    }

    fn recover_secret(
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
                loop {
                    let (root, dir) = (root.clone(), dir.clone());
                    let (name, copy) = (name.clone(), copy.clone());
                    let result = cx
                        .background_executor()
                        .spawn(async move {
                            vault_files::store_unique(&root, &dir, &name, copy.as_bytes())
                        })
                        .await;
                    if let Ok(path) = result {
                        paths.push(path);
                        break;
                    }
                    if this
                        .update(cx, |w, cx| {
                            let why = "Cannot write the encrypted copy. Trying again.";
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
                w.set_notice(format!("Saved your edits in {}.", paths.join(", ")), cx);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }
}
