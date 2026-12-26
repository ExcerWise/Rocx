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

#[test]
fn parse_cli_limits_handles_trailing_flags_without_values() {
    assert_eq!(
        parse_cli_limits_from(["rocx-sandbox-worker", "--max-memory"]),
        OsSandboxLimits::default()
    );
    assert_eq!(
        parse_cli_limits_from(["rocx-sandbox-worker", "--max-cpu"]),
        OsSandboxLimits::default()
    );
}

#[test]
fn run_worker_with_io_covers_success_and_error_exit_codes() {
    use std::io::{self, Cursor, Write};
    use std::process::ExitCode;

    use rocx_os_sandbox::OsSandboxError;
    use rocx_sandbox::{FrameKind, RetryTier, read_frame, write_frame, write_postcard_frame};

    use super::{
        EXIT_CONFINEMENT_FAILED, EXIT_PROTOCOL_ERROR, MAX_WORKER_IPC_BYTES, run_worker_with_io,
    };

    struct FailingWriter;
    impl Write for FailingWriter {
        fn write(&mut self, _buf: &[u8]) -> io::Result<usize> {
            Err(io::Error::new(io::ErrorKind::BrokenPipe, "broken pipe"))
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    // 1. Confinement failure returns EXIT_CONFINEMENT_FAILED (78).
    let mut empty_in = Cursor::new(Vec::<u8>::new());
    let mut out = Vec::new();
    let code = run_worker_with_io(
        &mut empty_in,
        &mut out,
        || Err(OsSandboxError::ConfinementFailed("denied".to_owned())),
        |_, _| Ok(FormatRegistry::with_builtin_codecs()),
    );
    assert_eq!(code, ExitCode::from(EXIT_CONFINEMENT_FAILED));
    assert!(out.is_empty());

    // 2. Empty / malformed frame returns EXIT_PROTOCOL_ERROR (79).
    let mut bad_frame = Cursor::new(b"bad".to_vec());
    let code = run_worker_with_io(
        &mut bad_frame,
        &mut out,
        || Ok(()),
        |_, _| Ok(FormatRegistry::with_builtin_codecs()),
    );
    assert_eq!(code, ExitCode::from(EXIT_PROTOCOL_ERROR));

    // 3. Valid request frame carrying corrupt postcard payload returns EXIT_PROTOCOL_ERROR (79).
    let mut corrupt_framed = Vec::new();
    write_frame(
        &mut corrupt_framed,
        FrameKind::Request,
        &[0xFF, 0xFF, 0xFF],
        MAX_WORKER_IPC_BYTES,
        RetryTier::Standard,
        false,
    )
    .expect("frame corrupt payload");
    let code = run_worker_with_io(
        &mut Cursor::new(corrupt_framed),
        &mut out,
        || Ok(()),
        |_, _| Ok(FormatRegistry::with_builtin_codecs()),
    );
    assert_eq!(code, ExitCode::from(EXIT_PROTOCOL_ERROR));

    // 4. Valid framed request round-trips to a framed WorkerResponse::Ok and ExitCode::SUCCESS.
    let req = WorkerRequest::ImportDocument {
        format: FormatId::PlainText,
        raw_bytes: b"Framed worker body".to_vec(),
        limits: Box::new(ResourceLimits::DEFAULT),
        template_open_mode: TemplateOpenMode::OpenAsNewDocument,
        is_global_normal: false,
        skip_embedded_media: false,
        source_file_name: Some("sample.txt".to_owned()),
        password: None,
        capability_token: None,
    };
    let mut valid_in = Vec::new();
    write_postcard_frame(
        &mut valid_in,
        FrameKind::Request,
        &req,
        MAX_WORKER_IPC_BYTES,
        RetryTier::Standard,
        false,
    )
    .expect("write request frame");

    let mut response_buf = Vec::new();
    let code = run_worker_with_io(
        &mut Cursor::new(valid_in.clone()),
        &mut response_buf,
        || Ok(()),
        |_, _| Ok(FormatRegistry::with_builtin_codecs()),
    );
    assert_eq!(code, ExitCode::SUCCESS);
    let resp_bytes = read_frame(
        &mut Cursor::new(response_buf),
        FrameKind::Response,
        MAX_WORKER_IPC_BYTES,
        RetryTier::Standard,
        false,
    )
    .expect("read response frame");
    let resp: WorkerResponse = postcard::from_bytes(&resp_bytes).expect("decode response payload");
    match resp {
        WorkerResponse::Ok(payload) => assert_eq!(payload.format, FormatId::PlainText),
        other => panic!("expected Ok response, got {other:?}"),
    }

    // 5. Write error while sending framed response returns EXIT_PROTOCOL_ERROR (79).
    let code = run_worker_with_io(
        &mut Cursor::new(valid_in),
        &mut FailingWriter,
        || Ok(()),
        |_, _| Ok(FormatRegistry::with_builtin_codecs()),
    );
    assert_eq!(code, ExitCode::from(EXIT_PROTOCOL_ERROR));
}
