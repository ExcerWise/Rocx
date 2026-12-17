use super::{
    BLOBS_DIR_NAME, BTreeMap, BTreeSet, LockedQuotaPlan, OoxmlPackage, OtherDocState, Path,
    PathBuf, PreparedOtherEviction, RecordOutcome, RestoreResult, SnapshotInput, VersionDocKey,
    VersionEntry, VersionKind, VersionLock, VersionManifest, VersionStore, VersionStoreConfig,
    VersioningError, check_lock_exists, collect_eviction_candidates, collect_other_doc_keys,
    commit_eviction_manifests, delete_entry_locked, find_newest_entry, gc_unreferenced_blobs,
    generate_version_id, inspect_blob_file, load_manifest_if_present, parse_and_validate_package,
    prepare_eviction_manifest, prevalidate_manifest_budget, prevalidate_target_doc_paths,
    prune_per_doc_unpinned, read_file_bounded, release_lock_preserving_existence,
    release_prepared_evictions, rollback_eviction_manifests, sha256_hex, simulate_quota_evictions,
    sort_entries_newest_first, sum_candidate_and_other_bytes, sum_dir_blob_files,
    unique_blob_bytes, update_entry_locked, validate_config, validate_existing_safe_dir,
    validate_snapshot_input, validate_version_id, validate_version_label,
    verify_locked_quota_total, write_blob_if_needed, write_manifest,
};

impl VersionStore {
    /// Validates `config` and constructs a [`VersionStore`].
    pub fn new(config: VersionStoreConfig) -> Result<Self, VersioningError> {
        validate_config(&config)?;
        Ok(Self { config })
    }

    /// Returns the validated [`VersionStoreConfig`] governing this store.
    #[must_use]
    pub const fn config(&self) -> &VersionStoreConfig {
        &self.config
    }

    /// Validates `.docx` bytes, deduplicates against the newest entry, writes the blob,
    /// enforces quotas, and garbage-collects orphaned blobs.
    pub fn record_auto_save(
        &self,
        input: &SnapshotInput<'_>,
    ) -> Result<RecordOutcome, VersioningError> {
        self.record_snapshot_with_kind(input, VersionKind::AutoSave, true)
    }

    /// Saves a pinned [`VersionKind::Named`] milestone with a validated non-empty label
    /// protected from automatic FIFO pruning.
    pub fn save_named_version(
        &self,
        input: &SnapshotInput<'_>,
    ) -> Result<RecordOutcome, VersioningError> {
        self.record_snapshot_with_kind(input, VersionKind::Named, false)
    }

    /// Lists recorded version entries for `doc_key` in newest-first deterministic order.
    pub fn list_versions(
        &self,
        doc_key: &VersionDocKey,
    ) -> Result<Vec<VersionEntry>, VersioningError> {
        let Some((lock, lock_existed)) = self.acquire_existing_doc_lock(doc_key)? else {
            return Ok(Vec::new());
        };
        let doc_dir = self.doc_dir(doc_key);
        let result = load_manifest_if_present(&doc_dir, doc_key);
        release_lock_preserving_existence(lock, lock_existed);
        let Some(manifest) = result? else {
            return Ok(Vec::new());
        };
        Ok(sort_entries_newest_first(manifest.entries))
    }

    /// Loads and verifies the `.docx` bytes for `version_id` under `doc_key`, checking
    /// regular-file safety, size caps, and SHA-256 digest.
    pub fn load_version_bytes(
        &self,
        doc_key: &VersionDocKey,
        version_id: &str,
    ) -> Result<Vec<u8>, VersioningError> {
        validate_version_id(version_id)?;
        let Some((lock, lock_existed)) = self.acquire_existing_doc_lock(doc_key)? else {
            return Err(VersioningError::VersionNotFound(version_id.to_owned()));
        };
        let doc_dir = self.doc_dir(doc_key);
        let result = self
            .load_entry_and_bytes_locked(doc_key, &doc_dir, version_id)
            .map(|(_manifest, bytes)| bytes);
        release_lock_preserving_existence(lock, lock_existed);
        result
    }

    /// Loads, verifies, and parses the canonical [`OoxmlPackage`] for `version_id` under `doc_key`.
    pub fn load_version_package(
        &self,
        doc_key: &VersionDocKey,
        version_id: &str,
    ) -> Result<OoxmlPackage, VersioningError> {
        let bytes = self.load_version_bytes(doc_key, version_id)?;
        parse_and_validate_package(&bytes, &self.config.resource_limits)
    }

    /// Updates the validated human-readable label for `version_id` under `doc_key`.
    pub fn rename_version(
        &self,
        doc_key: &VersionDocKey,
        version_id: &str,
        new_label: &str,
    ) -> Result<VersionEntry, VersioningError> {
        validate_version_id(version_id)?;
        validate_version_label(new_label)?;
        self.update_entry_in_manifest(doc_key, version_id, |entry| {
            entry.label = Some(Box::<str>::from(new_label));
        })
    }

    /// Sets or clears the `pinned` protection flag for `version_id` under `doc_key`.
    pub fn set_pinned(
        &self,
        doc_key: &VersionDocKey,
        version_id: &str,
        pinned: bool,
    ) -> Result<VersionEntry, VersioningError> {
        validate_version_id(version_id)?;
        self.update_entry_in_manifest(doc_key, version_id, |entry| {
            entry.pinned = pinned;
        })
    }

    /// Deletes `version_id` from `doc_key`'s manifest and garbage-collects its blob if no
    /// remaining entry references that SHA-256.
    pub fn delete_version(
        &self,
        doc_key: &VersionDocKey,
        version_id: &str,
    ) -> Result<(), VersioningError> {
        validate_version_id(version_id)?;
        let Some((lock, lock_existed)) = self.acquire_existing_doc_lock(doc_key)? else {
            return Err(VersioningError::VersionNotFound(version_id.to_owned()));
        };
        let doc_dir = self.doc_dir(doc_key);
        let result = delete_entry_locked(&doc_dir, doc_key, version_id);
        release_lock_preserving_existence(lock, lock_existed);
        result
    }

    /// Performs a read-only verified load and OOXML parse for `version_id` without writing any
    /// safety snapshot or manifest changes.
    pub fn restore_as_copy(
        &self,
        doc_key: &VersionDocKey,
        version_id: &str,
    ) -> Result<RestoreResult, VersioningError> {
        let restored_bytes = self.load_version_bytes(doc_key, version_id)?;
        let restored_package =
            parse_and_validate_package(&restored_bytes, &self.config.resource_limits)?;
        Ok(RestoreResult {
            restored_bytes,
            restored_package,
            safety_snapshot: None,
        })
    }

    /// Verifies `version_id` and `current_input`, records a reversible
    /// [`VersionKind::PreRestore`] safety snapshot of `current_input`, and returns the restored package.
    pub fn restore_into_current(
        &self,
        doc_key: &VersionDocKey,
        version_id: &str,
        current_input: &SnapshotInput<'_>,
    ) -> Result<RestoreResult, VersioningError> {
        validate_version_id(version_id)?;
        if current_input.doc_key != doc_key {
            return Err(VersioningError::InvalidDocKey(
                current_input.doc_key.as_str().to_owned(),
            ));
        }
        validate_snapshot_input(current_input, &self.config, false)?;

        let Some((lock, lock_existed)) = self.acquire_existing_doc_lock(doc_key)? else {
            return Err(VersioningError::VersionNotFound(version_id.to_owned()));
        };
        let doc_dir = self.doc_dir(doc_key);
        let result = self.restore_into_current_locked(doc_key, &doc_dir, version_id, current_input);
        release_lock_preserving_existence(lock, lock_existed);
        result
    }

    pub(super) fn doc_dir(&self, doc_key: &VersionDocKey) -> PathBuf {
        self.config.versions_root.join(doc_key.as_str())
    }

    pub(super) fn acquire_existing_doc_lock(
        &self,
        doc_key: &VersionDocKey,
    ) -> Result<Option<(VersionLock, bool)>, VersioningError> {
        if !validate_existing_safe_dir(&self.config.versions_root)? {
            return Ok(None);
        }
        let doc_dir = self.doc_dir(doc_key);
        let doc_dir_exists = validate_existing_safe_dir(&doc_dir)?;
        let lock_existed = check_lock_exists(&self.config.versions_root, doc_key)?;
        if !doc_dir_exists && !lock_existed {
            return Ok(None);
        }
        let lock = VersionLock::try_acquire(&self.config.versions_root, doc_key)?;
        Ok(Some((lock, lock_existed)))
    }

    pub(super) fn record_snapshot_with_kind(
        &self,
        input: &SnapshotInput<'_>,
        kind: VersionKind,
        allow_dedup: bool,
    ) -> Result<RecordOutcome, VersioningError> {
        validate_config(&self.config)?;
        let require_label = kind == VersionKind::Named;
        validate_snapshot_input(input, &self.config, require_label)?;

        let root_existed = validate_existing_safe_dir(&self.config.versions_root)?;
        let lock_existed = if root_existed {
            check_lock_exists(&self.config.versions_root, input.doc_key)?
        } else {
            false
        };

        let lock = VersionLock::try_acquire(&self.config.versions_root, input.doc_key)?;
        let doc_dir = self.doc_dir(input.doc_key);
        let result = self.commit_snapshot_locked(&doc_dir, input, kind, allow_dedup);
        if result.is_err() && !lock_existed {
            lock.unlock_and_remove();
        }
        result
    }

    pub(super) fn commit_snapshot_locked(
        &self,
        doc_dir: &Path,
        input: &SnapshotInput<'_>,
        kind: VersionKind,
        allow_dedup: bool,
    ) -> Result<RecordOutcome, VersioningError> {
        let mut manifest = match load_manifest_if_present(doc_dir, input.doc_key)? {
            Some(existing) => existing,
            None => VersionManifest::new(
                input.doc_key.clone(),
                input.source_display_name.map(str::to_owned),
            ),
        };
        if let Some(display_name) = input.source_display_name {
            manifest.source_display_name = Some(display_name.to_owned());
        }

        let sha_hex = sha256_hex(input.docx_bytes);
        if allow_dedup
            && let Some(newest) = find_newest_entry(&manifest)
            && newest.sha256_hex() == sha_hex
        {
            if newest.byte_len != input.docx_bytes.len() as u64 {
                return Err(VersioningError::CorruptBlob(
                    "duplicate snapshot length disagrees with manifest".to_owned(),
                ));
            }
            prevalidate_target_doc_paths(doc_dir, &sha_hex)?;
            write_blob_if_needed(doc_dir, &sha_hex, input.docx_bytes)?;
            return Ok(RecordOutcome {
                entry: newest.clone(),
                deduplicated: true,
                pruned_versions: 0,
            });
        }

        let version_id = generate_version_id(&manifest.entries)?;
        let entry = VersionEntry {
            version_id,
            sha256_hex: sha_hex.into_boxed_str(),
            byte_len: input.docx_bytes.len() as u64,
            kind,
            pinned: kind == VersionKind::Named,
            label: input.label.map(Box::<str>::from),
            author: Box::<str>::from(input.author),
            created_epoch_secs: input.created_epoch_secs,
        };

        let pruned_versions =
            self.commit_new_entry_locked(&mut manifest, doc_dir, entry.clone(), input.docx_bytes)?;
        Ok(RecordOutcome {
            entry,
            deduplicated: false,
            pruned_versions,
        })
    }

    pub(super) fn commit_new_entry_locked(
        &self,
        manifest: &mut VersionManifest,
        doc_dir: &Path,
        entry: VersionEntry,
        docx_bytes: &[u8],
    ) -> Result<usize, VersioningError> {
        let prior_target = load_manifest_if_present(doc_dir, &manifest.doc_key)?;
        let mut candidate = manifest.clone();
        let protected_id = entry.version_id().to_owned();
        let blob_sha = entry.sha256_hex().to_owned();
        candidate.entries.push(entry);

        prevalidate_target_doc_paths(doc_dir, &blob_sha)?;

        let per_doc_pruned = prune_per_doc_unpinned(
            &mut candidate,
            self.config.max_versions_per_doc,
            &protected_id,
        );
        prevalidate_manifest_budget(&candidate)?;
        let quota_plan = self.plan_and_lock_profile_quota(&mut candidate, &protected_id)?;
        let total_pruned = per_doc_pruned.saturating_add(quota_plan.pruned);

        self.execute_atomic_quota_commit(
            doc_dir,
            &blob_sha,
            docx_bytes,
            prior_target.as_ref(),
            &candidate,
            quota_plan.prepared_evictions,
        )?;
        *manifest = candidate;
        Ok(total_pruned)
    }

    pub(super) fn plan_and_lock_profile_quota(
        &self,
        candidate_manifest: &mut VersionManifest,
        protected_version_id: &str,
    ) -> Result<LockedQuotaPlan, VersioningError> {
        let other_keys =
            collect_other_doc_keys(&self.config.versions_root, &candidate_manifest.doc_key)?;
        let mut other_states = self.inspect_other_docs(&other_keys)?;
        let initial_total_bytes = sum_candidate_and_other_bytes(candidate_manifest, &other_states);
        if initial_total_bytes <= self.config.max_total_bytes {
            return Ok(LockedQuotaPlan {
                pruned: 0,
                prepared_evictions: Vec::new(),
            });
        }

        let candidates =
            collect_eviction_candidates(candidate_manifest, protected_version_id, &other_states);
        let plan = simulate_quota_evictions(
            candidate_manifest,
            &candidates,
            &mut other_states,
            initial_total_bytes,
            self.config.max_total_bytes,
        )?;
        if plan.evicted_by_doc.is_empty() {
            return Ok(LockedQuotaPlan {
                pruned: plan.target_pruned,
                prepared_evictions: Vec::new(),
            });
        }

        let prepared_evictions = self.lock_and_prepare_evictions(&plan.evicted_by_doc)?;
        if let Err(err) = verify_locked_quota_total(
            candidate_manifest,
            &other_states,
            &prepared_evictions,
            self.config.max_total_bytes,
        ) {
            release_prepared_evictions(prepared_evictions);
            return Err(err);
        }
        let other_pruned: usize = prepared_evictions.iter().map(|i| i.actually_pruned).sum();
        Ok(LockedQuotaPlan {
            pruned: plan.target_pruned.saturating_add(other_pruned),
            prepared_evictions,
        })
    }

    pub(super) fn inspect_other_docs(
        &self,
        other_keys: &BTreeSet<VersionDocKey>,
    ) -> Result<BTreeMap<VersionDocKey, OtherDocState>, VersioningError> {
        let mut states = BTreeMap::new();
        for other_key in other_keys {
            let state = self.inspect_single_other_doc(other_key)?;
            states.insert(other_key.clone(), state);
        }
        Ok(states)
    }

    pub(super) fn inspect_single_other_doc(
        &self,
        other_key: &VersionDocKey,
    ) -> Result<OtherDocState, VersioningError> {
        let doc_dir = self.doc_dir(other_key);
        let lock_existed = check_lock_exists(&self.config.versions_root, other_key)?;
        match VersionLock::try_acquire(&self.config.versions_root, other_key) {
            Ok(lock) => {
                let res = match load_manifest_if_present(&doc_dir, other_key) {
                    Ok(Some(manifest)) => Ok(OtherDocState {
                        fixed_bytes: unique_blob_bytes(&manifest),
                        manifest: Some(manifest),
                        locked: false,
                    }),
                    Ok(None) => Ok(OtherDocState {
                        fixed_bytes: sum_dir_blob_files(&doc_dir)?,
                        manifest: None,
                        locked: false,
                    }),
                    Err(VersioningError::CorruptManifest(_)) => Ok(OtherDocState {
                        fixed_bytes: sum_dir_blob_files(&doc_dir)?,
                        manifest: None,
                        locked: true,
                    }),
                    Err(err) => Err(err),
                };
                release_lock_preserving_existence(lock, lock_existed);
                res
            }
            Err(VersioningError::LockHeld(_)) => {
                let fixed_bytes = match load_manifest_if_present(&doc_dir, other_key) {
                    Ok(Some(manifest)) => unique_blob_bytes(&manifest),
                    Ok(None) | Err(VersioningError::CorruptManifest(_)) => {
                        sum_dir_blob_files(&doc_dir)?
                    }
                    Err(err) => return Err(err),
                };
                Ok(OtherDocState {
                    manifest: None,
                    fixed_bytes,
                    locked: true,
                })
            }
            Err(err) => Err(err),
        }
    }

    pub(super) fn lock_and_prepare_evictions(
        &self,
        evicted_by_doc: &BTreeMap<VersionDocKey, BTreeSet<Box<str>>>,
    ) -> Result<Vec<PreparedOtherEviction>, VersioningError> {
        let mut prepared = Vec::with_capacity(evicted_by_doc.len());
        for (other_key, removed_ids) in evicted_by_doc {
            if removed_ids.is_empty() {
                continue;
            }
            match self.prepare_single_other_eviction(other_key, removed_ids) {
                Ok(item) => prepared.push(item),
                Err(err) => {
                    release_prepared_evictions(prepared);
                    return Err(err);
                }
            }
        }
        Ok(prepared)
    }

    pub(super) fn prepare_single_other_eviction(
        &self,
        other_key: &VersionDocKey,
        removed_ids: &BTreeSet<Box<str>>,
    ) -> Result<PreparedOtherEviction, VersioningError> {
        let lock_existed = check_lock_exists(&self.config.versions_root, other_key)?;
        let lock = VersionLock::try_acquire(&self.config.versions_root, other_key)?;
        let other_dir = self.doc_dir(other_key);
        let prep_res = prepare_eviction_manifest(&other_dir, other_key, removed_ids);
        match prep_res {
            Ok((prior_manifest, updated_manifest, actually_pruned, changed)) => {
                Ok(PreparedOtherEviction {
                    doc_key: other_key.clone(),
                    doc_dir: other_dir,
                    lock,
                    lock_existed,
                    prior_manifest,
                    updated_manifest,
                    actually_pruned,
                    changed,
                })
            }
            Err(err) => {
                release_lock_preserving_existence(lock, lock_existed);
                Err(err)
            }
        }
    }

    pub(super) fn execute_atomic_quota_commit(
        &self,
        doc_dir: &Path,
        blob_sha: &str,
        docx_bytes: &[u8],
        prior_target: Option<&VersionManifest>,
        candidate_manifest: &VersionManifest,
        prepared_evictions: Vec<PreparedOtherEviction>,
    ) -> Result<(), VersioningError> {
        let rollback_target = prior_target
            .cloned()
            .unwrap_or_else(|| VersionManifest::new(candidate_manifest.doc_key.clone(), None));
        if let Err(err) = write_blob_if_needed(doc_dir, blob_sha, docx_bytes) {
            release_prepared_evictions(prepared_evictions);
            return Err(err);
        }

        let committed_indices = match commit_eviction_manifests(&prepared_evictions) {
            Ok(indices) => indices,
            Err((failed_indices, err)) => {
                rollback_eviction_manifests(&prepared_evictions, &failed_indices);
                gc_unreferenced_blobs(doc_dir, &rollback_target);
                release_prepared_evictions(prepared_evictions);
                return Err(err);
            }
        };

        if let Err(err) = write_manifest(doc_dir, candidate_manifest) {
            rollback_eviction_manifests(&prepared_evictions, &committed_indices);
            gc_unreferenced_blobs(doc_dir, &rollback_target);
            release_prepared_evictions(prepared_evictions);
            return Err(err);
        }

        gc_unreferenced_blobs(doc_dir, candidate_manifest);
        for item in &prepared_evictions {
            if item.changed {
                gc_unreferenced_blobs(&item.doc_dir, &item.updated_manifest);
            }
        }
        release_prepared_evictions(prepared_evictions);
        Ok(())
    }

    pub(super) fn update_entry_in_manifest<F>(
        &self,
        doc_key: &VersionDocKey,
        version_id: &str,
        mutate: F,
    ) -> Result<VersionEntry, VersioningError>
    where
        F: FnOnce(&mut VersionEntry),
    {
        let Some((lock, lock_existed)) = self.acquire_existing_doc_lock(doc_key)? else {
            return Err(VersioningError::VersionNotFound(version_id.to_owned()));
        };
        let doc_dir = self.doc_dir(doc_key);
        let result = update_entry_locked(&doc_dir, doc_key, version_id, mutate);
        release_lock_preserving_existence(lock, lock_existed);
        result
    }

    pub(super) fn load_entry_and_bytes_locked(
        &self,
        doc_key: &VersionDocKey,
        doc_dir: &Path,
        version_id: &str,
    ) -> Result<(VersionManifest, Vec<u8>), VersioningError> {
        let Some(manifest) = load_manifest_if_present(doc_dir, doc_key)? else {
            return Err(VersioningError::VersionNotFound(version_id.to_owned()));
        };
        let entry = manifest
            .entries
            .iter()
            .find(|entry| entry.version_id() == version_id)
            .ok_or_else(|| VersioningError::VersionNotFound(version_id.to_owned()))?;
        let bytes = self.load_and_verify_blob(doc_dir, entry)?;
        Ok((manifest, bytes))
    }

    pub(super) fn load_and_verify_blob(
        &self,
        doc_dir: &Path,
        entry: &VersionEntry,
    ) -> Result<Vec<u8>, VersioningError> {
        if entry.byte_len == 0 {
            return Err(VersioningError::CorruptBlob(format!(
                "version `{}` has zero-byte manifest entry",
                entry.version_id()
            )));
        }
        if entry.byte_len > self.config.max_blob_bytes {
            return Err(VersioningError::ResourceLimitExceeded(format!(
                "version `{}` byte_len {} exceeds max_blob_bytes {}",
                entry.version_id(),
                entry.byte_len,
                self.config.max_blob_bytes
            )));
        }
        let blobs_dir = doc_dir.join(BLOBS_DIR_NAME);
        if !validate_existing_safe_dir(&blobs_dir)? {
            return Err(VersioningError::CorruptBlob(format!(
                "missing blobs directory for version `{}`",
                entry.version_id()
            )));
        }
        let blob_name = format!("{}.docx", entry.sha256_hex());
        let blob_path = blobs_dir.join(&blob_name);
        let meta = inspect_blob_file(&blob_path, entry, self.config.max_blob_bytes)?;

        let cap = usize::try_from(self.config.max_blob_bytes).unwrap_or(usize::MAX);
        let bytes = read_file_bounded(&blob_path, cap)?;
        if bytes.len() as u64 != entry.byte_len || meta.len() != entry.byte_len {
            return Err(VersioningError::CorruptBlob(format!(
                "version `{}` blob length mismatch",
                entry.version_id()
            )));
        }
        if sha256_hex(&bytes) != entry.sha256_hex() {
            return Err(VersioningError::CorruptBlob(format!(
                "version `{}` SHA-256 digest mismatch",
                entry.version_id()
            )));
        }
        Ok(bytes)
    }

    pub(super) fn restore_into_current_locked(
        &self,
        doc_key: &VersionDocKey,
        doc_dir: &Path,
        version_id: &str,
        current_input: &SnapshotInput<'_>,
    ) -> Result<RestoreResult, VersioningError> {
        let (mut manifest, restored_bytes) =
            self.load_entry_and_bytes_locked(doc_key, doc_dir, version_id)?;
        let restored_package =
            parse_and_validate_package(&restored_bytes, &self.config.resource_limits)?;

        if let Some(display_name) = current_input.source_display_name {
            manifest.source_display_name = Some(display_name.to_owned());
        }
        let safety_id = generate_version_id(&manifest.entries)?;
        let safety_entry = VersionEntry {
            version_id: safety_id,
            sha256_hex: sha256_hex(current_input.docx_bytes).into_boxed_str(),
            byte_len: current_input.docx_bytes.len() as u64,
            kind: VersionKind::PreRestore,
            pinned: false,
            label: current_input.label.map(Box::<str>::from),
            author: Box::<str>::from(current_input.author),
            created_epoch_secs: current_input.created_epoch_secs,
        };
        self.commit_new_entry_locked(
            &mut manifest,
            doc_dir,
            safety_entry.clone(),
            current_input.docx_bytes,
        )?;

        Ok(RestoreResult {
            restored_bytes,
            restored_package,
            safety_snapshot: Some(safety_entry),
        })
    }
}
