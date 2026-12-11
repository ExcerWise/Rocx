//! Sandbox execution limits and user-selectable retry tiers.

use std::time::Duration;

use rocx_os_sandbox::OsSandboxLimits;
use serde::{Deserialize, Serialize};

/// Resource limit tier applied to a sandboxed document worker.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum RetryTier {
    /// Default conservative limits (`15 s` wall clock, `512 MiB` memory, `256 MiB` IPC).
    #[default]
    Standard,
    /// Elevated user-confirmed limits (`60 s` wall clock, `1.5 GiB` memory, `512 MiB` IPC).
    Elevated,
}

/// Complete supervision policy for one sandboxed document import invocation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SandboxPolicy {
    /// Active retry tier.
    pub tier: RetryTier,
    /// Hard wall-clock timeout enforced by the supervisor.
    pub wall_timeout: Duration,
    /// Maximum serialized IPC request bytes accepted.
    pub max_ipc_request_bytes: usize,
    /// Maximum serialized IPC response bytes accepted.
    pub max_ipc_response_bytes: usize,
    /// OS-level resource caps passed to `rocx-os-sandbox`.
    pub os_limits: OsSandboxLimits,
    /// When `true`, skips decoding/loading embedded images, SVGs, and fonts for recovery.
    pub skip_embedded_media: bool,
}

impl SandboxPolicy {
    /// Default standard confinement policy (`15 s`, `512 MiB` RAM).
    #[must_use]
    pub const fn standard() -> Self {
        Self {
            tier: RetryTier::Standard,
            wall_timeout: Duration::from_secs(15),
            max_ipc_request_bytes: 128 * 1024 * 1024,
            max_ipc_response_bytes: 256 * 1024 * 1024,
            os_limits: OsSandboxLimits {
                max_memory_bytes: 512 * 1024 * 1024,
                max_cpu_seconds: 15,
                max_open_files: 16,
            },
            skip_embedded_media: false,
        }
    }

    /// Elevated confinement policy (`60 s`, `1.5 GiB` RAM) still running with zero OS permissions.
    #[must_use]
    pub const fn elevated() -> Self {
        Self {
            tier: RetryTier::Elevated,
            wall_timeout: Duration::from_secs(60),
            max_ipc_request_bytes: 256 * 1024 * 1024,
            max_ipc_response_bytes: 512 * 1024 * 1024,
            os_limits: OsSandboxLimits {
                max_memory_bytes: 1536 * 1024 * 1024,
                max_cpu_seconds: 60,
                max_open_files: 16,
            },
            skip_embedded_media: false,
        }
    }

    /// Tablet standard confinement policy (`15 s`, `384 MiB` RAM).
    #[must_use]
    pub const fn tablet_standard() -> Self {
        Self {
            tier: RetryTier::Standard,
            wall_timeout: Duration::from_secs(15),
            max_ipc_request_bytes: 96 * 1024 * 1024,
            max_ipc_response_bytes: 192 * 1024 * 1024,
            os_limits: OsSandboxLimits {
                max_memory_bytes: 384 * 1024 * 1024,
                max_cpu_seconds: 15,
                max_open_files: 16,
            },
            skip_embedded_media: false,
        }
    }

    /// Tablet elevated confinement policy (`45 s`, `768 MiB` RAM) still running with zero OS permissions.
    #[must_use]
    pub const fn tablet_elevated() -> Self {
        Self {
            tier: RetryTier::Elevated,
            wall_timeout: Duration::from_secs(45),
            max_ipc_request_bytes: 192 * 1024 * 1024,
            max_ipc_response_bytes: 384 * 1024 * 1024,
            os_limits: OsSandboxLimits {
                max_memory_bytes: 768 * 1024 * 1024,
                max_cpu_seconds: 45,
                max_open_files: 16,
            },
            skip_embedded_media: false,
        }
    }

    /// Returns the base policy for `tier`.
    #[must_use]
    pub const fn for_tier(tier: RetryTier) -> Self {
        match tier {
            RetryTier::Standard => Self::standard(),
            RetryTier::Elevated => Self::elevated(),
        }
    }

    /// Sets `skip_embedded_media` while preserving all confinement and resource limits.
    #[must_use]
    pub const fn with_skip_embedded_media(mut self, skip: bool) -> Self {
        self.skip_embedded_media = skip;
        self
    }

    /// Overrides the wall-clock timeout (primarily for bounded tests).
    #[must_use]
    pub const fn with_wall_timeout(mut self, timeout: Duration) -> Self {
        self.wall_timeout = timeout;
        self
    }

    /// Overrides the OS memory cap in bytes (clamped to `rocx-os-sandbox` minimum on spawn).
    #[must_use]
    pub const fn with_max_memory_bytes(mut self, bytes: u64) -> Self {
        self.os_limits.max_memory_bytes = bytes;
        self
    }

    /// Overrides the OS CPU time cap in seconds (primarily for bounded tests).
    #[must_use]
    pub const fn with_max_cpu_seconds(mut self, seconds: u32) -> Self {
        self.os_limits.max_cpu_seconds = seconds;
        self
    }
}

impl Default for SandboxPolicy {
    fn default() -> Self {
        Self::standard()
    }
}

#[cfg(test)]
mod tests {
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
}
