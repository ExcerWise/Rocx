use super::{
    DocumentId, DocumentLock, InspectedGeneration, MAX_META_JSON_BYTES, ORIGINAL_BACKUP_FILE,
    ORIGINAL_META_FILE, OoxmlPackage, OriginalBackupMeta, Path, PathBuf, PendingWrite,
    PreparedSnapshot, RecoverableDraft, RecoveryConfig, RecoveryError, RecoveryRestoreResult,
    RecoveryStore, RestoredOriginalBackup, RevisionId, SnapshotMeta, StageTempFile,
    VerifiedOriginalBackup, check_existing_lock_path, collect_doc_subdirs,
    compute_recovery_dir_bytes, current_epoch_secs, encode_original_meta_checked,
    encode_snapshot_meta_checked, encode_snapshot_meta_checked_from_meta, ensure_safe_dir, fs,
    generation_docx_name, generation_meta_name, generation_pair_size, lock_file_path,
    read_file_bounded, remove_generation_pair, remove_paths, scan_doc_dir, sha256_hex_str,
    sync_dir_best_effort, validate_existing_safe_dir, validate_format_id, validate_original_meta,
    validate_source_name, verify_committed_generation, verify_existing_regular_file,
    verify_staged_docx_file, verify_staged_raw_file,
};

impl RecoveryStore {
    /// Constructs a [`RecoveryStore`] rooted at `recovery_dir` after validating `config`.
    pub fn new(
        recovery_dir: impl Into<PathBuf>,
        config: RecoveryConfig,
    ) -> Result<Self, RecoveryError> {
        config.validate()?;
        let recovery_dir = recovery_dir.into();
        if recovery_dir.as_os_str().is_empty() {
            return Err(RecoveryError::InvalidConfig(
                "recovery_dir cannot be empty".to_owned(),
            ));
        }
        Ok(Self {
            recovery_dir,
            config,
        })
    }

    /// Constructs a [`RecoveryStore`] with [`RecoveryConfig::default()`].
    pub fn with_defaults(recovery_dir: impl Into<PathBuf>) -> Result<Self, RecoveryError> {
        Self::new(recovery_dir, RecoveryConfig::default())
    }

    /// Returns the recovery root directory path.
    #[must_use]
    pub fn recovery_dir(&self) -> &Path {
        &self.recovery_dir
    }

    /// Returns the validated [`RecoveryConfig`] governing this store.
    #[must_use]
    pub const fn config(&self) -> &RecoveryConfig {
        &self.config
    }

    /// Acquires the exclusive OS advisory lock (`<recovery_dir>/<doc_id>.lock`) for `doc_id`.
    pub fn lock_document(&self, doc_id: &DocumentId) -> Result<DocumentLock, RecoveryError> {
        DocumentLock::try_acquire(&self.recovery_dir, doc_id)
    }

    /// Acquires `doc_id`'s OS lock, atomically writes and verifies a snapshot generation,
    /// prunes excess older generations, and releases the temporary lock.
    pub fn write_snapshot(
        &self,
        doc_id: &DocumentId,
        revision: RevisionId,
        package: &OoxmlPackage,
        source_name: Option<&str>,
    ) -> Result<SnapshotMeta, RecoveryError> {
        let prepared = self.prepare_snapshot(package, source_name)?;
        let min_meta_bytes = encode_snapshot_meta_checked(
            1,
            revision,
            prepared.sha256_hex.clone(),
            source_name,
            prepared.bytes.len() as u64,
        )?;

        let lock_existed = if validate_existing_safe_dir(&self.recovery_dir)? {
            let _ = validate_existing_safe_dir(&self.doc_dir(doc_id))?;
            self.enforce_pre_write_profile_budget(
                doc_id,
                PendingWrite::Snapshot,
                &prepared.bytes,
                &min_meta_bytes,
            )?;
            check_existing_lock_path(&lock_file_path(&self.recovery_dir, doc_id))?
        } else {
            let estimated_total =
                (prepared.bytes.len() as u64).saturating_add(min_meta_bytes.len() as u64);
            let profile_cap = self.config.effective_profile_cap();
            if estimated_total > profile_cap {
                return Err(RecoveryError::LimitExceeded(format!(
                    "recovery profile storage {estimated_total} exceeds max_profile_bytes {profile_cap}"
                )));
            }
            false
        };

        let lock = self.lock_document(doc_id)?;
        let result =
            self.write_prepared_snapshot_with_lock(&lock, revision, &prepared, source_name);
        if result.is_err() && !lock_existed {
            lock.unlock_and_remove();
        }
        result
    }

    /// Atomically writes and verifies a new snapshot generation while the caller holds `lock`.
    pub fn write_snapshot_with_lock(
        &self,
        lock: &DocumentLock,
        revision: RevisionId,
        package: &OoxmlPackage,
        source_name: Option<&str>,
    ) -> Result<SnapshotMeta, RecoveryError> {
        let prepared = self.prepare_snapshot(package, source_name)?;
        self.write_prepared_snapshot_with_lock(lock, revision, &prepared, source_name)
    }

    pub(super) fn prepare_snapshot(
        &self,
        package: &OoxmlPackage,
        source_name: Option<&str>,
    ) -> Result<PreparedSnapshot, RecoveryError> {
        self.config.validate()?;
        validate_source_name(source_name)?;

        let bytes = package.to_bytes()?;
        let snap_cap = self.config.effective_snapshot_cap();
        if bytes.is_empty() || bytes.len() > snap_cap {
            return Err(RecoveryError::LimitExceeded(format!(
                "snapshot size {} exceeds configured limit {snap_cap}",
                bytes.len()
            )));
        }
        let sha256_hex: Box<str> = sha256_hex_str(&bytes).into_boxed_str();
        Ok(PreparedSnapshot {
            bytes,
            sha256_hex,
            snap_cap,
        })
    }

    pub(super) fn write_prepared_snapshot_with_lock(
        &self,
        lock: &DocumentLock,
        revision: RevisionId,
        prepared: &PreparedSnapshot,
        source_name: Option<&str>,
    ) -> Result<SnapshotMeta, RecoveryError> {
        let doc_id = lock.doc_id();
        ensure_safe_dir(&self.recovery_dir)?;

        let doc_dir = self.doc_dir(doc_id);
        let max_gen_existing = if validate_existing_safe_dir(&doc_dir)? {
            let inventory = scan_doc_dir(&doc_dir)?;
            remove_paths(&inventory.temp_files);
            inventory.max_generation
        } else {
            0
        };
        let next_gen = max_gen_existing.checked_add(1).ok_or_else(|| {
            RecoveryError::LimitExceeded(format!(
                "generation counter overflow for document `{doc_id}`"
            ))
        })?;
        let meta = SnapshotMeta {
            generation: next_gen,
            revision: revision.0,
            sha256_hex: prepared.sha256_hex.clone(),
            source_name: source_name.map(Box::<str>::from),
            timestamp_epoch_secs: current_epoch_secs(),
            byte_len: prepared.bytes.len() as u64,
        };
        let meta_bytes = encode_snapshot_meta_checked_from_meta(&meta)?;

        let _budget = crate::lock::lock_profile_budget(&self.recovery_dir)?;
        self.enforce_pre_write_profile_budget(
            doc_id,
            PendingWrite::Snapshot,
            &prepared.bytes,
            &meta_bytes,
        )?;

        ensure_safe_dir(&doc_dir)?;
        let staged_docx = StageTempFile::create_and_write(&doc_dir, "part", &prepared.bytes)?;
        verify_staged_docx_file(
            staged_docx.path(),
            &prepared.bytes,
            &meta.sha256_hex,
            prepared.snap_cap,
        )?;

        let dest_docx = doc_dir.join(generation_docx_name(next_gen));
        if fs::symlink_metadata(&dest_docx).is_ok() {
            return Err(RecoveryError::VerificationFailed(
                doc_id.as_str().to_owned(),
                format!("generation target {} already exists", dest_docx.display()),
            ));
        }
        staged_docx.persist(&dest_docx)?;

        let staged_meta = StageTempFile::create_and_write(&doc_dir, "meta.part", &meta_bytes)?;
        let dest_meta = doc_dir.join(generation_meta_name(next_gen));
        if fs::symlink_metadata(&dest_meta).is_ok() {
            return Err(RecoveryError::VerificationFailed(
                doc_id.as_str().to_owned(),
                format!("metadata target {} already exists", dest_meta.display()),
            ));
        }
        staged_meta.persist(&dest_meta)?;
        sync_dir_best_effort(&doc_dir);

        self.prune_doc_generations(doc_id, next_gen)?;
        Ok(meta)
    }

    /// Scans `recovery_dir` deterministically, skipping any document whose `.lock` is held by
    /// an active session, and returns validated newest-first metadata for recoverable drafts.
    pub fn scan_recoverable(&self) -> Result<Vec<RecoverableDraft>, RecoveryError> {
        if !validate_existing_safe_dir(&self.recovery_dir)? {
            return Ok(Vec::new());
        }

        let doc_ids = collect_doc_subdirs(&self.recovery_dir)?;
        let mut drafts = Vec::new();
        for doc_id in doc_ids {
            let lock = match self.lock_document(&doc_id) {
                Ok(lock) => lock,
                Err(RecoveryError::DocumentLocked(_)) => continue,
                Err(err) => return Err(err),
            };
            let result = self.inspect_doc_generations(lock.doc_id(), false);
            let has_original_backup = self
                .verify_original_backup_locked(&lock, false)
                .is_ok_and(|o| o.is_some());
            drop(lock);

            match result {
                Ok(Some(inspected)) => {
                    drafts.push(RecoverableDraft {
                        doc_id,
                        meta: inspected.meta,
                        generation_count: inspected.generation_count,
                        has_original_backup,
                        warnings: inspected.warnings,
                    });
                }
                Ok(None) | Err(RecoveryError::DraftNotFound(_)) => {}
                Err(err) => return Err(err),
            }
        }
        Ok(drafts)
    }

    /// Acquires `doc_id`'s lock and writes the untouched original document copy (`original.bak` +
    /// `original.meta.json`), releasing the temporary lock if none was previously held.
    pub fn write_original_backup(
        &self,
        doc_id: &DocumentId,
        bytes: &[u8],
        format_id: &str,
        source_name: Option<&str>,
    ) -> Result<OriginalBackupMeta, RecoveryError> {
        let lock_existed = check_existing_lock_path(&lock_file_path(&self.recovery_dir, doc_id))?;
        let lock = self.lock_document(doc_id)?;
        let result = self.write_original_backup_locked(&lock, bytes, format_id, source_name);
        if !lock_existed {
            lock.unlock_and_remove();
        }
        result
    }

    /// Atomically stages, fsyncs, verifies, and persists the untouched original document copy
    /// (`original.bak` and `original.meta.json`) while the caller holds `lock`.
    pub fn write_original_backup_locked(
        &self,
        lock: &DocumentLock,
        bytes: &[u8],
        format_id: &str,
        source_name: Option<&str>,
    ) -> Result<OriginalBackupMeta, RecoveryError> {
        self.config.validate()?;
        validate_source_name(source_name)?;
        validate_format_id(format_id)?;

        let snap_cap = self.config.effective_snapshot_cap();
        if bytes.len() > snap_cap {
            return Err(RecoveryError::LimitExceeded(format!(
                "original backup size {} exceeds configured limit {snap_cap}",
                bytes.len()
            )));
        }

        let meta = OriginalBackupMeta {
            format_id: Box::from(format_id),
            sha256_hex: sha256_hex_str(bytes).into_boxed_str(),
            byte_len: bytes.len() as u64,
            timestamp_epoch_secs: current_epoch_secs(),
            source_name: source_name.map(Box::<str>::from),
        };
        let meta_bytes = encode_original_meta_checked(&meta)?;

        let doc_id = lock.doc_id();
        ensure_safe_dir(&self.recovery_dir)?;
        let _budget = crate::lock::lock_profile_budget(&self.recovery_dir)?;
        self.enforce_pre_write_profile_budget(doc_id, PendingWrite::Original, bytes, &meta_bytes)?;

        let doc_dir = self.doc_dir(doc_id);
        ensure_safe_dir(&doc_dir)?;

        let staged_bak = StageTempFile::create_and_write(&doc_dir, "orig.part", bytes)?;
        verify_staged_raw_file(staged_bak.path(), bytes, &meta.sha256_hex, snap_cap)?;
        staged_bak.persist(&doc_dir.join(ORIGINAL_BACKUP_FILE))?;

        let staged_meta = StageTempFile::create_and_write(&doc_dir, "origmeta.part", &meta_bytes)?;
        staged_meta.persist(&doc_dir.join(ORIGINAL_META_FILE))?;
        sync_dir_best_effort(&doc_dir);

        Ok(meta)
    }

    /// Reads and verifies `original.bak` + `original.meta.json` for `doc_id`, returning `None`
    /// when no original backup exists.
    pub fn read_original_backup(
        &self,
        doc_id: &DocumentId,
    ) -> Result<Option<RestoredOriginalBackup>, RecoveryError> {
        if !validate_existing_safe_dir(&self.recovery_dir)? {
            return Ok(None);
        }
        let doc_dir = self.doc_dir(doc_id);
        if !validate_existing_safe_dir(&doc_dir)? {
            return Ok(None);
        }
        let lock_existed = check_existing_lock_path(&lock_file_path(&self.recovery_dir, doc_id))?;
        let lock = self.lock_document(doc_id)?;
        let res = self.verify_original_backup_locked(&lock, true);
        if !lock_existed {
            lock.unlock_and_remove();
        }
        match res? {
            Some(VerifiedOriginalBackup {
                meta,
                bytes: Some(bytes),
            }) => Ok(Some(RestoredOriginalBackup {
                doc_id: doc_id.clone(),
                bytes,
                meta,
            })),
            _ => Ok(None),
        }
    }

    /// Scans `recovery_dir` for unlocked orphaned original backups preserved during crashed edits.
    pub fn scan_original_backups(
        &self,
    ) -> Result<Vec<(DocumentId, OriginalBackupMeta)>, RecoveryError> {
        if !validate_existing_safe_dir(&self.recovery_dir)? {
            return Ok(Vec::new());
        }
        let doc_ids = collect_doc_subdirs(&self.recovery_dir)?;
        let mut backups = Vec::new();
        for doc_id in doc_ids {
            let lock = match self.lock_document(&doc_id) {
                Ok(lock) => lock,
                Err(RecoveryError::DocumentLocked(_)) => continue,
                Err(err) => return Err(err),
            };
            let found = self.verify_original_backup_locked(&lock, false);
            drop(lock);
            if let Ok(Some(verified)) = found {
                backups.push((doc_id, verified.meta));
            }
        }
        Ok(backups)
    }

    pub(crate) fn verify_original_backup_locked(
        &self,
        lock: &DocumentLock,
        read_bytes: bool,
    ) -> Result<Option<VerifiedOriginalBackup>, RecoveryError> {
        let doc_dir = self.doc_dir(lock.doc_id());
        if !validate_existing_safe_dir(&doc_dir)? {
            return Ok(None);
        }
        let bak_path = doc_dir.join(ORIGINAL_BACKUP_FILE);
        let meta_path = doc_dir.join(ORIGINAL_META_FILE);
        if fs::symlink_metadata(&bak_path).is_err() && fs::symlink_metadata(&meta_path).is_err() {
            return Ok(None);
        }
        let meta_fs = verify_existing_regular_file(&meta_path)?;
        if meta_fs.len() > MAX_META_JSON_BYTES as u64 {
            return Err(RecoveryError::LimitExceeded(format!(
                "original backup metadata size {} exceeds {MAX_META_JSON_BYTES}",
                meta_fs.len()
            )));
        }
        let meta_bytes = read_file_bounded(&meta_path, MAX_META_JSON_BYTES)?;
        let meta: OriginalBackupMeta = serde_json::from_slice(&meta_bytes)?;
        validate_original_meta(&meta, self.config.effective_snapshot_cap())?;

        let bak_fs = verify_existing_regular_file(&bak_path)?;
        let snap_cap = self.config.effective_snapshot_cap();
        if bak_fs.len() > snap_cap as u64 || bak_fs.len() != meta.byte_len {
            return Err(RecoveryError::VerificationFailed(
                lock.doc_id().as_str().to_owned(),
                "original backup byte length mismatch".to_owned(),
            ));
        }
        let raw_bytes = read_file_bounded(&bak_path, snap_cap)?;
        if raw_bytes.len() as u64 != meta.byte_len
            || !sha256_hex_str(&raw_bytes).eq_ignore_ascii_case(&meta.sha256_hex)
        {
            return Err(RecoveryError::VerificationFailed(
                lock.doc_id().as_str().to_owned(),
                "original backup SHA-256 mismatch".to_owned(),
            ));
        }
        Ok(Some(VerifiedOriginalBackup {
            meta,
            bytes: read_bytes.then_some(raw_bytes),
        }))
    }

    /// Acquires `doc_id`'s OS lock and restores the newest verified committed generation,
    /// automatically falling back to older verified generations with warning notices if newer
    /// generations fail metadata, checksum, size, or OOXML verification.
    pub fn restore_draft(
        &self,
        doc_id: &DocumentId,
    ) -> Result<RecoveryRestoreResult, RecoveryError> {
        if !validate_existing_safe_dir(&self.recovery_dir)? {
            return Err(RecoveryError::DraftNotFound(doc_id.as_str().to_owned()));
        }
        let doc_dir_exists = validate_existing_safe_dir(&self.doc_dir(doc_id))?;
        let lock_existed = check_existing_lock_path(&lock_file_path(&self.recovery_dir, doc_id))?;
        if !doc_dir_exists && !lock_existed {
            return Err(RecoveryError::DraftNotFound(doc_id.as_str().to_owned()));
        }

        let lock = self.lock_document(doc_id)?;
        let inspected = self.inspect_doc_generations(lock.doc_id(), true);
        if !lock_existed {
            lock.unlock_and_remove();
        } else {
            drop(lock);
        }

        let Some(inspected) = inspected? else {
            return Err(RecoveryError::DraftNotFound(doc_id.as_str().to_owned()));
        };
        let Some(package) = inspected.package else {
            return Err(RecoveryError::DraftNotFound(doc_id.as_str().to_owned()));
        };

        Ok(RecoveryRestoreResult {
            doc_id: doc_id.clone(),
            package,
            meta: inspected.meta,
            warnings: inspected.warnings,
        })
    }

    /// Ensures no sibling holds `doc_id`'s lock, removes `<recovery_dir>/<doc_id>/`, and
    /// unlocks + deletes `<recovery_dir>/<doc_id>.lock`.
    pub fn discard_document(&self, doc_id: &DocumentId) -> Result<(), RecoveryError> {
        if !validate_existing_safe_dir(&self.recovery_dir)? {
            return Ok(());
        }
        let doc_dir_exists = validate_existing_safe_dir(&self.doc_dir(doc_id))?;
        let lock_existed = check_existing_lock_path(&lock_file_path(&self.recovery_dir, doc_id))?;
        if !doc_dir_exists && !lock_existed {
            return Ok(());
        }

        let lock = self.lock_document(doc_id)?;
        let clear_res = self.clear_snapshot_dir_locked(&lock);
        if clear_res.is_ok() || !lock_existed {
            lock.unlock_and_remove();
        }
        clear_res
    }

    pub(crate) fn clear_snapshot_dir_locked(
        &self,
        lock: &DocumentLock,
    ) -> Result<(), RecoveryError> {
        let doc_dir = self.doc_dir(lock.doc_id());
        if validate_existing_safe_dir(&doc_dir)? {
            fs::remove_dir_all(&doc_dir)?;
            sync_dir_best_effort(&self.recovery_dir);
        }
        Ok(())
    }

    pub(super) fn doc_dir(&self, doc_id: &DocumentId) -> PathBuf {
        self.recovery_dir.join(doc_id.as_str())
    }

    pub(super) fn enforce_pre_write_profile_budget(
        &self,
        doc_id: &DocumentId,
        pending: PendingWrite,
        bytes: &[u8],
        meta_bytes: &[u8],
    ) -> Result<(), RecoveryError> {
        let profile_cap = self.config.effective_profile_cap();
        let new_entry_bytes = (bytes.len() as u64).saturating_add(meta_bytes.len() as u64);
        let other_bytes = compute_recovery_dir_bytes(&self.recovery_dir, Some((doc_id, pending)))?;
        let minimum_total = other_bytes.saturating_add(new_entry_bytes);
        if minimum_total > profile_cap {
            return Err(RecoveryError::LimitExceeded(format!(
                "recovery profile storage {minimum_total} exceeds max_profile_bytes {profile_cap}"
            )));
        }
        Ok(())
    }

    pub(super) fn prune_doc_generations(
        &self,
        doc_id: &DocumentId,
        newest_gen: u64,
    ) -> Result<(), RecoveryError> {
        let doc_dir = self.doc_dir(doc_id);
        let inventory = scan_doc_dir(&doc_dir)?;
        remove_paths(&inventory.temp_files);

        let max_gens = self.config.effective_max_generations();
        let mut committed_desc = Vec::new();
        for (&gen_num, slot) in inventory.generations.iter().rev() {
            if slot.docx_path.is_some() && slot.meta_path.is_some() {
                committed_desc.push(gen_num);
            } else if gen_num < newest_gen {
                remove_generation_pair(slot)?;
            }
        }

        for &old_gen in committed_desc.iter().skip(max_gens) {
            remove_generation_pair(&inventory.generations[&old_gen])?;
        }

        let profile_cap = self.config.effective_profile_cap();
        let kept_tail: Vec<u64> = committed_desc.into_iter().take(max_gens).collect();
        if kept_tail.len() > 1 {
            let mut total_now = compute_recovery_dir_bytes(&self.recovery_dir, None)?;
            for &old_gen in kept_tail.iter().rev() {
                if total_now <= profile_cap || old_gen == newest_gen {
                    break;
                }
                let freed = generation_pair_size(&inventory.generations, old_gen);
                remove_generation_pair(&inventory.generations[&old_gen])?;
                total_now = total_now.saturating_sub(freed);
            }
        }

        Ok(())
    }

    pub(super) fn inspect_doc_generations(
        &self,
        doc_id: &DocumentId,
        decode_package: bool,
    ) -> Result<Option<InspectedGeneration>, RecoveryError> {
        let doc_dir = self.doc_dir(doc_id);
        // Windows may report access denied while a directory found by the
        // earlier enumeration is being removed. Retry before validating it.
        let Some(meta) =
            super::scan_doc_dir::retry_on_transient_delete(|| std::fs::symlink_metadata(&doc_dir))?
        else {
            return Ok(None);
        };
        crate::lock::validate_real_dir(&doc_dir, &meta)?;

        let inventory = scan_doc_dir(&doc_dir)?;
        let committed_count = inventory
            .generations
            .values()
            .filter(|slot| slot.docx_path.is_some() && slot.meta_path.is_some())
            .count();

        let snap_cap = self.config.effective_snapshot_cap();
        let mut warnings = Vec::new();
        let mut last_error: Option<String> = None;

        for (&gen_num, slot) in inventory.generations.iter().rev() {
            let (Some(docx_path), Some(meta_path)) = (&slot.docx_path, &slot.meta_path) else {
                warnings.push(format!(
                    "generation {gen_num} for `{doc_id}` is incomplete; skipping"
                ));
                continue;
            };

            match verify_committed_generation(
                gen_num,
                docx_path,
                meta_path,
                snap_cap,
                decode_package,
            ) {
                Ok((meta, pkg)) => {
                    return Ok(Some(InspectedGeneration {
                        meta,
                        package: pkg,
                        generation_count: committed_count,
                        warnings,
                    }));
                }
                Err(reason) => {
                    warnings.push(format!(
                        "generation {gen_num} for `{doc_id}` failed verification ({reason}); trying older generation"
                    ));
                    last_error = Some(reason);
                }
            }
        }

        if let Some(reason) = last_error
            && decode_package
        {
            return Err(RecoveryError::VerificationFailed(
                doc_id.as_str().to_owned(),
                reason,
            ));
        }
        Ok(None)
    }
}
