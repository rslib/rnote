use super::*;
use std::sync::atomic::Ordering;

fn seal_names(sealed: Hash) -> [String; 2] {
    [
        format!("{MOVE_PREFIX}{sealed}.enc"),
        format!("{MOVE_PREFIX}{sealed}"),
    ]
}

fn is_armor(bytes: &[u8]) -> bool {
    bytes.len() as u64 <= vault::MAX_SEALED
        && bytes.starts_with(b"-----BEGIN AGE ENCRYPTED FILE-----\n")
        && bytes
            .trim_ascii_end()
            .ends_with(b"-----END AGE ENCRYPTED FILE-----")
}

/// Syncs a folder that another program may have removed.
fn sync_kept_dir(dir: &Path) -> io::Result<()> {
    match sync_dir(dir) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        r => r,
    }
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
        let job = self.begin_seal(vec![path.to_owned()], Some(Swap { base, sealed }), None)?;
        let dir = parent(&source);
        let [tmp, moved] = seal_names(sealed).map(|name| dir.join(name));
        let result = (|| -> Result<()> {
            fsutil::write_new(&tmp, armor.as_bytes())?;
            step();
            if !fsutil::try_link(&tmp, &dest)? {
                fsutil::rename_noreplace(&tmp, &dest)?;
            }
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
        if let Err(error) = result
            && (source.try_exists()? || self.hash_exact(&target)? != Some(sealed))
        {
            return Err(error);
        }
        Ok((sealed, false))
    }

    pub(crate) fn seal_part(&self, path: &str, base: Hash, text: &str, who: &Who) -> Result<Hash> {
        if who.writer != Writer::App {
            return Err(Error::Denied(crate::proto::SEALED_DENIAL.into()));
        }
        let valid = if vault::is_sealed(path) {
            is_armor(text.as_bytes())
        } else {
            vault::is_note(path) && !rnote_core::secret_parts(text).is_empty()
        };
        if !valid {
            return Err(Error::Bad("Expected a note with a secret part.".into()));
        }
        let _guard = self.lock();
        let sealed = rnote_core::hash(text.as_bytes());
        if sealed == base
            || self.hash_exact(path)? != Some(base)
            || fs::symlink_metadata(self.full(path)?)?.nlink() != 1
        {
            return Err(conflict(path, "note changed or has more than one link"));
        }
        self.begin_seal(vec![path.to_owned()], None, Some(Swap { base, sealed }))?;
        if text.len() as u64 > LARGE_FILE {
            self.keep(text.as_bytes())?;
        }
        self.do_write(path, base, text.as_bytes(), true, None, who)?;
        step();
        Ok(sealed)
    }

    /// Drops the older versions of each note that still has its `base` and returns the others.
    pub(crate) fn purge_versions(
        &self,
        notes: Vec<(String, Hash)>,
        who: &Who,
    ) -> Result<Vec<String>> {
        if who.writer != Writer::App
            || notes
                .iter()
                .any(|(path, _)| !vault::is_sealed(path) && !vault::is_note(path))
        {
            return Err(Error::Denied(crate::proto::SEALED_DENIAL.into()));
        }
        let _guard = self.lock();
        let replayed = self.resume_seal()?;
        let (mut paths, mut kept) = (vec![], vec![]);
        for (path, base) in notes {
            if replayed
                .as_ref()
                .is_some_and(|(name, h)| *name == path && *h == base)
            {
                continue;
            }
            self.full(&path)?;
            if self.read_exact(&path)?.is_some_and(|d| {
                d.hash == base
                    && if vault::is_sealed(&path) {
                        is_armor(&d.bytes)
                    } else {
                        std::str::from_utf8(&d.bytes)
                            .is_ok_and(|text| !rnote_core::secret_parts(text).is_empty())
                    }
            }) {
                paths.push(path);
            } else {
                kept.push(path);
            }
        }
        if !paths.is_empty() {
            let job = self.begin_seal(paths, None, None)?;
            self.finish_seal(&job, true, false)?;
        }
        Ok(kept)
    }

    fn begin_seal(
        &self,
        paths: Vec<String>,
        swap: Option<Swap>,
        part: Option<Swap>,
    ) -> Result<Job> {
        self.resume_seal()?;
        let mut job = Job {
            paths,
            swap,
            part,
            last: self.history.last_id()?,
            ids: vec![],
            hashes: vec![],
        };
        for path in &job.paths {
            self.versions(path, &mut job.ids, &mut job.hashes)?;
        }
        if let Some(part) = &job.part {
            job.hashes.push(part.base);
        }
        job.hashes.sort_unstable();
        job.hashes.dedup();
        if let Some(swap) = &job.swap {
            job.hashes.push(swap.base);
            let path = &job.paths[0];
            let source = self.full(path)?;
            for name in seal_names(swap.sealed) {
                if parent(&source).join(name).try_exists()? {
                    return Err(conflict(path, "temporary file exists"));
                }
            }
        }
        let tmp = self.data.join("sealing.tmp");
        if tmp.try_exists()? {
            fs::remove_file(&tmp)?;
        }
        fsutil::write_new(&tmp, &serde_json::to_vec(&job).map_err(io::Error::other)?)?;
        fsutil::rename_synced(&tmp, &self.data.join("sealing.json"), false)?;
        self.purge_later();
        step();
        Ok(job)
    }

    /// Collects the records and texts of `path`, through its renames, back to its creation.
    fn versions(&self, path: &str, ids: &mut Vec<i64>, hashes: &mut Vec<Hash>) -> Result<()> {
        let mut name = path.to_owned();
        let mut before = i64::MAX;
        loop {
            let mut previous = None;
            let (mut created, mut created_seen) = (None, false);
            // The history view puts unpublished writes last, even after a rename.
            let mut records = self.history.list(Some(&name), usize::MAX)?;
            records.sort_unstable_by_key(|r| std::cmp::Reverse(r.id));
            for r in records {
                if r.id >= before || r.state == State::Pending {
                    continue;
                }
                if r.state != State::Done {
                    ids.push(r.id);
                    hashes.extend(r.parent);
                    hashes.extend(r.new);
                    continue;
                }
                // A restored note goes on with the history from before its delete.
                let restored = created.take().is_some_and(|h| r.parent == Some(h));
                if created_seen && !(restored && r.kind == Kind::Delete) {
                    break;
                }
                created_seen = false;
                if (r.kind == Kind::Delete && !restored)
                    || (r.kind == Kind::Move && r.path2.as_deref() != Some(&name))
                {
                    break;
                }
                ids.push(r.id);
                hashes.extend(r.parent);
                hashes.extend(r.new);
                if r.kind == Kind::Create {
                    // Any two empty notes match, so that tells nothing.
                    created = r.new.filter(|h| *h != rnote_core::hash(b""));
                    created_seen = true;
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

    pub(super) fn resume_seal(&self) -> Result<Option<(String, Hash)>> {
        let mut marker = self.data.join("purging.json");
        if !marker.try_exists()? {
            marker = self.data.join("sealing.json");
        }
        if !marker.try_exists()? {
            return Ok(None);
        }
        let mut job: Job = serde_json::from_slice(&fs::read(marker)?)
            .map_err(|_| Error::Bad("Unreadable purge marker".into()))?;
        if let Some(path) = self.moved_seal(&job) {
            job.paths.insert(0, path);
        }
        self.finish_seal(&job, true, true)?;
        Ok(job.part.map(|part| (job.paths[0].clone(), part.sealed)))
    }

    /// The new path of a note whose lock stopped before the end and whose folder then moved.
    fn moved_seal(&self, job: &Job) -> Option<String> {
        let sealed = job.swap.as_ref()?.sealed;
        self.renamed_folder(&job.paths[0], &seal_names(sealed))
    }

    fn renamed_folder(&self, path: &str, names: &[String]) -> Option<String> {
        // Another folder or a link can have the old name now, so only the files count.
        if let Ok(full) = self.full(path)
            && names.iter().any(|n| parent(&full).join(n).exists())
        {
            return None;
        }
        let file = vault::named_files(&self.root, |n| names.iter().any(|w| w == n)).pop()?;
        let dir = parent(&file).strip_prefix(&self.root).ok()?;
        dir.join(name_of(path)).to_str().map(str::to_owned)
    }

    pub(crate) fn relocated_stage(&self, record: &Record) -> Option<(String, String)> {
        let name = name_of(record.tmp.as_deref()?).to_owned();
        let path = self.renamed_folder(&record.path, std::slice::from_ref(&name))?;
        let stage = Path::new(&path).with_file_name(name);
        Some((path, stage.to_str()?.to_owned()))
    }

    #[cfg(test)]
    pub(crate) fn finish_live(&self) -> Result<()> {
        let job = fs::read(self.data.join("sealing.json"))?;
        self.finish_seal(&serde_json::from_slice(&job).unwrap(), true, false)
    }

    /// Finishes a purge that failed. After a write it tries at most once a minute.
    pub(crate) fn retry_purge(&self, now: bool) {
        let at = self.purge_at.load(Ordering::Relaxed);
        if at == 0 || (!now && crate::history::now_ms() < at) {
            return;
        }
        let _guard = self.lock();
        self.purge_later();
        match self.resume_seal() {
            Ok(_) => self.purge_at.store(0, Ordering::Relaxed),
            Err(e) => eprintln!("rnote-engine: finish a purge: {e}"),
        }
    }

    pub(crate) fn purge_pending(&self) -> bool {
        self.purge_at.load(Ordering::Relaxed) != 0
    }

    // Save the proof of the exchange before removing the displaced clear text.
    pub(super) fn commit_part(&self, path: &str, base: Hash, sealed: Hash) -> Result<()> {
        if self.purge_pending() {
            let pending = self.data.join("sealing.json");
            if let Ok(bytes) = fs::read(&pending)
                && let Ok(job) = serde_json::from_slice::<Job>(&bytes)
                && job.paths.first().is_some_and(|p| p == path)
                && job
                    .part
                    .is_some_and(|part| part.base == base && part.sealed == sealed)
            {
                fsutil::rename_synced(&pending, &self.data.join("purging.json"), false)?;
            }
        }
        Ok(())
    }

    fn purge_later(&self) {
        let at = crate::history::now_ms() + 60_000;
        self.purge_at.store(at, Ordering::Relaxed);
    }

    fn finish_seal(&self, job: &Job, commit: bool, replay: bool) -> Result<()> {
        let committed = self.data.join("purging.json");
        let pending = self.data.join("sealing.json");
        let purging = committed.try_exists()?;
        // A link or a file stands where the folder was, and no file of this job is left.
        let lost = job.swap.is_some() && self.full(&job.paths[0]).is_err();
        if !replay && !purging && self.moved_seal(job).is_some() {
            // The folder moved during the lock. The next try looks for the files.
            return Err(conflict(&job.paths[0], "folder moved while locking"));
        }
        if lost && !purging {
            self.clear_marker()?;
            if !replay && commit {
                return Err(conflict(&job.paths[0], "note changed while locking"));
            }
            return Ok(());
        }
        if let (Some(Swap { base, sealed }), [path, ..]) = (&job.swap, &job.paths[..])
            && !lost
        {
            let (base, sealed) = (*base, *sealed);
            let source = self.full(path)?;
            let dir = parent(&source);
            let target = format!("{path}.enc");
            let dest = self.full(&target)?;
            let [tmp_name, moved_name] = seal_names(sealed);
            let tmp = dir.join(&tmp_name);
            let moved = dir.join(moved_name);
            let same = || match (fs::symlink_metadata(&tmp), fs::symlink_metadata(&dest)) {
                (Ok(a), Ok(b)) => a.ino() == b.ino() && a.dev() == b.dev(),
                _ => false,
            };
            let retire_tmp = || -> Result<()> {
                if tmp.try_exists()? {
                    if same()
                        || open_in_vault(dir, &tmp_name)
                            .and_then(|f| rnote_core::hash_reader(f, &mut [0; 8192]))
                            .is_ok_and(|h| h == sealed)
                    {
                        fs::remove_file(&tmp)?;
                    } else {
                        self.restore_staged(&tmp, &target)?;
                    }
                }
                Ok(())
            };
            let staged = moved.try_exists()?;
            let here = source.try_exists()?;
            let locked = self.hash_exact(&target)? == Some(sealed);
            // Another program took the clear note away, so only the sealed one is left.
            let gone = !purging && !staged && !here;
            let back = if staged {
                !commit || !locked || rnote_core::hash(&fs::read(&moved)?) != base
            } else {
                !purging && !(gone && locked)
            };
            if back {
                let to = if staged {
                    self.restore_staged(&moved, path)?
                } else {
                    path.clone()
                };
                // After a crash, another text at the old path can be a different note.
                if (same() || !tmp.try_exists()?)
                    && locked
                    && !gone
                    && (!replay || staged || self.hash_exact(path)? == Some(base))
                {
                    #[cfg(test)]
                    if let Some(action) = crate::write_tests::AFTER_CHECK.take() {
                        action(&dest);
                    }
                    if tmp.try_exists()? {
                        fs::remove_file(&tmp)?;
                    }
                    if let Err(e) = fsutil::rename_synced(&dest, &tmp, true)
                        && e.kind() != io::ErrorKind::NotFound
                    {
                        return Err(e.into());
                    }
                    step();
                }
                retire_tmp()?;
                sync_kept_dir(dir)?;
                if staged && self.index.file(&to)?.is_none() {
                    self.reindex(&to)?;
                }
                self.clear_marker()?;
                if !replay && commit {
                    return Err(conflict(path, "note changed while locking"));
                }
                return Ok(());
            }
            // A second try must not touch a new note at the old path.
            if !purging {
                self.index.remove(&job.paths)?;
                self.drop_collab(&job.paths);
            }
            step();
            if !purging {
                fsutil::rename_synced(&pending, &committed, false)?;
            }
            step();
            if staged {
                fs::remove_file(&moved)?;
            }
            sync_kept_dir(dir)?;
            step();
            retire_tmp()?;
            sync_kept_dir(dir)?;
            step();
            self.observe_locked(&target)?;
        }
        let mut ids = job.ids.clone();
        if let Some(part) = &job.part {
            let path = &job.paths[0];
            let mut record = self
                .history
                .list(Some(path), usize::MAX)?
                .into_iter()
                .filter(|r| r.id > job.last)
                .min_by_key(|r| r.id)
                .filter(|r| {
                    r.kind == Kind::Write
                        && r.parent == Some(part.base)
                        && r.new == Some(part.sealed)
                });
            let mut committed_part = purging;
            if let Some(r) = record.as_mut().filter(|r| r.state == State::Pending) {
                if let Some((rel, stage)) = self.relocated_stage(r) {
                    r.path = rel;
                    r.tmp = Some(stage);
                }
                let path = &r.path;
                if let Some(tmp) = &r.tmp
                    && self.hash_exact(tmp)? == Some(part.base)
                    && (self.exists_exact(path)?
                        || !self
                            .full(path)?
                            .with_file_name(format!("{TMP_PREFIX}{}", r.id))
                            .try_exists()?)
                {
                    if !purging {
                        self.store.get(&part.sealed)?;
                        sync_dir(parent(&self.full(path)?))?;
                        fsutil::rename_synced(&pending, &committed, false)?;
                        committed_part = true;
                    }
                    fsutil::remove_synced(&self.full_any(tmp)?)?;
                } else if self.settle_stage(r)? {
                    self.history.drop_record(r.id)?;
                    return self.clear_marker();
                }
            }
            if !committed_part {
                // Something else than a file can stand there after a crash.
                let file = self
                    .full(path)
                    .is_ok_and(|p| fs::symlink_metadata(p).is_ok_and(|m| m.is_file()));
                if !record.as_ref().is_some_and(|r| r.state == State::Done)
                    && (!file || self.hash_exact(path)? != Some(part.sealed))
                {
                    return self.clear_marker();
                }
                fsutil::rename_synced(&pending, &committed, false)?;
            }
            ids.extend(record.map(|r| r.id));
        }
        if job.swap.is_none() {
            for path in job.paths.iter().filter(|p| vault::is_note(p)) {
                self.reindex(path)?;
            }
            self.drop_collab(&job.paths);
        }
        step();
        for path in job.paths.iter().filter(|_| job.swap.is_some()) {
            // Before a second try, the file watch can record what came after the clear text.
            let next = self.history.list(Some(path), usize::MAX)?;
            let next = next
                .into_iter()
                .filter(|r| r.id > job.last)
                .min_by_key(|r| r.id);
            ids.extend(
                next.filter(|r| r.kind != Kind::Move)
                    .filter(|r| r.parent.is_some_and(|h| job.hashes.contains(&h)))
                    .map(|r| r.id),
            );
        }
        self.history.delete_records(&ids)?;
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

    /// Drops the suggestions, the presence and the caret of `paths`.
    fn drop_collab(&self, paths: &[String]) {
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
    }

    fn clear_marker(&self) -> Result<()> {
        let committed = self.data.join("purging.json");
        if committed.try_exists()? {
            fs::remove_file(committed)?;
        } else {
            fs::remove_file(self.data.join("sealing.json"))?;
        }
        self.purge_at.store(0, Ordering::Relaxed);
        Ok(sync_dir(&self.data)?)
    }
}

#[derive(serde::Serialize, serde::Deserialize)]
struct Job {
    paths: Vec<String>,
    /// Set when a clear note becomes a sealed one. `paths` starts with where it is now.
    swap: Option<Swap>,
    part: Option<Swap>,
    /// The newest history record when the job began.
    last: i64,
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
    crate::write_tests::step();
    #[cfg(test)]
    if STOP.get() > 0 {
        STOP.set(STOP.get() - 1);
        assert_ne!(STOP.get(), 0, "simulated crash");
    }
}
