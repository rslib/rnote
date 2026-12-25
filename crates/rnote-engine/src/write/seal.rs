use super::*;

fn is_armor(bytes: &[u8]) -> bool {
    bytes.len() as u64 <= vault::MAX_SEALED
        && bytes.starts_with(b"-----BEGIN AGE ENCRYPTED FILE-----\n")
        && bytes
            .trim_ascii_end()
            .ends_with(b"-----END AGE ENCRYPTED FILE-----")
}

impl Vault {
    pub(crate) fn seal_note(
        &self,
        path: &str,
        base: Hash,
        armor: &str,
        who: &Who,
    ) -> Result<(Hash, bool)> {
        if who.writer != Writer::App {
            return Err(Error::Denied(crate::proto::SEALED_DENIAL.into()));
        }
        let target = format!("{path}.enc");
        if !vault::is_note(path) || !vault::is_sealed(&target) || !is_armor(armor.as_bytes()) {
            return Err(Error::Bad("Expected a note and age armor.".into()));
        }
        let _guard = self.lock();
        let source = self.full(path)?;
        let dest = self.full(&target)?;
        self.check_folder_case(path)?;
        if self.hash_exact(path)? != Some(base) || self.clash(&target, None)?.is_some() {
            return Err(conflict(path, "note changed or target exists"));
        }
        let sealed = rnote_core::hash(armor.as_bytes());
        let job = self.begin_seal(vec![path.to_owned()], Some(Swap { base, sealed }))?;
        let dir = parent(&source);
        let tmp = dir.join(format!("{TMP_PREFIX}{sealed}"));
        let moved = dir.join(format!("{MOVE_PREFIX}{sealed}"));
        let result = (|| -> Result<()> {
            fsutil::write_new(&tmp, armor.as_bytes())?;
            step();
            fs::hard_link(&tmp, &dest)?;
            step();
            sync_dir(dir)?;
            step();
            if self
                .read_exact(&target)?
                .is_none_or(|d| d.bytes != armor.as_bytes())
                || self.hash_exact(path)? != Some(base)
            {
                return Err(conflict(path, "file changed while locking"));
            }
            step();
            fsutil::rename_synced(&source, &moved, true)?;
            step();
            Ok(())
        })();
        if let Err(error) = self.finish_seal(&job, result.is_ok(), false) {
            if moved.try_exists()? && !source.try_exists()? {
                self.finish_seal(&job, false, false)?;
            } else if self.data.join("purging.json").try_exists()?
                && !moved.try_exists()?
                && self.hash_exact(&target)? == Some(sealed)
            {
                return Ok((sealed, true));
            }
            return Err(error);
        }
        result?;
        Ok((sealed, false))
    }

    /// Drops the older versions of each note that still has its `base` and returns the others.
    pub(crate) fn purge_versions(
        &self,
        notes: Vec<(String, Hash)>,
        who: &Who,
    ) -> Result<Vec<String>> {
        if who.writer != Writer::App || notes.iter().any(|(path, _)| !vault::is_sealed(path)) {
            return Err(Error::Denied(crate::proto::SEALED_DENIAL.into()));
        }
        let _guard = self.lock();
        let (mut paths, mut kept) = (vec![], vec![]);
        for (path, base) in notes {
            self.full(&path)?;
            if self
                .read_exact(&path)?
                .is_some_and(|d| d.hash == base && is_armor(&d.bytes))
            {
                paths.push(path);
            } else {
                kept.push(path);
            }
        }
        if !paths.is_empty() {
            let job = self.begin_seal(paths, None)?;
            self.finish_seal(&job, true, false)?;
        }
        Ok(kept)
    }

    fn begin_seal(&self, paths: Vec<String>, swap: Option<Swap>) -> Result<Job> {
        self.resume_seal()?;
        let mut job = Job {
            paths,
            swap,
            ids: vec![],
            hashes: vec![],
        };
        for path in &job.paths {
            self.versions(path, &mut job.ids, &mut job.hashes)?;
        }
        job.hashes.sort_unstable();
        job.hashes.dedup();
        if let Some(swap) = &job.swap {
            job.hashes.push(swap.base);
            let path = &job.paths[0];
            let source = self.full(path)?;
            for prefix in [TMP_PREFIX, MOVE_PREFIX] {
                if parent(&source)
                    .join(format!("{prefix}{}", swap.sealed))
                    .try_exists()?
                {
                    return Err(conflict(path, "temporary file exists"));
                }
            }
        }
        let tmp = self.data.join("sealing.tmp");
        if tmp.try_exists()? {
            fs::remove_file(&tmp)?;
        }
        fsutil::write_new(&tmp, &serde_json::to_vec(&job).map_err(io::Error::other)?)?;
        fsutil::rename_synced(&tmp, &self.data.join("sealing.json"), true)?;
        step();
        Ok(job)
    }

    /// Collects the records and texts of `path`, through its renames, back to its creation.
    fn versions(&self, path: &str, ids: &mut Vec<i64>, hashes: &mut Vec<Hash>) -> Result<()> {
        let mut name = path.to_owned();
        let mut before = i64::MAX;
        loop {
            let mut previous = None;
            // The history view puts unpublished writes last, even after a rename.
            let mut records = self.history.list(Some(&name), usize::MAX)?;
            records.sort_unstable_by_key(|r| std::cmp::Reverse(r.id));
            for r in records {
                if r.id >= before || r.state != State::Done {
                    continue;
                }
                if r.kind == Kind::Delete
                    || (r.kind == Kind::Move && r.path2.as_deref() != Some(&name))
                {
                    break;
                }
                ids.push(r.id);
                hashes.extend(r.parent);
                hashes.extend(r.new);
                if r.kind == Kind::Create {
                    break;
                }
                if r.kind == Kind::Move {
                    previous = Some(r.path);
                    before = r.id;
                    break;
                }
            }
            let Some(old) = previous else { break };
            name = old;
        }
        hashes.extend(self.index.file(path)?.map(|row| row.hash));
        Ok(())
    }

    pub(super) fn resume_seal(&self) -> Result<()> {
        let mut marker = self.data.join("purging.json");
        if !marker.try_exists()? {
            marker = self.data.join("sealing.json");
        }
        if !marker.try_exists()? {
            return Ok(());
        }
        let job: Job = serde_json::from_slice(&fs::read(marker)?)
            .map_err(|_| Error::Bad("Unreadable purge marker".into()))?;
        self.finish_seal(&job, true, true)
    }

    fn finish_seal(&self, job: &Job, commit: bool, replay: bool) -> Result<()> {
        let committed = self.data.join("purging.json");
        let pending = self.data.join("sealing.json");
        let purging = committed.try_exists()?;
        if let (Some(Swap { base, sealed }), [path]) = (&job.swap, &job.paths[..]) {
            let (base, sealed) = (*base, *sealed);
            let source = self.full(path)?;
            let dir = parent(&source);
            let target = format!("{path}.enc");
            let dest = self.full(&target)?;
            let tmp = dir.join(format!("{TMP_PREFIX}{sealed}"));
            let moved = dir.join(format!("{MOVE_PREFIX}{sealed}"));
            let same = match (fs::symlink_metadata(&tmp), fs::symlink_metadata(&dest)) {
                (Ok(a), Ok(b)) => a.ino() == b.ino() && a.dev() == b.dev(),
                _ => false,
            };
            let staged = moved.try_exists()?;
            let changed =
                commit && staged && (rnote_core::hash(&fs::read(&moved)?) != base || !same);
            if !commit
                || changed
                || (!purging && !staged)
                // Once the purge starts, the new note can change before it ends.
                || (!(purging && !staged) && self.hash_exact(&target)? != Some(sealed))
            {
                if staged {
                    fsutil::rename_synced(&moved, &source, true)?;
                }
                if source.try_exists()? && (!purging || staged) {
                    if same {
                        fs::remove_file(&dest)?;
                    }
                    if tmp.try_exists()? {
                        fs::remove_file(&tmp)?;
                    }
                    sync_dir(dir)?;
                    if staged && self.index.file(path)?.is_none() {
                        self.reindex(path)?;
                    }
                    self.clear_marker()?;
                    if !replay && commit {
                        return Err(conflict(path, "note changed while locking"));
                    }
                    return Ok(());
                }
                return Err(conflict(path, "missing verified armor"));
            }
            self.index.remove(std::slice::from_ref(path))?;
            step();
            // Once the original is gone, a new source belongs to a different note.
            if !purging {
                fsutil::rename_synced(&pending, &committed, true)?;
            }
            step();
            if staged {
                fs::remove_file(&moved)?;
            }
            sync_dir(dir)?;
            step();
            if tmp.try_exists()? {
                fs::remove_file(&tmp)?;
            }
            sync_dir(dir)?;
            step();
            self.observe_locked(&target)?;
        }
        step();
        let paths = &job.paths;
        self.clear_suggestions_for(&paths.iter().map(String::as_str).collect::<Vec<_>>());
        let incoming = self
            .lock_collab()
            .suggestions
            .iter()
            .filter_map(|s| {
                matches!(&s.act,SuggestedAct::Rename { to } if paths.contains(to)).then_some(s.id)
            })
            .collect::<Vec<_>>();
        for id in incoming {
            self.drop_suggestion(id);
        }
        {
            let mut c = self.lock_collab();
            c.presence.retain(|_, p| !paths.contains(&p.path));
            if c.caret.as_ref().is_some_and(|(p, _, _)| paths.contains(p)) {
                c.caret = None;
            }
            let _ = self.collab_events.send(Event::Presence {
                presence: c.active_presence(crate::history::now_ms()),
            });
        }
        self.history.delete_records(&job.ids)?;
        step();
        let mut keep = self.history.journal_hashes()?;
        keep.extend(self.pending_base_hashes());
        for h in &job.hashes {
            if !self.needed(h, &keep)? {
                let freed = self.store.remove(h)?;
                self.history.add_store_bytes(-(freed as i64))?;
            }
        }
        step();
        self.store.scrub()?;
        step();
        self.index.scrub()?;
        step();
        self.history.scrub()?;
        step();
        self.clear_marker()
    }

    fn clear_marker(&self) -> Result<()> {
        let committed = self.data.join("purging.json");
        if committed.try_exists()? {
            fs::remove_file(committed)?;
        } else {
            fs::remove_file(self.data.join("sealing.json"))?;
        }
        Ok(sync_dir(&self.data)?)
    }
}

#[derive(serde::Serialize, serde::Deserialize)]
struct Job {
    paths: Vec<String>,
    /// Set when a clear note becomes a sealed one. Then `paths` holds only that note.
    swap: Option<Swap>,
    ids: Vec<i64>,
    hashes: Vec<Hash>,
}

#[derive(serde::Serialize, serde::Deserialize)]
struct Swap {
    base: Hash,
    sealed: Hash,
}

#[cfg(test)]
thread_local! {pub(crate) static STOP: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };}

fn step() {
    #[cfg(test)]
    if STOP.get() > 0 {
        STOP.set(STOP.get() - 1);
        assert_ne!(STOP.get(), 0, "simulated crash");
    }
}
