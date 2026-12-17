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

mod commit_snapshot_locked;

mod simulate_quota_evictions;
use self::simulate_quota_evictions::{
    check_lock_exists, collect_eviction_candidates, collect_other_doc_keys,
    commit_eviction_manifests, delete_entry_locked, find_newest_entry, gc_unreferenced_blobs,
    generate_version_id, inspect_blob_file, load_manifest_if_present, parse_and_validate_package,
    prepare_eviction_manifest, prevalidate_manifest_budget, prevalidate_target_doc_paths,
    prune_per_doc_unpinned, release_lock_preserving_existence, release_prepared_evictions,
    rollback_eviction_manifests, simulate_quota_evictions, sort_entries_newest_first,
    sum_candidate_and_other_bytes, sum_dir_blob_files, unique_blob_bytes, update_entry_locked,
    validate_config, validate_snapshot_input, verify_locked_quota_total, write_blob_if_needed,
};

#[cfg(test)]
mod tests;
