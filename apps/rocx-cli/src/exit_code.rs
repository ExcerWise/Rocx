//! Deterministic process exit codes (`0/2/3/4/5`) for `rocx-cli`.

use rocx_api::{ApiError, CommandError, ControlErrorCode, ControlKeyError, SandboxFailureKind};

use crate::cli::CliError;

/// Deterministic CLI process exit code defined by Phase 3 Section 6.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum ExitCode {
    /// Command completed without error.
    Success = 0,
    /// Invalid CLI arguments, usage error, malformed JSON, or bad request.
    BadRequest = 2,
    /// Path sandbox denial, symlink escape, disallowed host, or control auth failure.
    SecurityOrAuth = 3,
    /// Document format, command rejection, conversion, or script failure.
    DocumentOrCommand = 4,
    /// Filesystem stream, loopback TCP connection, or protocol transport failure.
    IoOrConnection = 5,
}

impl ExitCode {
    /// Returns the raw POSIX/Windows exit code byte.
    #[must_use]
    pub const fn as_u8(self) -> u8 {
        self as u8
    }
}

impl From<ExitCode> for std::process::ExitCode {
    fn from(code: ExitCode) -> Self {
        Self::from(code.as_u8())
    }
}

/// Maps a CLI parsing or validation error to [`ExitCode::BadRequest`] (`2`).
#[must_use]
pub const fn map_cli_error(_err: &CliError) -> ExitCode {
    ExitCode::BadRequest
}

/// Maps a loopback [`ControlKeyError`] to [`ExitCode`].
#[must_use]
pub fn map_control_key_error(err: &ControlKeyError) -> ExitCode {
    match err {
        ControlKeyError::InvalidInstanceName(_) => ExitCode::BadRequest,
        ControlKeyError::DisallowedHost(_) | ControlKeyError::Io(_) => ExitCode::SecurityOrAuth,
        ControlKeyError::Entropy(_) => ExitCode::IoOrConnection,
    }
}

/// Maps a Layer 4 [`CommandError`] to [`ExitCode`].
#[must_use]
pub fn map_command_error(err: &CommandError) -> ExitCode {
    match err {
        CommandError::BadRequest(_) => ExitCode::BadRequest,
        CommandError::SandboxViolation(_) | CommandError::Unauthorized(_) => {
            ExitCode::SecurityOrAuth
        }
        CommandError::PayloadTooLarge(_) => ExitCode::IoOrConnection,
        CommandError::InternalError(msg) => {
            if msg.contains("panicked") {
                ExitCode::DocumentOrCommand
            } else {
                ExitCode::IoOrConnection
            }
        }
        CommandError::UnknownCommand(_) | CommandError::Rejected(_) => ExitCode::DocumentOrCommand,
        CommandError::SandboxLoadFailed(sb) => match sb.kind {
            SandboxFailureKind::SandboxUnavailable | SandboxFailureKind::ProtocolViolation => {
                ExitCode::IoOrConnection
            }
            SandboxFailureKind::TimedOut
            | SandboxFailureKind::MemoryLimitExceeded
            | SandboxFailureKind::WorkerCrashed
            | SandboxFailureKind::Cancelled
            | SandboxFailureKind::WorkerIoError => ExitCode::DocumentOrCommand,
        },
        CommandError::Engine(_)
        | CommandError::Io(_)
        | CommandError::Recovery(_)
        | CommandError::Review(_)
        | CommandError::Versioning(_) => map_nested_command_error(err),
    }
}

fn map_nested_command_error(err: &CommandError) -> ExitCode {
    if err.control_error_code() == ControlErrorCode::BadRequest {
        return ExitCode::BadRequest;
    }
    let text = err.to_string();
    if matches!(err, CommandError::Engine(_) | CommandError::Io(_))
        && text.starts_with("security violation:")
    {
        return ExitCode::SecurityOrAuth;
    }
    if matches!(err, CommandError::Versioning(_) | CommandError::Recovery(_))
        && (text.starts_with("unsafe versioning path:")
            || text.starts_with("unsafe recovery path "))
    {
        return ExitCode::SecurityOrAuth;
    }
    ExitCode::DocumentOrCommand
}

/// Maps a Layer 5 [`ApiError`] to [`ExitCode`].
#[must_use]
pub fn map_api_error(err: &ApiError) -> ExitCode {
    match err {
        ApiError::Command(cmd_err) => map_command_error(cmd_err),
        ApiError::ControlKey(key_err) => map_control_key_error(key_err),
        ApiError::Io(_) => ExitCode::IoOrConnection,
        ApiError::InvalidArgument(_) | ApiError::Script(_) => ExitCode::BadRequest,
        ApiError::NoControlInstance { .. } | ApiError::AmbiguousControlInstance { .. } => {
            ExitCode::SecurityOrAuth
        }
    }
}

#[cfg(test)]
mod tests;
