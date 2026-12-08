//! Typed failure classification for sandboxed document loading.

use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::limits::RetryTier;

/// Root cause category reported when sandboxed document loading fails or is killed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum SandboxFailureKind {
    /// Worker exceeded the wall-clock or CPU time cap and was hard-killed.
    TimedOut,
    /// Worker exceeded the OS memory cap and was hard-killed.
    MemoryLimitExceeded,
    /// Worker aborted abnormally (e.g., stack overflow, access violation, `SIGSYS`, panic).
    WorkerCrashed,
    /// IPC frame was truncated, oversized, malformed, or failed parent invariant validation.
    ProtocolViolation,
    /// Worker executable was missing or OS confinement could not be initialized (never falls back).
    SandboxUnavailable,
    /// User or caller cancelled the operation; worker was hard-killed.
    Cancelled,
    /// Worker decoded the input and returned a domain/codec error.
    WorkerIoError,
}

/// Structured error returned by [`crate::SandboxedDocumentLoader`].
#[derive(Debug, Clone, PartialEq, Eq, Error)]
#[error("sandboxed document load failed ({kind:?}, tier={tier:?}): {detail}")]
pub struct SandboxError {
    /// Classified failure category.
    pub kind: SandboxFailureKind,
    /// Human-readable diagnostic detail.
    pub detail: String,
    /// OS exit or signal classification if available.
    pub exit_status: Option<String>,
    /// Policy tier that was active during this attempt.
    pub tier: RetryTier,
    /// Whether embedded media sanitization was skipped on this attempt.
    pub skip_embedded_media: bool,
}

impl SandboxError {
    /// Returns `true` when retrying the load makes sense for the user.
    #[must_use]
    pub const fn is_retryable(&self) -> bool {
        matches!(
            self.kind,
            SandboxFailureKind::TimedOut
                | SandboxFailureKind::MemoryLimitExceeded
                | SandboxFailureKind::WorkerCrashed
                | SandboxFailureKind::ProtocolViolation
                | SandboxFailureKind::SandboxUnavailable
        )
    }

    /// Returns `true` when the failure was caused by time or memory caps under `Standard` limits.
    #[must_use]
    pub const fn suggests_elevated_limits(&self) -> bool {
        matches!(
            self.kind,
            SandboxFailureKind::TimedOut | SandboxFailureKind::MemoryLimitExceeded
        ) && matches!(self.tier, RetryTier::Standard)
    }

    /// Returns `true` when retrying with `skip_embedded_media = true` is a useful recovery option.
    #[must_use]
    pub const fn suggests_skip_media(&self) -> bool {
        !self.skip_embedded_media
            && matches!(
                self.kind,
                SandboxFailureKind::WorkerCrashed
                    | SandboxFailureKind::TimedOut
                    | SandboxFailureKind::MemoryLimitExceeded
            )
    }
}
