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
mod tests {
    use std::net::{IpAddr, Ipv4Addr, SocketAddr};
    use std::path::PathBuf;

    use rocx_api::{ApiConfig, ApiError, CommandError, ControlKeyError, DocxClient};
    use rocx_commands::ControlClient;
    use rocx_io::IoError;
    use rocx_store::{StoreError, StoreRejection};

    use super::{
        ExitCode, map_api_error, map_cli_error, map_command_error, map_control_key_error,
    };
    use crate::cli::CliError;

    fn assert_bad_request_mappings() {
        for cli_err in [
            CliError::InvalidArgument("unknown".to_owned()),
            CliError::MissingValue("--script"),
            CliError::InvalidValue {
                flag: "--connect",
                reason: "bad port".to_owned(),
            },
            CliError::Conflict("conflicting flags".to_owned()),
        ] {
            assert_eq!(map_cli_error(&cli_err), ExitCode::BadRequest);
        }

        assert_eq!(
            map_api_error(&ApiError::InvalidArgument("bad".to_owned())),
            ExitCode::BadRequest
        );
        assert_eq!(
            map_api_error(&ApiError::Script("bad script".to_owned())),
            ExitCode::BadRequest
        );
        assert_eq!(
            map_control_key_error(&ControlKeyError::InvalidInstanceName("../x".to_owned())),
            ExitCode::BadRequest
        );
        assert_eq!(
            map_api_error(&ApiError::Command(CommandError::BadRequest(
                "bad params".to_owned()
            ))),
            ExitCode::BadRequest
        );

        let mut client = DocxClient::new_blank(ApiConfig::default()).expect("blank client");
        let bad_xml_comment_err = client
            .create_comment("bad\x01text")
            .expect_err("invalid XML char triggers ReviewError::InvalidInput");
        assert_eq!(map_api_error(&bad_xml_comment_err), ExitCode::BadRequest);
    }

    fn assert_security_and_document_mappings() {
        assert_eq!(
            map_api_error(&ApiError::Command(CommandError::SandboxViolation(
                "escape".to_owned()
            ))),
            ExitCode::SecurityOrAuth
        );
        assert_eq!(
            map_api_error(&ApiError::Command(CommandError::Unauthorized(
                "bad key".to_owned()
            ))),
            ExitCode::SecurityOrAuth
        );
        assert_eq!(
            map_api_error(&ApiError::ControlKey(ControlKeyError::DisallowedHost(
                "0.0.0.0".to_owned()
            ))),
            ExitCode::SecurityOrAuth
        );
        assert_eq!(
            map_api_error(&ApiError::ControlKey(ControlKeyError::Io(
                std::io::Error::new(std::io::ErrorKind::NotFound, "missing key")
            ))),
            ExitCode::SecurityOrAuth
        );
        assert_eq!(
            map_api_error(&ApiError::NoControlInstance {
                profile_dir: PathBuf::from("profile")
            }),
            ExitCode::SecurityOrAuth
        );
        assert_eq!(
            map_api_error(&ApiError::AmbiguousControlInstance {
                profile_dir: PathBuf::from("profile"),
                instances: vec!["a".to_owned(), "b".to_owned()],
            }),
            ExitCode::SecurityOrAuth
        );

        let non_loopback = SocketAddr::new(IpAddr::V4(Ipv4Addr::new(192, 168, 1, 10)), 7981);
        let non_loopback_err =
            ControlClient::connect_unauthenticated(non_loopback).expect_err("reject non-loopback");
        assert_eq!(
            map_command_error(&non_loopback_err),
            ExitCode::SecurityOrAuth
        );

        let mut client = DocxClient::new_blank(ApiConfig::default()).expect("blank client");
        let missing_comment_err = client
            .reply_comment("999", "reply")
            .expect_err("missing comment triggers ReviewError::CommentNotFound");
        assert_eq!(
            map_api_error(&missing_comment_err),
            ExitCode::DocumentOrCommand
        );

        for doc_err in [
            ApiError::Command(CommandError::Rejected(StoreRejection::ContentControlLocked)),
            ApiError::Command(CommandError::UnknownCommand("foo.bar".to_owned())),
            ApiError::Command(CommandError::Io(IoError::UnsupportedFormat(
                "rtf".to_owned(),
            ))),
            ApiError::Command(CommandError::Io(IoError::Store(StoreError::Zip(
                "corrupt".to_owned(),
            )))),
            ApiError::Command(CommandError::Io(IoError::InvalidInput(
                "unable to stat `missing.docx`: not found".to_owned(),
            ))),
            ApiError::Command(CommandError::InternalError(
                "edit.insertText panicked and rolled back atomically: boom".to_owned(),
            )),
        ] {
            assert_eq!(map_api_error(&doc_err), ExitCode::DocumentOrCommand);
        }
    }

    fn assert_io_mappings() {
        for io_err in [
            ApiError::Io(std::io::Error::other("pipe")),
            ApiError::Command(CommandError::InternalError(
                "failed to connect to 127.0.0.1:7981: refused".to_owned(),
            )),
            ApiError::Command(CommandError::PayloadTooLarge("control frame".to_owned())),
            ApiError::ControlKey(ControlKeyError::Entropy("rng".to_owned())),
        ] {
            assert_eq!(map_api_error(&io_err), ExitCode::IoOrConnection);
        }
    }

    #[test]
    fn maps_api_and_cli_errors_to_deterministic_codes() {
        assert_eq!(ExitCode::Success.as_u8(), 0);
        assert_eq!(ExitCode::BadRequest.as_u8(), 2);
        assert_eq!(ExitCode::SecurityOrAuth.as_u8(), 3);
        assert_eq!(ExitCode::DocumentOrCommand.as_u8(), 4);
        assert_eq!(ExitCode::IoOrConnection.as_u8(), 5);
        assert_eq!(
            std::process::ExitCode::from(ExitCode::BadRequest),
            std::process::ExitCode::from(2)
        );

        assert_bad_request_mappings();
        assert_security_and_document_mappings();
        assert_io_mappings();
    }
}
