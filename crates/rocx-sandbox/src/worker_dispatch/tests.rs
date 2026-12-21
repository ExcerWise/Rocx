use rocx_contracts::ResourceLimits;
use rocx_io::{
    DocumentImporter, FormatId, FormatRegistry, ImportOptions, ImportResult, IoError,
    TemplateOpenMode,
};

use super::{handle_import_with_registry, handle_import_with_registry_resolver};
use crate::protocol::{WorkerPassword, WorkerRequest, WorkerResponse};

struct PanickingImporter;

impl DocumentImporter for PanickingImporter {
    fn format(&self) -> FormatId {
        FormatId::PlainText
    }

    fn import(&self, _bytes: &[u8], _opts: &ImportOptions) -> Result<ImportResult, IoError> {
        panic!("simulated codec panic");
    }
}

fn sample_request(format: FormatId, raw_bytes: Vec<u8>) -> WorkerRequest {
    WorkerRequest::ImportDocument {
        format,
        raw_bytes,
        limits: Box::new(ResourceLimits::DEFAULT),
        template_open_mode: TemplateOpenMode::OpenAsNewDocument,
        is_global_normal: false,
        skip_embedded_media: false,
        source_file_name: Some("sample.txt".to_owned()),
        password: None,
        capability_token: None,
    }
}

#[test]
fn handle_import_with_registry_imports_valid_and_reports_codec_errors() {
    let registry = FormatRegistry::with_builtin_codecs();

    let ok_resp = handle_import_with_registry(
        sample_request(FormatId::PlainText, b"Dispatch test".to_vec()),
        &registry,
    );
    match ok_resp {
        WorkerResponse::Ok(payload) => assert_eq!(payload.format, FormatId::PlainText),
        other => panic!("expected Ok payload, got {other:?}"),
    }

    let err_resp = handle_import_with_registry(
        sample_request(FormatId::Docx, b"corrupt-docx".to_vec()),
        &registry,
    );
    match err_resp {
        WorkerResponse::Err(err) => {
            assert!(!err.panicked);
            assert!(!err.message.is_empty());
        }
        other => panic!("expected Err payload, got {other:?}"),
    }
}

#[test]
fn handle_import_with_registry_contains_codec_panics() {
    let mut registry = FormatRegistry::new();
    registry.register_importer(Box::new(PanickingImporter));

    let resp = handle_import_with_registry(
        sample_request(FormatId::PlainText, b"trigger panic".to_vec()),
        &registry,
    );
    match resp {
        WorkerResponse::Err(err) => {
            assert!(err.panicked);
            assert_eq!(err.message, "sandbox failed while decoding document");
        }
        other => panic!("expected panicked Err payload, got {other:?}"),
    }
}

#[test]
fn handle_import_with_registry_resolver_checks_capability_token_and_password() {
    let req = WorkerRequest::ImportDocument {
        format: FormatId::PlainText,
        raw_bytes: b"Authorized dispatch".to_vec(),
        limits: Box::new(ResourceLimits::DEFAULT),
        template_open_mode: TemplateOpenMode::OpenAsNewDocument,
        is_global_normal: true,
        skip_embedded_media: true,
        source_file_name: None,
        password: Some(WorkerPassword::new("secret-pw")),
        capability_token: Some(vec![0xDE, 0xAD, 0xBE, 0xEF]),
    };
    let ok_resp = handle_import_with_registry_resolver(req, |token, has_pw| {
        assert_eq!(token, Some([0xDEu8, 0xAD, 0xBE, 0xEF].as_slice()));
        assert!(has_pw);
        Ok(FormatRegistry::with_builtin_codecs())
    });
    match ok_resp {
        WorkerResponse::Ok(payload) => assert_eq!(payload.format, FormatId::PlainText),
        other => panic!("expected Ok payload, got {other:?}"),
    }

    let denied_resp = handle_import_with_registry_resolver(
        sample_request(FormatId::PlainText, b"denied".to_vec()),
        |token, has_pw| {
            assert_eq!(token, None);
            assert!(!has_pw);
            Err("invalid capability token".to_owned())
        },
    );
    match denied_resp {
        WorkerResponse::Err(err) => {
            assert!(!err.panicked);
            assert_eq!(err.message, "invalid capability token");
        }
        other => panic!("expected Err payload, got {other:?}"),
    }
}

#[cfg(feature = "test-probes")]
#[test]
fn self_test_probe_env_var_reports_blocked_when_absent() {
    use crate::protocol::SelfTestKind;

    let resp = handle_import_with_registry(
        WorkerRequest::SelfTest(SelfTestKind::AttemptReadEnvVar(
            "ROCX_NONEXISTENT_TEST_ENV_VAR_98765".to_owned(),
        )),
        &FormatRegistry::new(),
    );
    match resp {
        WorkerResponse::SelfTestResult { blocked, detail } => {
            assert!(blocked);
            assert!(!detail.is_empty());
        }
        other => panic!("expected SelfTestResult, got {other:?}"),
    }
}

#[test]
fn handle_import_with_registry_preserves_inert_vba_and_activex_for_docm_and_dotm() {
    use rocx_contracts::{ImportWarningKind, PartId};
    use rocx_store::{
        CONTENT_TYPE_ACTIVEX_BIN, CONTENT_TYPE_VBA_PROJECT, OoxmlPackage, PackageKind,
        REL_TYPE_VBA_PROJECT, TargetMode, add_relationship, ensure_raw_part,
    };

    let mut docm = OoxmlPackage::new_blank_macro_document();
    let main_id = docm.main_part_id().clone();
    let vba_id = PartId::new("word/vbaProject.bin").unwrap();
    let ax_id = PartId::new("word/activeX/activeX1.bin").unwrap();
    let vba_bytes = b"\xD0\xCF\x11\xE0SANDBOX_VBA".to_vec();
    let ax_bytes = b"SANDBOX_AX".to_vec();
    ensure_raw_part(
        &mut docm,
        vba_id.clone(),
        CONTENT_TYPE_VBA_PROJECT,
        vba_bytes.clone(),
    )
    .unwrap();
    ensure_raw_part(
        &mut docm,
        ax_id.clone(),
        CONTENT_TYPE_ACTIVEX_BIN,
        ax_bytes.clone(),
    )
    .unwrap();
    let _ = add_relationship(
        &mut docm,
        Some(&main_id),
        REL_TYPE_VBA_PROJECT,
        "vbaProject.bin",
        TargetMode::Internal,
    )
    .unwrap();
    let docm_bytes = docm.to_bytes().unwrap();

    let registry = FormatRegistry::with_builtin_codecs();
    let resp = handle_import_with_registry(sample_request(FormatId::Docm, docm_bytes), &registry);
    match resp {
        WorkerResponse::Ok(payload) => {
            assert_eq!(payload.format, FormatId::Docm);
            assert_eq!(payload.package.package_kind(), PackageKind::MacroDocument);
            assert_eq!(
                payload.package.raw_part(&vba_id),
                Some(vba_bytes.as_slice())
            );
            assert_eq!(payload.package.raw_part(&ax_id), Some(ax_bytes.as_slice()));
            assert!(
                payload
                    .warnings
                    .iter()
                    .any(|w| w.kind == ImportWarningKind::Loss && w.message.contains("inactive"))
            );
        }
        other => panic!("expected Ok payload, got {other:?}"),
    }

    let mut dotm = OoxmlPackage::new_blank_macro_template();
    let dotm_main = dotm.main_part_id().clone();
    ensure_raw_part(
        &mut dotm,
        vba_id.clone(),
        CONTENT_TYPE_VBA_PROJECT,
        vba_bytes.clone(),
    )
    .unwrap();
    let _ = add_relationship(
        &mut dotm,
        Some(&dotm_main),
        REL_TYPE_VBA_PROJECT,
        "vbaProject.bin",
        TargetMode::Internal,
    )
    .unwrap();
    let dotm_bytes = dotm.to_bytes().unwrap();

    let edit_req = WorkerRequest::ImportDocument {
        format: FormatId::Dotm,
        raw_bytes: dotm_bytes,
        limits: Box::new(ResourceLimits::DEFAULT),
        template_open_mode: TemplateOpenMode::EditTemplate,
        is_global_normal: false,
        skip_embedded_media: false,
        source_file_name: Some("Template.dotm".to_owned()),
        password: None,
        capability_token: None,
    };
    match handle_import_with_registry(edit_req, &registry) {
        WorkerResponse::Ok(payload) => {
            assert_eq!(payload.format, FormatId::Dotm);
            assert_eq!(payload.package.package_kind(), PackageKind::MacroTemplate);
            assert_eq!(
                payload.package.raw_part(&vba_id),
                Some(vba_bytes.as_slice())
            );
        }
        other => panic!("expected Ok payload, got {other:?}"),
    }
}
