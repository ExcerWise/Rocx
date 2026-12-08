#![deny(unsafe_code)]

//! Cross-platform OS-enforced zero-permission worker process confinement.
//!
//! This crate isolates all platform FFI needed to launch an untrusted worker process with zero
//! filesystem, network, UI, or child-process capabilities, bounded memory/CPU limits, and
//! deterministic hard-kill cleanup. All other workspace crates keep `#![forbid(unsafe_code)]`.

use std::fmt;
use std::fs::File;
use std::path::Path;

use thiserror::Error;

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "macos")]
mod macos;
#[cfg(windows)]
mod windows;

/// OS-enforced resource limits applied to a confined worker process.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OsSandboxLimits {
    /// Hard virtual/commit/RSS memory cap in bytes.
    pub max_memory_bytes: u64,
    /// Hard CPU time cap in seconds.
    pub max_cpu_seconds: u32,
    /// Maximum open file descriptors permitted inside the worker.
    pub max_open_files: u32,
}

impl Default for OsSandboxLimits {
    fn default() -> Self {
        Self {
            max_memory_bytes: 512 * 1024 * 1024,
            max_cpu_seconds: 15,
            max_open_files: 16,
        }
    }
}

/// Errors returned by platform process confinement and hard-kill operations.
#[derive(Debug, Error)]
pub enum OsSandboxError {
    /// Failed to create pipes or spawn the worker executable.
    #[error("failed to spawn confined worker: {0}")]
    SpawnFailed(String),
    /// Platform confinement primitives failed to initialize.
    #[error("failed to apply OS confinement: {0}")]
    ConfinementFailed(String),
    /// OS resource limits could not be configured.
    #[error("failed to apply OS resource limits: {0}")]
    ResourceLimitFailed(String),
    /// Current target OS is unsupported for zero-permission sandboxing.
    #[error("unsupported sandboxing platform: {0}")]
    UnsupportedPlatform(String),
    /// Failed to hard-terminate the worker process.
    #[error("failed to terminate worker process: {0}")]
    KillFailed(String),
    /// Invalid limit configuration supplied by caller.
    #[error("invalid sandbox limits: {0}")]
    InvalidLimits(String),
    /// Underlying OS I/O failure.
    #[error("sandbox I/O error: {0}")]
    Io(#[from] std::io::Error),
}

/// Terminal state of a confined worker process.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WorkerExitStatus {
    /// Process exited cleanly or aborted with an OS exit/status code.
    Exited(i32),
    /// Process was terminated by an OS signal (Unix) or fatal exception code.
    TerminatedBySignal(i32),
    /// Process was terminated because it exceeded an OS memory or CPU limit.
    KilledByLimit,
    /// Process was forcibly terminated by the supervisor.
    KilledBySupervisor,
}

impl fmt::Display for WorkerExitStatus {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Exited(code) => write!(f, "exited with code {code}"),
            Self::TerminatedBySignal(sig) => write!(f, "terminated by signal {sig}"),
            Self::KilledByLimit => f.write_str("killed by OS resource limit"),
            Self::KilledBySupervisor => f.write_str("killed by supervisor"),
        }
    }
}

#[cfg(windows)]
type PlatformChild = windows::WindowsChild;
#[cfg(target_os = "linux")]
type PlatformChild = linux::LinuxChild;
#[cfg(target_os = "macos")]
type PlatformChild = macos::MacosChild;

#[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
struct UnsupportedChild;

#[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
type PlatformChild = UnsupportedChild;

/// Handle to a running confined worker process with anonymous stdin/stdout pipes.
pub struct ConfinedChild {
    inner: PlatformChild,
}

impl ConfinedChild {
    /// Takes ownership of the pipe connected to the worker's `stdin`.
    pub fn take_stdin(&mut self) -> Option<File> {
        self.inner.take_stdin()
    }

    /// Takes ownership of the pipe connected to the worker's `stdout`.
    pub fn take_stdout(&mut self) -> Option<File> {
        self.inner.take_stdout()
    }

    /// Non-blocking check for whether the worker has exited.
    pub fn try_wait(&mut self) -> Result<Option<WorkerExitStatus>, OsSandboxError> {
        self.inner.try_wait()
    }

    /// Blocks until the worker exits and returns its classified status.
    pub fn wait(&mut self) -> Result<WorkerExitStatus, OsSandboxError> {
        self.inner.wait()
    }

    /// Returns the worker's current resident memory usage in bytes, if measurable by the OS.
    #[must_use]
    pub fn current_rss_bytes(&self) -> Option<u64> {
        self.inner.current_rss_bytes()
    }

    /// Unconditionally hard-kills the worker process (and any job/process-group descendants).
    pub fn terminate_hard(&mut self) -> Result<(), OsSandboxError> {
        self.inner.terminate_hard()
    }
}

impl Drop for ConfinedChild {
    fn drop(&mut self) {
        let _ = self.inner.terminate_hard();
    }
}

/// Validates `limits` before applying OS confinement.
pub fn validate_limits(limits: &OsSandboxLimits) -> Result<(), OsSandboxError> {
    if limits.max_memory_bytes < 16 * 1024 * 1024 {
        return Err(OsSandboxError::InvalidLimits(
            "max_memory_bytes must be at least 16 MiB".to_owned(),
        ));
    }
    if limits.max_cpu_seconds == 0 {
        return Err(OsSandboxError::InvalidLimits(
            "max_cpu_seconds must be greater than zero".to_owned(),
        ));
    }
    if limits.max_open_files < 8 {
        return Err(OsSandboxError::InvalidLimits(
            "max_open_files must be at least 8".to_owned(),
        ));
    }
    Ok(())
}

/// Returns `true` when hard OS sandboxing is supported on the current target platform.
#[must_use]
pub const fn is_platform_sandbox_supported() -> bool {
    cfg!(any(windows, target_os = "linux", target_os = "macos"))
}

/// Spawns `exe` inside a fresh, zero-permission OS sandbox with anonymous `stdin`/`stdout` pipes.
pub fn spawn_confined(
    exe: &Path,
    args: &[&str],
    limits: &OsSandboxLimits,
) -> Result<ConfinedChild, OsSandboxError> {
    validate_limits(limits)?;
    if !exe.is_file() {
        return Err(OsSandboxError::SpawnFailed(format!(
            "worker executable `{}` does not exist or is not a regular file",
            exe.display()
        )));
    }
    #[cfg(windows)]
    {
        let inner = windows::spawn_confined_windows(exe, args, limits)?;
        Ok(ConfinedChild { inner })
    }
    #[cfg(target_os = "linux")]
    {
        let inner = linux::spawn_confined_linux(exe, args, limits)?;
        Ok(ConfinedChild { inner })
    }
    #[cfg(target_os = "macos")]
    {
        let inner = macos::spawn_confined_macos(exe, args, limits)?;
        Ok(ConfinedChild { inner })
    }
    #[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
    {
        let _ = args;
        Err(OsSandboxError::UnsupportedPlatform(
            std::env::consts::OS.to_owned(),
        ))
    }
}

/// Applies irreversible self-confinement inside the worker process before reading untrusted input.
pub fn enter_worker_sandbox(limits: &OsSandboxLimits) -> Result<(), OsSandboxError> {
    validate_limits(limits)?;
    #[cfg(windows)]
    {
        windows::enter_worker_sandbox_windows(limits)
    }
    #[cfg(target_os = "linux")]
    {
        linux::enter_worker_sandbox_linux(limits)
    }
    #[cfg(target_os = "macos")]
    {
        macos::enter_worker_sandbox_macos(limits)
    }
    #[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
    {
        Err(OsSandboxError::UnsupportedPlatform(
            std::env::consts::OS.to_owned(),
        ))
    }
}

#[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
impl UnsupportedChild {
    fn take_stdin(&mut self) -> Option<File> {
        None
    }
    fn take_stdout(&mut self) -> Option<File> {
        None
    }
    fn try_wait(&mut self) -> Result<Option<WorkerExitStatus>, OsSandboxError> {
        Err(OsSandboxError::UnsupportedPlatform(
            std::env::consts::OS.to_owned(),
        ))
    }
    fn wait(&mut self) -> Result<WorkerExitStatus, OsSandboxError> {
        Err(OsSandboxError::UnsupportedPlatform(
            std::env::consts::OS.to_owned(),
        ))
    }
    fn current_rss_bytes(&self) -> Option<u64> {
        None
    }
    fn terminate_hard(&mut self) -> Result<(), OsSandboxError> {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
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
}
