use rocx_contracts::EngineError;
use rocx_store::StoreError;
use thiserror::Error;

/// Errors returned by crash AutoRecover storage, OS locking, and background worker operations.
#[derive(Debug, Error)]
pub enum RecoveryError {
    /// Error lifted from Layer 0 contract validation or security limits.
    #[error(transparent)]
    Contract(#[from] EngineError),
    /// Error lifted from canonical OOXML package serialization or validation.
    #[error(transparent)]
    Store(#[from] StoreError),
    /// Document identifier failed strict `[A-Za-z0-9_-]{1,64}` validation.
    #[error("invalid recovery document id `{0}`")]
    InvalidDocumentId(String),
    /// Recovery configuration violated required bounds.
    #[error("invalid recovery configuration: {0}")]
    InvalidConfig(String),
    /// Another active session or process holds the OS advisory lock for this document.
    #[error("recovery document `{0}` is locked by another active session")]
    DocumentLocked(String),
    /// Snapshot, profile, metadata, or document count budget exceeded.
    #[error("recovery limit exceeded: {0}")]
    LimitExceeded(String),
    /// No verified committed snapshot exists for the requested document.
    #[error("recoverable draft not found for document `{0}`")]
    DraftNotFound(String),
    /// Snapshot verification failed across all committed generations on disk.
    #[error("recovery verification failed for document `{0}`: {1}")]
    VerificationFailed(String, String),
    /// Recovery directory or artifact path violated symlink or file-type safety checks.
    #[error("unsafe recovery path `{0}`: {1}")]
    UnsafePath(String, String),
    /// Document identifier is not registered in the active [`crate::RecoveryWorker`].
    #[error("recovery document `{0}` is not registered")]
    DocumentNotRegistered(String),
    /// Background recovery worker has already stopped.
    #[error("recovery background worker has stopped")]
    WorkerStopped,
    /// Underlying filesystem I/O failure.
    #[error("recovery I/O error: {0}")]
    Io(#[from] std::io::Error),
    /// Snapshot metadata JSON encoding or decoding failure.
    #[error("recovery metadata JSON error: {0}")]
    Json(#[from] serde_json::Error),
}

impl RecoveryError {
    /// Clones this error for cross-thread `flush_now` propagation while preserving
    /// exact error variants and `std::io::ErrorKind` where applicable.
    pub(crate) fn clone_preserving_kind(&self) -> Self {
        match self {
            Self::Contract(err) => Self::Contract(err.clone()),
            Self::Store(err) => Self::Store(err.clone()),
            Self::InvalidDocumentId(id) => Self::InvalidDocumentId(id.clone()),
            Self::InvalidConfig(msg) => Self::InvalidConfig(msg.clone()),
            Self::DocumentLocked(id) => Self::DocumentLocked(id.clone()),
            Self::LimitExceeded(msg) => Self::LimitExceeded(msg.clone()),
            Self::DraftNotFound(id) => Self::DraftNotFound(id.clone()),
            Self::VerificationFailed(id, msg) => Self::VerificationFailed(id.clone(), msg.clone()),
            Self::UnsafePath(path, msg) => Self::UnsafePath(path.clone(), msg.clone()),
            Self::DocumentNotRegistered(id) => Self::DocumentNotRegistered(id.clone()),
            Self::WorkerStopped => Self::WorkerStopped,
            Self::Io(err) => Self::Io(std::io::Error::new(err.kind(), err.to_string())),
            Self::Json(err) => Self::Json(serde::de::Error::custom(err.to_string())),
        }
    }
}

#[cfg(test)]
mod tests {
    use rocx_contracts::EngineError;
    use rocx_store::StoreError;

    use super::RecoveryError;

    #[test]
    fn clone_preserving_kind_and_display_cover_all_variants() {
        let variants: Vec<RecoveryError> = vec![
            RecoveryError::Contract(EngineError::ResourceLimitExceeded("cap".to_owned())),
            RecoveryError::Store(StoreError::Contract(EngineError::InvalidIdentifier(
                "bad".to_owned(),
            ))),
            RecoveryError::InvalidDocumentId("bad id".to_owned()),
            RecoveryError::InvalidConfig("zero".to_owned()),
            RecoveryError::DocumentLocked("doc1".to_owned()),
            RecoveryError::LimitExceeded("max".to_owned()),
            RecoveryError::DraftNotFound("doc2".to_owned()),
            RecoveryError::VerificationFailed("doc3".to_owned(), "sha".to_owned()),
            RecoveryError::UnsafePath("p".to_owned(), "sym".to_owned()),
            RecoveryError::DocumentNotRegistered("doc4".to_owned()),
            RecoveryError::WorkerStopped,
            RecoveryError::Io(std::io::Error::new(std::io::ErrorKind::TimedOut, "t")),
            RecoveryError::Json(serde_json::from_str::<u32>("nope").unwrap_err()),
        ];
        for err in &variants {
            let cloned = err.clone_preserving_kind();
            assert!(!cloned.to_string().is_empty());
            assert_eq!(cloned.to_string(), err.to_string());
        }
        assert!(matches!(
            variants[11].clone_preserving_kind(),
            RecoveryError::Io(e) if e.kind() == std::io::ErrorKind::TimedOut
        ));
    }
}
