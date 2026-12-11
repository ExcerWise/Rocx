//! Unified UniFFI error type and engine error conversions for `rocx-android-ffi`.

use rocx_app_core::profile::ProfileError;
use rocx_commands::CommandError;
use rocx_contracts::EngineError;
use rocx_recovery::RecoveryError;
use rocx_render::RenderError;
use rocx_sandbox::SandboxError;

/// Error surfaced across the UniFFI boundary to Android Kotlin callers.
#[derive(Debug, thiserror::Error, uniffi::Error)]
pub enum AndroidFfiError {
    /// Invalid caller input, format identifier, coordinate, or JSON payload.
    #[error("invalid input: {detail}")]
    InvalidInput {
        /// Human-readable error details.
        detail: String,
    },
    /// Operation was blocked by the active enterprise [`SessionPolicy`](rocx_commands::SessionPolicy).
    #[error("policy blocked: {detail}")]
    PolicyBlocked {
        /// Human-readable policy denial details.
        detail: String,
    },
    /// Out-of-process sandbox transport or worker failed.
    #[error("sandbox failed: {detail}")]
    SandboxFailed {
        /// Human-readable sandbox failure details.
        detail: String,
    },
    /// Editor command dispatch or document validation failed.
    #[error("command failed: {detail}")]
    CommandFailed {
        /// Human-readable command failure details.
        detail: String,
    },
    /// Document import, export, or serialization failed.
    #[error("I/O failed: {detail}")]
    IoFailed {
        /// Human-readable I/O failure details.
        detail: String,
    },
    /// Page display-list painting or tile rasterization failed.
    #[error("render failed: {detail}")]
    RenderFailed {
        /// Human-readable rendering failure details.
        detail: String,
    },
    /// AutoRecover snapshot persistence or profile initialization failed.
    #[error("recovery failed: {detail}")]
    RecoveryFailed {
        /// Human-readable recovery failure details.
        detail: String,
    },
    /// Unexpected internal error or lock poisoning.
    #[error("internal error: {detail}")]
    Internal {
        /// Human-readable internal error details.
        detail: String,
    },
}

impl AndroidFfiError {
    /// Constructs an [`AndroidFfiError::InvalidInput`] with `detail`.
    #[must_use]
    pub fn invalid_input(detail: impl Into<String>) -> Self {
        Self::InvalidInput {
            detail: detail.into(),
        }
    }

    /// Constructs an [`AndroidFfiError::Internal`] with `detail`.
    #[must_use]
    pub fn internal(detail: impl Into<String>) -> Self {
        Self::Internal {
            detail: detail.into(),
        }
    }
}

impl From<CommandError> for AndroidFfiError {
    fn from(err: CommandError) -> Self {
        match err {
            CommandError::BadRequest(detail) | CommandError::UnknownCommand(detail) => {
                Self::InvalidInput { detail }
            }
            CommandError::Engine(EngineError::SecurityViolation(detail))
            | CommandError::SandboxViolation(detail) => Self::PolicyBlocked { detail },
            CommandError::SandboxLoadFailed(inner) => Self::SandboxFailed {
                detail: inner.to_string(),
            },
            CommandError::Io(inner) => Self::IoFailed {
                detail: inner.to_string(),
            },
            CommandError::Recovery(inner) => Self::RecoveryFailed {
                detail: inner.to_string(),
            },
            other => Self::CommandFailed {
                detail: other.to_string(),
            },
        }
    }
}

impl From<RenderError> for AndroidFfiError {
    fn from(err: RenderError) -> Self {
        Self::RenderFailed {
            detail: err.to_string(),
        }
    }
}

impl From<RecoveryError> for AndroidFfiError {
    fn from(err: RecoveryError) -> Self {
        Self::RecoveryFailed {
            detail: err.to_string(),
        }
    }
}

impl From<ProfileError> for AndroidFfiError {
    fn from(err: ProfileError) -> Self {
        Self::RecoveryFailed {
            detail: err.to_string(),
        }
    }
}

impl From<SandboxError> for AndroidFfiError {
    fn from(err: SandboxError) -> Self {
        Self::SandboxFailed {
            detail: err.to_string(),
        }
    }
}

impl From<serde_json::Error> for AndroidFfiError {
    fn from(err: serde_json::Error) -> Self {
        Self::InvalidInput {
            detail: err.to_string(),
        }
    }
}

#[cfg(test)]
mod tests {
    use rocx_commands::CommandError;
    use rocx_contracts::EngineError;
    use rocx_io::IoError;
    use rocx_recovery::RecoveryError;
    use rocx_render::RenderError;
    use rocx_sandbox::{RetryTier, SandboxError, SandboxFailureKind};

    use super::AndroidFfiError;

    #[test]
    fn maps_command_and_engine_errors_to_distinct_ffi_variants() {
        assert!(matches!(
            AndroidFfiError::from(CommandError::BadRequest("bad".to_owned())),
            AndroidFfiError::InvalidInput { .. }
        ));
        assert!(matches!(
            AndroidFfiError::from(CommandError::UnknownCommand("missing".to_owned())),
            AndroidFfiError::InvalidInput { .. }
        ));
        assert!(matches!(
            AndroidFfiError::from(CommandError::Engine(EngineError::SecurityViolation(
                "blocked".to_owned()
            ))),
            AndroidFfiError::PolicyBlocked { .. }
        ));
        assert!(matches!(
            AndroidFfiError::from(CommandError::Io(IoError::InvalidInput("bad doc".to_owned()))),
            AndroidFfiError::IoFailed { .. }
        ));
        assert!(matches!(
            AndroidFfiError::from(CommandError::Recovery(RecoveryError::InvalidConfig(
                "bad cfg".to_owned()
            ))),
            AndroidFfiError::RecoveryFailed { .. }
        ));
        assert!(matches!(
            AndroidFfiError::from(CommandError::SandboxLoadFailed(Box::new(SandboxError {
                kind: SandboxFailureKind::TimedOut,
                detail: "timeout".to_owned(),
                exit_status: None,
                tier: RetryTier::Standard,
                skip_embedded_media: false,
            }))),
            AndroidFfiError::SandboxFailed { .. }
        ));
        assert!(matches!(
            AndroidFfiError::from(RenderError::InvalidDimensions("0x0".to_owned())),
            AndroidFfiError::RenderFailed { .. }
        ));
    }
}
