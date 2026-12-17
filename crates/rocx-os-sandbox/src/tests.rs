use super::{
    OsSandboxError, OsSandboxLimits, WorkerExitStatus, is_platform_sandbox_supported,
    spawn_confined, validate_limits,
};

#[test]
fn default_limits_and_validation_enforce_minimum_bounds() {
    let def = OsSandboxLimits::default();
    assert_eq!(def.max_memory_bytes, 512 * 1024 * 1024);
    assert_eq!(def.max_cpu_seconds, 15);
    assert_eq!(def.max_open_files, 16);
    assert!(validate_limits(&def).is_ok());

    let low_mem = OsSandboxLimits {
        max_memory_bytes: 1024,
        ..def
    };
    assert!(matches!(
        validate_limits(&low_mem),
        Err(OsSandboxError::InvalidLimits(_))
    ));

    let zero_cpu = OsSandboxLimits {
        max_cpu_seconds: 0,
        ..def
    };
    assert!(matches!(
        validate_limits(&zero_cpu),
        Err(OsSandboxError::InvalidLimits(_))
    ));

    let low_fds = OsSandboxLimits {
        max_open_files: 4,
        ..def
    };
    assert!(matches!(
        validate_limits(&low_fds),
        Err(OsSandboxError::InvalidLimits(_))
    ));
}

#[test]
fn exit_status_display_and_missing_exe_error_are_descriptive() {
    assert_eq!(
        WorkerExitStatus::Exited(42).to_string(),
        "exited with code 42"
    );
    assert_eq!(
        WorkerExitStatus::TerminatedBySignal(9).to_string(),
        "terminated by signal 9"
    );
    assert_eq!(
        WorkerExitStatus::KilledByLimit.to_string(),
        "killed by OS resource limit"
    );
    assert_eq!(
        WorkerExitStatus::KilledBySupervisor.to_string(),
        "killed by supervisor"
    );
    assert!(is_platform_sandbox_supported());

    let missing = std::path::Path::new("nonexistent-rocx-worker-binary-xyz");
    let err = spawn_confined(missing, &[], &OsSandboxLimits::default())
        .err()
        .expect("missing executable must fail");
    assert!(matches!(err, OsSandboxError::SpawnFailed(_)));
}
