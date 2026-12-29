//! Supervisor orchestrating confined worker execution, hard kill, and parent-side validation.

use std::collections::BTreeMap;
use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use rocx_contracts::{ImportWarning, PartId};
use rocx_io::{FormatId, ImportOptions, ImportResult, TemplateOpenMode};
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
const MAX_EXTRA_ARGS: usize = 16;
const MAX_EXTRA_ARG_LEN: usize = 1024;

/// Per-spawn worker capability authentication arguments and token.
#[derive(Clone)]
pub struct WorkerSpawnAuth {
    /// Additional CLI flags appended after `--max-memory` and `--max-cpu`.
    pub extra_args: Vec<String>,
    /// Capability token attached to `WorkerRequest::ImportDocument`.
    pub capability_token: Vec<u8>,
}

impl std::fmt::Debug for WorkerSpawnAuth {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WorkerSpawnAuth")
            .field("extra_args", &self.extra_args)
            .field("capability_token", &"<redacted>")
            .finish()
    }
}

impl Drop for WorkerSpawnAuth {
    fn drop(&mut self) {
        self.capability_token.fill(0);
    }
}

/// Callback supplying per-spawn worker capability credentials and extra CLI arguments.
pub type WorkerCapabilityProvider = Arc<dyn Fn() -> Option<WorkerSpawnAuth> + Send + Sync>;

/// Pluggable IPC transport executing a serialized worker request without spawning a desktop subprocess.
pub trait SandboxWorkerTransport: Send + Sync {
    /// Executes one serialized [`WorkerRequest`] and returns serialized [`WorkerResponse`] bytes.
    fn execute_request(
        &self,
        encoded_request: &[u8],
        extra_args: &[String],
        opts: &ImportOptions,
        policy: &SandboxPolicy,
    ) -> Result<Vec<u8>, SandboxError>;
}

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
#[derive(Clone, Default)]
pub struct SandboxedDocumentLoader {
    explicit_worker_exe: Option<PathBuf>,
    capability_provider: Option<WorkerCapabilityProvider>,
    transport: Option<Arc<dyn SandboxWorkerTransport>>,
}

impl std::fmt::Debug for SandboxedDocumentLoader {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SandboxedDocumentLoader")
            .field("explicit_worker_exe", &self.explicit_worker_exe)
            .field(
                "has_capability_provider",
                &self.capability_provider.is_some(),
            )
            .field("has_transport", &self.transport.is_some())
            .finish()
    }
}

impl SandboxedDocumentLoader {
    /// Creates a loader that discovers `rocx-sandbox-worker` beside the current executable.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            explicit_worker_exe: None,
            capability_provider: None,
            transport: None,
        }
    }

    /// Creates a loader pinned to an explicit worker executable path (useful in tests/packaging).
    #[must_use]
    pub fn with_worker_exe(path: PathBuf) -> Self {
        Self {
            explicit_worker_exe: Some(path),
            capability_provider: None,
            transport: None,
        }
    }

    /// Creates a loader that dispatches requests over a custom [`SandboxWorkerTransport`].
    #[must_use]
    pub fn with_transport(transport: Arc<dyn SandboxWorkerTransport>) -> Self {
        Self {
            explicit_worker_exe: None,
            capability_provider: None,
            transport: Some(transport),
        }
    }

    /// Attaches a per-spawn capability provider supplying extra worker CLI args and tokens.
    #[must_use]
    pub fn with_capability_provider(mut self, provider: WorkerCapabilityProvider) -> Self {
        self.capability_provider = Some(provider);
        self
    }

    /// Attaches a custom [`SandboxWorkerTransport`] to this loader configuration.
    #[must_use]
    pub fn with_custom_transport(mut self, transport: Arc<dyn SandboxWorkerTransport>) -> Self {
        self.transport = Some(transport);
        self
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

        // A basename cannot identify the original template. Resolving it in the
        // worker would also require getcwd, which Linux confinement forbids.
        let template_source = deferred_template_source(&format, opts);
        let source_file_name = opts
            .source_path
            .as_deref()
            .filter(|_| template_source.is_none())
            .and_then(Path::file_name)
            .and_then(|n| n.to_str())
            .map(ToOwned::to_owned);
        let auth = self
            .capability_provider
            .as_ref()
            .and_then(|provider| provider());
        let (extra_args, capability_token) = match auth {
            Some(auth) => {
                validate_extra_args(&auth.extra_args, policy)?;
                (auth.extra_args.clone(), Some(auth.capability_token.clone()))
            }
            None => (Vec::new(), None),
        };

        let mut req = WorkerRequest::ImportDocument {
            format,
            raw_bytes: bytes.to_vec(),
            limits: Box::new(opts.limits),
            template_open_mode: opts.template_open_mode,
            is_global_normal: opts.is_global_normal,
            skip_embedded_media: policy.skip_embedded_media,
            source_file_name,
            password: opts
                .password
                .as_ref()
                .map(|cred| WorkerPassword::new(cred.as_str())),
            capability_token,
        };
        let resp_res = self.run_worker_request(&req, &extra_args, opts, policy);
        if let WorkerRequest::ImportDocument {
            capability_token: Some(tok),
            ..
        } = &mut req
        {
            tok.fill(0);
        }
        let resp = resp_res?;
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
                crate::embedded::validate_predecoded_media_cache(&payload.predecoded_media)
                    .map_err(|err| SandboxError {
                        kind: SandboxFailureKind::ProtocolViolation,
                        detail: format!("worker returned invalid predecoded media: {err}"),
                        exit_status: None,
                        tier: policy.tier,
                        skip_embedded_media: policy.skip_embedded_media,
                    })?;
                let mut package = payload.package;
                if let Some(path) = template_source {
                    package = package
                        .with_template_source(path)
                        .map_err(|_| SandboxError {
                            kind: SandboxFailureKind::WorkerIoError,
                            detail: "could not link document to its source template".to_owned(),
                            exit_status: None,
                            tier: policy.tier,
                            skip_embedded_media: policy.skip_embedded_media,
                        })?;
                }
                let warnings: Vec<ImportWarning> = payload.warnings;
                Ok(SandboxedImportResult {
                    import: ImportResult {
                        package,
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
        match self.run_worker_request(&req, &[], opts, policy)? {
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
        extra_args: &[String],
        opts: &ImportOptions,
        policy: &SandboxPolicy,
    ) -> Result<WorkerResponse, SandboxError> {
        validate_extra_args(extra_args, policy)?;
        let mut encoded_req = postcard::to_allocvec(req).map_err(|err| SandboxError {
            kind: SandboxFailureKind::ProtocolViolation,
            detail: format!("failed to serialize worker request: {err}"),
            exit_status: None,
            tier: policy.tier,
            skip_embedded_media: policy.skip_embedded_media,
        })?;
        if encoded_req.len() > policy.max_ipc_request_bytes {
            let len = encoded_req.len();
            encoded_req.fill(0);
            return Err(SandboxError {
                kind: SandboxFailureKind::ProtocolViolation,
                detail: format!(
                    "serialized request {len} bytes exceeds limit {}",
                    policy.max_ipc_request_bytes
                ),
                exit_status: None,
                tier: policy.tier,
                skip_embedded_media: policy.skip_embedded_media,
            });
        }

        if let Some(transport) = &self.transport {
            return run_transport_request(
                transport.as_ref(),
                &mut encoded_req,
                extra_args,
                opts,
                policy,
            );
        }

        self.run_process_request(encoded_req, extra_args, opts, policy)
    }

    fn run_process_request(
        &self,
        mut encoded_req: Vec<u8>,
        extra_args: &[String],
        opts: &ImportOptions,
        policy: &SandboxPolicy,
    ) -> Result<WorkerResponse, SandboxError> {
        let (mut child, mut stdin_pipe, mut stdout_pipe) =
            match self.spawn_confined_with_pipes(extra_args, policy) {
                Ok(parts) => parts,
                Err(err) => {
                    encoded_req.fill(0);
                    return Err(err);
                }
            };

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

    fn spawn_confined_with_pipes(
        &self,
        extra_args: &[String],
        policy: &SandboxPolicy,
    ) -> Result<(ConfinedChild, std::fs::File, std::fs::File), SandboxError> {
        let exe = self.resolve_worker_exe(policy)?;
        let mem_arg = policy.os_limits.max_memory_bytes.to_string();
        let cpu_arg = policy.os_limits.max_cpu_seconds.to_string();
        let mut args = vec![
            "--max-memory",
            mem_arg.as_str(),
            "--max-cpu",
            cpu_arg.as_str(),
        ];
        args.extend(extra_args.iter().map(String::as_str));

        let mut child =
            spawn_confined(&exe, &args, &policy.os_limits).map_err(|err| SandboxError {
                kind: SandboxFailureKind::SandboxUnavailable,
                detail: err.to_string(),
                exit_status: None,
                tier: policy.tier,
                skip_embedded_media: policy.skip_embedded_media,
            })?;

        let stdin_pipe = child.take_stdin().ok_or_else(|| SandboxError {
            kind: SandboxFailureKind::SandboxUnavailable,
            detail: "confined child missing stdin pipe".to_owned(),
            exit_status: None,
            tier: policy.tier,
            skip_embedded_media: policy.skip_embedded_media,
        })?;
        let stdout_pipe = child.take_stdout().ok_or_else(|| SandboxError {
            kind: SandboxFailureKind::SandboxUnavailable,
            detail: "confined child missing stdout pipe".to_owned(),
            exit_status: None,
            tier: policy.tier,
            skip_embedded_media: policy.skip_embedded_media,
        })?;

        Ok((child, stdin_pipe, stdout_pipe))
    }
}

fn run_transport_request(
    transport: &dyn SandboxWorkerTransport,
    encoded_req: &mut [u8],
    extra_args: &[String],
    opts: &ImportOptions,
    policy: &SandboxPolicy,
) -> Result<WorkerResponse, SandboxError> {
    let resp_res = transport.execute_request(encoded_req, extra_args, opts, policy);
    encoded_req.fill(0);
    let resp_bytes = resp_res?;
    if resp_bytes.len() > policy.max_ipc_response_bytes {
        return Err(SandboxError {
            kind: SandboxFailureKind::ProtocolViolation,
            detail: format!(
                "transport response {} bytes exceeds limit {}",
                resp_bytes.len(),
                policy.max_ipc_response_bytes
            ),
            exit_status: None,
            tier: policy.tier,
            skip_embedded_media: policy.skip_embedded_media,
        });
    }
    postcard::from_bytes::<WorkerResponse>(&resp_bytes).map_err(|err| SandboxError {
        kind: SandboxFailureKind::ProtocolViolation,
        detail: format!("failed to deserialize worker response: {err}"),
        exit_status: None,
        tier: policy.tier,
        skip_embedded_media: policy.skip_embedded_media,
    })
}

fn validate_extra_args(extra_args: &[String], policy: &SandboxPolicy) -> Result<(), SandboxError> {
    if extra_args.len() > MAX_EXTRA_ARGS {
        return Err(SandboxError {
            kind: SandboxFailureKind::ProtocolViolation,
            detail: format!(
                "worker extra_args count {} exceeds maximum {MAX_EXTRA_ARGS}",
                extra_args.len()
            ),
            exit_status: None,
            tier: policy.tier,
            skip_embedded_media: policy.skip_embedded_media,
        });
    }
    for arg in extra_args {
        if arg.len() > MAX_EXTRA_ARG_LEN {
            return Err(SandboxError {
                kind: SandboxFailureKind::ProtocolViolation,
                detail: format!(
                    "worker extra_arg length {} exceeds maximum {MAX_EXTRA_ARG_LEN}",
                    arg.len()
                ),
                exit_status: None,
                tier: policy.tier,
                skip_embedded_media: policy.skip_embedded_media,
            });
        }
        if arg.contains('\0') {
            return Err(SandboxError {
                kind: SandboxFailureKind::ProtocolViolation,
                detail: "worker extra_arg contains interior NUL byte".to_owned(),
                exit_status: None,
                tier: policy.tier,
                skip_embedded_media: policy.skip_embedded_media,
            });
        }
    }
    Ok(())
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

fn deferred_template_source<'a>(format: &FormatId, opts: &'a ImportOptions) -> Option<&'a Path> {
    opts.source_path.as_deref().filter(|_| {
        matches!(format, FormatId::Dotx | FormatId::Dotm)
            && opts.template_open_mode == TemplateOpenMode::OpenAsNewDocument
            && !opts.is_global_normal
    })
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
mod tests;
