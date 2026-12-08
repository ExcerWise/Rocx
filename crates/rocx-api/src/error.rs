//! Unified error type for Layer 5 programmatic engine operations.

use std::path::PathBuf;

use rocx_commands::CommandError;
use rocx_contracts::ControlErrorCode;
use rocx_control_key::ControlKeyError;
use thiserror::Error;

/// Unified error type returned across `rocx-api` client, conversion, and script boundaries.
#[derive(Debug, Error)]
pub enum ApiError {
    /// Layer 4 command, session, sandbox, or control bridge error.
    #[error(transparent)]
    Command(#[from] CommandError),
    /// Layer 0 loopback control-key discovery, validation, or host-guard error.
    #[error(transparent)]
    ControlKey(#[from] ControlKeyError),
    /// Filesystem or socket I/O failure.
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    /// Caller-supplied option, identifier, or argument was invalid.
    #[error("invalid argument: {0}")]
    InvalidArgument(String),
    /// Batch script schema, size, depth, or execution failure.
    #[error("script error: {0}")]
    Script(String),
    /// No valid `control-key.<instance_id>` file was found in `profile_dir`.
    #[error("no live control instance found in `{}`", profile_dir.display())]
    NoControlInstance {
        /// Profile directory scanned for `control-key.*` files.
        profile_dir: PathBuf,
    },
    /// Multiple live `control-key.<instance_id>` files exist and `instance_id` was omitted.
    #[error(
        "multiple live control instances found in `{}` ({}); specify instance_id",
        profile_dir.display(),
        instances.join(", ")
    )]
    AmbiguousControlInstance {
        /// Profile directory scanned for `control-key.*` files.
        profile_dir: PathBuf,
        /// Deterministically sorted valid instance identifiers discovered in `profile_dir`.
        instances: Vec<String>,
    },
}

impl ApiError {
    /// Maps this error onto the stable [`ControlErrorCode`] wire vocabulary.
    #[must_use]
    pub const fn error_code(&self) -> ControlErrorCode {
        match self {
            Self::Command(err) => err.control_error_code(),
            Self::ControlKey(err) => match err {
                ControlKeyError::InvalidInstanceName(_) => ControlErrorCode::BadRequest,
                ControlKeyError::DisallowedHost(_) => ControlErrorCode::Rejected,
                ControlKeyError::Io(_) => ControlErrorCode::Unauthorized,
                ControlKeyError::Entropy(_) => ControlErrorCode::InternalError,
            },
            Self::InvalidArgument(_) | Self::Script(_) => ControlErrorCode::BadRequest,
            Self::NoControlInstance { .. } => ControlErrorCode::Unauthorized,
            Self::AmbiguousControlInstance { .. } => ControlErrorCode::Rejected,
            Self::Io(_) => ControlErrorCode::InternalError,
        }
    }

    /// Maps this error to its `rocx-i18n` disabled-reason key when UI/command gating applies.
    #[must_use]
    pub const fn disabled_reason_key(&self) -> Option<&'static str> {
        match self {
            Self::Command(err) => err.disabled_reason_key(),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use rocx_commands::CommandError;
    use rocx_contracts::ControlErrorCode;
    use rocx_control_key::ControlKeyError;
    use rocx_store::StoreRejection;

    use super::ApiError;

    #[test]
    fn api_error_maps_control_error_codes_and_disabled_reason_keys() {
        let locked = ApiError::from(CommandError::Rejected(StoreRejection::ContentControlLocked));
        assert_eq!(locked.error_code(), ControlErrorCode::Rejected);
        assert_eq!(
            locked.disabled_reason_key(),
            Some("disabledReason.contentLocked")
        );

        let bad_host = ApiError::from(ControlKeyError::DisallowedHost("::1".to_owned()));
        assert_eq!(bad_host.error_code(), ControlErrorCode::Rejected);
        assert_eq!(bad_host.disabled_reason_key(), None);

        let bad_inst = ApiError::from(ControlKeyError::InvalidInstanceName("../x".to_owned()));
        assert_eq!(bad_inst.error_code(), ControlErrorCode::BadRequest);

        let no_inst = ApiError::NoControlInstance {
            profile_dir: PathBuf::from("p"),
        };
        assert_eq!(no_inst.error_code(), ControlErrorCode::Unauthorized);

        let ambig = ApiError::AmbiguousControlInstance {
            profile_dir: PathBuf::from("p"),
            instances: vec!["a".to_owned(), "b".to_owned()],
        };
        assert_eq!(ambig.error_code(), ControlErrorCode::Rejected);

        let script = ApiError::Script("bad version".to_owned());
        assert_eq!(script.error_code(), ControlErrorCode::BadRequest);

        let io_err = ApiError::from(std::io::Error::other("disk error"));
        assert_eq!(io_err.error_code(), ControlErrorCode::InternalError);
    }
}
