//! Reusable worker request dispatch and document import execution.

use std::path::PathBuf;

use rocx_contracts::ResourceLimits;
use rocx_io::{
    FormatId, FormatRegistry, ImportOptions, IoError, SecretCredential, TemplateOpenMode,
};

use crate::embedded::sanitize_embedded_elements;
#[cfg(feature = "test-probes")]
use crate::protocol::SelfTestKind;
use crate::protocol::{
    WorkerErrorPayload, WorkerImportPayload, WorkerPassword, WorkerRequest, WorkerResponse,
};

struct ImportDocumentParams {
    format: FormatId,
    raw_bytes: Vec<u8>,
    limits: ResourceLimits,
    template_open_mode: TemplateOpenMode,
    is_global_normal: bool,
    skip_embedded_media: bool,
    source_file_name: Option<String>,
    password: Option<WorkerPassword>,
}

fn import_document_with_registry(
    params: ImportDocumentParams,
    registry: &FormatRegistry,
) -> WorkerResponse {
    let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let opts = ImportOptions {
            limits: params.limits,
            template_open_mode: params.template_open_mode,
            source_path: params.source_file_name.map(PathBuf::from),
            is_global_normal: params.is_global_normal,
            password: params
                .password
                .map(|pw| SecretCredential::new(pw.as_str())),
            ..ImportOptions::default()
        };
        let mut imported = registry.import_bytes(&params.format, &params.raw_bytes, &opts)?;
        let sanitized = sanitize_embedded_elements(
            &mut imported.package,
            params.skip_embedded_media,
            &mut imported.warnings,
        );
        Ok::<_, IoError>(WorkerImportPayload {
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
            capability_token: _,
        } => import_document_with_registry(
            ImportDocumentParams {
                format,
                raw_bytes,
                limits: *limits,
                template_open_mode,
                is_global_normal,
                skip_embedded_media,
                source_file_name,
                password,
            },
            registry,
        ),
        #[cfg(feature = "test-probes")]
        WorkerRequest::SelfTest(probe) => run_self_test_probe(probe),
    }
}

/// Executes one [`WorkerRequest`], resolving the [`FormatRegistry`] from the capability token and
/// password presence before importing.
#[must_use]
pub fn handle_import_with_registry_resolver<F>(
    req: WorkerRequest,
    resolve_registry: F,
) -> WorkerResponse
where
    F: FnOnce(Option<&[u8]>, bool) -> Result<FormatRegistry, String>,
{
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
            mut capability_token,
        } => {
            let resolved = resolve_registry(capability_token.as_deref(), password.is_some());
            if let Some(tok) = capability_token.as_mut() {
                tok.fill(0);
            }
            match resolved {
                Ok(registry) => import_document_with_registry(
                    ImportDocumentParams {
                        format,
                        raw_bytes,
                        limits: *limits,
                        template_open_mode,
                        is_global_normal,
                        skip_embedded_media,
                        source_file_name,
                        password,
                    },
                    &registry,
                ),
                Err(message) => WorkerResponse::Err(WorkerErrorPayload {
                    message,
                    panicked: false,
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

#[cfg(test)]
mod tests {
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
                assert!(err.message.contains("panicked"));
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
                assert_eq!(payload.package.raw_part(&vba_id), Some(vba_bytes.as_slice()));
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
                assert_eq!(payload.package.raw_part(&vba_id), Some(vba_bytes.as_slice()));
            }
            other => panic!("expected Ok payload, got {other:?}"),
        }
    }
}
