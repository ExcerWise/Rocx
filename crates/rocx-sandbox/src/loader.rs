//! Supervisor orchestrating confined worker execution, hard kill, and parent-side validation.

use std::collections::BTreeMap;
use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use rocx_contracts::{ImportWarning, PartId};
use rocx_io::{FormatId, ImportOptions, ImportResult};
use rocx_layout::MediaProbeMap;
use rocx_os_sandbox::{
    ConfinedChild, WorkerExitStatus, is_platform_sandbox_supported, spawn_confined,
};
use rocx_paint_ir::PredecodedMediaCache;

use crate::error::{SandboxError, SandboxFailureKind};
use crate::limits::SandboxPolicy;
use crate::protocol::{
    FrameKind, ValidatedEmbeddedFont, WorkerPassword, WorkerRequest, WorkerResponse, read_frame,
    write_frame,
};

#[cfg(feature = "test-probes")]
use crate::protocol::SelfTestKind;

const WORKER_BIN_NAME: &str = if cfg!(windows) {
    "rocx-sandbox-worker.exe"
} else {
    "rocx-sandbox-worker"
};
const POLL_INTERVAL: Duration = Duration::from_millis(5);
const EXIT_STATUS_CONFINEMENT_FAILED: i32 = 78;

/// Successful output returned by [`SandboxedDocumentLoader`].
#[derive(Debug, Clone)]
pub struct SandboxedImportResult {
    /// Core import result (`package`, `format`, `warnings`, `lossy_source`).
    pub import: ImportResult,
    /// Pre-decoded raster images and pre-translated SVG display commands.
    pub predecoded_media: Arc<PredecodedMediaCache>,
    /// Pre-probed raster/SVG natural dimensions for layout.
    pub preprobed_media: Arc<MediaProbeMap>,
    /// De-obfuscated, SFNT-validated embedded font payloads.
    pub validated_embedded_fonts: BTreeMap<PartId, ValidatedEmbeddedFont>,
}

/// Supervises isolated document import and media sanitization inside `rocx-sandbox-worker`.
#[derive(Debug, Clone, Default)]
pub struct SandboxedDocumentLoader {
    explicit_worker_exe: Option<PathBuf>,
}

impl SandboxedDocumentLoader {
    /// Creates a loader that discovers `rocx-sandbox-worker` beside the current executable.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            explicit_worker_exe: None,
        }
    }

    /// Creates a loader pinned to an explicit worker executable path (useful in tests/packaging).
    #[must_use]
    pub fn with_worker_exe(path: PathBuf) -> Self {
        Self {
            explicit_worker_exe: Some(path),
        }
    }

    /// Resolves the worker executable path or fails closed with [`SandboxFailureKind::SandboxUnavailable`].
    pub fn resolve_worker_exe(&self, policy: &SandboxPolicy) -> Result<PathBuf, SandboxError> {
        if !is_platform_sandbox_supported() {
            return Err(SandboxError {
                kind: SandboxFailureKind::SandboxUnavailable,
                detail: format!(
                    "OS sandboxing is not supported on platform `{}`",
                    std::env::consts::OS
                ),
                exit_status: None,
                tier: policy.tier,
                skip_embedded_media: policy.skip_embedded_media,
            });
        }
        if let Some(explicit) = &self.explicit_worker_exe {
            if explicit.is_file() {
                return Ok(explicit.clone());
            }
            return Err(SandboxError {
                kind: SandboxFailureKind::SandboxUnavailable,
                detail: format!(
                    "configured sandbox worker executable `{}` not found",
                    explicit.display()
                ),
                exit_status: None,
                tier: policy.tier,
                skip_embedded_media: policy.skip_embedded_media,
            });
        }

        if let Ok(current) = std::env::current_exe()
            && let Some(found) = resolve_worker_from_exe_path(&current)
        {
            return Ok(found);
        }

        Err(SandboxError {
            kind: SandboxFailureKind::SandboxUnavailable,
            detail: format!(
                "sandbox worker executable `{WORKER_BIN_NAME}` not found next to application binary"
            ),
            exit_status: None,
            tier: policy.tier,
            skip_embedded_media: policy.skip_embedded_media,
        })
    }

    /// Imports `bytes` inside a fresh confined worker process and validates the returned package.
    pub fn import_bytes(
        &self,
        format: FormatId,
        bytes: &[u8],
        opts: &ImportOptions,
        policy: &SandboxPolicy,
    ) -> Result<SandboxedImportResult, SandboxError> {
        if opts.cancel.is_cancelled() {
            return Err(SandboxError {
                kind: SandboxFailureKind::Cancelled,
                detail: "document load was cancelled before spawning sandbox worker".to_owned(),
                exit_status: None,
                tier: policy.tier,
                skip_embedded_media: policy.skip_embedded_media,
            });
        }
        if bytes.len() > opts.limits.max_package_bytes {
            return Err(SandboxError {
                kind: SandboxFailureKind::WorkerIoError,
                detail: format!(
                    "input size {} bytes exceeds package limit {}",
                    bytes.len(),
                    opts.limits.max_package_bytes
                ),
                exit_status: None,
                tier: policy.tier,
                skip_embedded_media: policy.skip_embedded_media,
            });
        }

        let source_file_name = opts
            .source_path
            .as_deref()
            .and_then(Path::file_name)
            .and_then(|n| n.to_str())
            .map(ToOwned::to_owned);
        let req = WorkerRequest::ImportDocument {
            format,
            raw_bytes: bytes.to_vec(),
            limits: opts.limits,
            template_open_mode: opts.template_open_mode,
            is_global_normal: opts.is_global_normal,
            skip_embedded_media: policy.skip_embedded_media,
            source_file_name,
            password: opts
                .password
                .as_ref()
                .map(|cred| WorkerPassword::new(cred.as_str())),
        };
        let resp = self.run_worker_request(&req, opts, policy)?;
        match resp {
            WorkerResponse::Ok(payload) => {
                payload
                    .package
                    .validate_deserialized_invariants(&opts.limits)
                    .map_err(|err| SandboxError {
                        kind: SandboxFailureKind::ProtocolViolation,
                        detail: format!("worker returned invalid package invariants: {err}"),
                        exit_status: None,
                        tier: policy.tier,
                        skip_embedded_media: policy.skip_embedded_media,
                    })?;
                let warnings: Vec<ImportWarning> = payload.warnings;
                Ok(SandboxedImportResult {
                    import: ImportResult {
                        package: payload.package,
                        format: payload.format,
                        warnings,
                        lossy_source: payload.lossy_source,
                    },
                    predecoded_media: Arc::new(payload.predecoded_media),
                    preprobed_media: Arc::new(payload.preprobed_media),
                    validated_embedded_fonts: payload.validated_embedded_fonts,
                })
            }
            WorkerResponse::Err(err) => Err(SandboxError {
                kind: if err.panicked {
                    SandboxFailureKind::WorkerCrashed
                } else {
                    SandboxFailureKind::WorkerIoError
                },
                detail: err.message,
                exit_status: Some("exited with code 0".to_owned()),
                tier: policy.tier,
                skip_embedded_media: policy.skip_embedded_media,
            }),
            #[cfg(feature = "test-probes")]
            WorkerResponse::SelfTestResult { .. } => Err(SandboxError {
                kind: SandboxFailureKind::ProtocolViolation,
                detail: "unexpected self-test response for ImportDocument request".to_owned(),
                exit_status: None,
                tier: policy.tier,
                skip_embedded_media: policy.skip_embedded_media,
            }),
        }
    }

    /// Executes a feature-gated confinement/crash probe inside the real sandbox worker.
    #[cfg(feature = "test-probes")]
    pub fn run_self_test(
        &self,
        probe: SelfTestKind,
        opts: &ImportOptions,
        policy: &SandboxPolicy,
    ) -> Result<(bool, String), SandboxError> {
        let req = WorkerRequest::SelfTest(probe);
        match self.run_worker_request(&req, opts, policy)? {
            WorkerResponse::SelfTestResult { blocked, detail } => Ok((blocked, detail)),
            WorkerResponse::Err(err) => Err(SandboxError {
                kind: SandboxFailureKind::WorkerCrashed,
                detail: err.message,
                exit_status: None,
                tier: policy.tier,
                skip_embedded_media: policy.skip_embedded_media,
            }),
            WorkerResponse::Ok(_) => Err(SandboxError {
                kind: SandboxFailureKind::ProtocolViolation,
                detail: "unexpected ImportDocument response for SelfTest request".to_owned(),
                exit_status: None,
                tier: policy.tier,
                skip_embedded_media: policy.skip_embedded_media,
            }),
        }
    }

    fn run_worker_request(
        &self,
        req: &WorkerRequest,
        opts: &ImportOptions,
        policy: &SandboxPolicy,
    ) -> Result<WorkerResponse, SandboxError> {
        let exe = self.resolve_worker_exe(policy)?;
        let mut encoded_req = postcard::to_allocvec(req).map_err(|err| SandboxError {
            kind: SandboxFailureKind::ProtocolViolation,
            detail: format!("failed to serialize worker request: {err}"),
            exit_status: None,
            tier: policy.tier,
            skip_embedded_media: policy.skip_embedded_media,
        })?;
        if encoded_req.len() > policy.max_ipc_request_bytes {
            return Err(SandboxError {
                kind: SandboxFailureKind::ProtocolViolation,
                detail: format!(
                    "serialized request {} bytes exceeds limit {}",
                    encoded_req.len(),
                    policy.max_ipc_request_bytes
                ),
                exit_status: None,
                tier: policy.tier,
                skip_embedded_media: policy.skip_embedded_media,
            });
        }

        let mem_arg = policy.os_limits.max_memory_bytes.to_string();
        let cpu_arg = policy.os_limits.max_cpu_seconds.to_string();
        let args = [
            "--max-memory",
            mem_arg.as_str(),
            "--max-cpu",
            cpu_arg.as_str(),
        ];

        let mut child =
            spawn_confined(&exe, &args, &policy.os_limits).map_err(|err| SandboxError {
                kind: SandboxFailureKind::SandboxUnavailable,
                detail: err.to_string(),
                exit_status: None,
                tier: policy.tier,
                skip_embedded_media: policy.skip_embedded_media,
            })?;

        let mut stdin_pipe = child.take_stdin().ok_or_else(|| SandboxError {
            kind: SandboxFailureKind::SandboxUnavailable,
            detail: "confined child missing stdin pipe".to_owned(),
            exit_status: None,
            tier: policy.tier,
            skip_embedded_media: policy.skip_embedded_media,
        })?;
        let mut stdout_pipe = child.take_stdout().ok_or_else(|| SandboxError {
            kind: SandboxFailureKind::SandboxUnavailable,
            detail: "confined child missing stdout pipe".to_owned(),
            exit_status: None,
            tier: policy.tier,
            skip_embedded_media: policy.skip_embedded_media,
        })?;

        let max_req = policy.max_ipc_request_bytes;
        let max_resp = policy.max_ipc_response_bytes;
        let tier = policy.tier;
        let skip_media = policy.skip_embedded_media;

        // Write request and read response on dedicated threads so pipe buffers never deadlock
        // while the supervisor enforces wall-clock timeout, cancellation, and RSS memory caps.
        let writer_handle = thread::spawn(move || {
            let res = write_frame(
                &mut stdin_pipe,
                FrameKind::Request,
                &encoded_req,
                max_req,
                tier,
                skip_media,
            );
            encoded_req.fill(0);
            drop(stdin_pipe);
            res
        });

        let reader_handle = thread::spawn(move || {
            let frame_res = read_frame(
                &mut stdout_pipe,
                FrameKind::Response,
                max_resp,
                tier,
                skip_media,
            );
            let mut trailing = [0u8; 1];
            let has_extra = matches!(stdout_pipe.read(&mut trailing), Ok(1..));
            (frame_res, has_extra)
        });

        let exit_status = supervise_child(&mut child, opts, policy, &reader_handle)?;
        let _ = writer_handle.join();
        let read_outcome = reader_handle.join().map_err(|_| SandboxError {
            kind: SandboxFailureKind::ProtocolViolation,
            detail: "IPC reader thread panicked".to_owned(),
            exit_status: Some(exit_status.to_string()),
            tier: policy.tier,
            skip_embedded_media: policy.skip_embedded_media,
        })?;

        interpret_worker_outcome(exit_status, read_outcome, policy)
    }
}

fn supervise_child(
    child: &mut ConfinedChild,
    opts: &ImportOptions,
    policy: &SandboxPolicy,
    reader_handle: &thread::JoinHandle<(Result<Vec<u8>, SandboxError>, bool)>,
) -> Result<WorkerExitStatus, SandboxError> {
    let deadline = Instant::now() + policy.wall_timeout;
    loop {
        if opts.cancel.is_cancelled() {
            let _ = child.terminate_hard();
            return Err(SandboxError {
                kind: SandboxFailureKind::Cancelled,
                detail: "document load cancelled by caller; sandbox worker terminated".to_owned(),
                exit_status: Some(WorkerExitStatus::KilledBySupervisor.to_string()),
                tier: policy.tier,
                skip_embedded_media: policy.skip_embedded_media,
            });
        }
        if Instant::now() >= deadline {
            let _ = child.terminate_hard();
            return Err(SandboxError {
                kind: SandboxFailureKind::TimedOut,
                detail: format!(
                    "sandbox worker exceeded {}s wall-clock limit and was killed",
                    policy.wall_timeout.as_secs()
                ),
                exit_status: Some(WorkerExitStatus::KilledBySupervisor.to_string()),
                tier: policy.tier,
                skip_embedded_media: policy.skip_embedded_media,
            });
        }
        if let Some(rss) = child.current_rss_bytes()
            && rss > policy.os_limits.max_memory_bytes
        {
            let _ = child.terminate_hard();
            return Err(SandboxError {
                kind: SandboxFailureKind::MemoryLimitExceeded,
                detail: format!(
                    "sandbox worker memory usage ({rss} bytes) exceeded {} byte cap and was killed",
                    policy.os_limits.max_memory_bytes
                ),
                exit_status: Some(WorkerExitStatus::KilledByLimit.to_string()),
                tier: policy.tier,
                skip_embedded_media: policy.skip_embedded_media,
            });
        }

        if let Some(status) = child.try_wait().map_err(|err| SandboxError {
            kind: SandboxFailureKind::WorkerCrashed,
            detail: format!("failed polling sandbox worker status: {err}"),
            exit_status: None,
            tier: policy.tier,
            skip_embedded_media: policy.skip_embedded_media,
        })? {
            return Ok(status);
        }

        if reader_handle.is_finished() {
            // Worker closed stdout; wait briefly for exit status within remaining deadline.
            let rem = deadline.saturating_duration_since(Instant::now());
            let wait_slice = rem.min(Duration::from_millis(250));
            let slice_end = Instant::now() + wait_slice;
            while Instant::now() < slice_end {
                if let Some(status) = child.try_wait().ok().flatten() {
                    return Ok(status);
                }
                thread::sleep(POLL_INTERVAL);
            }
            let _ = child.terminate_hard();
            return Ok(WorkerExitStatus::KilledBySupervisor);
        }

        thread::sleep(POLL_INTERVAL);
    }
}

fn interpret_worker_outcome(
    exit_status: WorkerExitStatus,
    read_outcome: (Result<Vec<u8>, SandboxError>, bool),
    policy: &SandboxPolicy,
) -> Result<WorkerResponse, SandboxError> {
    let (frame_res, has_extra) = read_outcome;
    match exit_status {
        WorkerExitStatus::Exited(0) => {
            if has_extra {
                return Err(SandboxError {
                    kind: SandboxFailureKind::ProtocolViolation,
                    detail: "worker wrote unexpected trailing bytes after IPC response".to_owned(),
                    exit_status: Some(exit_status.to_string()),
                    tier: policy.tier,
                    skip_embedded_media: policy.skip_embedded_media,
                });
            }
            let payload = frame_res?;
            postcard::from_bytes::<WorkerResponse>(&payload).map_err(|err| SandboxError {
                kind: SandboxFailureKind::ProtocolViolation,
                detail: format!("failed to deserialize worker response: {err}"),
                exit_status: Some(exit_status.to_string()),
                tier: policy.tier,
                skip_embedded_media: policy.skip_embedded_media,
            })
        }
        WorkerExitStatus::Exited(EXIT_STATUS_CONFINEMENT_FAILED) => Err(SandboxError {
            kind: SandboxFailureKind::SandboxUnavailable,
            detail: "worker failed to initialize OS sandbox confinement".to_owned(),
            exit_status: Some(exit_status.to_string()),
            tier: policy.tier,
            skip_embedded_media: policy.skip_embedded_media,
        }),
        WorkerExitStatus::KilledByLimit => Err(SandboxError {
            kind: SandboxFailureKind::MemoryLimitExceeded,
            detail: "sandbox worker exceeded OS memory or CPU resource limit".to_owned(),
            exit_status: Some(exit_status.to_string()),
            tier: policy.tier,
            skip_embedded_media: policy.skip_embedded_media,
        }),
        WorkerExitStatus::Exited(code) => {
            if let Err(frame_err) = frame_res
                && frame_err.kind == SandboxFailureKind::ProtocolViolation
            {
                return Err(frame_err);
            }
            Err(SandboxError {
                kind: classify_abnormal_exit_code(code),
                detail: format!("sandbox worker terminated abnormally ({exit_status})"),
                exit_status: Some(exit_status.to_string()),
                tier: policy.tier,
                skip_embedded_media: policy.skip_embedded_media,
            })
        }
        WorkerExitStatus::TerminatedBySignal(sig) => Err(SandboxError {
            kind: classify_signal_code(sig),
            detail: format!("sandbox worker crashed or was terminated by OS ({exit_status})"),
            exit_status: Some(exit_status.to_string()),
            tier: policy.tier,
            skip_embedded_media: policy.skip_embedded_media,
        }),
        WorkerExitStatus::KilledBySupervisor => Err(SandboxError {
            kind: SandboxFailureKind::WorkerCrashed,
            detail: "sandbox worker exited without completing IPC handshake".to_owned(),
            exit_status: Some(exit_status.to_string()),
            tier: policy.tier,
            skip_embedded_media: policy.skip_embedded_media,
        }),
    }
}

const fn classify_abnormal_exit_code(code: i32) -> SandboxFailureKind {
    // Windows NTSTATUS OOM / commit exhaustion vs stack overflow / access violation.
    let u = code as u32;
    if u == 0xC000_0017 || u == 0xC000_012D {
        SandboxFailureKind::MemoryLimitExceeded
    } else {
        SandboxFailureKind::WorkerCrashed
    }
}

const fn classify_signal_code(sig: i32) -> SandboxFailureKind {
    let u = sig as u32;
    if u == 0xC000_0017 || u == 0xC000_012D {
        SandboxFailureKind::MemoryLimitExceeded
    } else {
        SandboxFailureKind::WorkerCrashed
    }
}

fn resolve_worker_from_exe_path(current_exe: &Path) -> Option<PathBuf> {
    if let Some(exe_dir) = current_exe.parent()
        && let Some(found) = resolve_worker_in_dir(exe_dir)
    {
        return Some(found);
    }

    // When `rocx` or `rocx-cli` is invoked via a symlink (for example `/usr/local/bin/rocx-cli`
    // pointing into `/usr/lib/rocx/` or `Rocx.app/Contents/MacOS/`), resolve the canonical target.
    if let Ok(canonical) = std::fs::canonicalize(current_exe)
        && canonical != current_exe
        && let Some(canonical_dir) = canonical.parent()
    {
        return resolve_worker_in_dir(canonical_dir);
    }

    None
}

fn resolve_worker_in_dir(exe_dir: &Path) -> Option<PathBuf> {
    let sibling = exe_dir.join(WORKER_BIN_NAME);
    if sibling.is_file() {
        return Some(sibling);
    }
    // Support `cargo test` binaries located in `target/<profile>/deps/`.
    if exe_dir.file_name().is_some_and(|n| n == "deps")
        && let Some(profile_dir) = exe_dir.parent()
    {
        let target_bin = profile_dir.join(WORKER_BIN_NAME);
        if target_bin.is_file() {
            return Some(target_bin);
        }
    }
    // Support Cargo build-dir test layout `target/<profile>/build/<pkg>/<hash>/out/<test>`.
    if exe_dir.file_name().is_some_and(|n| n == "out")
        && exe_dir
            .ancestors()
            .nth(3)
            .and_then(|p| p.file_name())
            .is_some_and(|n| n == "build")
        && let Some(profile_dir) = exe_dir.ancestors().nth(4)
    {
        let target_bin = profile_dir.join(WORKER_BIN_NAME);
        if target_bin.is_file() {
            return Some(target_bin);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use std::time::{SystemTime, UNIX_EPOCH};

    use super::{WORKER_BIN_NAME, resolve_worker_from_exe_path};

    fn make_temp_root(label: &str) -> std::path::PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("rocx-sandbox-loader-{label}-{nanos}"));
        std::fs::create_dir_all(&dir).expect("create temp root");
        dir
    }

    #[test]
    fn resolve_worker_from_exe_path_finds_sibling_and_cargo_layouts() {
        let root = make_temp_root("layouts");

        // Direct sibling layout.
        let direct_dir = root.join("bin");
        std::fs::create_dir_all(&direct_dir).unwrap();
        let direct_exe = direct_dir.join("rocx");
        let direct_worker = direct_dir.join(WORKER_BIN_NAME);
        std::fs::write(&direct_exe, b"").unwrap();
        std::fs::write(&direct_worker, b"").unwrap();
        assert_eq!(
            resolve_worker_from_exe_path(&direct_exe),
            Some(direct_worker)
        );

        // `target/<profile>/deps/<test>` layout.
        let profile_dir = root.join("target").join("debug");
        let deps_dir = profile_dir.join("deps");
        std::fs::create_dir_all(&deps_dir).unwrap();
        let deps_exe = deps_dir.join("unit_test");
        let deps_worker = profile_dir.join(WORKER_BIN_NAME);
        std::fs::write(&deps_exe, b"").unwrap();
        std::fs::write(&deps_worker, b"").unwrap();
        assert_eq!(resolve_worker_from_exe_path(&deps_exe), Some(deps_worker));

        // `target/<profile>/build/<pkg>/<hash>/out/<test>` layout.
        let out_dir = profile_dir
            .join("build")
            .join("rocx")
            .join("abc123")
            .join("out");
        std::fs::create_dir_all(&out_dir).unwrap();
        let out_exe = out_dir.join("rocx_test");
        std::fs::write(&out_exe, b"").unwrap();
        assert_eq!(
            resolve_worker_from_exe_path(&out_exe),
            Some(profile_dir.join(WORKER_BIN_NAME))
        );

        let missing_dir = root.join("empty");
        std::fs::create_dir_all(&missing_dir).unwrap();
        assert_eq!(
            resolve_worker_from_exe_path(&missing_dir.join("rocx")),
            None
        );

        let _ = std::fs::remove_dir_all(&root);
    }

    #[cfg(unix)]
    #[test]
    fn resolve_worker_from_exe_path_follows_symlinked_binary() {
        let root = make_temp_root("symlink");
        let lib_dir = root.join("lib").join("rocx");
        let bin_dir = root.join("bin");
        std::fs::create_dir_all(&lib_dir).unwrap();
        std::fs::create_dir_all(&bin_dir).unwrap();

        let real_exe = lib_dir.join("rocx-cli");
        let real_worker = lib_dir.join(WORKER_BIN_NAME);
        std::fs::write(&real_exe, b"").unwrap();
        std::fs::write(&real_worker, b"").unwrap();

        let symlink_exe = bin_dir.join("rocx-cli");
        std::os::unix::fs::symlink(&real_exe, &symlink_exe).unwrap();

        let resolved = resolve_worker_from_exe_path(&symlink_exe).expect("resolve via symlink");
        assert_eq!(
            std::fs::canonicalize(resolved).unwrap(),
            std::fs::canonicalize(real_worker).unwrap()
        );

        let _ = std::fs::remove_dir_all(&root);
    }
}
