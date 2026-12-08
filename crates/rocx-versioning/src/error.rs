use rocx_contracts::EngineError;
use rocx_store::StoreError;
use thiserror::Error;

/// Errors returned by `rocx-versioning` key derivation, locking, manifest, and snapshot store operations.
#[derive(Debug, Error)]
pub enum VersioningError {
    /// Document key failed lowercase 64-character SHA-256 hex or path derivation validation.
    #[error("invalid version doc key `{0}`")]
    InvalidDocKey(String),
    /// Version identifier failed strict `[A-Za-z0-9_-]{1,64}` validation.
    #[error("invalid version id `{0}`")]
    InvalidVersionId(String),
    /// Version label was empty, contained control characters, or exceeded [`crate::MAX_VERSION_LABEL_BYTES`].
    #[error("invalid version label: {0}")]
    InvalidLabel(String),
    /// Another active session or handle already holds the sibling OS advisory lock.
    #[error("version lock held for document `{0}`")]
    LockHeld(String),
    /// Requested version identifier does not exist in the document manifest.
    #[error("version not found: {0}")]
    VersionNotFound(String),
    /// On-disk `manifest.json` failed JSON decoding, schema version, doc key, or entry validation.
    #[error("corrupt version manifest: {0}")]
    CorruptManifest(String),
    /// Stored `.docx` version blob failed size, digest, or OOXML package verification.
    #[error("corrupt version blob: {0}")]
    CorruptBlob(String),
    /// Profile-wide or per-document pinned storage quota prevented storing a new version.
    #[error("version storage quota exceeded: {0}")]
    QuotaExceeded(String),
    /// Payload, manifest, or directory scan exceeded configured safety limits.
    #[error("versioning resource limit exceeded: {0}")]
    ResourceLimitExceeded(String),
    /// Filesystem path violated directory, filename, or symlink/reparse-point safety checks.
    #[error("unsafe versioning path: {0}")]
    PathUnsafe(String),
    /// Error lifted from canonical OOXML package decoding or validation.
    #[error(transparent)]
    Store(#[from] StoreError),
    /// Underlying filesystem I/O failure.
    #[error("versioning I/O error: {0}")]
    Io(#[from] std::io::Error),
}

impl From<EngineError> for VersioningError {
    fn from(err: EngineError) -> Self {
        match err {
            EngineError::ResourceLimitExceeded(msg) => Self::ResourceLimitExceeded(msg),
            other => Self::Store(StoreError::Contract(other)),
        }
    }
}

#[cfg(test)]
mod tests {
    use rocx_contracts::EngineError;
    use rocx_store::StoreError;

    use super::VersioningError;

    #[test]
    fn from_engine_error_and_display_cover_all_variants() {
        let limit = VersioningError::from(EngineError::ResourceLimitExceeded("cap".to_owned()));
        assert!(matches!(limit, VersioningError::ResourceLimitExceeded(_)));
        let other = VersioningError::from(EngineError::InvalidIdentifier("bad".to_owned()));
        assert!(matches!(
            other,
            VersioningError::Store(StoreError::Contract(_))
        ));

        let errs = [
            VersioningError::InvalidDocKey("k".to_owned()),
            VersioningError::InvalidVersionId("v".to_owned()),
            VersioningError::InvalidLabel("l".to_owned()),
            VersioningError::LockHeld("d".to_owned()),
            VersioningError::VersionNotFound("missing".to_owned()),
            VersioningError::CorruptManifest("json".to_owned()),
            VersioningError::CorruptBlob("sha".to_owned()),
            VersioningError::QuotaExceeded("quota".to_owned()),
            VersioningError::PathUnsafe("sym".to_owned()),
            VersioningError::Io(std::io::Error::other("io")),
            limit,
            other,
        ];
        for e in errs {
            assert!(!e.to_string().is_empty());
        }
    }
}
