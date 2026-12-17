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

mod prepared_snapshot_lock;

mod scan_doc_dir;
pub(crate) use self::scan_doc_dir::current_epoch_secs;
use self::scan_doc_dir::{
    collect_doc_subdirs, compute_recovery_dir_bytes, encode_original_meta_checked,
    encode_snapshot_meta_checked, encode_snapshot_meta_checked_from_meta, generation_docx_name,
    generation_meta_name, generation_pair_size, parse_generation_file, read_file_bounded,
    remove_generation_pair, remove_paths, scan_doc_dir, sha256_hex_str, sync_dir_best_effort,
    validate_format_id, validate_original_meta, validate_source_name, verify_committed_generation,
    verify_staged_docx_file, verify_staged_raw_file,
};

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

#[cfg(test)]
mod tests;
