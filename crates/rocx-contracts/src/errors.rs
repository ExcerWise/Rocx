use serde::{Deserialize, Serialize};

/// Top-level error returned across `Rocx` engine boundaries.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error, Serialize, Deserialize)]
pub enum EngineError {
    /// Encrypted or password-protected containers are unsupported in Phase 1.
    #[error("encrypted or password-protected documents are not supported")]
    EncryptedDocumentUnsupported,
    /// Digital signatures and signature-line authoring are unsupported in Community builds.
    #[error("digital signatures are not supported")]
    DigitalSignatureUnsupported,
    /// A geometric dimension or unit value was non-finite or out of range.
    #[error("invalid dimension: {0}")]
    InvalidDimension(String),
    /// A trust-boundary or security policy check rejected an input.
    #[error("security violation: {0}")]
    SecurityViolation(String),
    /// An identifier failed structural or character validation.
    #[error("invalid identifier: {0}")]
    InvalidIdentifier(String),
    /// A document or control payload exceeded a configured resource budget.
    #[error("resource limit exceeded: {0}")]
    ResourceLimitExceeded(String),
}

/// Structured reason a store transaction was atomically rejected.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error, Serialize, Deserialize)]
pub enum RejectionReason {
    /// Referenced node does not exist in the active revision.
    #[error("target node not found")]
    NodeNotFound,
    /// Nodes cannot be merged or operated on because they are not adjacent siblings.
    #[error("nodes are not adjacent siblings")]
    NotAdjacentSiblings,
    /// Document protection forbids the requested mutation.
    #[error("document is protected against edits")]
    DocumentProtected,
    /// UTF-16 offset or index is outside valid bounds.
    #[error("offset out of bounds")]
    OutOfBounds,
    /// Operation is structurally invalid in the current tree context.
    #[error("invalid operation: {0}")]
    InvalidOperation(String),
    /// Editing tracked changes or revision-wrapped spans is unsupported in Phase 1.
    #[error("tracked changes editing is not supported in Phase 1")]
    TrackedChangesUnsupported,
}

/// Classification for non-fatal notices emitted during package import.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ImportWarningKind {
    /// Feature or formatting could not be represented with full fidelity.
    Loss,
    /// A non-critical package part could not be read or decoded.
    UnreadablePart,
    /// Malformed structure was repaired using a safe fallback.
    Repair,
    /// Content or warning stream was truncated due to configured resource caps.
    Truncated,
}

/// Non-fatal diagnostic emitted during bounded document import.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImportWarning {
    /// Warning classification.
    pub kind: ImportWarningKind,
    /// Optional OPC part path associated with the warning.
    pub part: Option<String>,
    /// Human-readable description of the notice.
    pub message: String,
}

/// Stable error codes returned by the loopback control protocol and command boundary.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, thiserror::Error, Serialize, Deserialize)]
pub enum ControlErrorCode {
    /// Authentication key missing, invalid, or timed out.
    #[error("unauthorized control request")]
    Unauthorized,
    /// Request frame or JSON payload is malformed.
    #[error("bad control request")]
    BadRequest,
    /// Request line exceeded `ResourceLimits::max_control_line_bytes`.
    #[error("control payload exceeds size limit")]
    PayloadTooLarge,
    /// Referenced `CommandId` is not registered.
    #[error("unknown command")]
    UnknownCommand,
    /// Command could not execute or transaction was rejected.
    #[error("command rejected")]
    Rejected,
    /// Unexpected internal failure caught at the control boundary.
    #[error("internal engine error")]
    InternalError,
}

#[cfg(test)]
mod tests {
    use super::{ControlErrorCode, EngineError, ImportWarning, ImportWarningKind, RejectionReason};

    #[test]
    fn error_types_format_cleanly() {
        let err = EngineError::EncryptedDocumentUnsupported;
        assert!(err.to_string().contains("encrypted"));

        let sig_err = EngineError::DigitalSignatureUnsupported;
        assert!(sig_err.to_string().contains("digital signatures"));

        let rejection = RejectionReason::NotAdjacentSiblings;
        assert!(rejection.to_string().contains("adjacent"));

        let warning = ImportWarning {
            kind: ImportWarningKind::Repair,
            part: Some("word/document.xml".to_owned()),
            message: "repaired unclosed run".to_owned(),
        };
        assert_eq!(warning.kind, ImportWarningKind::Repair);
        assert_eq!(
            ControlErrorCode::PayloadTooLarge.to_string(),
            "control payload exceeds size limit"
        );
    }
}
