//! Content-addressed version history lifecycle, quota enforcement, and reversible restore store.

use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use rocx_contracts::ResourceLimits;
use rocx_store::{OoxmlPackage, validate_package_invariants};

use crate::error::VersioningError;
use crate::limits::{
    MAX_MANIFEST_BYTES, MAX_TOTAL_VERSIONS_BYTES, MAX_VERSION_BLOB_BYTES, MAX_VERSION_DOC_KEYS,
    MAX_VERSIONS_PER_DOC,
};
use crate::lock::{
    VersionDocKey, VersionLock, ensure_safe_dir, is_valid_lower_sha256_hex, lock_file_path,
    reject_symlink_or_non_file_if_present, sync_dir_best_effort, validate_existing_safe_dir,
};
use crate::manifest::{
    MANIFEST_FILE_NAME, VersionEntry, VersionKind, VersionManifest, atomic_write_verified,
    read_file_bounded, read_manifest, sha256_hex, validate_author, validate_source_display_name,
    validate_version_id, validate_version_label, verify_regular_file_digest, write_manifest,
};

const BLOBS_DIR_NAME: &str = "blobs";
const VERSION_ID_RAND_BYTES: usize = 4;
const MAX_VERSION_ID_RETRIES: usize = 8;
const MAX_ROOT_SCAN_ENTRIES: usize = MAX_VERSION_DOC_KEYS * 4 + 64;

/// Configuration governing [`VersionStore`] storage location, blob caps, and retention quotas.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VersionStoreConfig {
    /// Root profile versions directory holding `<doc_key>.lock` and `<doc_key>/`.
    pub versions_root: PathBuf,
    /// Maximum byte size permitted for a single `.docx` version blob (`1..=MAX_VERSION_BLOB_BYTES`).
    pub max_blob_bytes: u64,
    /// Maximum unpinned versions retained per document before FIFO eviction (`1..=MAX_VERSIONS_PER_DOC`).
    pub max_versions_per_doc: usize,
    /// Maximum aggregate unique blob bytes allowed across `versions_root` (`1..=MAX_TOTAL_VERSIONS_BYTES`).
    pub max_total_bytes: u64,
    /// OOXML archive and XML parsing resource bounds enforced on blob validation and load.
    pub resource_limits: ResourceLimits,
}

impl Default for VersionStoreConfig {
    fn default() -> Self {
        Self {
            versions_root: PathBuf::new(),
            max_blob_bytes: MAX_VERSION_BLOB_BYTES,
            max_versions_per_doc: MAX_VERSIONS_PER_DOC,
            max_total_bytes: MAX_TOTAL_VERSIONS_BYTES,
            resource_limits: ResourceLimits::DEFAULT,
        }
    }
}

impl VersionStoreConfig {
    /// Builds a [`VersionStoreConfig`] rooted at `versions_root` using default bounds from [`crate::limits`].
    #[must_use]
    pub fn with_versions_root(versions_root: impl Into<PathBuf>) -> Self {
        Self {
            versions_root: versions_root.into(),
            ..Self::default()
        }
    }
}

/// Borrowed input payload describing a candidate `.docx` snapshot to record.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SnapshotInput<'a> {
    /// Validated target document key under `<versions_root>/<doc_key>/`.
    pub doc_key: &'a VersionDocKey,
    /// Optional human-readable source document display name saved into `manifest.json`.
    pub source_display_name: Option<&'a str>,
    /// Author display name recorded on the version entry.
    pub author: &'a str,
    /// Optional human-readable label (required for [`VersionStore::save_named_version`]).
    pub label: Option<&'a str>,
    /// Unix epoch timestamp in seconds associated with this snapshot.
    pub created_epoch_secs: i64,
    /// Serialized `.docx` package bytes to validate and store.
    pub docx_bytes: &'a [u8],
}

/// Outcome returned by [`VersionStore::record_auto_save`] and [`VersionStore::save_named_version`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecordOutcome {
    /// Recorded or deduplicated [`VersionEntry`] metadata.
    pub entry: VersionEntry,
    /// `true` when auto-save matched the newest entry's SHA-256 and wrote no new entry or blob.
    pub deduplicated: bool,
    /// Number of older unpinned versions pruned by per-document or profile-wide quotas.
    pub pruned_versions: usize,
}

/// Verified package bytes, parsed [`OoxmlPackage`], and optional safety snapshot produced on restore.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RestoreResult {
    /// Verified `.docx` bytes loaded from the restored version blob.
    pub restored_bytes: Vec<u8>,
    /// Parsed and invariant-validated canonical [`OoxmlPackage`] for the restored version.
    pub restored_package: OoxmlPackage,
    /// `Some(entry)` containing the [`VersionKind::PreRestore`] safety snapshot for
    /// [`VersionStore::restore_into_current`], or `None` for [`VersionStore::restore_as_copy`].
    pub safety_snapshot: Option<VersionEntry>,
}

#[derive(Debug)]
struct OtherDocState {
    manifest: Option<VersionManifest>,
    fixed_bytes: u64,
    locked: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct EvictionCandidate {
    created_epoch_secs: i64,
    doc_key: VersionDocKey,
    entry_index: usize,
    version_id: Box<str>,
}

struct QuotaEvictionPlan {
    target_pruned: usize,
    evicted_by_doc: BTreeMap<VersionDocKey, BTreeSet<Box<str>>>,
}

#[derive(Debug)]
struct PreparedOtherEviction {
    doc_key: VersionDocKey,
    doc_dir: PathBuf,
    lock: VersionLock,
    lock_existed: bool,
    prior_manifest: Option<VersionManifest>,
    updated_manifest: VersionManifest,
    actually_pruned: usize,
    changed: bool,
}

struct LockedQuotaPlan {
    pruned: usize,
    prepared_evictions: Vec<PreparedOtherEviction>,
}

/// Local profile-directory version history store implementing "Keep Standard" `.docx` snapshots.
#[derive(Debug, Clone)]
pub struct VersionStore {
    config: VersionStoreConfig,
}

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

    fn doc_dir(&self, doc_key: &VersionDocKey) -> PathBuf {
        self.config.versions_root.join(doc_key.as_str())
    }

    fn acquire_existing_doc_lock(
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

    fn record_snapshot_with_kind(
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

    fn commit_snapshot_locked(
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

    fn commit_new_entry_locked(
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

    fn plan_and_lock_profile_quota(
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

    fn inspect_other_docs(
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

    fn inspect_single_other_doc(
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

    fn lock_and_prepare_evictions(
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

    fn prepare_single_other_eviction(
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

    fn execute_atomic_quota_commit(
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

    fn update_entry_in_manifest<F>(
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

    fn load_entry_and_bytes_locked(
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

    fn load_and_verify_blob(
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

    fn restore_into_current_locked(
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

fn validate_config(config: &VersionStoreConfig) -> Result<(), VersioningError> {
    let raw_bytes = config.versions_root.as_os_str().as_encoded_bytes();
    if raw_bytes.is_empty() || raw_bytes.contains(&0) {
        return Err(VersioningError::PathUnsafe(
            "versions_root path cannot be empty or contain NUL".to_owned(),
        ));
    }
    validate_existing_safe_dir(&config.versions_root)?;

    if config.max_blob_bytes == 0 || config.max_blob_bytes > MAX_VERSION_BLOB_BYTES {
        return Err(VersioningError::ResourceLimitExceeded(format!(
            "max_blob_bytes {} must be in 1..={MAX_VERSION_BLOB_BYTES}",
            config.max_blob_bytes
        )));
    }
    if config.max_versions_per_doc == 0 || config.max_versions_per_doc > MAX_VERSIONS_PER_DOC {
        return Err(VersioningError::ResourceLimitExceeded(format!(
            "max_versions_per_doc {} must be in 1..={MAX_VERSIONS_PER_DOC}",
            config.max_versions_per_doc
        )));
    }
    if config.max_total_bytes == 0 || config.max_total_bytes > MAX_TOTAL_VERSIONS_BYTES {
        return Err(VersioningError::ResourceLimitExceeded(format!(
            "max_total_bytes {} must be in 1..={MAX_TOTAL_VERSIONS_BYTES}",
            config.max_total_bytes
        )));
    }
    Ok(())
}

fn validate_snapshot_input(
    input: &SnapshotInput<'_>,
    config: &VersionStoreConfig,
    require_label: bool,
) -> Result<(), VersioningError> {
    if input.docx_bytes.is_empty() {
        return Err(VersioningError::CorruptBlob(
            "version .docx payload cannot be empty".to_owned(),
        ));
    }
    if input.docx_bytes.len() as u64 > config.max_blob_bytes {
        return Err(VersioningError::ResourceLimitExceeded(format!(
            "version blob size {} exceeds max_blob_bytes {}",
            input.docx_bytes.len(),
            config.max_blob_bytes
        )));
    }
    if let Some(name) = input.source_display_name {
        validate_source_display_name(name)?;
    }
    validate_author(input.author)?;
    validate_snapshot_label(input.label, require_label)?;
    let _pkg = parse_and_validate_package(input.docx_bytes, &config.resource_limits)?;
    Ok(())
}

fn validate_snapshot_label(
    label: Option<&str>,
    require_label: bool,
) -> Result<(), VersioningError> {
    match (label, require_label) {
        (Some(raw), _) => validate_version_label(raw),
        (None, true) => Err(VersioningError::InvalidLabel(
            "named version requires a non-empty label".to_owned(),
        )),
        (None, false) => Ok(()),
    }
}

fn parse_and_validate_package(
    bytes: &[u8],
    limits: &ResourceLimits,
) -> Result<OoxmlPackage, VersioningError> {
    let (pkg, _warnings) = OoxmlPackage::from_bytes(bytes, limits)?;
    validate_package_invariants(&pkg)?;
    Ok(pkg)
}

fn check_lock_exists(
    versions_root: &Path,
    doc_key: &VersionDocKey,
) -> Result<bool, VersioningError> {
    let lock_path = lock_file_path(versions_root, doc_key);
    reject_symlink_or_non_file_if_present(&lock_path)?;
    match fs::symlink_metadata(&lock_path) {
        Ok(_) => Ok(true),
        Err(err) if err.kind() == ErrorKind::NotFound => Ok(false),
        Err(err) => Err(VersioningError::Io(err)),
    }
}

fn release_lock_preserving_existence(lock: VersionLock, lock_existed: bool) {
    if !lock_existed {
        lock.unlock_and_remove();
    } else {
        drop(lock);
    }
}

fn load_manifest_if_present(
    doc_dir: &Path,
    doc_key: &VersionDocKey,
) -> Result<Option<VersionManifest>, VersioningError> {
    match read_manifest(doc_dir, doc_key) {
        Ok(manifest) => Ok(Some(manifest)),
        Err(VersioningError::Io(err)) if err.kind() == ErrorKind::NotFound => Ok(None),
        Err(err) => Err(err),
    }
}

fn update_entry_locked<F>(
    doc_dir: &Path,
    doc_key: &VersionDocKey,
    version_id: &str,
    mutate: F,
) -> Result<VersionEntry, VersioningError>
where
    F: FnOnce(&mut VersionEntry),
{
    let Some(mut manifest) = load_manifest_if_present(doc_dir, doc_key)? else {
        return Err(VersioningError::VersionNotFound(version_id.to_owned()));
    };
    let Some(entry) = manifest
        .entries
        .iter_mut()
        .find(|entry| entry.version_id() == version_id)
    else {
        return Err(VersioningError::VersionNotFound(version_id.to_owned()));
    };
    mutate(entry);
    let updated = entry.clone();
    write_manifest(doc_dir, &manifest)?;
    Ok(updated)
}

fn delete_entry_locked(
    doc_dir: &Path,
    doc_key: &VersionDocKey,
    version_id: &str,
) -> Result<(), VersioningError> {
    let Some(mut manifest) = load_manifest_if_present(doc_dir, doc_key)? else {
        return Err(VersioningError::VersionNotFound(version_id.to_owned()));
    };
    let Some(pos) = manifest
        .entries
        .iter()
        .position(|entry| entry.version_id() == version_id)
    else {
        return Err(VersioningError::VersionNotFound(version_id.to_owned()));
    };
    manifest.entries.remove(pos);
    write_manifest(doc_dir, &manifest)?;
    gc_unreferenced_blobs(doc_dir, &manifest);
    Ok(())
}

fn inspect_blob_file(
    blob_path: &Path,
    entry: &VersionEntry,
    max_blob_bytes: u64,
) -> Result<fs::Metadata, VersioningError> {
    let meta = match fs::symlink_metadata(blob_path) {
        Ok(meta) => meta,
        Err(err) if err.kind() == ErrorKind::NotFound => {
            return Err(VersioningError::CorruptBlob(format!(
                "missing blob file `{}`",
                blob_path.display()
            )));
        }
        Err(err) => return Err(VersioningError::Io(err)),
    };
    if meta.file_type().is_symlink() || !meta.is_file() {
        return Err(VersioningError::PathUnsafe(format!(
            "{}: blob path must be a regular non-symlink file",
            blob_path.display()
        )));
    }
    if meta.len() > max_blob_bytes {
        return Err(VersioningError::ResourceLimitExceeded(format!(
            "blob `{}` size {} exceeds max_blob_bytes {max_blob_bytes}",
            blob_path.display(),
            meta.len()
        )));
    }
    if meta.len() != entry.byte_len {
        return Err(VersioningError::CorruptBlob(format!(
            "blob `{}` size {} does not match manifest byte_len {}",
            blob_path.display(),
            meta.len(),
            entry.byte_len
        )));
    }
    Ok(meta)
}

fn find_newest_entry(manifest: &VersionManifest) -> Option<&VersionEntry> {
    manifest
        .entries
        .iter()
        .enumerate()
        .max_by_key(|(idx, entry)| (entry.created_epoch_secs, *idx))
        .map(|(_, entry)| entry)
}

fn sort_entries_newest_first(entries: Vec<VersionEntry>) -> Vec<VersionEntry> {
    let mut indexed: Vec<(usize, VersionEntry)> = entries.into_iter().enumerate().collect();
    indexed.sort_by_key(|(idx, entry)| (Reverse(entry.created_epoch_secs), Reverse(*idx)));
    indexed.into_iter().map(|(_, entry)| entry).collect()
}

fn generate_version_id(entries: &[VersionEntry]) -> Result<Box<str>, VersioningError> {
    let mut max_seq = entries.len() as u64;
    for entry in entries {
        if let Some(seq) = parse_seq_prefix(entry.version_id()) {
            max_seq = max_seq.max(seq);
        }
    }
    let next_seq = max_seq.saturating_add(1);

    for _ in 0..MAX_VERSION_ID_RETRIES {
        let mut rand_bytes = [0u8; VERSION_ID_RAND_BYTES];
        getrandom::fill(&mut rand_bytes)
            .map_err(|err| VersioningError::Io(std::io::Error::other(err.to_string())))?;
        let candidate = format!("ver_{next_seq:06}_{}", hex::encode(rand_bytes));
        if !entries.iter().any(|e| e.version_id() == candidate) {
            validate_version_id(&candidate)?;
            return Ok(candidate.into_boxed_str());
        }
    }

    Err(VersioningError::Io(std::io::Error::new(
        ErrorKind::AlreadyExists,
        "failed to allocate unique version identifier",
    )))
}

fn parse_seq_prefix(version_id: &str) -> Option<u64> {
    let rest = version_id.strip_prefix("ver_")?;
    let seq_str = rest.split('_').next()?;
    seq_str.parse::<u64>().ok()
}

fn prune_per_doc_unpinned(
    manifest: &mut VersionManifest,
    max_unpinned: usize,
    protected_version_id: &str,
) -> usize {
    let mut unpinned_count = manifest.entries.iter().filter(|e| !e.pinned).count();
    let mut pruned = 0usize;
    while unpinned_count > max_unpinned {
        let Some(oldest_idx) = manifest
            .entries
            .iter()
            .enumerate()
            .filter(|(_, entry)| !entry.pinned && entry.version_id() != protected_version_id)
            .min_by_key(|(idx, entry)| (entry.created_epoch_secs, *idx))
            .map(|(idx, _)| idx)
        else {
            break;
        };
        manifest.entries.remove(oldest_idx);
        unpinned_count -= 1;
        pruned += 1;
    }
    pruned
}

fn unique_blob_bytes(manifest: &VersionManifest) -> u64 {
    let mut seen: BTreeMap<&str, u64> = BTreeMap::new();
    for entry in &manifest.entries {
        seen.entry(entry.sha256_hex()).or_insert(entry.byte_len);
    }
    seen.values().copied().fold(0u64, u64::saturating_add)
}

fn collect_other_doc_keys(
    versions_root: &Path,
    target_doc_key: &VersionDocKey,
) -> Result<BTreeSet<VersionDocKey>, VersioningError> {
    let mut others = BTreeSet::new();
    if !validate_existing_safe_dir(versions_root)? {
        return Ok(others);
    }
    let mut doc_dirs_seen = 0usize;
    let mut raw_entries_seen = 0usize;
    for raw_entry in fs::read_dir(versions_root)? {
        raw_entries_seen += 1;
        if raw_entries_seen > MAX_ROOT_SCAN_ENTRIES {
            return Err(VersioningError::ResourceLimitExceeded(format!(
                "versions_root entry count exceeds {MAX_ROOT_SCAN_ENTRIES}"
            )));
        }
        let Some(doc_key) = parse_doc_dir_entry(raw_entry)? else {
            continue;
        };
        doc_dirs_seen += 1;
        if doc_dirs_seen > MAX_VERSION_DOC_KEYS {
            return Err(VersioningError::ResourceLimitExceeded(format!(
                "versioned document count exceeds MAX_VERSION_DOC_KEYS {MAX_VERSION_DOC_KEYS}"
            )));
        }
        if &doc_key != target_doc_key {
            others.insert(doc_key);
        }
    }
    Ok(others)
}

fn parse_doc_dir_entry(
    raw_entry: std::io::Result<fs::DirEntry>,
) -> Result<Option<VersionDocKey>, VersioningError> {
    let entry = match raw_entry {
        Ok(item) => item,
        Err(err) if err.kind() == ErrorKind::NotFound => return Ok(None),
        Err(err) => return Err(VersioningError::Io(err)),
    };
    let file_name = entry.file_name();
    let Some(name) = file_name.to_str() else {
        return Ok(None);
    };
    let Ok(doc_key) = VersionDocKey::new(name) else {
        return Ok(None);
    };
    let path = entry.path();
    let ft = entry.file_type()?;
    if ft.is_symlink() || !ft.is_dir() || !validate_existing_safe_dir(&path)? {
        return Err(VersioningError::PathUnsafe(format!(
            "{}: versioned document directory must be a real non-symlink directory",
            path.display()
        )));
    }
    Ok(Some(doc_key))
}

fn sum_dir_blob_files(doc_dir: &Path) -> Result<u64, VersioningError> {
    let blobs_dir = doc_dir.join(BLOBS_DIR_NAME);
    if !validate_existing_safe_dir(&blobs_dir)? {
        return Ok(0);
    }
    let mut total = 0u64;
    for raw_entry in fs::read_dir(&blobs_dir)? {
        let entry = match raw_entry {
            Ok(item) => item,
            Err(err) if err.kind() == ErrorKind::NotFound => continue,
            Err(err) => return Err(VersioningError::Io(err)),
        };
        let Ok(ft) = entry.file_type() else {
            continue;
        };
        if ft.is_symlink() || !ft.is_file() {
            continue;
        }
        let file_name = entry.file_name();
        let Some(name) = file_name.to_str() else {
            continue;
        };
        if !name.ends_with(".docx") {
            continue;
        }
        if let Ok(meta) = fs::symlink_metadata(entry.path())
            && !meta.file_type().is_symlink()
            && meta.is_file()
        {
            total = total.saturating_add(meta.len());
        }
    }
    Ok(total)
}

fn collect_eviction_candidates(
    candidate_manifest: &VersionManifest,
    protected_version_id: &str,
    other_states: &BTreeMap<VersionDocKey, OtherDocState>,
) -> Vec<EvictionCandidate> {
    let mut candidates = Vec::new();
    append_doc_eviction_candidates(
        &candidate_manifest.doc_key,
        candidate_manifest,
        Some(protected_version_id),
        &mut candidates,
    );
    for (doc_key, state) in other_states {
        if !state.locked
            && let Some(manifest) = &state.manifest
        {
            append_doc_eviction_candidates(doc_key, manifest, None, &mut candidates);
        }
    }
    candidates.sort_by(|a, b| {
        a.created_epoch_secs
            .cmp(&b.created_epoch_secs)
            .then_with(|| a.doc_key.cmp(&b.doc_key))
            .then_with(|| a.entry_index.cmp(&b.entry_index))
    });
    candidates
}

fn append_doc_eviction_candidates(
    doc_key: &VersionDocKey,
    manifest: &VersionManifest,
    protected_version_id: Option<&str>,
    out: &mut Vec<EvictionCandidate>,
) {
    let mut protected_hashes: BTreeSet<&str> = BTreeSet::new();
    for entry in &manifest.entries {
        if entry.pinned || protected_version_id == Some(entry.version_id()) {
            protected_hashes.insert(entry.sha256_hex());
        }
    }
    for (entry_index, entry) in manifest.entries.iter().enumerate() {
        if entry.pinned
            || protected_version_id == Some(entry.version_id())
            || protected_hashes.contains(entry.sha256_hex())
        {
            continue;
        }
        out.push(EvictionCandidate {
            created_epoch_secs: entry.created_epoch_secs,
            doc_key: doc_key.clone(),
            entry_index,
            version_id: entry.version_id.clone(),
            // sha256_hex checked via manifest
        });
    }
}

fn simulate_quota_evictions(
    candidate_manifest: &mut VersionManifest,
    candidates: &[EvictionCandidate],
    other_states: &mut BTreeMap<VersionDocKey, OtherDocState>,
    initial_total_bytes: u64,
    max_total_bytes: u64,
) -> Result<QuotaEvictionPlan, VersioningError> {
    let mut total_bytes = initial_total_bytes;
    let mut target_pruned = 0usize;
    let mut evicted_by_doc: BTreeMap<VersionDocKey, BTreeSet<Box<str>>> = BTreeMap::new();

    for candidate in candidates {
        if total_bytes <= max_total_bytes {
            break;
        }
        if candidate.doc_key == candidate_manifest.doc_key {
            if let Some(freed_bytes) = remove_entry_by_id(candidate_manifest, &candidate.version_id)
            {
                total_bytes = total_bytes.saturating_sub(freed_bytes);
                target_pruned += 1;
            }
        } else if let Some(state) = other_states.get_mut(&candidate.doc_key)
            && let Some(other_manifest) = state.manifest.as_mut()
            && let Some(freed_bytes) = remove_entry_by_id(other_manifest, &candidate.version_id)
        {
            evicted_by_doc
                .entry(candidate.doc_key.clone())
                .or_default()
                .insert(candidate.version_id.clone());
            total_bytes = total_bytes.saturating_sub(freed_bytes);
        }
    }

    if total_bytes > max_total_bytes {
        return Err(VersioningError::QuotaExceeded(format!(
            "profile version storage {total_bytes} bytes exceeds max_total_bytes {max_total_bytes} even after evicting unpinned versions"
        )));
    }
    Ok(QuotaEvictionPlan {
        target_pruned,
        evicted_by_doc,
    })
}

fn prevalidate_target_doc_paths(doc_dir: &Path, blob_sha: &str) -> Result<(), VersioningError> {
    if validate_existing_safe_dir(doc_dir)? {
        reject_symlink_or_non_file_if_present(&doc_dir.join(MANIFEST_FILE_NAME))?;
        let blobs_dir = doc_dir.join(BLOBS_DIR_NAME);
        if validate_existing_safe_dir(&blobs_dir)? {
            reject_symlink_or_non_file_if_present(&blobs_dir.join(format!("{blob_sha}.docx")))?;
        }
    }
    Ok(())
}

fn prevalidate_manifest_budget(manifest: &VersionManifest) -> Result<(), VersioningError> {
    manifest.validate(None)?;
    let encoded = serde_json::to_vec(manifest)
        .map_err(|err| VersioningError::CorruptManifest(err.to_string()))?;
    if encoded.len() > MAX_MANIFEST_BYTES {
        return Err(VersioningError::ResourceLimitExceeded(format!(
            "manifest JSON length {} exceeds MAX_MANIFEST_BYTES {MAX_MANIFEST_BYTES}",
            encoded.len()
        )));
    }
    Ok(())
}

fn sum_candidate_and_other_bytes(
    candidate_manifest: &VersionManifest,
    other_states: &BTreeMap<VersionDocKey, OtherDocState>,
) -> u64 {
    let mut total = unique_blob_bytes(candidate_manifest);
    for state in other_states.values() {
        total = total.saturating_add(state.fixed_bytes);
    }
    total
}

fn prepare_eviction_manifest(
    other_dir: &Path,
    other_key: &VersionDocKey,
    removed_ids: &BTreeSet<Box<str>>,
) -> Result<(Option<VersionManifest>, VersionManifest, usize, bool), VersioningError> {
    if validate_existing_safe_dir(other_dir)? {
        reject_symlink_or_non_file_if_present(&other_dir.join(MANIFEST_FILE_NAME))?;
    }
    let Some(prior) = load_manifest_if_present(other_dir, other_key)? else {
        return Ok((
            None,
            VersionManifest::new(other_key.clone(), None),
            0,
            false,
        ));
    };
    let mut updated = prior.clone();
    updated
        .entries
        .retain(|entry| !(!entry.pinned && removed_ids.contains(entry.version_id())));
    let actually_pruned = prior.entries.len().saturating_sub(updated.entries.len());
    let changed = actually_pruned > 0;
    if changed {
        prevalidate_manifest_budget(&updated)?;
    }
    Ok((Some(prior), updated, actually_pruned, changed))
}

fn verify_locked_quota_total(
    candidate_manifest: &VersionManifest,
    other_states: &BTreeMap<VersionDocKey, OtherDocState>,
    prepared_evictions: &[PreparedOtherEviction],
    max_total_bytes: u64,
) -> Result<(), VersioningError> {
    let mut evicted_keys = BTreeSet::new();
    let mut total = unique_blob_bytes(candidate_manifest);
    for item in prepared_evictions {
        evicted_keys.insert(&item.doc_key);
        total = total.saturating_add(unique_blob_bytes(&item.updated_manifest));
    }
    for (doc_key, state) in other_states {
        if !evicted_keys.contains(doc_key) {
            total = total.saturating_add(state.fixed_bytes);
        }
    }
    if total > max_total_bytes {
        return Err(VersioningError::QuotaExceeded(format!(
            "profile version storage {total} bytes exceeds max_total_bytes {max_total_bytes} after locking eviction targets"
        )));
    }
    Ok(())
}

fn commit_eviction_manifests(
    prepared_evictions: &[PreparedOtherEviction],
) -> Result<Vec<usize>, (Vec<usize>, VersioningError)> {
    let mut committed = Vec::new();
    for (idx, item) in prepared_evictions.iter().enumerate() {
        if !item.changed {
            continue;
        }
        if let Err(err) = write_manifest(&item.doc_dir, &item.updated_manifest) {
            return Err((committed, err));
        }
        committed.push(idx);
    }
    Ok(committed)
}

fn rollback_eviction_manifests(prepared_evictions: &[PreparedOtherEviction], indices: &[usize]) {
    for &idx in indices.iter().rev() {
        if let Some(item) = prepared_evictions.get(idx)
            && let Some(prior) = &item.prior_manifest
        {
            let _ = write_manifest(&item.doc_dir, prior);
        }
    }
}

fn release_prepared_evictions(prepared_evictions: Vec<PreparedOtherEviction>) {
    for item in prepared_evictions {
        release_lock_preserving_existence(item.lock, item.lock_existed);
    }
}

fn remove_entry_by_id(manifest: &mut VersionManifest, version_id: &str) -> Option<u64> {
    let pos = manifest
        .entries
        .iter()
        .position(|e| e.version_id() == version_id)?;
    let removed = manifest.entries.remove(pos);
    let still_referenced = manifest
        .entries
        .iter()
        .any(|e| e.sha256_hex() == removed.sha256_hex());
    Some(if still_referenced {
        0
    } else {
        removed.byte_len
    })
}

fn write_blob_if_needed(doc_dir: &Path, sha256: &str, bytes: &[u8]) -> Result<(), VersioningError> {
    let blobs_dir = doc_dir.join(BLOBS_DIR_NAME);
    ensure_safe_dir(&blobs_dir)?;
    let blob_name = format!("{sha256}.docx");
    let blob_path = blobs_dir.join(&blob_name);
    reject_symlink_or_non_file_if_present(&blob_path)?;

    let mut expected_digest = [0u8; 32];
    if hex::decode_to_slice(sha256, &mut expected_digest).is_ok()
        && verify_regular_file_digest(&blob_path, bytes.len() as u64, &expected_digest, "blob")
            .is_ok()
    {
        return Ok(());
    }

    atomic_write_verified(&blobs_dir, &blob_name, bytes)
}

fn gc_unreferenced_blobs(doc_dir: &Path, manifest: &VersionManifest) {
    let blobs_dir = doc_dir.join(BLOBS_DIR_NAME);
    let Ok(true) = validate_existing_safe_dir(&blobs_dir) else {
        return;
    };
    let referenced: BTreeSet<&str> = manifest
        .entries
        .iter()
        .map(VersionEntry::sha256_hex)
        .collect();
    let Ok(entries) = fs::read_dir(&blobs_dir) else {
        return;
    };
    for raw_entry in entries {
        let Ok(entry) = raw_entry else {
            continue;
        };
        let Ok(ft) = entry.file_type() else {
            continue;
        };
        if ft.is_symlink() || !ft.is_file() {
            continue;
        }
        let file_name = entry.file_name();
        let Some(name) = file_name.to_str() else {
            continue;
        };
        let should_remove = name.starts_with(".tmp.")
            || name
                .strip_suffix(".docx")
                .is_some_and(|stem| is_valid_lower_sha256_hex(stem) && !referenced.contains(stem));
        if should_remove {
            let _ = fs::remove_file(entry.path());
        }
    }
    sync_dir_best_effort(&blobs_dir);
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;
    use std::fs;
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicU64, Ordering};

    use rocx_contracts::ResourceLimits;
    use rocx_store::{
        CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_RELS, CONTENT_TYPE_SETTINGS, CONTENT_TYPE_STYLES,
        OPC_CONTENT_TYPES_NS, OPC_RELS_NS, REL_TYPE_OFFICE_DOCUMENT, REL_TYPE_SETTINGS,
        REL_TYPE_STYLES, WML_NS, write_zip_deterministic,
    };

    use super::{SnapshotInput, VersionStore, VersionStoreConfig};
    use crate::error::VersioningError;
    use crate::lock::VersionDocKey;
    use crate::manifest::{MANIFEST_FILE_NAME, VersionManifest, read_manifest};

    static STORE_TEST_SEQ: AtomicU64 = AtomicU64::new(0);

    struct TempDirGuard(PathBuf);

    impl TempDirGuard {
        fn new(name: &str) -> Self {
            let seq = STORE_TEST_SEQ.fetch_add(1, Ordering::Relaxed);
            let path = std::env::temp_dir().join(format!(
                "rust-docx-versioning-unit-{name}-{}-{seq}",
                std::process::id()
            ));
            let _ = fs::remove_dir_all(&path);
            fs::create_dir_all(&path).expect("create temp dir");
            Self(path)
        }

        fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for TempDirGuard {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn minimal_docx_bytes(text: &str) -> Vec<u8> {
        let ct = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/></Types>"#
        );
        let root_rels = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
        );
        let doc_rels = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rIdStyles" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="rIdSettings" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/></Relationships>"#
        );
        let doc_xml = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:document xmlns:w="{WML_NS}"><w:body><w:p><w:r><w:t>{text}</w:t></w:r></w:p></w:body></w:document>"#
        );
        let styles_xml = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style></w:styles>"#
        );
        let settings_xml = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:settings xmlns:w="{WML_NS}"/>"#
        );
        let entries = [
            ("[Content_Types].xml".to_owned(), ct.as_bytes()),
            ("_rels/.rels".to_owned(), root_rels.as_bytes()),
            (
                "word/_rels/document.xml.rels".to_owned(),
                doc_rels.as_bytes(),
            ),
            ("word/document.xml".to_owned(), doc_xml.as_bytes()),
            ("word/styles.xml".to_owned(), styles_xml.as_bytes()),
            ("word/settings.xml".to_owned(), settings_xml.as_bytes()),
        ];
        write_zip_deterministic(&entries).expect("write zip")
    }

    #[test]
    fn atomic_quota_commit_rolls_back_other_doc_manifests_on_target_write_failure() {
        let root = TempDirGuard::new("rollback");
        let store = VersionStore::new(VersionStoreConfig {
            versions_root: root.path().to_path_buf(),
            max_blob_bytes: 1024 * 1024,
            max_versions_per_doc: 8,
            max_total_bytes: 10 * 1024 * 1024,
            resource_limits: ResourceLimits::DEFAULT,
        })
        .expect("create store");

        let doc_a = VersionDocKey::from_stable_id("rollback-doc-a").expect("doc A");
        let doc_b = VersionDocKey::from_stable_id("rollback-doc-b").expect("doc B");
        let a_bytes = minimal_docx_bytes("Doc A payload");
        let b_bytes = minimal_docx_bytes("Doc B payload");

        let saved_a = store
            .record_auto_save(&SnapshotInput {
                doc_key: &doc_a,
                source_display_name: None,
                author: "Alice",
                label: None,
                created_epoch_secs: 100,
                docx_bytes: &a_bytes,
            })
            .expect("save doc A");

        let mut remove_ids = BTreeSet::new();
        remove_ids.insert(Box::<str>::from(saved_a.entry.version_id()));
        let prepared = vec![
            store
                .prepare_single_other_eviction(&doc_a, &remove_ids)
                .expect("prepare eviction"),
        ];

        // Sabotage target doc_b's manifest.json path with a directory so write_manifest fails
        // AFTER doc_a's updated manifest was written, forcing rollback of doc_a.
        let target_dir = store.doc_dir(&doc_b);
        fs::create_dir_all(target_dir.join(MANIFEST_FILE_NAME))
            .expect("create dir hazard at target manifest");
        let target_manifest = VersionManifest::new(doc_b.clone(), None);
        let b_sha = super::sha256_hex(&b_bytes);

        let err = store
            .execute_atomic_quota_commit(
                &target_dir,
                &b_sha,
                &b_bytes,
                None,
                &target_manifest,
                prepared,
            )
            .expect_err("target write must fail");
        assert!(matches!(err, VersioningError::PathUnsafe(_)));

        let reloaded_a = read_manifest(&store.doc_dir(&doc_a), &doc_a).expect("read rolled-back A");
        assert_eq!(reloaded_a.entries, vec![saved_a.entry.clone()]);
        assert_eq!(
            store
                .load_version_bytes(&doc_a, saved_a.entry.version_id())
                .expect("doc A blob preserved"),
            a_bytes
        );
        assert!(
            !target_dir
                .join("blobs")
                .join(format!("{b_sha}.docx"))
                .exists(),
            "orphan target blob must be cleaned up on rollback"
        );
    }

    #[test]
    fn locked_eviction_prep_refuses_concurrently_pinned_or_contended_target_with_zero_writes() {
        use std::collections::BTreeMap;

        let root = TempDirGuard::new("prep-toctou");
        let a_bytes = minimal_docx_bytes("TOCTOU A");
        let b_bytes = minimal_docx_bytes("TOCTOU B");
        let c_bytes = minimal_docx_bytes("TOCTOU C");
        let cap = (a_bytes.len() + b_bytes.len()) as u64 + 64;

        let store = VersionStore::new(VersionStoreConfig {
            versions_root: root.path().to_path_buf(),
            max_blob_bytes: 1024 * 1024,
            max_versions_per_doc: 8,
            max_total_bytes: cap,
            resource_limits: ResourceLimits::DEFAULT,
        })
        .expect("create store");

        let doc_a = VersionDocKey::from_stable_id("toctou-a").expect("doc A");
        let doc_b = VersionDocKey::from_stable_id("toctou-b").expect("doc B");
        let doc_c = VersionDocKey::from_stable_id("toctou-c").expect("doc C");

        let saved_a = store
            .record_auto_save(&SnapshotInput {
                doc_key: &doc_a,
                source_display_name: None,
                author: "Alice",
                label: None,
                created_epoch_secs: 100,
                docx_bytes: &a_bytes,
            })
            .expect("save A");
        let saved_b = store
            .record_auto_save(&SnapshotInput {
                doc_key: &doc_b,
                source_display_name: None,
                author: "Bob",
                label: None,
                created_epoch_secs: 200,
                docx_bytes: &b_bytes,
            })
            .expect("save B");

        // 1. Concurrent pin on doc_a preserves it under lock and verify_locked_quota_total fails closed.
        store
            .set_pinned(&doc_a, saved_a.entry.version_id(), true)
            .expect("concurrently pin A");
        let mut evicted_map = BTreeMap::new();
        let mut set_a = BTreeSet::new();
        set_a.insert(Box::<str>::from(saved_a.entry.version_id()));
        evicted_map.insert(doc_a.clone(), set_a);

        let prepared = store
            .lock_and_prepare_evictions(&evicted_map)
            .expect("lock and prepare A");
        assert!(!prepared[0].changed);
        assert_eq!(prepared[0].actually_pruned, 0);

        let mut candidate_c = VersionManifest::new(doc_c, None);
        candidate_c.entries.push(super::VersionEntry {
            version_id: "ver_000001_aaaaaaaa".into(),
            sha256_hex: super::sha256_hex(&c_bytes).into_boxed_str(),
            byte_len: c_bytes.len() as u64,
            kind: super::VersionKind::AutoSave,
            pinned: false,
            label: None,
            author: "Carol".into(),
            created_epoch_secs: 300,
        });
        let mut other_states = BTreeMap::new();
        other_states.insert(
            doc_b.clone(),
            super::OtherDocState {
                manifest: None,
                fixed_bytes: b_bytes.len() as u64,
                locked: false,
            },
        );
        let err = super::verify_locked_quota_total(&candidate_c, &other_states, &prepared, cap)
            .expect_err("pinned A cannot satisfy cap");
        super::release_prepared_evictions(prepared);
        assert!(matches!(err, VersioningError::QuotaExceeded(_)));

        // 2. Contended second eviction target (doc_b) fails lock_and_prepare_evictions without writing doc_a.
        store
            .set_pinned(&doc_a, saved_a.entry.version_id(), false)
            .expect("unpin A");
        let mut set_b = BTreeSet::new();
        set_b.insert(Box::<str>::from(saved_b.entry.version_id()));
        evicted_map.insert(doc_b.clone(), set_b);

        let held_b = super::VersionLock::try_acquire(root.path(), &doc_b).expect("hold B");
        let lock_err = store
            .lock_and_prepare_evictions(&evicted_map)
            .expect_err("contended B must fail");
        drop(held_b);
        assert!(matches!(lock_err, VersioningError::LockHeld(_)));

        assert_eq!(
            store
                .load_version_bytes(&doc_a, saved_a.entry.version_id())
                .expect("doc A untouched"),
            a_bytes
        );
        assert_eq!(
            store
                .load_version_bytes(&doc_b, saved_b.entry.version_id())
                .expect("doc B untouched"),
            b_bytes
        );
    }

    #[test]
    fn fifo_pruning_runs_before_manifest_budget_check() {
        let root = TempDirGuard::new("budget-after-prune");
        let store = VersionStore::new(VersionStoreConfig {
            versions_root: root.path().to_path_buf(),
            max_blob_bytes: 1024 * 1024,
            max_versions_per_doc: 1,
            max_total_bytes: 64 * 1024 * 1024,
            resource_limits: ResourceLimits::DEFAULT,
        })
        .expect("create store");

        let doc_key = VersionDocKey::from_stable_id("budget-prune-doc").expect("doc key");
        let bytes_old = minimal_docx_bytes("Budget old");
        let bytes_new = minimal_docx_bytes("Budget new");
        let sha_old = super::sha256_hex(&bytes_old);

        let long_label = "L".repeat(crate::limits::MAX_VERSION_LABEL_BYTES);
        let long_author = "A".repeat(crate::limits::MAX_AUTHOR_NAME_BYTES);
        let sample_entry = super::VersionEntry {
            version_id: "ver_000001_aaaaaaaa".into(),
            sha256_hex: sha_old.clone().into_boxed_str(),
            byte_len: bytes_old.len() as u64,
            kind: super::VersionKind::Named,
            pinned: true,
            label: Some(long_label.clone().into_boxed_str()),
            author: long_author.clone().into_boxed_str(),
            created_epoch_secs: 1,
        };
        let entry_json_bytes = serde_json::to_vec(&sample_entry).expect("sample").len() + 6;
        let target_pinned =
            (crate::limits::MAX_MANIFEST_BYTES / entry_json_bytes).saturating_sub(3);

        let mut manifest = VersionManifest::new(doc_key.clone(), None);
        for idx in 1..=target_pinned {
            manifest.entries.push(super::VersionEntry {
                version_id: format!("ver_{idx:06}_aaaaaaaa").into_boxed_str(),
                sha256_hex: sha_old.clone().into_boxed_str(),
                byte_len: bytes_old.len() as u64,
                kind: super::VersionKind::Named,
                pinned: true,
                label: Some(long_label.clone().into_boxed_str()),
                author: long_author.clone().into_boxed_str(),
                created_epoch_secs: idx as i64,
            });
        }
        // Push one unpinned entry, then pad with pinned entries while staying <= MAX_MANIFEST_BYTES
        // so the next AutoSave crosses MAX_MANIFEST_BYTES before FIFO pruning runs.
        manifest.entries.push(super::VersionEntry {
            version_id: "ver_999997_bbbbbbbb".into(),
            sha256_hex: sha_old.clone().into_boxed_str(),
            byte_len: bytes_old.len() as u64,
            kind: super::VersionKind::AutoSave,
            pinned: false,
            label: Some(long_label.into_boxed_str()),
            author: long_author.clone().into_boxed_str(),
            created_epoch_secs: 1,
        });
        while serde_json::to_vec(&manifest).expect("manifest").len() + entry_json_bytes
            <= crate::limits::MAX_MANIFEST_BYTES
        {
            let idx = manifest.entries.len() + 1;
            manifest.entries.push(super::VersionEntry {
                version_id: format!("ver_{idx:06}_cccccccc").into_boxed_str(),
                sha256_hex: sha_old.clone().into_boxed_str(),
                byte_len: bytes_old.len() as u64,
                kind: super::VersionKind::Named,
                pinned: true,
                label: Some(
                    "P".repeat(crate::limits::MAX_VERSION_LABEL_BYTES)
                        .into_boxed_str(),
                ),
                author: long_author.clone().into_boxed_str(),
                created_epoch_secs: idx as i64,
            });
        }
        let gap = crate::limits::MAX_MANIFEST_BYTES
            .saturating_sub(serde_json::to_vec(&manifest).expect("manifest").len());
        if gap > 200 {
            let pad_len = gap
                .saturating_sub(200)
                .clamp(1, crate::limits::MAX_VERSION_LABEL_BYTES);
            manifest.entries.push(super::VersionEntry {
                version_id: "ver_999996_dddddddd".into(),
                sha256_hex: sha_old.clone().into_boxed_str(),
                byte_len: bytes_old.len() as u64,
                kind: super::VersionKind::Named,
                pinned: true,
                label: Some("P".repeat(pad_len).into_boxed_str()),
                author: "Pad".into(),
                created_epoch_secs: 2,
            });
        }
        let encoded_len = serde_json::to_vec(&manifest).expect("manifest").len();
        assert!(encoded_len <= crate::limits::MAX_MANIFEST_BYTES);
        assert!(encoded_len + 450 > crate::limits::MAX_MANIFEST_BYTES);
        let doc_dir = store.doc_dir(&doc_key);
        super::write_manifest(&doc_dir, &manifest).expect("seed near-budget manifest");
        super::write_blob_if_needed(&doc_dir, &sha_old, &bytes_old).expect("seed old blob");

        let outcome = store
            .record_auto_save(&SnapshotInput {
                doc_key: &doc_key,
                source_display_name: None,
                author: &long_author,
                label: None,
                created_epoch_secs: 999_999,
                docx_bytes: &bytes_new,
            })
            .expect("FIFO prune before manifest budget check must allow save");
        assert_eq!(outcome.pruned_versions, 1);
    }

    #[test]
    fn duplicate_auto_save_restores_missing_truncated_and_corrupt_blobs() {
        let root = TempDirGuard::new("repair-duplicate");
        let store = VersionStore::new(VersionStoreConfig::with_versions_root(root.path())).unwrap();
        let key = VersionDocKey::from_stable_id("duplicate").unwrap();
        let bytes = minimal_docx_bytes("Original");
        let mut input = SnapshotInput {
            doc_key: &key,
            source_display_name: None,
            author: "Test",
            label: Some("Pinned"),
            created_epoch_secs: 1,
            docx_bytes: &bytes,
        };
        let saved = store.save_named_version(&input).unwrap();
        input.label = None;
        let blob = root
            .path()
            .join(key.as_str())
            .join("blobs")
            .join(format!("{}.docx", saved.entry.sha256_hex()));
        for damaged in [None, Some(vec![1]), Some(vec![0; bytes.len()])] {
            match damaged {
                None => fs::remove_file(&blob).unwrap(),
                Some(data) => fs::write(&blob, data).unwrap(),
            }
            let duplicate = store.record_auto_save(&input).unwrap();
            assert!(duplicate.deduplicated);
            assert_eq!(duplicate.entry, saved.entry);
            assert_eq!(
                store
                    .load_version_bytes(&key, saved.entry.version_id())
                    .unwrap(),
                bytes
            );
        }
        let dir = store.doc_dir(&key);
        let mut manifest = read_manifest(&dir, &key).unwrap();
        let path = dir.join(MANIFEST_FILE_NAME);
        let original_manifest = fs::read(&path).unwrap();
        manifest.entries[0].byte_len += 1;
        fs::write(&path, serde_json::to_vec(&manifest).unwrap()).unwrap();
        assert!(matches!(
            store.record_auto_save(&input),
            Err(VersioningError::CorruptBlob(_))
        ));
        assert_eq!(fs::read(&blob).unwrap(), bytes);
        fs::write(path, original_manifest).unwrap();
        fs::remove_file(&blob).unwrap();
        fs::create_dir(&blob).unwrap();
        assert!(store.record_auto_save(&input).is_err());
        assert_eq!(store.list_versions(&key).unwrap().len(), 1);
    }

    #[test]
    fn version_store_full_lifecycle_dedup_rename_pin_restore_and_corruption_errors() {
        assert!(matches!(
            VersionStore::new(VersionStoreConfig::default()),
            Err(VersioningError::PathUnsafe(_))
        ));
        let bad_blob_cfg = VersionStoreConfig {
            versions_root: PathBuf::from("ok"),
            max_blob_bytes: 0,
            ..VersionStoreConfig::default()
        };
        assert!(matches!(
            VersionStore::new(bad_blob_cfg),
            Err(VersioningError::ResourceLimitExceeded(_))
        ));

        let root = TempDirGuard::new("full-life");
        let store = VersionStore::new(VersionStoreConfig::with_versions_root(root.path()))
            .expect("valid store");
        let doc_key = VersionDocKey::from_stable_id("lifecycle-doc").expect("key");
        assert!(
            store
                .list_versions(&doc_key)
                .expect("empty list")
                .is_empty()
        );
        assert!(matches!(
            store.load_version_bytes(&doc_key, "ver_000001_aaaaaaaa"),
            Err(VersioningError::VersionNotFound(_))
        ));

        let b1 = minimal_docx_bytes("Version One");
        let b2 = minimal_docx_bytes("Version Two");
        let out1 = store
            .save_named_version(&SnapshotInput {
                doc_key: &doc_key,
                source_display_name: Some("Report.docx"),
                author: "Alice",
                label: Some("Milestone 1"),
                created_epoch_secs: 100,
                docx_bytes: &b1,
            })
            .expect("save named");
        assert!(!out1.deduplicated);

        let dedup = store
            .record_auto_save(&SnapshotInput {
                doc_key: &doc_key,
                source_display_name: Some("Report.docx"),
                author: "Alice",
                label: None,
                created_epoch_secs: 105,
                docx_bytes: &b1,
            })
            .expect("dedup auto save");
        assert!(dedup.deduplicated);

        let renamed = store
            .rename_version(&doc_key, &out1.entry.version_id, "Renamed M1")
            .expect("rename");
        assert_eq!(renamed.label.as_deref(), Some("Renamed M1"));

        let unpinned = store
            .set_pinned(&doc_key, &out1.entry.version_id, false)
            .expect("unpin");
        assert!(!unpinned.pinned);

        let restored_copy = store
            .restore_as_copy(&doc_key, &out1.entry.version_id)
            .expect("restore copy");
        assert!(restored_copy.safety_snapshot.is_none());

        let restored_cur = store
            .restore_into_current(
                &doc_key,
                &out1.entry.version_id,
                &SnapshotInput {
                    doc_key: &doc_key,
                    source_display_name: Some("Report.docx"),
                    author: "Bob",
                    label: None,
                    created_epoch_secs: 200,
                    docx_bytes: &b2,
                },
            )
            .expect("restore into current");
        assert!(restored_cur.safety_snapshot.is_some());
        assert!(
            store
                .load_version_package(&doc_key, &out1.entry.version_id)
                .is_ok()
        );

        let list = store.list_versions(&doc_key).expect("list");
        assert_eq!(list.len(), 2);

        // Tamper blob file to trigger CorruptBlob verification failure.
        let blob_path = root
            .path()
            .join(doc_key.as_str())
            .join("blobs")
            .join(format!("{}.docx", out1.entry.sha256_hex));
        fs::write(&blob_path, b"tampered").expect("tamper blob");
        assert!(matches!(
            store.load_version_bytes(&doc_key, &out1.entry.version_id),
            Err(VersioningError::CorruptBlob(_))
        ));

        store
            .delete_version(&doc_key, &out1.entry.version_id)
            .expect("delete version");
        assert_eq!(
            store.list_versions(&doc_key).expect("after delete").len(),
            1
        );
    }
}
