use std::time::Duration;

use super::{RetryTier, SandboxPolicy};

#[test]
fn tablet_standard_policy_matches_expected_limits() {
    const MIB: usize = 1024 * 1024;
    const MIB_U64: u64 = 1024 * 1024;

    let tab_std = SandboxPolicy::tablet_standard();
    assert_eq!(tab_std.tier, RetryTier::Standard);
    assert_eq!(tab_std.wall_timeout, Duration::from_secs(15));
    assert_eq!(tab_std.max_ipc_request_bytes, 96 * MIB);
    assert_eq!(tab_std.max_ipc_response_bytes, 192 * MIB);
    assert_eq!(tab_std.os_limits.max_memory_bytes, 384 * MIB_U64);
    assert_eq!(tab_std.os_limits.max_cpu_seconds, 15);
    assert_eq!(tab_std.os_limits.max_open_files, 16);
    assert!(!tab_std.skip_embedded_media);
}

#[test]
fn tablet_elevated_policy_matches_expected_limits() {
    const MIB: usize = 1024 * 1024;
    const MIB_U64: u64 = 1024 * 1024;

    let tab_elev = SandboxPolicy::tablet_elevated();
    assert_eq!(tab_elev.tier, RetryTier::Elevated);
    assert_eq!(tab_elev.wall_timeout, Duration::from_secs(45));
    assert_eq!(tab_elev.max_ipc_request_bytes, 192 * MIB);
    assert_eq!(tab_elev.max_ipc_response_bytes, 384 * MIB);
    assert_eq!(tab_elev.os_limits.max_memory_bytes, 768 * MIB_U64);
    assert_eq!(tab_elev.os_limits.max_cpu_seconds, 45);
    assert_eq!(tab_elev.os_limits.max_open_files, 16);
    assert!(!tab_elev.skip_embedded_media);
}

#[test]
fn tablet_policy_hierarchy_and_desktop_comparison_invariants() {
    let tab_std = SandboxPolicy::tablet_standard();
    let tab_elev = SandboxPolicy::tablet_elevated();
    let desk_std = SandboxPolicy::standard();
    let desk_elev = SandboxPolicy::elevated();

    assert!(tab_elev.wall_timeout > tab_std.wall_timeout);
    assert!(tab_elev.os_limits.max_cpu_seconds > tab_std.os_limits.max_cpu_seconds);
    assert!(tab_elev.os_limits.max_memory_bytes > tab_std.os_limits.max_memory_bytes);
    assert!(tab_elev.max_ipc_request_bytes > tab_std.max_ipc_request_bytes);
    assert!(tab_elev.max_ipc_response_bytes > tab_std.max_ipc_response_bytes);

    assert!(tab_std.os_limits.max_memory_bytes < desk_std.os_limits.max_memory_bytes);
    assert!(tab_std.max_ipc_request_bytes < desk_std.max_ipc_request_bytes);
    assert!(tab_std.max_ipc_response_bytes < desk_std.max_ipc_response_bytes);
    assert!(tab_elev.os_limits.max_memory_bytes < desk_elev.os_limits.max_memory_bytes);
    assert!(tab_elev.wall_timeout < desk_elev.wall_timeout);
    assert!(tab_elev.max_ipc_request_bytes < desk_elev.max_ipc_request_bytes);
    assert!(tab_elev.max_ipc_response_bytes < desk_elev.max_ipc_response_bytes);
}
