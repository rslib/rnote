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
pub(crate) fn sync_kept_dir(dir: &Path) -> io::Result<()> {
    match sync_dir(dir) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        r => r,
    }
}

pub(crate) fn regular(path: &Path) -> io::Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(m) => Ok(m.is_file()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e),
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
        if let Err(e) = fs::symlink_metadata(&dest)
            && e.kind() == io::ErrorKind::InvalidFilename
        {
            let why =
                "The name of this note is too long to lock. Rename the note to a shorter name.";
            return Err(Error::Bad(why.into()));
        }
        let sealed = self.keep(armor.as_bytes())?;
        let mut job = self.begin_seal(vec![path.to_owned()], Some(Swap { base, sealed }), None)?;
        let dir = parent(&source);
        let [tmp, moved] = seal_names(sealed).map(|name| dir.join(name));
        let result = (|| -> Result<()> {
            let partial = dir.join(format!("{TMP_PREFIX}{sealed}"));
            fsutil::write_new(&partial, armor.as_bytes())?;
            fsutil::rename_noreplace(&partial, &tmp)?;
            step()?;
            if !fsutil::try_link(&tmp, &dest)? {
                // Keep the staged name so a folder rename cannot hide the unfinished seal.
                fsutil::write_new(&partial, armor.as_bytes())?;
                fsutil::rename_noreplace(&partial, &dest)?;
            }
            step()?;
            sync_dir(dir)?;
            step()?;
            if self
                .read_exact(&target)?
                .is_none_or(|d| d.bytes != armor.as_bytes())
                || self.hash_exact(path)? != Some(base)
            {
                return Err(conflict(path, "file changed while locking"));
            }
            step()?;
            fsutil::rename_synced(&source, &moved, true)?;
            step()?;
            Ok(())
        })();
        if let Err(error) = self.finish_seal(&mut job, result.is_ok(), false) {
            if regular(&moved)? && !regular(&source)? {
                self.finish_seal(&mut job, false, false)?;
            } else if self.data.join("purging.json").try_exists()?
                && !regular(&moved)?
                && self.hash_exact(&target)? == Some(sealed)
            {
                return Ok((sealed, true));
            }
            return Err(error);
        }
        if let Err(error) = result
            && (regular(&source)? || self.hash_exact(&target)? != Some(sealed))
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
        step()?;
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
            let mut job = self.begin_seal(paths, None, None)?;
            self.finish_seal(&mut job, true, false)?;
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
        for mut r in self.history.pending()? {
            if paths.contains(&r.path) || r.path2.as_ref().is_some_and(|p| paths.contains(p)) {
                self.recover_record(&mut r)?;
            }
        }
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
        job.hashes.extend(
            self.history
                .journal_hashes_for(|n| job.paths.contains(&n.path))?,
        );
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
        self.save_seal(&job, false)?;
        self.purge_later();
        step()?;
        Ok(job)
    }

    fn save_seal(&self, job: &Job, purging: bool) -> Result<()> {
        let tmp = self.data.join("sealing.tmp");
        if tmp.try_exists()? {
            fs::remove_file(&tmp)?;
        }
        fsutil::write_new(&tmp, &serde_json::to_vec(job).map_err(io::Error::other)?)?;
        let marker = if purging {
            "purging.json"
        } else {
            "sealing.json"
        };
        Ok(fsutil::rename_synced(&tmp, &self.data.join(marker), false)?)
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

    fn seal_job(&self) -> Result<Option<Job>> {
        let mut marker = self.data.join("purging.json");
        if !marker.try_exists()? {
            marker = self.data.join("sealing.json");
        }
        if !marker.try_exists()? {
            return Ok(None);
        }
        serde_json::from_slice(&fs::read(marker)?)
            .map(Some)
            .map_err(|_| Error::Bad("Unreadable purge marker".into()))
    }

    pub(crate) fn awaiting_purge(&self, r: &Record) -> bool {
        if !self.purge_pending() || r.kind != Kind::Write {
            return false;
        }
        match self.seal_job() {
            Ok(Some(job)) => job.part.is_some_and(|p| {
                r.id > job.last
                    && job.paths.contains(&r.path)
                    && r.parent == Some(p.base)
                    && r.new == Some(p.sealed)
            }),
            Ok(None) => false,
            Err(_) => true,
        }
    }

    pub(super) fn resume_seal(&self) -> Result<Option<(String, Hash)>> {
        let Some(mut job) = self.seal_job()? else {
            return Ok(None);
        };
        if let Some(path) = self.moved_seal(&job) {
            job.paths.insert(0, path);
            self.save_seal(&job, self.data.join("purging.json").try_exists()?)?;
        }
        self.finish_seal(&mut job, true, true)?;
        Ok(job.part.map(|part| (job.paths[0].clone(), part.sealed)))
    }

    fn moved_seal(&self, job: &Job) -> Option<String> {
        let path = &job.paths[0];
        let staged = self.stage_file(path, &seal_names(job.swap.as_ref()?.sealed))?;
        let found = staged.with_file_name(name_of(path));
        (found != Path::new(path)).then(|| found.to_string_lossy().into_owned())
    }

    fn stage_file(&self, path: &str, names: &[String]) -> Option<PathBuf> {
        if let Ok(full) = self.full(path)
            && let Some(p) = names
                .iter()
                .map(|n| full.with_file_name(n))
                .find(|p| fs::symlink_metadata(p).is_ok_and(|m| m.is_file()))
        {
            return Some(p.strip_prefix(&self.root).ok()?.to_owned());
        }
        let file = vault::named_files(&self.root, |n| names.iter().any(|w| w == n)).pop()?;
        Some(file.strip_prefix(&self.root).ok()?.to_owned())
    }

    pub(crate) fn relocate_stage(&self, r: &mut Record) -> bool {
        let Some(tmp) = &r.tmp else { return false };
        let mut names = vec![name_of(tmp).to_owned()];
        if r.kind == Kind::Move {
            names.push(format!("{}.ready", names[0]));
        }
        let Some(file) = self.stage_file(&r.path, &names) else {
            return false;
        };
        r.tmp = Some(file.to_string_lossy().into_owned());
        if file.parent() == Path::new(&r.path).parent() {
            return false;
        }
        let relocated = |p: &str| {
            file.with_file_name(name_of(p))
                .to_string_lossy()
                .into_owned()
        };
        if let Some(to) = &mut r.path2
            && Path::new(to).parent() == Path::new(&r.path).parent()
        {
            *to = relocated(to);
        }
        r.path = relocated(&r.path);
        true
    }

    #[cfg(test)]
    pub(crate) fn finish_live(&self) -> Result<()> {
        let job = fs::read(self.data.join("sealing.json"))?;
        self.finish_seal(&mut serde_json::from_slice(&job).unwrap(), true, false)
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

    fn seal_path(&self, path: &str) -> Result<Option<PathBuf>> {
        match self.full(path) {
            Ok(p) => Ok(Some(p)),
            Err(Error::Denied(_) | Error::Bad(_)) => Ok(None),
            Err(e) => Err(e),
        }
    }

    fn finish_note(&self, job: &Job, commit: bool, replay: bool) -> Result<bool> {
        let committed = self.data.join("purging.json");
        let pending = self.data.join("sealing.json");
        let purging = committed.try_exists()?;
        let source = self.seal_path(&job.paths[0])?;
        if !replay && !purging && self.moved_seal(job).is_some() {
            // The folder moved during the lock. The next try looks for the files.
            return Err(conflict(&job.paths[0], "folder moved while locking"));
        }
        let Some(source) = source else {
            if purging {
                if let Some(swap) = &job.swap {
                    self.keep_displaced_seal(&format!("{}.enc", job.paths[0]), swap.sealed, job)?;
                }
                return Ok(true);
            }
            self.clear_marker()?;
            if !replay && commit {
                return Err(conflict(&job.paths[0], "note changed while locking"));
            }
            return Ok(false);
        };
        if let (Some(Swap { base, sealed }), [path, ..]) = (&job.swap, &job.paths[..]) {
            let (base, sealed) = (*base, *sealed);
            let dir = parent(&source);
            let target = format!("{path}.enc");
            let dest = self.full(&target)?;
            let [tmp_name, moved_name] = seal_names(sealed);
            let tmp = dir.join(&tmp_name);
            let moved = dir.join(&moved_name);
            let ours = || -> io::Result<bool> {
                Ok(fsutil::same_file(&fs::symlink_metadata(&tmp)?, &dest)
                    || rnote_core::hash_reader(open_in_vault(dir, &tmp_name)?, &mut [0; 8192])?
                        == sealed)
            };
            let retire_tmp = || -> Result<()> {
                if regular(&tmp)? {
                    if ours()? {
                        fs::remove_file(&tmp)?;
                    } else {
                        self.restore_staged(&tmp, &target)?;
                    }
                }
                Ok(())
            };
            let staged = regular(&moved)?;
            let here = regular(&source)?;
            let locked = self.recovery_hash(&target)? == Some(sealed);
            // Another program took the clear note away, so only the sealed one is left.
            let gone = !purging && !staged && !here;
            let back = if staged {
                (!purging && (!commit || !locked))
                    || rnote_core::hash_reader(open_in_vault(dir, &moved_name)?, &mut [0; 8192])?
                        != base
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
                if locked
                    && !gone
                    && (!replay || staged || self.recovery_hash(path)? == Some(base))
                    && (!regular(&tmp)? || ours()?)
                {
                    #[cfg(test)]
                    if let Some(action) = crate::write_tests::AFTER_CHECK.take() {
                        action(&dest);
                    }
                    if regular(&tmp)? {
                        fs::remove_file(&tmp)?;
                    }
                    if let Err(e) = fsutil::rename_synced(&dest, &tmp, true)
                        && e.kind() != io::ErrorKind::NotFound
                    {
                        return Err(e.into());
                    }
                    step()?;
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
                return Ok(false);
            }
            // A second try must not touch a new note at the old path.
            if !purging {
                self.index.remove(&job.paths)?;
                self.drop_collab(&job.paths);
            }
            step()?;
            #[cfg(test)]
            if let Some(action) = crate::write_tests::AFTER_CHECK.take() {
                action(&dest);
            }
            self.observe_locked(&target)?;
            self.keep_displaced_seal(&target, sealed, job)?;
            if !purging {
                fsutil::rename_synced(&pending, &committed, false)?;
            }
            step()?;
            if staged {
                fs::remove_file(&moved)?;
            }
            sync_kept_dir(dir)?;
            step()?;
            retire_tmp()?;
            sync_kept_dir(dir)?;
            step()?;
        }
        Ok(true)
    }

    fn keep_displaced_seal(&self, path: &str, sealed: Hash, job: &Job) -> Result<()> {
        if self.recovery_hash(path)? == Some(sealed) {
            return Ok(());
        }
        for name in &job.paths {
            let name = if job.swap.is_some() {
                Cow::Owned(format!("{name}.enc"))
            } else {
                Cow::Borrowed(name.as_str())
            };
            let records = self.history.list(Some(&name), usize::MAX)?;
            for r in records.iter().filter(|r| r.id > job.last) {
                if r.state == State::Kept && r.new == Some(sealed) {
                    return self.history.publish();
                }
                if job.part.is_some()
                    && r.state == State::Done
                    && r.kind == Kind::Write
                    && r.parent == Some(sealed)
                    && !job.refers_to_clear_text(r)
                {
                    return Ok(());
                }
            }
        }
        self.recover_large_seal(path, sealed)?;
        self.history.keep_sealed(path, sealed)
    }

    fn recover_large_seal(&self, path: &str, sealed: Hash) -> Result<()> {
        let bytes = self.store.get(&sealed)?;
        if bytes.len() > SNAPSHOT_LIMIT {
            let path = if self.seal_path(path)?.is_some_and(|p| parent(&p).is_dir()) {
                path
            } else {
                name_of(path)
            };
            let tmp = self
                .full(path)?
                .with_file_name(format!("{TMP_PREFIX}{sealed}"));
            if tmp.try_exists()? {
                fs::remove_file(&tmp)?;
            }
            fsutil::write_new(&tmp, &bytes)?;
            self.place_staged(&tmp, path, 1, Some(sealed))?;
        }
        Ok(())
    }

    fn finish_part(&self, job: &mut Job, part: Swap) -> Result<bool> {
        let original = job.paths.last().unwrap();
        let records = self.history.list(Some(original), usize::MAX)?;
        let mut record = records
            .into_iter()
            .filter(|r| r.id > job.last)
            .min_by_key(|r| r.id)
            .filter(|r| {
                r.kind == Kind::Write && r.parent == Some(part.base) && r.new == Some(part.sealed)
            });
        let committed = self.data.join("purging.json");
        let purging = committed.try_exists()?;
        if let Some(r) = &mut record {
            if r.state == State::Pending {
                if purging {
                    self.relocate_stage(r);
                } else {
                    match self.settle(r, true)? {
                        crate::recover::Outcome::Done => {}
                        crate::recover::Outcome::Drop => {
                            self.history.drop_record(r.id)?;
                            return Ok(false);
                        }
                        _ => return Ok(false),
                    }
                }
            }
        } else if !purging {
            return Ok(false);
        }
        if let Some(r) = &record
            && r.path != *original
            && r.path != job.paths[0]
        {
            // The stage is the only way to find the folder until this marker is durable.
            job.paths.insert(0, r.path.clone());
            self.save_seal(job, purging)?;
        }
        let path = &job.paths[0];
        self.keep_displaced_seal(path, part.sealed, job)?;
        if !purging {
            if let Some(full) = self.seal_path(path)? {
                sync_kept_dir(parent(&full))?;
            }
            fsutil::rename_synced(&self.data.join("sealing.json"), &committed, false)?;
        }
        if let Some(tmp) = record.and_then(|r| r.tmp)
            && self
                .recovery_hash(&tmp)?
                .is_some_and(|h| h == part.base || h == part.sealed)
        {
            fsutil::remove_synced(&self.full_any(&tmp)?)?;
        }
        Ok(true)
    }

    fn finish_seal(&self, job: &mut Job, commit: bool, replay: bool) -> Result<()> {
        if job.swap.is_some() && !self.finish_note(job, commit, replay)? {
            return Ok(());
        }
        let mut ids = job.ids.clone();
        if let Some(part) = job.part
            && !self.finish_part(job, part)?
        {
            return self.clear_marker();
        }
        if job.swap.is_none() {
            for path in job.paths.iter().filter(|p| vault::is_note(p)) {
                self.reindex(path)?;
            }
            self.drop_collab(&job.paths);
        }
        step()?;
        for path in job
            .paths
            .iter()
            .filter(|_| job.swap.is_some() || job.part.is_some())
        {
            // Before a second try, the file watch can record what came after the clear text.
            let next = self.history.list(Some(path), usize::MAX)?;
            let next = next.into_iter().filter(|r| r.id > job.last);
            if job.part.is_some() {
                ids.extend(next.filter(|r| job.refers_to_clear_text(r)).map(|r| r.id));
                continue;
            }
            let next = next.min_by_key(|r| r.id);
            ids.extend(
                next.filter(|r| r.kind != Kind::Move)
                    .filter(|r| r.parent.is_some_and(|h| job.hashes.contains(&h)))
                    .map(|r| r.id),
            );
        }
        self.history.delete_records(&ids)?;
        step()?;
        let mut keep = self
            .history
            .journal_hashes_for(|n| !job.paths.contains(&n.path))?;
        keep.extend(self.pending_base_hashes());
        for h in &job.hashes {
            if !self.needed(h, &keep)? {
                let freed = self.store.remove(h)?;
                self.history.add_store_bytes(-(freed as i64))?;
            }
        }
        step()?;
        self.store.scrub()?;
        step()?;
        self.index.scrub()?;
        step()?;
        self.history.scrub()?;
        step()?;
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
    /// For a lock, the current path comes first and the original path comes last.
    paths: Vec<String>,
    swap: Option<Swap>,
    part: Option<Swap>,
    /// The newest history record when the job began.
    last: i64,
    ids: Vec<i64>,
    hashes: Vec<Hash>,
}

impl Job {
    fn refers_to_clear_text(&self, r: &Record) -> bool {
        r.parent
            .iter()
            .chain(&r.new)
            .any(|h| self.hashes.contains(h))
    }
}

#[derive(Clone, Copy, serde::Serialize, serde::Deserialize)]
struct Swap {
    base: Hash,
    sealed: Hash,
}

#[cfg(test)]
thread_local! {pub(crate) static STOP: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };}

fn step() -> io::Result<()> {
    #[cfg(test)]
    crate::write_tests::step()?;
    #[cfg(test)]
    if STOP.get() > 0 {
        STOP.set(STOP.get() - 1);
        assert_ne!(STOP.get(), 0, "simulated crash");
    }
    Ok(())
}
