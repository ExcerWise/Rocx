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
