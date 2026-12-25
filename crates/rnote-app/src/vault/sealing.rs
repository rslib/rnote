use super::*;

impl Vault {
    pub(crate) fn finish_conversion(&mut self, path: &str, armor: String, cx: &mut Context<Self>) {
        let target = format!("{path}.enc");
        self.sealing.remove(path);
        for window in self.windows().collect::<Vec<_>>() {
            window.update(cx, |w, cx| w.replace_clear_note(path, &target, cx));
        }
        self.clear_versions(path);
        self.forget(path, cx);
        if !self.files.contains(&target) {
            self.files = Arc::new(self.files.with_inserted(&target));
            self.tree_rev += 1;
        }
        let hash = text_hash(&armor);
        self.notes
            .insert(target, NoteBody::Sealed(armor.into(), hash.into()));
        self.refresh_tasks(cx);
        cx.refresh_windows();
    }

    pub(crate) fn clear_versions(&mut self, path: &str) {
        self.reads.forget(path);
        self.agent_edits.retain(|e| e.path != path);
        self.texts = Texts::default();
        self.snaps_pending.clear();
        self.histories.remove(path);
        self.backlinks.clear();
        self.recent.retain(|r| r.path != path);
        self.suggestions.remove(path);
        for list in self.suggestions.values_mut() {
            list.retain(
                |s| !matches!(&s.act,rnote_client::proto::SuggestedAct::Rename{to} if to==path),
            );
        }
        self.presence.retain(|p| p.path != path);
        self.suggestion_events += 1;
        self.presence_events += 1;
        self.tasks = Default::default();
        self.undo = None;
    }

    pub(crate) fn purge(&self, notes: Vec<(String, String)>, cx: &mut Context<Self>) -> Task<()> {
        #[derive(serde::Deserialize)]
        struct Purged {
            kept: Vec<String>,
        }
        let paths: Vec<_> = notes.iter().map(|n| n.0.clone()).collect();
        let op = self.call::<Purged>(Op::PurgeVersions { notes });
        cx.spawn(async move |this, cx| {
            let failed = op.await.map_or(true, |r| !r.kept.is_empty());
            this.update(cx, |v, cx| v.purged(&paths, failed, cx)).ok();
        })
    }

    fn purged(&mut self, paths: &[String], failed: bool, cx: &mut Context<Self>) {
        self.histories.retain(|p, _| !paths.contains(p));
        self.texts = Texts::default();
        self.snaps_pending.clear();
        if failed {
            self.set_notice(
                "Password changed. Could not delete older versions.".into(),
                cx,
            );
        }
        cx.notify();
    }
}
