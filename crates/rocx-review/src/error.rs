use rocx_contracts::EngineError;
use rocx_store::{DocumentProtectionEdit, StoreError, StoreRejection};
use thiserror::Error;

/// Errors returned by `rocx-review` inventory, navigation, resolution, authoring, and comment APIs.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum ReviewError {
    /// Target revision lies inside a locked or data-bound content control (`w:sdt`).
    #[error("content control locks the targeted revision")]
    LockedContent,
    /// Document protection forbids this reviewing or editing operation.
    #[error("document protection ({0:?}) forbids this operation")]
    ProtectedDocument(DocumentProtectionEdit),
    /// Atomic change group cannot be resolved while part or all of it is hidden by the active filter.
    #[error("cannot resolve incomplete atomic change group under active filter")]
    IncompleteGroup,
    /// Referenced revision group or revision identifier was not found.
    #[error("revision not found: {0}")]
    RevisionNotFound(String),
    /// Referenced comment or thread identifier was not found.
    #[error("comment not found: {0}")]
    CommentNotFound(String),
    /// Cycle detected in comment thread parent references.
    #[error("cycle detected: {0}")]
    CycleDetected(String),
    /// Document exceeded a configured review scan or count limit.
    #[error("review resource limit exceeded: {0}")]
    ResourceLimitExceeded(String),
    /// Caller supplied invalid review arguments.
    #[error("invalid review input: {0}")]
    InvalidInput(String),
    /// Underlying store package or XML error.
    #[error(transparent)]
    Store(#[from] StoreError),
    /// Underlying store transaction rejection.
    #[error(transparent)]
    Rejected(#[from] StoreRejection),
}

impl ReviewError {
    /// Maps this error to its workspace i18n key when UI gating applies.
    #[must_use]
    pub const fn disabled_reason_key(&self) -> Option<&'static str> {
        match self {
            Self::LockedContent => Some("disabledReason.reviewLockedChanges"),
            Self::ProtectedDocument(DocumentProtectionEdit::TrackedChanges) => {
                Some("disabledReason.trackedOnly")
            }
            Self::ProtectedDocument(
                DocumentProtectionEdit::ReadOnly
                | DocumentProtectionEdit::Comments
                | DocumentProtectionEdit::Forms
                | DocumentProtectionEdit::None,
            ) => Some("disabledReason.viewing"),
            Self::IncompleteGroup => Some("review.refusedIncompleteGroup"),
            Self::RevisionNotFound(_) => Some("disabledReason.noReviewChanges"),
            Self::Rejected(StoreRejection::ContentControlLocked) => {
                Some("disabledReason.contentLocked")
            }
            Self::Rejected(StoreRejection::TrackedChangesUnsupported) => {
                Some("disabledReason.trackedOnly")
            }
            Self::Rejected(StoreRejection::DocumentProtected) => Some("disabledReason.viewing"),
            Self::CommentNotFound(_)
            | Self::CycleDetected(_)
            | Self::ResourceLimitExceeded(_)
            | Self::InvalidInput(_)
            | Self::Store(_)
            | Self::Rejected(_) => None,
        }
    }
}

impl From<EngineError> for ReviewError {
    fn from(err: EngineError) -> Self {
        match err {
            EngineError::ResourceLimitExceeded(msg) => Self::ResourceLimitExceeded(msg),
            other => Self::Store(StoreError::Contract(other)),
        }
    }
}

#[cfg(test)]
mod tests {
    use rocx_store::{DocumentProtectionEdit, StoreError, StoreRejection};

    use super::ReviewError;

    #[test]
    fn disabled_reason_key_maps_review_errors_to_workspace_keys() {
        assert_eq!(
            ReviewError::LockedContent.disabled_reason_key(),
            Some("disabledReason.reviewLockedChanges")
        );
        assert_eq!(
            ReviewError::IncompleteGroup.disabled_reason_key(),
            Some("review.refusedIncompleteGroup")
        );
        assert_eq!(
            ReviewError::ProtectedDocument(DocumentProtectionEdit::TrackedChanges)
                .disabled_reason_key(),
            Some("disabledReason.trackedOnly")
        );
        assert_eq!(
            ReviewError::ProtectedDocument(DocumentProtectionEdit::ReadOnly).disabled_reason_key(),
            Some("disabledReason.viewing")
        );
        assert_eq!(
            ReviewError::ProtectedDocument(DocumentProtectionEdit::Comments).disabled_reason_key(),
            Some("disabledReason.viewing")
        );
        assert_eq!(
            ReviewError::ProtectedDocument(DocumentProtectionEdit::Forms).disabled_reason_key(),
            Some("disabledReason.viewing")
        );
        assert_eq!(
            ReviewError::RevisionNotFound("1".to_owned()).disabled_reason_key(),
            Some("disabledReason.noReviewChanges")
        );
        assert_eq!(
            ReviewError::Rejected(StoreRejection::ContentControlLocked).disabled_reason_key(),
            Some("disabledReason.contentLocked")
        );
        assert_eq!(
            ReviewError::Rejected(StoreRejection::TrackedChangesUnsupported).disabled_reason_key(),
            Some("disabledReason.trackedOnly")
        );
        assert_eq!(
            ReviewError::Rejected(StoreRejection::DocumentProtected).disabled_reason_key(),
            Some("disabledReason.viewing")
        );
        assert_eq!(
            ReviewError::InvalidInput("bad".to_owned()).disabled_reason_key(),
            None
        );
        assert_eq!(
            ReviewError::Store(StoreError::BadPartName("x".to_owned())).disabled_reason_key(),
            None
        );
    }
}
