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
