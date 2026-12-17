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
        AndroidFfiError::from(CommandError::Io(IoError::InvalidInput(
            "bad doc".to_owned()
        ))),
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
