#![forbid(unsafe_code)]

//! Reusable sandboxed document import worker library for `Rocx` and derivative editions.

use std::io::{stdin, stdout};
use std::process::ExitCode;

use rocx_io::FormatRegistry;
use rocx_os_sandbox::{OsSandboxLimits, enter_worker_sandbox};
use rocx_sandbox::{FrameKind, RetryTier, WorkerRequest, read_frame, write_postcard_frame};
pub use rocx_sandbox::{handle_import_with_registry, handle_import_with_registry_resolver};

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

/// Enters OS sandbox confinement, decodes one framed request using `resolve_registry`, and writes the response.
pub fn run_worker_with_registry_resolver<F>(resolve_registry: F) -> ExitCode
where
    F: FnOnce(Option<&[u8]>, bool) -> Result<FormatRegistry, String>,
{
    let os_limits = parse_cli_limits_from(std::env::args());
    if enter_worker_sandbox(&os_limits).is_err() {
        return ExitCode::from(EXIT_CONFINEMENT_FAILED);
    }

    let mut stdin_lock = stdin().lock();
    let Ok(mut req_bytes) = read_frame(
        &mut stdin_lock,
        FrameKind::Request,
        MAX_WORKER_IPC_BYTES,
        RetryTier::Standard,
        false,
    ) else {
        return ExitCode::from(EXIT_PROTOCOL_ERROR);
    };

    let req_result = postcard::from_bytes::<WorkerRequest>(&req_bytes);
    req_bytes.fill(0);
    let Ok(req) = req_result else {
        return ExitCode::from(EXIT_PROTOCOL_ERROR);
    };
    drop(req_bytes);

    let resp = handle_import_with_registry_resolver(req, resolve_registry);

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

/// Enters OS sandbox confinement, decodes one framed request using `registry`, and writes the response.
pub fn run_worker_with_registry(registry: FormatRegistry) -> ExitCode {
    run_worker_with_registry_resolver(move |_capability_token, _has_password| Ok(registry))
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
            limits: Box::new(ResourceLimits::DEFAULT),
            template_open_mode: TemplateOpenMode::OpenAsNewDocument,
            is_global_normal: false,
            skip_embedded_media: false,
            source_file_name: Some("note.txt".to_owned()),
            password: None,
            capability_token: None,
        };
        match handle_import_with_registry(ok_req, &registry) {
            WorkerResponse::Ok(payload) => assert_eq!(payload.format, FormatId::PlainText),
            other => panic!("expected Ok payload, got {other:?}"),
        }

        let bad_req = WorkerRequest::ImportDocument {
            format: FormatId::Docx,
            raw_bytes: b"not-a-valid-zip-docx".to_vec(),
            limits: Box::new(ResourceLimits::DEFAULT),
            template_open_mode: TemplateOpenMode::OpenAsNewDocument,
            is_global_normal: false,
            skip_embedded_media: true,
            source_file_name: Some("corrupt.docx".to_owned()),
            password: None,
            capability_token: None,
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

    #[test]
    fn handle_import_with_registry_resolver_enforces_token_and_password_checks() {
        use rocx_sandbox::WorkerPassword;

        use super::handle_import_with_registry_resolver;

        let req_with_token = WorkerRequest::ImportDocument {
            format: FormatId::PlainText,
            raw_bytes: b"Authorized body".to_vec(),
            limits: Box::new(ResourceLimits::DEFAULT),
            template_open_mode: TemplateOpenMode::OpenAsNewDocument,
            is_global_normal: false,
            skip_embedded_media: false,
            source_file_name: Some("auth.txt".to_owned()),
            password: Some(WorkerPassword::new("pw123")),
            capability_token: Some(vec![0x11, 0x22, 0x33]),
        };
        let ok_resp = handle_import_with_registry_resolver(req_with_token, |token, has_pw| {
            assert_eq!(token, Some([0x11u8, 0x22, 0x33].as_slice()));
            assert!(has_pw);
            Ok(FormatRegistry::with_builtin_codecs())
        });
        match ok_resp {
            WorkerResponse::Ok(payload) => assert_eq!(payload.format, FormatId::PlainText),
            other => panic!("expected Ok payload, got {other:?}"),
        }

        let denied_req = WorkerRequest::ImportDocument {
            format: FormatId::PlainText,
            raw_bytes: b"Denied body".to_vec(),
            limits: Box::new(ResourceLimits::DEFAULT),
            template_open_mode: TemplateOpenMode::OpenAsNewDocument,
            is_global_normal: false,
            skip_embedded_media: false,
            source_file_name: None,
            password: None,
            capability_token: None,
        };
        let err_resp = handle_import_with_registry_resolver(denied_req, |token, has_pw| {
            assert_eq!(token, None);
            assert!(!has_pw);
            Err("capability verification failed".to_owned())
        });
        match err_resp {
            WorkerResponse::Err(err) => {
                assert!(!err.panicked);
                assert_eq!(err.message, "capability verification failed");
            }
            other => panic!("expected Err payload, got {other:?}"),
        }
    }
}
