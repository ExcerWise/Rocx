use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File, OpenOptions};
use std::io::{ErrorKind, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use rocx_contracts::{ResourceLimits, RevisionId};
use rocx_store::OoxmlPackage;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::error::RecoveryError;
use crate::limits::{
    DEFAULT_AUTORECOVER_INTERVAL_SECS, DEFAULT_MAX_GENERATIONS, MAX_AUTORECOVER_INTERVAL_SECS,
    MAX_GENERATION_FILES_PER_DOC, MAX_GENERATIONS, MAX_META_JSON_BYTES, MAX_PROFILE_RECOVERY_BYTES,
    MAX_SCAN_DIR_ENTRIES, MAX_SNAPSHOT_BYTES, MAX_SOURCE_NAME_BYTES,
};
use crate::lock::{
    DocumentId, DocumentLock, check_existing_lock_path, ensure_safe_dir, lock_file_path,
    validate_existing_safe_dir, verify_existing_regular_file,
};

const READ_PREALLOC_CAP_BYTES: usize = 64 * 1024;
const ORIGINAL_BACKUP_FILE: &str = "original.bak";
const ORIGINAL_META_FILE: &str = "original.meta.json";
const MAX_FORMAT_ID_LEN: usize = 64;
static TEMP_FILE_SEQ: AtomicU64 = AtomicU64::new(0);

/// Configuration bounds governing AutoRecover flush cadence, retention, and disk caps.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RecoveryConfig {
    /// Minimum flush interval between periodic dirty-document snapshots.
    pub interval: Duration,
    /// Maximum number of verified snapshot generations kept per document (`1..=16`).
    pub max_generations: usize,
    /// Maximum serialized `.docx` byte size permitted for one snapshot (`1..=256 MiB`).
    pub max_snapshot_bytes: usize,
    /// Maximum aggregate byte size permitted across the entire recovery folder (`1..=2 GiB`).
    pub max_profile_bytes: u64,
}

impl Default for RecoveryConfig {
    fn default() -> Self {
        Self {
            interval: Duration::from_secs(DEFAULT_AUTORECOVER_INTERVAL_SECS),
            max_generations: DEFAULT_MAX_GENERATIONS,
            max_snapshot_bytes: MAX_SNAPSHOT_BYTES,
            max_profile_bytes: MAX_PROFILE_RECOVERY_BYTES,
        }
    }
}

impl RecoveryConfig {
    /// Validates all fields against hard safety limits (`1..=MAX_*`).
    pub fn validate(&self) -> Result<(), RecoveryError> {
        if self.interval.is_zero()
            || self.interval > Duration::from_secs(MAX_AUTORECOVER_INTERVAL_SECS)
        {
            return Err(RecoveryError::InvalidConfig(format!(
                "interval {:?} must be between 1ns and {MAX_AUTORECOVER_INTERVAL_SECS}s",
                self.interval
            )));
        }
        if self.max_generations == 0 || self.max_generations > MAX_GENERATIONS {
            return Err(RecoveryError::InvalidConfig(format!(
                "max_generations {} must be in 1..={MAX_GENERATIONS}",
                self.max_generations
            )));
        }
        if self.max_snapshot_bytes == 0 || self.max_snapshot_bytes > MAX_SNAPSHOT_BYTES {
            return Err(RecoveryError::InvalidConfig(format!(
                "max_snapshot_bytes {} must be in 1..={MAX_SNAPSHOT_BYTES}",
                self.max_snapshot_bytes
            )));
        }
        if self.max_profile_bytes == 0 || self.max_profile_bytes > MAX_PROFILE_RECOVERY_BYTES {
            return Err(RecoveryError::InvalidConfig(format!(
                "max_profile_bytes {} must be in 1..={MAX_PROFILE_RECOVERY_BYTES}",
                self.max_profile_bytes
            )));
        }
        Ok(())
    }

    fn effective_snapshot_cap(&self) -> usize {
        self.max_snapshot_bytes.clamp(1, MAX_SNAPSHOT_BYTES)
    }

    fn effective_profile_cap(&self) -> u64 {
        self.max_profile_bytes.clamp(1, MAX_PROFILE_RECOVERY_BYTES)
    }

    fn effective_max_generations(&self) -> usize {
        self.max_generations.clamp(1, MAX_GENERATIONS)
    }
}

/// Compact metadata describing one committed snapshot generation on disk.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SnapshotMeta {
    /// Monotonic 1-based generation number (`gen-<NNNNNN>`).
    #[serde(alias = "gen")]
    pub generation: u64,
    /// Monotonic document [`RevisionId`] serialized in this snapshot.
    pub revision: u64,
    /// Lowercase 64-character SHA-256 hex digest of the `.docx` snapshot payload.
    pub sha256_hex: Box<str>,
    /// Original document display name preserved for restore-as-untitled prompts.
    pub source_name: Option<Box<str>>,
    /// Unix epoch timestamp in seconds when this snapshot was created.
    pub timestamp_epoch_secs: u64,
    /// Exact byte length of the corresponding `gen-<NNNNNN>.docx` payload.
    pub byte_len: u64,
}

/// Summary of an unlocked recoverable document discovered during [`RecoveryStore::scan_recoverable`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecoverableDraft {
    /// Validated document identifier.
    pub doc_id: DocumentId,
    /// Metadata of the newest verified committed generation.
    pub meta: SnapshotMeta,
    /// Number of committed generation pairs present in the document's folder.
    pub generation_count: usize,
    /// `true` when a verified untouched original-document backup (`original.bak`) also exists.
    pub has_original_backup: bool,
    /// Non-fatal fallback warnings emitted when newer generations were corrupt or incomplete.
    pub warnings: Vec<String>,
}

/// Metadata describing the preserved copy of the untouched original document while editing.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OriginalBackupMeta {
    /// Source document format identifier (`"docx"`, `"odt"`, `"rtf"`, etc.).
    pub format_id: Box<str>,
    /// Lowercase 64-character SHA-256 hex digest of `original.bak`.
    pub sha256_hex: Box<str>,
    /// Exact byte length of `original.bak`.
    pub byte_len: u64,
    /// Unix epoch timestamp in seconds when this backup was captured.
    pub timestamp_epoch_secs: u64,
    /// Original document display name, if known.
    pub source_name: Option<Box<str>>,
}

/// Verified raw bytes and metadata returned by [`RecoveryStore::read_original_backup`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RestoredOriginalBackup {
    /// Validated document identifier.
    pub doc_id: DocumentId,
    /// Exact original file bytes captured before editing.
    pub bytes: Vec<u8>,
    /// Verified metadata of the original backup.
    pub meta: OriginalBackupMeta,
}

/// Verified package and metadata returned by [`RecoveryStore::restore_draft`].
#[derive(Debug, Clone)]
pub struct RecoveryRestoreResult {
    /// Validated document identifier of the restored draft.
    pub doc_id: DocumentId,
    /// Decoded and verified canonical OOXML package.
    pub package: OoxmlPackage,
    /// Metadata of the verified generation that was restored.
    pub meta: SnapshotMeta,
    /// Non-fatal fallback notices recorded when a newer generation failed verification.
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum GenFileKind {
    Docx,
    Meta,
}

#[derive(Debug, Default)]
struct GenerationSlot {
    docx_path: Option<PathBuf>,
    meta_path: Option<PathBuf>,
}

struct DocDirInventory {
    generations: BTreeMap<u64, GenerationSlot>,
    max_generation: u64,
    temp_files: Vec<PathBuf>,
}

pub(crate) struct VerifiedOriginalBackup {
    pub(crate) meta: OriginalBackupMeta,
    pub(crate) bytes: Option<Vec<u8>>,
}

struct InspectedGeneration {
    meta: SnapshotMeta,
    package: Option<OoxmlPackage>,
    generation_count: usize,
    warnings: Vec<String>,
}

/// Bounded atomic AutoRecover storage manager backed by `<recovery_dir>/<doc_id>/`.
#[derive(Debug, Clone)]
pub struct RecoveryStore {
    recovery_dir: PathBuf,
    config: RecoveryConfig,
}

struct PreparedSnapshot {
    bytes: Vec<u8>,
    sha256_hex: Box<str>,
    snap_cap: usize,
}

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

    fn prepare_snapshot(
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

    fn write_prepared_snapshot_with_lock(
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

    fn doc_dir(&self, doc_id: &DocumentId) -> PathBuf {
        self.recovery_dir.join(doc_id.as_str())
    }

    fn enforce_pre_write_profile_budget(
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

    fn prune_doc_generations(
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

    fn inspect_doc_generations(
        &self,
        doc_id: &DocumentId,
        decode_package: bool,
    ) -> Result<Option<InspectedGeneration>, RecoveryError> {
        let doc_dir = self.doc_dir(doc_id);
        if !validate_existing_safe_dir(&doc_dir)? {
            return Ok(None);
        }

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

pub(crate) struct StageTempFile {
    path: PathBuf,
    armed: bool,
}

impl StageTempFile {
    pub(crate) fn create_and_write(
        dir: &Path,
        suffix: &str,
        bytes: &[u8],
    ) -> Result<Self, RecoveryError> {
        let seq = TEMP_FILE_SEQ.fetch_add(1, Ordering::Relaxed);
        let path = dir.join(format!("tmp-{}-{seq}.{suffix}", std::process::id()));
        let mut opts = OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        let mut file = opts.open(&path)?;
        let staged = Self {
            path: path.clone(),
            armed: true,
        };
        file.write_all(bytes)?;
        file.flush()?;
        file.sync_all()?;
        drop(file);
        Ok(staged)
    }

    fn path(&self) -> &Path {
        &self.path
    }

    pub(crate) fn persist(mut self, dest: &Path) -> Result<(), RecoveryError> {
        fs::rename(&self.path, dest)?;
        self.armed = false;
        Ok(())
    }
}

impl Drop for StageTempFile {
    fn drop(&mut self) {
        if self.armed {
            let _ = fs::remove_file(&self.path);
        }
    }
}

fn verify_staged_raw_file(
    staged_path: &Path,
    expected_bytes: &[u8],
    expected_sha256: &str,
    snap_cap: usize,
) -> Result<Vec<u8>, RecoveryError> {
    let meta = verify_existing_regular_file(staged_path)?;
    if meta.len() > snap_cap as u64 {
        return Err(RecoveryError::LimitExceeded(format!(
            "staged snapshot size {} exceeds limit {snap_cap}",
            meta.len()
        )));
    }
    let read_back = read_file_bounded(staged_path, snap_cap)?;
    if read_back.len() != expected_bytes.len() {
        return Err(RecoveryError::VerificationFailed(
            staged_path.display().to_string(),
            "staged file length mismatch after fsync".to_owned(),
        ));
    }
    let actual_sha = sha256_hex_str(&read_back);
    if actual_sha != expected_sha256 {
        return Err(RecoveryError::VerificationFailed(
            staged_path.display().to_string(),
            "staged file SHA-256 mismatch after fsync".to_owned(),
        ));
    }
    Ok(read_back)
}

fn verify_staged_docx_file(
    staged_path: &Path,
    expected_bytes: &[u8],
    expected_sha256: &str,
    snap_cap: usize,
) -> Result<(), RecoveryError> {
    let read_back = verify_staged_raw_file(staged_path, expected_bytes, expected_sha256, snap_cap)?;
    let _ = OoxmlPackage::from_bytes(&read_back, &ResourceLimits::DEFAULT)?;
    Ok(())
}

fn validate_format_id(format_id: &str) -> Result<(), RecoveryError> {
    if format_id.is_empty()
        || format_id.len() > MAX_FORMAT_ID_LEN
        || format_id.chars().any(char::is_control)
    {
        return Err(RecoveryError::InvalidConfig(
            "original backup format_id must be 1..=64 non-control chars".to_owned(),
        ));
    }
    Ok(())
}

fn encode_original_meta_checked(meta: &OriginalBackupMeta) -> Result<Vec<u8>, RecoveryError> {
    let bytes = serde_json::to_vec(meta)?;
    if bytes.len() > MAX_META_JSON_BYTES {
        return Err(RecoveryError::LimitExceeded(format!(
            "original metadata JSON length {} exceeds MAX_META_JSON_BYTES {MAX_META_JSON_BYTES}",
            bytes.len()
        )));
    }
    Ok(bytes)
}

fn validate_original_meta(meta: &OriginalBackupMeta, snap_cap: usize) -> Result<(), RecoveryError> {
    validate_format_id(&meta.format_id)?;
    if meta.byte_len > snap_cap as u64 {
        return Err(RecoveryError::LimitExceeded(format!(
            "original backup byte_len {} exceeds {snap_cap}",
            meta.byte_len
        )));
    }
    if meta.sha256_hex.len() != 64 || !meta.sha256_hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(RecoveryError::VerificationFailed(
            ORIGINAL_META_FILE.to_owned(),
            "original backup sha256_hex is malformed".to_owned(),
        ));
    }
    validate_source_name(meta.source_name.as_deref())
}

fn verify_committed_generation(
    expected_gen: u64,
    docx_path: &Path,
    meta_path: &Path,
    snap_cap: usize,
    decode_package: bool,
) -> Result<(SnapshotMeta, Option<OoxmlPackage>), String> {
    let meta_fs = verify_existing_regular_file(meta_path).map_err(|e| e.to_string())?;
    if meta_fs.len() > MAX_META_JSON_BYTES as u64 {
        return Err(format!(
            "metadata file size {} exceeds MAX_META_JSON_BYTES {MAX_META_JSON_BYTES}",
            meta_fs.len()
        ));
    }
    let meta_bytes =
        read_file_bounded(meta_path, MAX_META_JSON_BYTES).map_err(|e| e.to_string())?;
    let meta: SnapshotMeta = serde_json::from_slice(&meta_bytes).map_err(|e| e.to_string())?;
    validate_loaded_meta(&meta, expected_gen, snap_cap)?;

    let docx_fs = verify_existing_regular_file(docx_path).map_err(|e| e.to_string())?;
    if docx_fs.len() > snap_cap as u64 {
        return Err(format!(
            "snapshot file size {} exceeds limit {snap_cap}",
            docx_fs.len()
        ));
    }
    if docx_fs.len() != meta.byte_len {
        return Err(format!(
            "snapshot byte length {} does not match metadata byte_len {}",
            docx_fs.len(),
            meta.byte_len
        ));
    }

    let docx_bytes = read_file_bounded(docx_path, snap_cap).map_err(|e| e.to_string())?;
    if docx_bytes.len() as u64 != meta.byte_len {
        return Err("snapshot read length mismatch".to_owned());
    }

    let actual_sha = sha256_hex_str(&docx_bytes);
    if !actual_sha.eq_ignore_ascii_case(&meta.sha256_hex) {
        return Err("snapshot SHA-256 checksum mismatch".to_owned());
    }

    let (pkg, _warnings) = OoxmlPackage::from_bytes(&docx_bytes, &ResourceLimits::DEFAULT)
        .map_err(|e| format!("corrupt OOXML package: {e}"))?;
    let returned_pkg = if decode_package { Some(pkg) } else { None };
    Ok((meta, returned_pkg))
}

fn validate_loaded_meta(
    meta: &SnapshotMeta,
    expected_gen: u64,
    snap_cap: usize,
) -> Result<(), String> {
    if meta.generation != expected_gen {
        return Err(format!(
            "metadata generation {} does not match filename generation {expected_gen}",
            meta.generation
        ));
    }
    if meta.byte_len == 0 || meta.byte_len > snap_cap as u64 {
        return Err(format!(
            "metadata byte_len {} outside 1..={snap_cap}",
            meta.byte_len
        ));
    }
    if meta.sha256_hex.len() != 64 || !meta.sha256_hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err("metadata sha256_hex is malformed".to_owned());
    }
    if let Some(name) = meta.source_name.as_deref()
        && let Err(err) = validate_source_name(Some(name))
    {
        return Err(err.to_string());
    }
    Ok(())
}

fn validate_source_name(source_name: Option<&str>) -> Result<(), RecoveryError> {
    let Some(name) = source_name else {
        return Ok(());
    };
    if name.len() > MAX_SOURCE_NAME_BYTES {
        return Err(RecoveryError::LimitExceeded(format!(
            "source_name length {} exceeds {MAX_SOURCE_NAME_BYTES}",
            name.len()
        )));
    }
    if name.chars().any(char::is_control) {
        return Err(RecoveryError::InvalidConfig(
            "source_name cannot contain control characters".to_owned(),
        ));
    }
    Ok(())
}

fn read_file_bounded(path: &Path, max_bytes: usize) -> Result<Vec<u8>, RecoveryError> {
    let file = File::open(path)?;
    let hint = file
        .metadata()
        .map(|m| usize::try_from(m.len()).unwrap_or(max_bytes))
        .unwrap_or(0)
        .min(max_bytes)
        .min(READ_PREALLOC_CAP_BYTES);
    let mut buf = Vec::with_capacity(hint);
    let mut limited = file.take((max_bytes as u64).saturating_add(1));
    limited.read_to_end(&mut buf)?;
    if buf.len() > max_bytes {
        return Err(RecoveryError::LimitExceeded(format!(
            "file {} exceeds bounded read cap {max_bytes}",
            path.display()
        )));
    }
    Ok(buf)
}

fn encode_snapshot_meta_checked(
    generation: u64,
    revision: RevisionId,
    sha256_hex: Box<str>,
    source_name: Option<&str>,
    byte_len: u64,
) -> Result<Vec<u8>, RecoveryError> {
    let meta = SnapshotMeta {
        generation,
        revision: revision.0,
        sha256_hex,
        source_name: source_name.map(Box::<str>::from),
        timestamp_epoch_secs: current_epoch_secs(),
        byte_len,
    };
    encode_snapshot_meta_checked_from_meta(&meta)
}

fn encode_snapshot_meta_checked_from_meta(meta: &SnapshotMeta) -> Result<Vec<u8>, RecoveryError> {
    let meta_bytes = serde_json::to_vec(meta)?;
    if meta_bytes.len() > MAX_META_JSON_BYTES {
        return Err(RecoveryError::LimitExceeded(format!(
            "metadata JSON length {} exceeds MAX_META_JSON_BYTES {MAX_META_JSON_BYTES}",
            meta_bytes.len()
        )));
    }
    Ok(meta_bytes)
}

#[cfg(windows)]
fn is_transient_delete_error(err: &std::io::Error) -> bool {
    const ERROR_ACCESS_DENIED: i32 = 5;
    const ERROR_SHARING_VIOLATION: i32 = 32;
    matches!(
        err.raw_os_error(),
        Some(ERROR_ACCESS_DENIED | ERROR_SHARING_VIOLATION)
    )
}

#[cfg(not(windows))]
fn is_transient_delete_error(_err: &std::io::Error) -> bool {
    false
}

fn retry_on_transient_delete<T, F>(mut op: F) -> Result<Option<T>, RecoveryError>
where
    F: FnMut() -> std::io::Result<T>,
{
    const MAX_RETRIES: usize = 8;
    for attempt in 0..MAX_RETRIES {
        match op() {
            Ok(val) => return Ok(Some(val)),
            Err(err) if err.kind() == ErrorKind::NotFound => return Ok(None),
            Err(err) if attempt + 1 < MAX_RETRIES && is_transient_delete_error(&err) => {
                if attempt < 4 {
                    std::thread::yield_now();
                } else {
                    std::thread::sleep(Duration::from_millis(1));
                }
            }
            Err(err) => return Err(RecoveryError::Io(err)),
        }
    }
    Ok(None)
}

fn read_dir_or_none(dir: &Path) -> Result<Option<fs::ReadDir>, RecoveryError> {
    retry_on_transient_delete(|| fs::read_dir(dir))
}

fn next_dir_entry(
    entry: std::io::Result<fs::DirEntry>,
) -> Result<Option<fs::DirEntry>, RecoveryError> {
    match entry {
        Ok(item) => Ok(Some(item)),
        Err(err) if err.kind() == ErrorKind::NotFound => Ok(None),
        Err(err) => Err(RecoveryError::Io(err)),
    }
}

fn dir_entry_file_type(entry: &fs::DirEntry) -> Result<Option<fs::FileType>, RecoveryError> {
    retry_on_transient_delete(|| entry.file_type())
}

fn dir_entry_len_or_zero(entry: &fs::DirEntry) -> Result<u64, RecoveryError> {
    Ok(retry_on_transient_delete(|| entry.metadata())?.map_or(0, |meta| meta.len()))
}

fn is_symlink_by_lstat(path: &Path) -> Result<Option<bool>, RecoveryError> {
    Ok(retry_on_transient_delete(|| fs::symlink_metadata(path))?
        .map(|meta| meta.file_type().is_symlink()))
}

fn collect_doc_subdirs(recovery_dir: &Path) -> Result<BTreeSet<DocumentId>, RecoveryError> {
    let mut ids = BTreeSet::new();
    let Some(entries) = read_dir_or_none(recovery_dir)? else {
        return Ok(ids);
    };
    let mut count = 0usize;
    for raw_entry in entries {
        count += 1;
        if count > MAX_SCAN_DIR_ENTRIES {
            return Err(RecoveryError::LimitExceeded(format!(
                "recovery directory entry count exceeds {MAX_SCAN_DIR_ENTRIES}"
            )));
        }
        let Some(entry) = next_dir_entry(raw_entry)? else {
            continue;
        };
        let Some(file_type) = dir_entry_file_type(&entry)? else {
            continue;
        };
        if file_type.is_symlink() || !file_type.is_dir() {
            continue;
        }
        if is_symlink_by_lstat(&entry.path())? != Some(false) {
            continue;
        }
        if let Some(name) = entry.file_name().to_str()
            && let Ok(doc_id) = DocumentId::new(name)
        {
            ids.insert(doc_id);
        }
    }
    Ok(ids)
}

fn scan_doc_dir(doc_dir: &Path) -> Result<DocDirInventory, RecoveryError> {
    let mut generations: BTreeMap<u64, GenerationSlot> = BTreeMap::new();
    let mut max_generation = 0u64;
    let mut temp_files = Vec::new();
    let Some(entries) = read_dir_or_none(doc_dir)? else {
        return Ok(DocDirInventory {
            generations,
            max_generation,
            temp_files,
        });
    };
    let mut count = 0usize;

    for raw_entry in entries {
        count += 1;
        if count > MAX_GENERATION_FILES_PER_DOC {
            return Err(RecoveryError::LimitExceeded(format!(
                "document recovery folder {} exceeds {MAX_GENERATION_FILES_PER_DOC} entries",
                doc_dir.display()
            )));
        }
        let Some(entry) = next_dir_entry(raw_entry)? else {
            continue;
        };
        let Some(file_type) = dir_entry_file_type(&entry)? else {
            continue;
        };
        if file_type.is_symlink() || !file_type.is_file() {
            continue;
        }
        let path = entry.path();
        if is_symlink_by_lstat(&path)? != Some(false) {
            continue;
        }
        let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
            continue;
        };
        if name.starts_with("tmp-") && name.ends_with(".part") {
            temp_files.push(path);
            continue;
        }
        if name == ORIGINAL_BACKUP_FILE || name == ORIGINAL_META_FILE {
            // Original backup pair is preserved independently of generation pruning.
            continue;
        }
        if let Some((gen_num, kind)) = parse_generation_file(&name) {
            max_generation = max_generation.max(gen_num);
            let slot = generations.entry(gen_num).or_default();
            match kind {
                GenFileKind::Docx => slot.docx_path = Some(path),
                GenFileKind::Meta => slot.meta_path = Some(path),
            }
        }
    }

    Ok(DocDirInventory {
        generations,
        max_generation,
        temp_files,
    })
}

#[derive(Clone, Copy)]
enum PendingWrite {
    Snapshot,
    Original,
}

impl PendingWrite {
    // Older generations can be pruned for a snapshot. A backup only
    // replaces the original pair and must leave every generation intact.
    fn replaces(self, name: &str) -> bool {
        match self {
            Self::Snapshot => parse_generation_file(name).is_some(),
            Self::Original => matches!(name, ORIGINAL_BACKUP_FILE | ORIGINAL_META_FILE),
        }
    }
}

fn compute_recovery_dir_bytes(
    recovery_dir: &Path,
    pending: Option<(&DocumentId, PendingWrite)>,
) -> Result<u64, RecoveryError> {
    if !validate_existing_safe_dir(recovery_dir)? {
        return Ok(0);
    }
    let Some(entries) = read_dir_or_none(recovery_dir)? else {
        return Ok(0);
    };
    let mut total = 0u64;
    let mut entries_seen = 0usize;
    for raw_entry in entries {
        entries_seen += 1;
        if entries_seen > MAX_SCAN_DIR_ENTRIES {
            return Err(RecoveryError::LimitExceeded(format!(
                "recovery directory entry count exceeds {MAX_SCAN_DIR_ENTRIES}"
            )));
        }
        let Some(entry) = next_dir_entry(raw_entry)? else {
            continue;
        };
        let Some(ft) = dir_entry_file_type(&entry)? else {
            continue;
        };
        if ft.is_symlink() {
            continue;
        }
        let entry_path = entry.path();
        if is_symlink_by_lstat(&entry_path)? != Some(false) {
            continue;
        }
        if ft.is_file() {
            total = total.saturating_add(dir_entry_len_or_zero(&entry)?);
        } else if ft.is_dir() {
            let write = pending
                .filter(|(doc, _)| entry.file_name().to_str() == Some(doc.as_str()))
                .map(|(_, write)| write);
            total = total.saturating_add(sum_subdir_file_bytes(&entry_path, write)?);
        }
    }
    Ok(total)
}

fn sum_subdir_file_bytes(dir: &Path, pending: Option<PendingWrite>) -> Result<u64, RecoveryError> {
    let mut total = 0u64;
    let mut count = 0usize;
    let Some(entries) = read_dir_or_none(dir)? else {
        return Ok(0);
    };
    for raw_entry in entries {
        count += 1;
        if count > MAX_GENERATION_FILES_PER_DOC {
            return Err(RecoveryError::LimitExceeded(format!(
                "document recovery folder {} exceeds {MAX_GENERATION_FILES_PER_DOC} entries",
                dir.display()
            )));
        }
        let Some(entry) = next_dir_entry(raw_entry)? else {
            continue;
        };
        let Some(ft) = dir_entry_file_type(&entry)? else {
            continue;
        };
        if ft.is_symlink() || !ft.is_file() {
            continue;
        }
        if is_symlink_by_lstat(&entry.path())? != Some(false) {
            continue;
        }
        if pending.is_some_and(|write| {
            entry
                .file_name()
                .to_str()
                .is_some_and(|name| write.replaces(name))
        }) {
            continue;
        }
        total = total.saturating_add(dir_entry_len_or_zero(&entry)?);
    }
    Ok(total)
}

fn generation_pair_size(generations: &BTreeMap<u64, GenerationSlot>, gen_num: u64) -> u64 {
    let Some(slot) = generations.get(&gen_num) else {
        return 0;
    };
    let docx_len = slot
        .docx_path
        .as_ref()
        .and_then(|p| fs::metadata(p).ok())
        .map_or(0, |m| m.len());
    let meta_len = slot
        .meta_path
        .as_ref()
        .and_then(|p| fs::metadata(p).ok())
        .map_or(0, |m| m.len());
    docx_len.saturating_add(meta_len)
}

fn remove_generation_pair(slot: &GenerationSlot) -> Result<(), RecoveryError> {
    for path in [&slot.docx_path, &slot.meta_path].into_iter().flatten() {
        if let Err(err) = fs::remove_file(path)
            && err.kind() != ErrorKind::NotFound
        {
            return Err(err.into());
        }
    }
    Ok(())
}

fn remove_paths(paths: &[PathBuf]) {
    for path in paths {
        let _ = fs::remove_file(path);
    }
}

fn parse_generation_file(file_name: &str) -> Option<(u64, GenFileKind)> {
    let rest = file_name.strip_prefix("gen-")?;
    if let Some(digits) = rest.strip_suffix(".docx") {
        if digits.len() >= 6 && digits.bytes().all(|b| b.is_ascii_digit()) {
            return digits
                .parse::<u64>()
                .ok()
                .filter(|&g| g >= 1)
                .map(|g| (g, GenFileKind::Docx));
        }
    } else if let Some(digits) = rest.strip_suffix(".meta.json")
        && digits.len() >= 6
        && digits.bytes().all(|b| b.is_ascii_digit())
    {
        return digits
            .parse::<u64>()
            .ok()
            .filter(|&g| g >= 1)
            .map(|g| (g, GenFileKind::Meta));
    }
    None
}

fn generation_docx_name(gen_num: u64) -> String {
    format!("gen-{gen_num:06}.docx")
}

fn generation_meta_name(gen_num: u64) -> String {
    format!("gen-{gen_num:06}.meta.json")
}

fn sha256_hex_str(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let digest = Sha256::digest(bytes);
    let mut out = String::with_capacity(64);
    for byte in digest {
        out.push(HEX[(byte >> 4) as usize] as char);
        out.push(HEX[(byte & 0x0F) as usize] as char);
    }
    out
}

pub(crate) fn current_epoch_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

fn sync_dir_best_effort(dir: &Path) {
    #[cfg(unix)]
    if let Ok(handle) = File::open(dir) {
        let _ = handle.sync_all();
    }
    #[cfg(not(unix))]
    let _ = dir;
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::Duration;

    use rocx_contracts::RevisionId;
    use rocx_store::{OoxmlPackage, TreeDocOp, TreeDocumentStore};

    use super::{
        DocumentId, GenFileKind, RecoveryConfig, RecoveryError, RecoveryStore,
        parse_generation_file, sha256_hex_str,
    };
    use crate::limits::{
        MAX_AUTORECOVER_INTERVAL_SECS, MAX_GENERATIONS, MAX_PROFILE_RECOVERY_BYTES,
        MAX_SNAPSHOT_BYTES,
    };

    static STORE_TEST_SEQ: AtomicU64 = AtomicU64::new(0);

    struct StoreTempDir(PathBuf);

    impl StoreTempDir {
        fn new(tag: &str) -> Self {
            let seq = STORE_TEST_SEQ.fetch_add(1, Ordering::Relaxed);
            let p = std::env::temp_dir().join(format!(
                "rust-docx-recstore-unit-{tag}-{}-{seq}",
                std::process::id()
            ));
            let _ = fs::remove_dir_all(&p);
            fs::create_dir_all(&p).expect("mkdir");
            Self(p)
        }
    }

    impl Drop for StoreTempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn pkg_with_text(text: &str) -> OoxmlPackage {
        let mut store = TreeDocumentStore::new(OoxmlPackage::new_blank());
        let p = store.index().paragraphs()[0];
        store
            .transact([TreeDocOp::InsertText {
                paragraph_id: p,
                offset: 0,
                text: text.to_owned(),
            }])
            .expect("edit");
        store.snapshot()
    }

    #[test]
    fn recovery_config_validation_and_filename_parsers_reject_invalid_inputs() {
        assert!(RecoveryConfig::default().validate().is_ok());

        let invalid_cases = [
            RecoveryConfig {
                interval: Duration::ZERO,
                ..RecoveryConfig::default()
            },
            RecoveryConfig {
                interval: Duration::from_secs(MAX_AUTORECOVER_INTERVAL_SECS + 1),
                ..RecoveryConfig::default()
            },
            RecoveryConfig {
                max_generations: 0,
                ..RecoveryConfig::default()
            },
            RecoveryConfig {
                max_generations: MAX_GENERATIONS + 1,
                ..RecoveryConfig::default()
            },
            RecoveryConfig {
                max_snapshot_bytes: 0,
                ..RecoveryConfig::default()
            },
            RecoveryConfig {
                max_snapshot_bytes: MAX_SNAPSHOT_BYTES + 1,
                ..RecoveryConfig::default()
            },
            RecoveryConfig {
                max_profile_bytes: 0,
                ..RecoveryConfig::default()
            },
            RecoveryConfig {
                max_profile_bytes: MAX_PROFILE_RECOVERY_BYTES + 1,
                ..RecoveryConfig::default()
            },
        ];
        for cfg in invalid_cases {
            assert!(matches!(
                cfg.validate(),
                Err(RecoveryError::InvalidConfig(_))
            ));
        }

        assert_eq!(
            parse_generation_file("gen-000001.docx"),
            Some((1, GenFileKind::Docx))
        );
        assert_eq!(
            parse_generation_file("gen-000012.meta.json"),
            Some((12, GenFileKind::Meta))
        );
        assert_eq!(parse_generation_file("gen-000000.docx"), None);
        assert_eq!(parse_generation_file("bad.txt"), None);
        assert_eq!(sha256_hex_str(b"").len(), 64);
    }

    #[test]
    fn recovery_store_lifecycle_prunes_falls_back_on_corruption_and_discards() {
        let tmp = StoreTempDir::new("lifecycle");
        let rec_dir = tmp.0.join("rec");
        let store = RecoveryStore::new(
            &rec_dir,
            RecoveryConfig {
                max_generations: 2,
                ..RecoveryConfig::default()
            },
        )
        .expect("store");
        assert_eq!(store.recovery_dir(), rec_dir.as_path());
        assert!(store.scan_recoverable().expect("empty scan").is_empty());

        let doc_id = DocumentId::new("draft_alpha").expect("doc id");
        assert!(matches!(
            store.restore_draft(&doc_id),
            Err(RecoveryError::DraftNotFound(_))
        ));

        for (idx, txt) in ["rev1", "rev2", "rev3"].into_iter().enumerate() {
            let rev = RevisionId((idx + 1) as u64);
            let pkg = pkg_with_text(txt);
            store
                .write_snapshot(&doc_id, rev, &pkg, Some("notes.docx"))
                .expect("write snapshot");
        }
        let drafts = store.scan_recoverable().expect("scan");
        assert_eq!(drafts.len(), 1);
        assert_eq!(drafts[0].generation_count, 2);

        // Corrupt newest generation payload to force fallback to older verified generation with warnings.
        let latest_gen_docx = rec_dir.join("draft_alpha").join("gen-000003.docx");
        fs::write(&latest_gen_docx, b"corrupted").expect("corrupt latest");
        let restored = store.restore_draft(&doc_id).expect("fallback restore");
        assert_eq!(restored.meta.generation, 2);
        assert!(!restored.warnings.is_empty());

        let held_lock = store.lock_document(&doc_id).expect("lock held");
        assert!(store.scan_recoverable().expect("skip locked").is_empty());
        drop(held_lock);

        store.discard_document(&doc_id).expect("discard");
        assert!(store.scan_recoverable().expect("post-discard").is_empty());
    }

    #[test]
    fn profile_cap_counts_retained_files_and_serializes_writers() {
        let tmp = StoreTempDir::new("shared-budget");
        let store = RecoveryStore::new(
            &tmp.0,
            RecoveryConfig {
                max_profile_bytes: 8192,
                ..RecoveryConfig::default()
            },
        )
        .unwrap();
        let results = std::thread::scope(|scope| {
            let write = |name| {
                store.write_original_backup(
                    &DocumentId::new(name).unwrap(),
                    &[0; 5000],
                    "txt",
                    None,
                )
            };
            let a = scope.spawn(move || write("a"));
            let b = scope.spawn(move || write("b"));
            [a.join().unwrap(), b.join().unwrap()]
        });
        assert_eq!(results.iter().filter(|r| r.is_ok()).count(), 1);
        assert_eq!(
            results
                .iter()
                .filter(|r| matches!(r, Err(RecoveryError::LimitExceeded(_))))
                .count(),
            1
        );
        let id = DocumentId::new(if results[0].is_ok() { "a" } else { "b" }).unwrap();
        let size = super::compute_recovery_dir_bytes(&tmp.0, None).unwrap();
        let spare = 8192 - size;
        let extra = tmp.0.join(id.as_str()).join("retained.bin");
        fs::write(&extra, vec![0; spare as usize]).unwrap();
        store
            .write_original_backup(&id, &[0; 5000], "txt", None)
            .unwrap();
        assert!(matches!(
            store.write_original_backup(&id, &[0; 5001], "txt", None),
            Err(RecoveryError::LimitExceeded(_))
        ));
        assert_eq!(
            super::compute_recovery_dir_bytes(&tmp.0, None).unwrap(),
            8192
        );
    }

    #[test]
    fn profile_cap_accounts_for_original_and_snapshot_in_both_orders() {
        for original_first in [true, false] {
            let tmp = StoreTempDir::new("combined-budget");
            let store = RecoveryStore::new(
                &tmp.0,
                RecoveryConfig {
                    max_profile_bytes: 8192,
                    ..RecoveryConfig::default()
                },
            )
            .unwrap();
            let id = DocumentId::new("draft").unwrap();
            let backup = || store.write_original_backup(&id, &[b'x'; 7500], "txt", None);
            let snapshot =
                || store.write_snapshot(&id, RevisionId(1), &OoxmlPackage::new_blank(), None);
            if original_first {
                backup().unwrap();
                backup().unwrap();
                assert!(matches!(snapshot(), Err(RecoveryError::LimitExceeded(_))));
                assert_eq!(
                    store
                        .read_original_backup(&id)
                        .unwrap()
                        .unwrap()
                        .bytes
                        .len(),
                    7500
                );
            } else {
                snapshot().unwrap();
                assert!(matches!(backup(), Err(RecoveryError::LimitExceeded(_))));
                store.restore_draft(&id).unwrap();
            }
        }
    }

    #[test]
    fn original_backup_roundtrips_detects_tampering_and_survives_pruning() {
        let tmp = StoreTempDir::new("orig-bak");
        let rec_dir = tmp.0.join("rec");
        let store = RecoveryStore::new(
            &rec_dir,
            RecoveryConfig {
                max_generations: 1,
                ..RecoveryConfig::default()
            },
        )
        .expect("store");
        let doc_id = DocumentId::new("orig_doc").expect("doc id");
        assert!(store.read_original_backup(&doc_id).expect("none").is_none());

        let orig_bytes = b"ORIGINAL_BYTES_PAYLOAD";
        let meta = store
            .write_original_backup(&doc_id, orig_bytes, "docx", Some("notes.docx"))
            .expect("write original backup");
        assert_eq!(meta.byte_len, orig_bytes.len() as u64);
        assert_eq!(meta.format_id.as_ref(), "docx");

        // Writing multiple snapshot generations prunes older generations but preserves original.bak.
        for r in 1..=3u64 {
            store
                .write_snapshot(
                    &doc_id,
                    RevisionId(r),
                    &pkg_with_text("edited"),
                    Some("notes.docx"),
                )
                .expect("write snapshot");
        }
        let drafts = store.scan_recoverable().expect("scan drafts");
        assert_eq!(drafts.len(), 1);
        assert!(drafts[0].has_original_backup);

        let restored = store
            .read_original_backup(&doc_id)
            .expect("read original")
            .expect("present");
        assert_eq!(restored.bytes, orig_bytes);

        let backups = store
            .scan_original_backups()
            .expect("scan original backups");
        assert_eq!(backups.len(), 1);
        assert_eq!(backups[0].0, doc_id);

        // Tampering with original.bak triggers SHA-256 verification failure.
        fs::write(
            rec_dir.join("orig_doc").join("original.bak"),
            b"TAMPERED_BYTES_PAYLOAD",
        )
        .expect("tamper");
        assert!(matches!(
            store.read_original_backup(&doc_id),
            Err(RecoveryError::VerificationFailed(_, _))
        ));
    }
}
