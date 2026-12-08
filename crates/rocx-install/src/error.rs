#![forbid(unsafe_code)]

//! Error types returned by installation, payload verification, and OS association operations.

use thiserror::Error;

/// Failure returned by [`crate::InstallEngine`], payload extraction, or OS platform adapters.
#[derive(Debug, Error)]
pub enum InstallError {
    /// Invalid user-supplied path, CLI specification, or manifest/payload structure.
    #[error("invalid install configuration: {0}")]
    InvalidInput(String),
    /// Target installation directory or file is an unsafe symlink, junction, or root path.
    #[error("unsafe install path: {0}")]
    UnsafePath(String),
    /// A running Rocx process locks files in the target directory.
    #[error("running Rocx processes must be closed before continuing: {0}")]
    RunningProcess(String),
    /// Payload archive is missing, truncated, or failed SHA-256 verification.
    #[error("invalid installer payload: {0}")]
    InvalidPayload(String),
    /// Insufficient OS permissions (for example system-wide install without elevation).
    #[error("permission denied: {0}")]
    PermissionDenied(String),
    /// Underlying filesystem I/O failure.
    #[error("filesystem I/O error: {0}")]
    Io(#[from] std::io::Error),
    /// JSON serialization or deserialization error.
    #[error("manifest serialization error: {0}")]
    Json(#[from] serde_json::Error),
    /// Platform-specific registry, LaunchServices, or desktop integration error.
    #[error("platform integration error: {0}")]
    Platform(String),
}
