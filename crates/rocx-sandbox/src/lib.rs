#![forbid(unsafe_code)]

//! Out-of-process sandboxed document loading supervisor, embedded element sanitizer, and binary IPC.

pub mod embedded;
pub mod error;
pub mod limits;
pub mod loader;
pub mod protocol;
pub mod worker_dispatch;

pub use embedded::{SanitizedEmbeddedArtifacts, sanitize_embedded_elements};
pub use error::{SandboxError, SandboxFailureKind};
pub use limits::{RetryTier, SandboxPolicy};
pub use loader::{
    SandboxWorkerTransport, SandboxedDocumentLoader, SandboxedImportResult,
    WorkerCapabilityProvider, WorkerSpawnAuth,
};
pub use protocol::{
    FrameKind, ValidatedEmbeddedFont, WorkerErrorPayload, WorkerImportPayload, WorkerPassword,
    WorkerRequest, WorkerResponse, read_frame, write_frame, write_postcard_frame,
};
pub use worker_dispatch::{handle_import_with_registry, handle_import_with_registry_resolver};

#[cfg(feature = "test-probes")]
pub use protocol::SelfTestKind;

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use rocx_contracts::{ImportWarningKind, PartId};
    use rocx_fonts::deobfuscate_odttf;
    use rocx_io::{FormatId, ImportOptions, TemplateOpenMode};
    use rocx_store::{
        OoxmlPackage, REL_TYPE_IMAGE, REL_TYPE_OLE_OBJECT, TargetMode, add_relationship,
        ensure_raw_part,
    };

    use super::{
        FrameKind, RetryTier, SandboxError, SandboxFailureKind, SandboxPolicy,
        SandboxedDocumentLoader, read_frame, sanitize_embedded_elements, write_frame,
    };

    #[test]
    fn framing_enforces_magic_version_kind_and_preallocation_bounds() {
        let mut buf = Vec::new();
        write_frame(
            &mut buf,
            FrameKind::Request,
            b"hello-world",
            1024,
            RetryTier::Standard,
            false,
        )
        .expect("write valid frame");

        let decoded = read_frame(
            &mut Cursor::new(&buf),
            FrameKind::Request,
            1024,
            RetryTier::Standard,
            false,
        )
        .expect("read valid frame");
        assert_eq!(decoded, b"hello-world");

        // Reject oversized frame BEFORE allocating buffer.
        let err_too_big = read_frame(
            &mut Cursor::new(&buf),
            FrameKind::Request,
            4,
            RetryTier::Standard,
            false,
        )
        .expect_err("must reject payload exceeding cap");
        assert_eq!(err_too_big.kind, SandboxFailureKind::ProtocolViolation);

        // Reject wrong frame kind.
        let err_kind = read_frame(
            &mut Cursor::new(&buf),
            FrameKind::Response,
            1024,
            RetryTier::Standard,
            false,
        )
        .expect_err("must reject unexpected kind");
        assert_eq!(err_kind.kind, SandboxFailureKind::ProtocolViolation);

        // Reject bad magic.
        let mut bad_magic = buf.clone();
        bad_magic[0] = b'X';
        assert_eq!(
            read_frame(
                &mut Cursor::new(&bad_magic),
                FrameKind::Request,
                1024,
                RetryTier::Standard,
                false,
            )
            .unwrap_err()
            .kind,
            SandboxFailureKind::ProtocolViolation
        );

        // Reject bad version.
        let mut bad_ver = buf;
        bad_ver[4] = 99;
        assert_eq!(
            read_frame(
                &mut Cursor::new(&bad_ver),
                FrameKind::Request,
                1024,
                RetryTier::Standard,
                false,
            )
            .unwrap_err()
            .kind,
            SandboxFailureKind::ProtocolViolation
        );
    }

    #[test]
    fn retry_policies_and_error_suggestions_classify_properly() {
        let std_pol = SandboxPolicy::standard();
        let elev_pol = SandboxPolicy::elevated();
        assert!(elev_pol.wall_timeout > std_pol.wall_timeout);
        assert!(elev_pol.os_limits.max_memory_bytes > std_pol.os_limits.max_memory_bytes);

        let timeout_err = SandboxError {
            kind: SandboxFailureKind::TimedOut,
            detail: "timed out".to_owned(),
            exit_status: None,
            tier: RetryTier::Standard,
            skip_embedded_media: false,
        };
        assert!(timeout_err.is_retryable());
        assert!(timeout_err.suggests_elevated_limits());
        assert!(timeout_err.suggests_skip_media());

        let elev_timeout = SandboxError {
            tier: RetryTier::Elevated,
            ..timeout_err
        };
        assert!(!elev_timeout.suggests_elevated_limits());
        assert!(elev_timeout.suggests_skip_media());

        let crash_skip = SandboxError {
            kind: SandboxFailureKind::WorkerCrashed,
            detail: "crashed".to_owned(),
            exit_status: None,
            tier: RetryTier::Standard,
            skip_embedded_media: true,
        };
        assert!(crash_skip.is_retryable());
        assert!(!crash_skip.suggests_elevated_limits());
        assert!(!crash_skip.suggests_skip_media());
    }

    #[test]
    fn missing_worker_executable_fails_closed_without_in_process_fallback() {
        let loader =
            SandboxedDocumentLoader::with_worker_exe("nonexistent-worker-bin-for-test.exe".into());
        let opts = ImportOptions {
            template_open_mode: TemplateOpenMode::EditTemplate,
            ..ImportOptions::default()
        };
        let err = loader
            .import_bytes(
                FormatId::PlainText,
                b"hello",
                &opts,
                &SandboxPolicy::standard(),
            )
            .expect_err("missing worker must fail closed");
        assert_eq!(err.kind, SandboxFailureKind::SandboxUnavailable);
    }

    #[test]
    fn embedded_sanitizer_decodes_svg_and_strips_executable_ole_and_handles_skip_mode() {
        let mut pkg = OoxmlPackage::new_blank();
        let main_id = pkg.main_part_id().clone();
        let svg_id = PartId::new("word/media/icon.svg").unwrap();
        let bad_png_id = PartId::new("word/media/broken.png").unwrap();
        let exe_ole_id = PartId::new("word/embeddings/evil.bin").unwrap();

        let svg = br##"<svg xmlns="http://www.w3.org/2000/svg" width="40" height="20"><rect width="40" height="20" fill="#112233"/></svg>"##;
        ensure_raw_part(&mut pkg, svg_id.clone(), "image/svg+xml", svg.to_vec()).unwrap();
        ensure_raw_part(
            &mut pkg,
            bad_png_id.clone(),
            "image/png",
            b"not-a-png".to_vec(),
        )
        .unwrap();
        ensure_raw_part(
            &mut pkg,
            exe_ole_id.clone(),
            "application/octet-stream",
            b"MZ\x90\x00executable".to_vec(),
        )
        .unwrap();

        add_relationship(
            &mut pkg,
            Some(&main_id),
            REL_TYPE_IMAGE,
            "media/icon.svg",
            TargetMode::Internal,
        )
        .unwrap();
        add_relationship(
            &mut pkg,
            Some(&main_id),
            REL_TYPE_IMAGE,
            "media/broken.png",
            TargetMode::Internal,
        )
        .unwrap();
        add_relationship(
            &mut pkg,
            Some(&main_id),
            REL_TYPE_OLE_OBJECT,
            "embeddings/evil.bin",
            TargetMode::Internal,
        )
        .unwrap();

        let mut warnings = Vec::new();
        let sanitized = sanitize_embedded_elements(&mut pkg, false, &mut warnings);
        assert!(sanitized.predecoded_media.contains_key(&svg_id));
        assert!(sanitized.preprobed_media.contains_key(&svg_id));
        assert!(!sanitized.predecoded_media.contains_key(&bad_png_id));
        assert!(
            pkg.raw_part(&exe_ole_id).is_none(),
            "MZ payload must be stripped"
        );
        assert!(
            warnings
                .iter()
                .any(|w| w.kind == ImportWarningKind::UnreadablePart)
        );

        let mut skip_pkg = OoxmlPackage::new_blank();
        ensure_raw_part(&mut skip_pkg, svg_id.clone(), "image/svg+xml", svg.to_vec()).unwrap();
        let mut skip_warnings = Vec::new();
        let skipped = sanitize_embedded_elements(&mut skip_pkg, true, &mut skip_warnings);
        assert!(skipped.predecoded_media.is_empty());
        assert!(!skip_warnings.is_empty());

        // Sanity check that `deobfuscate_odttf` rejects truncated payloads cleanly.
        assert!(deobfuscate_odttf("{12345678-1234-5678-90AB-CDEF01234567}", b"short").is_err());
    }

    #[test]
    fn worker_request_capability_token_roundtrips_via_postcard() {
        use rocx_contracts::ResourceLimits;

        use super::WorkerRequest;

        for token in [None, Some(vec![0xCA, 0xFE, 0xBA, 0xBE])] {
            let req = WorkerRequest::ImportDocument {
                format: FormatId::PlainText,
                raw_bytes: b"hello".to_vec(),
                limits: Box::new(ResourceLimits::DEFAULT),
                template_open_mode: TemplateOpenMode::OpenAsNewDocument,
                is_global_normal: false,
                skip_embedded_media: false,
                source_file_name: Some("doc.txt".to_owned()),
                password: None,
                capability_token: token.clone(),
            };
            let encoded = postcard::to_allocvec(&req).expect("serialize request");
            let decoded: WorkerRequest =
                postcard::from_bytes(&encoded).expect("deserialize request");
            assert_eq!(decoded, req);
            match decoded {
                WorkerRequest::ImportDocument {
                    capability_token, ..
                } => assert_eq!(capability_token, token),
                #[cfg(feature = "test-probes")]
                WorkerRequest::SelfTest(_) => panic!("unexpected SelfTest"),
            }
        }
    }
}
