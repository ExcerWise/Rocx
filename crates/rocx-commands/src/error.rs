//! Error types returned by Layer 4 command dispatch, session operations, and control endpoints.

use rocx_contracts::{ControlErrorCode, EngineError};
use rocx_fonts::FontError;
use rocx_i18n::I18nError;
use rocx_io::IoError;
use rocx_layout::LayoutError;
use rocx_proof::ProofError;
use rocx_recovery::RecoveryError;
use rocx_review::ReviewError;
use rocx_sandbox::SandboxError;
use rocx_store::{StoreError, StoreRejection};
use rocx_versioning::VersioningError;
use thiserror::Error;

/// Unified error type returned across `rocx-commands` session, command, and control boundaries.
#[derive(Debug, Error)]
pub enum CommandError {
    /// Referenced command or slot identifier is not registered.
    #[error("unknown command: {0}")]
    UnknownCommand(String),
    /// Request framing, parameter schema, or argument value is invalid.
    #[error("bad command request: {0}")]
    BadRequest(String),
    /// Canonical document store or Phase 1 guard rejected the operation.
    #[error(transparent)]
    Rejected(#[from] StoreRejection),
    /// Layer 0 contract, security, font, layout, or proofing engine failure.
    #[error(transparent)]
    Engine(#[from] EngineError),
    /// Document import, export, or OPC serialization failure.
    #[error(transparent)]
    Io(#[from] IoError),
    /// Sandboxed document loader failed, crashed, timed out, or exceeded memory limits.
    #[error(transparent)]
    SandboxLoadFailed(Box<SandboxError>),
    /// Crash AutoRecover lock or snapshot failure.
    #[error(transparent)]
    Recovery(#[from] RecoveryError),
    /// Layer 3 review inventory, navigation, resolution, authoring, or comment failure.
    #[error(transparent)]
    Review(#[from] ReviewError),
    /// Layer 3 version history, lock, manifest, or snapshot store failure.
    #[error(transparent)]
    Versioning(#[from] VersioningError),
    /// Filesystem path escaped the configured automation read/write sandbox.
    #[error("path sandbox violation: {0}")]
    SandboxViolation(String),
    /// Command, clipboard, or control line payload exceeded configured bounds.
    #[error("payload exceeds size limit: {0}")]
    PayloadTooLarge(String),
    /// Loopback control authentication failed or timed out.
    #[error("unauthorized command request: {0}")]
    Unauthorized(String),
    /// Internal failure caught at the panic-rollback boundary or host channel.
    #[error("internal command error: {0}")]
    InternalError(String),
}

impl CommandError {
    /// Maps this error onto the stable [`ControlErrorCode`] wire vocabulary.
    #[must_use]
    pub const fn control_error_code(&self) -> ControlErrorCode {
        match self {
            Self::Unauthorized(_) => ControlErrorCode::Unauthorized,
            Self::BadRequest(_)
            | Self::Review(ReviewError::InvalidInput(_))
            | Self::Versioning(
                VersioningError::InvalidDocKey(_)
                | VersioningError::InvalidVersionId(_)
                | VersioningError::InvalidLabel(_),
            ) => ControlErrorCode::BadRequest,
            Self::PayloadTooLarge(_) => ControlErrorCode::PayloadTooLarge,
            Self::UnknownCommand(_) => ControlErrorCode::UnknownCommand,
            Self::Rejected(_)
            | Self::Engine(_)
            | Self::Io(_)
            | Self::Recovery(_)
            | Self::Review(_)
            | Self::Versioning(_)
            | Self::SandboxViolation(_)
            | Self::SandboxLoadFailed(_) => ControlErrorCode::Rejected,
            Self::InternalError(_) => ControlErrorCode::InternalError,
        }
    }

    /// Maps this error to its `rocx-i18n` disabled-reason key when UI gating applies.
    #[must_use]
    pub const fn disabled_reason_key(&self) -> Option<&'static str> {
        match self {
            Self::Review(err) => err.disabled_reason_key(),
            Self::Rejected(StoreRejection::ContentControlLocked) => {
                Some("disabledReason.contentLocked")
            }
            Self::Rejected(StoreRejection::TrackedChangesUnsupported) => {
                Some("disabledReason.trackedOnly")
            }
            Self::Rejected(StoreRejection::DocumentProtected) => Some("disabledReason.viewing"),
            Self::Versioning(VersioningError::VersionNotFound(_)) => {
                Some("disabledReason.noVersionHistory")
            }
            _ => None,
        }
    }
}

fn worker_io_error_to_command_error(detail: String) -> CommandError {
    if detail.contains("encrypted or password-protected documents are not supported") {
        return CommandError::Io(IoError::Engine(EngineError::EncryptedDocumentUnsupported));
    }
    if detail.contains("digital signatures are not supported") {
        return CommandError::Io(IoError::Engine(EngineError::DigitalSignatureUnsupported));
    }
    if let Some(rest) = detail.strip_prefix("resource limit exceeded: ") {
        return CommandError::Io(IoError::LimitExceeded(rest.to_owned()));
    }
    if detail.contains("input size ") && detail.contains("exceeds package limit") {
        return CommandError::Io(IoError::LimitExceeded(detail));
    }
    if let Some(rest) = detail.strip_prefix("ZIP archive error: ") {
        return CommandError::Io(IoError::Store(StoreError::Zip(rest.to_owned())));
    }
    if let Some(rest) = detail.strip_prefix("XML error: ") {
        return CommandError::Io(IoError::Store(StoreError::Xml(rest.to_owned())));
    }
    type IoErrorCtor = fn(String) -> IoError;
    let prefixes: [(&str, IoErrorCtor); 10] = [
        ("invalid input: ", IoError::InvalidInput),
        ("markdown error: ", IoError::Markdown),
        ("ODT error: ", IoError::Odt),
        ("RTF error: ", IoError::Rtf),
        ("plain text error: ", IoError::PlainText),
        ("HTML error: ", IoError::Html),
        ("EPUB error: ", IoError::Epub),
        ("binary DOC error: ", IoError::Doc),
        ("WordPerfect error: ", IoError::Wpd),
        ("PDF import error: ", IoError::PdfImport),
    ];
    for (prefix, ctor) in prefixes {
        if let Some(rest) = detail.strip_prefix(prefix) {
            return CommandError::Io(ctor(rest.to_owned()));
        }
    }
    CommandError::Io(IoError::Store(StoreError::Io(detail)))
}

impl From<SandboxError> for CommandError {
    fn from(err: SandboxError) -> Self {
        if matches!(err.kind, rocx_sandbox::SandboxFailureKind::WorkerIoError) {
            return worker_io_error_to_command_error(err.detail);
        }
        Self::SandboxLoadFailed(Box::new(err))
    }
}

impl From<StoreError> for CommandError {
    fn from(err: StoreError) -> Self {
        Self::Io(IoError::Store(err))
    }
}

impl From<LayoutError> for CommandError {
    fn from(err: LayoutError) -> Self {
        Self::Engine(EngineError::from(err))
    }
}

impl From<FontError> for CommandError {
    fn from(err: FontError) -> Self {
        Self::Engine(EngineError::from(err))
    }
}

impl From<ProofError> for CommandError {
    fn from(err: ProofError) -> Self {
        Self::Engine(EngineError::from(err))
    }
}

impl From<I18nError> for CommandError {
    fn from(err: I18nError) -> Self {
        Self::Engine(EngineError::from(err))
    }
}

impl From<serde_json::Error> for CommandError {
    fn from(err: serde_json::Error) -> Self {
        Self::BadRequest(err.to_string())
    }
}

#[cfg(test)]
mod tests {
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
            CommandError::Review(ReviewError::InvalidInput("bad arg".to_owned()))
                .control_error_code(),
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
            CommandError::Versioning(VersioningError::LockHeld("k".to_owned()))
                .control_error_code(),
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
}
