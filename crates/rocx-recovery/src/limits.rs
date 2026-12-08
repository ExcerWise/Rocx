//! Hard resource, retention, and identifier bounds for crash AutoRecover storage.

/// Default interval between background AutoRecover flush checks (`10 seconds`).
pub const DEFAULT_AUTORECOVER_INTERVAL_SECS: u64 = 10;

/// Default number of verified snapshot generations retained per document (`2`).
pub const DEFAULT_MAX_GENERATIONS: usize = 2;

/// Maximum configurable snapshot generations retained per document (`16`).
pub const MAX_GENERATIONS: usize = 16;

/// Maximum configurable AutoRecover flush interval (`24 hours`).
pub const MAX_AUTORECOVER_INTERVAL_SECS: u64 = 86_400;

/// Maximum serialized byte size permitted for a single snapshot (`256 MiB`).
pub const MAX_SNAPSHOT_BYTES: usize = 256 * 1024 * 1024;

/// Maximum aggregate recovery storage permitted across a profile directory (`2 GiB`).
pub const MAX_PROFILE_RECOVERY_BYTES: u64 = 2 * 1024 * 1024 * 1024;

/// Maximum number of documents concurrently registered with one [`crate::RecoveryWorker`] (`256`).
pub const MAX_RECOVERY_DOCUMENTS: usize = 256;

/// Maximum byte size permitted when reading a `gen-*.meta.json` metadata file (`64 KiB`).
pub const MAX_META_JSON_BYTES: usize = 64 * 1024;

/// Maximum character/byte length permitted for a [`crate::DocumentId`] (`64`).
pub const MAX_DOCUMENT_ID_LEN: usize = 64;

/// Maximum UTF-8 byte length permitted for `SnapshotMeta::source_name` (`512`).
pub const MAX_SOURCE_NAME_BYTES: usize = 512;

/// Maximum directory entries inspected during a single `scan_recoverable` or budget walk (`4_096`).
pub const MAX_SCAN_DIR_ENTRIES: usize = 4_096;

/// Maximum generation entries inspected inside a single document recovery folder (`256`).
pub const MAX_GENERATION_FILES_PER_DOC: usize = 256;

/// Maximum serialized byte size permitted for a single PII-scrubbed crash report (`512 KiB`).
pub const MAX_CRASH_REPORT_BYTES: usize = 512 * 1024;

/// Maximum number of retained crash report files in `<profile>/crashes` (`32`).
pub const MAX_CRASH_REPORTS: usize = 32;

/// Maximum recent non-PII breadcrumbs embedded in a crash report (`16`).
pub const MAX_CRASH_BREADCRUMBS: usize = 16;
