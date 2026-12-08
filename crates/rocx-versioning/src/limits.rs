//! Hard resource, retention, and identifier bounds for local version history storage.

/// Maximum serialized `.docx` byte size permitted for one version blob (`128 MiB`).
pub const MAX_VERSION_BLOB_BYTES: u64 = 128 * 1024 * 1024;

/// Maximum number of unpinned versions retained per document before FIFO eviction (`64`).
pub const MAX_VERSIONS_PER_DOC: usize = 64;

/// Maximum aggregate version storage permitted across a profile directory (`2 GiB`).
pub const MAX_TOTAL_VERSIONS_BYTES: u64 = 2 * 1024 * 1024 * 1024;

/// Maximum UTF-8 byte length permitted for a version label (`256`).
pub const MAX_VERSION_LABEL_BYTES: usize = 256;

/// Maximum byte size permitted when reading or writing `manifest.json` (`2 MiB`).
pub const MAX_MANIFEST_BYTES: usize = 2 * 1024 * 1024;

/// Maximum number of document key directories inspected in a profile versions root (`4_096`).
pub const MAX_VERSION_DOC_KEYS: usize = 4_096;

/// Current on-disk schema version for `manifest.json` (`1`).
pub const MANIFEST_SCHEMA_VERSION: u32 = 1;

/// Maximum ASCII byte length permitted for a `VersionEntry::version_id` (`64`).
pub const MAX_VERSION_ID_BYTES: usize = 64;

/// Maximum UTF-8 byte length permitted for a `VersionEntry::author` (`256`).
pub const MAX_AUTHOR_NAME_BYTES: usize = 256;

/// Maximum UTF-8 byte length permitted for `VersionManifest::source_display_name` (`512`).
pub const MAX_SOURCE_DISPLAY_NAME_BYTES: usize = 512;
