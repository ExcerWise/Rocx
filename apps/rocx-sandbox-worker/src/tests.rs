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
