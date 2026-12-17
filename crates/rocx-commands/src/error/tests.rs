use rocx_contracts::{ControlErrorCode, EngineError};
use rocx_io::IoError;
use rocx_recovery::RecoveryError;
use rocx_review::ReviewError;
use rocx_store::{DocumentProtectionEdit, StoreRejection};
use rocx_versioning::VersioningError;

use super::CommandError;

#[test]
fn command_errors_map_to_expected_control_error_codes() {
    assert_eq!(
        CommandError::Unauthorized("bad key".to_owned()).control_error_code(),
        ControlErrorCode::Unauthorized
    );
    assert_eq!(
        CommandError::BadRequest("bad json".to_owned()).control_error_code(),
        ControlErrorCode::BadRequest
    );
    assert_eq!(
        CommandError::Review(ReviewError::InvalidInput("bad arg".to_owned())).control_error_code(),
        ControlErrorCode::BadRequest
    );
    assert_eq!(
        CommandError::Versioning(VersioningError::InvalidLabel("empty".to_owned()))
            .control_error_code(),
        ControlErrorCode::BadRequest
    );
    assert_eq!(
        CommandError::PayloadTooLarge("17MiB".to_owned()).control_error_code(),
        ControlErrorCode::PayloadTooLarge
    );
    assert_eq!(
        CommandError::UnknownCommand("foo.bar".to_owned()).control_error_code(),
        ControlErrorCode::UnknownCommand
    );
    assert_eq!(
        CommandError::Rejected(StoreRejection::DocumentProtected).control_error_code(),
        ControlErrorCode::Rejected
    );
    assert_eq!(
        CommandError::Review(ReviewError::LockedContent).control_error_code(),
        ControlErrorCode::Rejected
    );
    assert_eq!(
        CommandError::Versioning(VersioningError::LockHeld("k".to_owned())).control_error_code(),
        ControlErrorCode::Rejected
    );
    assert_eq!(
        CommandError::Engine(EngineError::EncryptedDocumentUnsupported).control_error_code(),
        ControlErrorCode::Rejected
    );
    assert_eq!(
        CommandError::Engine(EngineError::DigitalSignatureUnsupported).control_error_code(),
        ControlErrorCode::Rejected
    );
    assert_eq!(
        CommandError::Io(IoError::Cancelled).control_error_code(),
        ControlErrorCode::Rejected
    );
    assert_eq!(
        CommandError::Recovery(RecoveryError::WorkerStopped).control_error_code(),
        ControlErrorCode::Rejected
    );
    assert_eq!(
        CommandError::SandboxViolation("escape".to_owned()).control_error_code(),
        ControlErrorCode::Rejected
    );
    assert_eq!(
        CommandError::InternalError("panic".to_owned()).control_error_code(),
        ControlErrorCode::InternalError
    );
}

#[test]
fn command_errors_map_disabled_reason_keys() {
    assert_eq!(
        CommandError::Review(ReviewError::ProtectedDocument(
            DocumentProtectionEdit::TrackedChanges
        ))
        .disabled_reason_key(),
        Some("disabledReason.trackedOnly")
    );
    assert_eq!(
        CommandError::Rejected(StoreRejection::TrackedChangesUnsupported).disabled_reason_key(),
        Some("disabledReason.trackedOnly")
    );
    assert_eq!(
        CommandError::Rejected(StoreRejection::ContentControlLocked).disabled_reason_key(),
        Some("disabledReason.contentLocked")
    );
    assert_eq!(
        CommandError::Rejected(StoreRejection::DocumentProtected).disabled_reason_key(),
        Some("disabledReason.viewing")
    );
    assert_eq!(
        CommandError::Versioning(VersioningError::VersionNotFound("v1".to_owned()))
            .disabled_reason_key(),
        Some("disabledReason.noVersionHistory")
    );
    assert_eq!(
        CommandError::BadRequest("bad".to_owned()).disabled_reason_key(),
        None
    );
}
