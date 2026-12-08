#![forbid(unsafe_code)]

//! Layer 3 local profile-directory version history store for `Rocx` ("Keep Standard").
//!
//! Stores content-addressed `.docx` snapshots, atomic schema-v1 manifests, and sibling OS
//! advisory file locks strictly under `<profile>/versions/<doc-key>/` without modifying user
//! `.docx` files.

pub mod error;
pub mod limits;
pub mod lock;
pub mod manifest;
pub mod store;

pub use error::VersioningError;
pub use limits::{
    MANIFEST_SCHEMA_VERSION, MAX_AUTHOR_NAME_BYTES, MAX_MANIFEST_BYTES,
    MAX_SOURCE_DISPLAY_NAME_BYTES, MAX_TOTAL_VERSIONS_BYTES, MAX_VERSION_BLOB_BYTES,
    MAX_VERSION_DOC_KEYS, MAX_VERSION_ID_BYTES, MAX_VERSION_LABEL_BYTES, MAX_VERSIONS_PER_DOC,
};
pub use lock::{VersionDocKey, VersionLock};
pub use manifest::{
    MANIFEST_FILE_NAME, VersionEntry, VersionKind, VersionManifest, atomic_write_verified,
    read_manifest, sha256_hex, validate_author, validate_sha256_hex, validate_source_display_name,
    validate_version_id, validate_version_label, write_manifest,
};
pub use store::{RecordOutcome, RestoreResult, SnapshotInput, VersionStore, VersionStoreConfig};
