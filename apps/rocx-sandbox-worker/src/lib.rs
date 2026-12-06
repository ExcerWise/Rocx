#![forbid(unsafe_code)]

//! Reusable sandboxed document import worker library for `Rocx` and derivative editions.

use std::io::{stdin, stdout};
use std::path::PathBuf;
use std::process::ExitCode;

use rocx_io::{FormatRegistry, ImportOptions, SecretCredential};
use rocx_os_sandbox::{OsSandboxLimits, enter_worker_sandbox};
use rocx_sandbox::{
    FrameKind, RetryTier, WorkerErrorPayload, WorkerImportPayload, WorkerRequest, WorkerResponse,
    read_frame, sanitize_embedded_elements, write_postcard_frame,
};

#[cfg(feature = "test-probes")]
use rocx_sandbox::SelfTestKind;

const EXIT_CONFINEMENT_FAILED: u8 = 78;
const EXIT_PROTOCOL_ERROR: u8 = 79;
const MAX_WORKER_IPC_BYTES: usize = 512 * 1024 * 1024;

/// Parses `--max-memory` and `--max-cpu` worker resource limits from command-line arguments.
#[must_use]
pub fn parse_cli_limits_from<I, S>(args: I) -> OsSandboxLimits
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    let mut limits = OsSandboxLimits::default();
    let mut iter = args.into_iter().skip(1);
    while let Some(flag) = iter.next() {
        match flag.as_ref() {
            "--max-memory" => {
                if let Some(val) = iter.next()
                    && let Ok(bytes) = val.as_ref().parse::<u64>()
                {
                    limits.max_memory_bytes = bytes;
                }
            }
            "--max-cpu" => {
                if let Some(val) = iter.next()
                    && let Ok(secs) = val.as_ref().parse::<u32>()
                {
                    limits.max_cpu_seconds = secs;
                }
            }
            _ => {}
        }
    }
    limits
}

/// Executes one [`WorkerRequest`] against the provided [`FormatRegistry`].
#[must_use]
pub fn handle_import_with_registry(
    req: WorkerRequest,
    registry: &FormatRegistry,
) -> WorkerResponse {
    match req {
        WorkerRequest::ImportDocument {
            format,
            raw_bytes,
            limits,
            template_open_mode,
            is_global_normal,
            skip_embedded_media,
            source_file_name,
            password,
        } => {
            let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                let opts = ImportOptions {
                    limits,
                    template_open_mode,
                    source_path: source_file_name.map(PathBuf::from),
                    is_global_normal,
                    password: password.map(|pw| SecretCredential::new(pw.as_str())),
                    ..ImportOptions::default()
                };
                let mut imported = registry.import_bytes(&format, &raw_bytes, &opts)?;
                let sanitized = sanitize_embedded_elements(
                    &mut imported.package,
                    skip_embedded_media,
                    &mut imported.warnings,
                );
                Ok::<_, rocx_io::IoError>(WorkerImportPayload {
                    package: imported.package,
                    format: imported.format,
                    warnings: imported.warnings,
                    lossy_source: imported.lossy_source,
                    predecoded_media: sanitized.predecoded_media,
                    preprobed_media: sanitized.preprobed_media,
                    validated_embedded_fonts: sanitized.validated_embedded_fonts,
                })
            }));
            match outcome {
                Ok(Ok(payload)) => WorkerResponse::Ok(Box::new(payload)),
                Ok(Err(err)) => WorkerResponse::Err(WorkerErrorPayload {
                    message: err.to_string(),
                    panicked: false,
                }),
                Err(_) => WorkerResponse::Err(WorkerErrorPayload {
                    message: "sandbox worker panicked while decoding document".to_owned(),
                    panicked: true,
                }),
            }
        }
        #[cfg(feature = "test-probes")]
        WorkerRequest::SelfTest(probe) => run_self_test_probe(probe),
    }
}

#[cfg(feature = "test-probes")]
fn run_self_test_probe(probe: SelfTestKind) -> WorkerResponse {
    match probe {
        SelfTestKind::AttemptFileRead(path) => match std::fs::read(&path) {
            Ok(bytes) => WorkerResponse::SelfTestResult {
                blocked: false,
                detail: format!("unexpectedly read {} bytes", bytes.len()),
            },
            Err(err) => WorkerResponse::SelfTestResult {
                blocked: true,
                detail: err.to_string(),
            },
        },
        SelfTestKind::AttemptFileMetadata(path) => match std::fs::metadata(&path) {
            Ok(meta) => WorkerResponse::SelfTestResult {
                blocked: false,
                detail: format!("unexpectedly read metadata (len={})", meta.len()),
            },
            Err(err) => WorkerResponse::SelfTestResult {
                blocked: true,
                detail: err.to_string(),
            },
        },
        SelfTestKind::AttemptReadEnvVar(name) => match std::env::var_os(&name) {
            Some(val) => WorkerResponse::SelfTestResult {
                blocked: false,
                detail: format!("unexpectedly observed env var ({} bytes)", val.len()),
            },
            None => WorkerResponse::SelfTestResult {
                blocked: true,
                detail: "environment variable absent".to_owned(),
            },
        },
        SelfTestKind::AttemptFileWrite(path) => match std::fs::write(&path, b"sandbox-escape") {
            Ok(()) => WorkerResponse::SelfTestResult {
                blocked: false,
                detail: "unexpectedly wrote file".to_owned(),
            },
            Err(err) => WorkerResponse::SelfTestResult {
                blocked: true,
                detail: err.to_string(),
            },
        },
        SelfTestKind::AttemptTcpConnect(port) => {
            let addr = std::net::SocketAddr::from(([127, 0, 0, 1], port));
            match std::net::TcpStream::connect_timeout(&addr, std::time::Duration::from_millis(500))
            {
                Ok(_) => WorkerResponse::SelfTestResult {
                    blocked: false,
                    detail: "unexpectedly connected to loopback TCP listener".to_owned(),
                },
                Err(err) => WorkerResponse::SelfTestResult {
                    blocked: true,
                    detail: err.to_string(),
                },
            }
        }
        SelfTestKind::AttemptSpawnChild => {
            let cmd = if cfg!(windows) { "cmd.exe" } else { "/bin/sh" };
            match std::process::Command::new(cmd).arg("--help").output() {
                Ok(out) => WorkerResponse::SelfTestResult {
                    blocked: false,
                    detail: format!("unexpectedly spawned child: {:?}", out.status),
                },
                Err(err) => WorkerResponse::SelfTestResult {
                    blocked: true,
                    detail: err.to_string(),
                },
            }
        }
        SelfTestKind::InfiniteLoop => loop {
            std::hint::spin_loop();
        },
        SelfTestKind::StackOverflow => {
            #[allow(unconditional_recursion)]
            fn recurse(depth: usize) -> usize {
                let buf = std::hint::black_box([depth as u8; 4096]);
                usize::from(buf[0]).wrapping_add(recurse(depth.wrapping_add(1)))
            }
            let _ = std::hint::black_box(recurse(1));
            WorkerResponse::SelfTestResult {
                blocked: false,
                detail: "recursion returned".to_owned(),
            }
        }
        SelfTestKind::RunawayAllocation(chunk_bytes) => {
            let mut slabs: Vec<Vec<u8>> = Vec::new();
            let size = chunk_bytes.max(1024 * 1024);
            loop {
                let mut slab = vec![0xA5u8; size];
                slab[0] = 1;
                slab[size - 1] = 2;
                slabs.push(std::hint::black_box(slab));
            }
        }
    }
}

/// Enters OS sandbox confinement, decodes one framed request using `registry`, and writes the response.
pub fn run_worker_with_registry(registry: FormatRegistry) -> ExitCode {
    let os_limits = parse_cli_limits_from(std::env::args());
    if enter_worker_sandbox(&os_limits).is_err() {
        return ExitCode::from(EXIT_CONFINEMENT_FAILED);
    }

    let mut stdin_lock = stdin().lock();
    let Ok(req_bytes) = read_frame(
        &mut stdin_lock,
        FrameKind::Request,
        MAX_WORKER_IPC_BYTES,
        RetryTier::Standard,
        false,
    ) else {
        return ExitCode::from(EXIT_PROTOCOL_ERROR);
    };

    let Ok(req) = postcard::from_bytes::<WorkerRequest>(&req_bytes) else {
        return ExitCode::from(EXIT_PROTOCOL_ERROR);
    };
    drop(req_bytes);

    let resp = handle_import_with_registry(req, &registry);

    let mut stdout_lock = stdout().lock();
    if write_postcard_frame(
        &mut stdout_lock,
        FrameKind::Response,
        &resp,
        MAX_WORKER_IPC_BYTES,
        RetryTier::Standard,
        false,
    )
    .is_err()
    {
        return ExitCode::from(EXIT_PROTOCOL_ERROR);
    }

    ExitCode::SUCCESS
}

/// Runs the sandbox worker using the built-in Community [`FormatRegistry`].
pub fn run_worker() -> ExitCode {
    run_worker_with_registry(FormatRegistry::with_builtin_codecs())
}

#[cfg(test)]
mod tests {
    use rocx_contracts::ResourceLimits;
    use rocx_io::{FormatId, FormatRegistry, TemplateOpenMode};
    use rocx_os_sandbox::OsSandboxLimits;
    use rocx_sandbox::{WorkerRequest, WorkerResponse};

    use super::{handle_import_with_registry, parse_cli_limits_from};

    #[test]
    fn parse_cli_limits_parses_overrides_and_ignores_invalid_values() {
        let defaults = parse_cli_limits_from(["rocx-sandbox-worker"]);
        assert_eq!(defaults, OsSandboxLimits::default());

        let parsed = parse_cli_limits_from([
            "rocx-sandbox-worker",
            "--max-memory",
            "268435456",
            "--max-cpu",
            "15",
            "--unknown",
            "value",
        ]);
        assert_eq!(parsed.max_memory_bytes, 268_435_456);
        assert_eq!(parsed.max_cpu_seconds, 15);

        let invalid = parse_cli_limits_from([
            "rocx-sandbox-worker",
            "--max-memory",
            "not-a-number",
            "--max-cpu",
            "bad",
        ]);
        assert_eq!(invalid, OsSandboxLimits::default());
    }

    #[test]
    fn handle_import_with_registry_handles_valid_txt_and_rejects_corrupt_docx() {
        let registry = FormatRegistry::with_builtin_codecs();

        let ok_req = WorkerRequest::ImportDocument {
            format: FormatId::PlainText,
            raw_bytes: b"Hello sandbox worker".to_vec(),
            limits: ResourceLimits::DEFAULT,
            template_open_mode: TemplateOpenMode::OpenAsNewDocument,
            is_global_normal: false,
            skip_embedded_media: false,
            source_file_name: Some("note.txt".to_owned()),
            password: None,
        };
        match handle_import_with_registry(ok_req, &registry) {
            WorkerResponse::Ok(payload) => assert_eq!(payload.format, FormatId::PlainText),
            other => panic!("expected Ok payload, got {other:?}"),
        }

        let bad_req = WorkerRequest::ImportDocument {
            format: FormatId::Docx,
            raw_bytes: b"not-a-valid-zip-docx".to_vec(),
            limits: ResourceLimits::DEFAULT,
            template_open_mode: TemplateOpenMode::OpenAsNewDocument,
            is_global_normal: false,
            skip_embedded_media: true,
            source_file_name: Some("corrupt.docx".to_owned()),
            password: None,
        };
        match handle_import_with_registry(bad_req, &registry) {
            WorkerResponse::Err(err) => {
                assert!(!err.panicked);
                assert!(!err.message.is_empty());
            }
            other => panic!("expected Err payload, got {other:?}"),
        }

        let pw = rocx_sandbox::WorkerPassword::new("S3cr3t!");
        assert_eq!(format!("{pw:?}"), "WorkerPassword(<redacted>)");
        assert_eq!(pw.as_str(), "S3cr3t!");
    }
}
