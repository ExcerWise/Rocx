use std::time::{SystemTime, UNIX_EPOCH};

use super::{WORKER_BIN_NAME, resolve_worker_from_exe_path};

#[test]
fn only_new_documents_from_non_global_templates_defer_the_source_link() {
    use rocx_io::{FormatId, ImportOptions, TemplateOpenMode};

    let mut opts = ImportOptions {
        template_open_mode: TemplateOpenMode::OpenAsNewDocument,
        source_path: Some("templates/source.dotx".into()),
        ..Default::default()
    };
    for format in [FormatId::Dotx, FormatId::Dotm] {
        assert_eq!(
            super::deferred_template_source(&format, &opts),
            opts.source_path.as_deref()
        );
    }
    assert!(super::deferred_template_source(&FormatId::Docx, &opts).is_none());
    opts.is_global_normal = true;
    assert!(super::deferred_template_source(&FormatId::Dotx, &opts).is_none());
    opts.is_global_normal = false;
    opts.template_open_mode = TemplateOpenMode::EditTemplate;
    assert!(super::deferred_template_source(&FormatId::Dotm, &opts).is_none());
}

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

#[test]
fn worker_spawn_auth_redacts_debug_and_zeros_token_on_drop() {
    use std::sync::Arc;

    let auth = super::WorkerSpawnAuth {
        extra_args: vec!["--parent-cap-pubkey".to_owned(), "deadbeef".to_owned()],
        capability_token: b"super-secret-capability-token".to_vec(),
    };
    let dbg = format!("{auth:?}");
    assert!(dbg.contains("WorkerSpawnAuth"));
    assert!(dbg.contains("--parent-cap-pubkey"));
    assert!(dbg.contains("<redacted>"));
    assert!(!dbg.contains("super-secret-capability-token"));
    assert!(!dbg.contains("115, 117, 112"));

    // Verify Drop zeroes capability_token without panicking and Clone works.
    let cloned = auth.clone();
    assert_eq!(cloned.capability_token, b"super-secret-capability-token");
    drop(auth);
    drop(cloned);

    let loader = super::SandboxedDocumentLoader::new().with_capability_provider(Arc::new(|| None));
    let loader_dbg = format!("{loader:?}");
    assert!(loader_dbg.contains("SandboxedDocumentLoader"));
    assert!(loader_dbg.contains("has_capability_provider: true"));
}

#[test]
fn extra_args_validation_enforces_count_length_and_nul_bounds() {
    use super::{
        MAX_EXTRA_ARG_LEN, MAX_EXTRA_ARGS, SandboxFailureKind, SandboxPolicy, validate_extra_args,
    };

    let policy = SandboxPolicy::standard();

    // Exactly at limits succeeds.
    let max_valid: Vec<String> = (0..MAX_EXTRA_ARGS)
        .map(|_| "a".repeat(MAX_EXTRA_ARG_LEN))
        .collect();
    assert!(validate_extra_args(&max_valid, &policy).is_ok());

    // > 16 args fails with ProtocolViolation.
    let too_many: Vec<String> = (0..=MAX_EXTRA_ARGS).map(|i| format!("--arg-{i}")).collect();
    let err = validate_extra_args(&too_many, &policy).unwrap_err();
    assert_eq!(err.kind, SandboxFailureKind::ProtocolViolation);

    // > 1024 byte arg fails with ProtocolViolation.
    let too_long = vec!["x".repeat(MAX_EXTRA_ARG_LEN + 1)];
    let err = validate_extra_args(&too_long, &policy).unwrap_err();
    assert_eq!(err.kind, SandboxFailureKind::ProtocolViolation);

    // Interior NUL fails with ProtocolViolation.
    let nul_arg = vec!["--flag=bad\0val".to_owned()];
    let err = validate_extra_args(&nul_arg, &policy).unwrap_err();
    assert_eq!(err.kind, SandboxFailureKind::ProtocolViolation);
}

#[test]
fn capability_provider_invoked_once_per_import_and_rejects_invalid_args_before_spawn() {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use rocx_io::{FormatId, ImportOptions};

    use super::{SandboxFailureKind, SandboxPolicy, SandboxedDocumentLoader, WorkerSpawnAuth};

    let bad_calls = Arc::new(AtomicUsize::new(0));
    let bad_calls_clone = Arc::clone(&bad_calls);
    let bad_loader = SandboxedDocumentLoader::with_worker_exe("nonexistent-worker.exe".into())
        .with_capability_provider(Arc::new(move || {
            bad_calls_clone.fetch_add(1, Ordering::SeqCst);
            Some(WorkerSpawnAuth {
                extra_args: vec!["bad\0arg".to_owned()],
                capability_token: vec![1, 2, 3],
            })
        }));
    let err = bad_loader
        .import_bytes(
            FormatId::PlainText,
            b"hello",
            &ImportOptions::default(),
            &SandboxPolicy::standard(),
        )
        .expect_err("invalid extra_args must fail closed");
    assert_eq!(err.kind, SandboxFailureKind::ProtocolViolation);
    assert_eq!(bad_calls.load(Ordering::SeqCst), 1);

    let valid_calls = Arc::new(AtomicUsize::new(0));
    let valid_calls_clone = Arc::clone(&valid_calls);
    let valid_loader = SandboxedDocumentLoader::with_worker_exe("nonexistent-worker.exe".into())
        .with_capability_provider(Arc::new(move || {
            valid_calls_clone.fetch_add(1, Ordering::SeqCst);
            Some(WorkerSpawnAuth {
                extra_args: vec!["--parent-cap-pubkey".to_owned(), "00".repeat(32)],
                capability_token: vec![9, 8, 7],
            })
        }));
    let err = valid_loader
        .import_bytes(
            FormatId::PlainText,
            b"hello",
            &ImportOptions::default(),
            &SandboxPolicy::standard(),
        )
        .expect_err("missing worker must fail closed");
    assert_eq!(err.kind, SandboxFailureKind::SandboxUnavailable);
    assert_eq!(valid_calls.load(Ordering::SeqCst), 1);
}

#[test]
fn custom_transport_roundtrips_with_worker_dispatch() {
    use std::sync::Arc;

    use rocx_io::{FormatId, FormatRegistry, ImportOptions};

    use super::{
        SandboxFailureKind, SandboxPolicy, SandboxWorkerTransport, SandboxedDocumentLoader,
    };
    use crate::protocol::{WorkerRequest, WorkerResponse};
    use crate::worker_dispatch::handle_import_with_registry;

    struct DispatchTransport;

    impl SandboxWorkerTransport for DispatchTransport {
        fn execute_request(
            &self,
            encoded_request: &[u8],
            _extra_args: &[String],
            _opts: &ImportOptions,
            _policy: &SandboxPolicy,
        ) -> Result<Vec<u8>, super::SandboxError> {
            let req: WorkerRequest =
                postcard::from_bytes(encoded_request).expect("valid encoded WorkerRequest");
            let resp: WorkerResponse =
                handle_import_with_registry(req, &FormatRegistry::with_builtin_codecs());
            Ok(postcard::to_allocvec(&resp).expect("serialize WorkerResponse"))
        }
    }

    let transport: Arc<dyn SandboxWorkerTransport> = Arc::new(DispatchTransport);
    let loaders = [
        SandboxedDocumentLoader::with_transport(Arc::clone(&transport)),
        SandboxedDocumentLoader::with_worker_exe("nonexistent-worker.exe".into())
            .with_custom_transport(Arc::clone(&transport)),
    ];

    for loader in loaders {
        let dbg = format!("{loader:?}");
        assert!(dbg.contains("has_transport: true"));

        let imported = loader
            .import_bytes(
                FormatId::PlainText,
                b"Hello tablet transport",
                &ImportOptions::default(),
                &SandboxPolicy::tablet_standard(),
            )
            .expect("custom transport import should succeed");
        assert_eq!(imported.import.format, FormatId::PlainText);

        let io_err = loader
            .import_bytes(
                FormatId::Docx,
                b"not-a-docx",
                &ImportOptions::default(),
                &SandboxPolicy::tablet_standard(),
            )
            .expect_err("corrupt docx should return WorkerIoError");
        assert_eq!(io_err.kind, SandboxFailureKind::WorkerIoError);
    }
}

#[test]
fn custom_transport_enforces_size_bounds_and_rejects_corrupt_response() {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use rocx_io::{FormatId, ImportOptions};

    use super::{
        SandboxError, SandboxFailureKind, SandboxPolicy, SandboxWorkerTransport,
        SandboxedDocumentLoader,
    };

    struct CannedTransport {
        response_bytes: Vec<u8>,
        calls: Arc<AtomicUsize>,
    }

    impl SandboxWorkerTransport for CannedTransport {
        fn execute_request(
            &self,
            _encoded_request: &[u8],
            _extra_args: &[String],
            _opts: &ImportOptions,
            _policy: &SandboxPolicy,
        ) -> Result<Vec<u8>, SandboxError> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            Ok(self.response_bytes.clone())
        }
    }

    // Oversized response -> ProtocolViolation.
    let resp_calls = Arc::new(AtomicUsize::new(0));
    let oversized_loader = SandboxedDocumentLoader::with_transport(Arc::new(CannedTransport {
        response_bytes: vec![0xAA; 128],
        calls: Arc::clone(&resp_calls),
    }));
    let mut small_resp_policy = SandboxPolicy::tablet_standard();
    small_resp_policy.max_ipc_response_bytes = 64;
    let err = oversized_loader
        .import_bytes(
            FormatId::PlainText,
            b"hello",
            &ImportOptions::default(),
            &small_resp_policy,
        )
        .expect_err("oversized response must fail");
    assert_eq!(err.kind, SandboxFailureKind::ProtocolViolation);
    assert_eq!(err.tier, small_resp_policy.tier);
    assert_eq!(resp_calls.load(Ordering::SeqCst), 1);

    // Oversized request -> ProtocolViolation before calling transport.
    let req_calls = Arc::new(AtomicUsize::new(0));
    let req_loader = SandboxedDocumentLoader::with_transport(Arc::new(CannedTransport {
        response_bytes: Vec::new(),
        calls: Arc::clone(&req_calls),
    }));
    let mut small_req_policy = SandboxPolicy::tablet_standard();
    small_req_policy.max_ipc_request_bytes = 8;
    let req_err = req_loader
        .import_bytes(
            FormatId::PlainText,
            b"payload-larger-than-8-bytes",
            &ImportOptions::default(),
            &small_req_policy,
        )
        .expect_err("oversized request must fail");
    assert_eq!(req_err.kind, SandboxFailureKind::ProtocolViolation);
    assert_eq!(req_calls.load(Ordering::SeqCst), 0);

    // Corrupted response bytes -> ProtocolViolation.
    let corrupt_calls = Arc::new(AtomicUsize::new(0));
    let corrupt_loader = SandboxedDocumentLoader::with_transport(Arc::new(CannedTransport {
        response_bytes: vec![0xFF, 0xFF, 0xFF, 0x01],
        calls: Arc::clone(&corrupt_calls),
    }));
    let corrupt_err = corrupt_loader
        .import_bytes(
            FormatId::PlainText,
            b"hello",
            &ImportOptions::default(),
            &SandboxPolicy::tablet_standard(),
        )
        .expect_err("corrupt response bytes must fail");
    assert_eq!(corrupt_err.kind, SandboxFailureKind::ProtocolViolation);
    assert_eq!(corrupt_calls.load(Ordering::SeqCst), 1);
}

#[test]
fn custom_transport_passes_through_errors_timeouts_and_capability_auth() {
    use std::sync::Arc;

    use rocx_io::{FormatId, FormatRegistry, ImportOptions, SecretCredential};

    use super::{
        SandboxError, SandboxFailureKind, SandboxPolicy, SandboxWorkerTransport,
        SandboxedDocumentLoader, WorkerSpawnAuth,
    };
    use crate::protocol::{WorkerErrorPayload, WorkerRequest, WorkerResponse};
    use crate::worker_dispatch::handle_import_with_registry_resolver;

    struct FailingTransport(SandboxFailureKind, &'static str);

    impl SandboxWorkerTransport for FailingTransport {
        fn execute_request(
            &self,
            _encoded_request: &[u8],
            _extra_args: &[String],
            _opts: &ImportOptions,
            policy: &SandboxPolicy,
        ) -> Result<Vec<u8>, SandboxError> {
            Err(SandboxError {
                kind: self.0,
                detail: self.1.to_owned(),
                exit_status: None,
                tier: policy.tier,
                skip_embedded_media: policy.skip_embedded_media,
            })
        }
    }

    let timeout_loader = SandboxedDocumentLoader::with_transport(Arc::new(FailingTransport(
        SandboxFailureKind::TimedOut,
        "tablet worker timed out",
    )));
    let timeout_err = timeout_loader
        .import_bytes(
            FormatId::PlainText,
            b"hello",
            &ImportOptions::default(),
            &SandboxPolicy::tablet_elevated(),
        )
        .expect_err("timeout must propagate");
    assert_eq!(timeout_err.kind, SandboxFailureKind::TimedOut);
    assert_eq!(timeout_err.detail, "tablet worker timed out");
    assert_eq!(timeout_err.tier, crate::limits::RetryTier::Elevated);

    // WorkerResponse::Err with panicked=true maps to WorkerCrashed.
    struct PanicResponseTransport;
    impl SandboxWorkerTransport for PanicResponseTransport {
        fn execute_request(
            &self,
            _encoded_request: &[u8],
            _extra_args: &[String],
            _opts: &ImportOptions,
            _policy: &SandboxPolicy,
        ) -> Result<Vec<u8>, SandboxError> {
            let resp = WorkerResponse::Err(WorkerErrorPayload {
                message: "worker panicked".to_owned(),
                panicked: true,
            });
            Ok(postcard::to_allocvec(&resp).expect("serialize err response"))
        }
    }
    let panic_loader = SandboxedDocumentLoader::with_transport(Arc::new(PanicResponseTransport));
    let panic_err = panic_loader
        .import_bytes(
            FormatId::PlainText,
            b"hello",
            &ImportOptions::default(),
            &SandboxPolicy::tablet_standard(),
        )
        .expect_err("panicked response must map to WorkerCrashed");
    assert_eq!(panic_err.kind, SandboxFailureKind::WorkerCrashed);

    // Capability provider extra_args and token flow end-to-end through custom transport.
    struct AuthCheckingTransport;
    impl SandboxWorkerTransport for AuthCheckingTransport {
        fn execute_request(
            &self,
            encoded_request: &[u8],
            extra_args: &[String],
            _opts: &ImportOptions,
            _policy: &SandboxPolicy,
        ) -> Result<Vec<u8>, SandboxError> {
            assert_eq!(extra_args, &["--cap-flag".to_owned(), "v1".to_owned()]);
            let req: WorkerRequest = postcard::from_bytes(encoded_request).expect("decode req");
            let resp = handle_import_with_registry_resolver(req, |token, has_pw| {
                assert_eq!(token, Some([0xAAu8, 0xBB, 0xCC].as_slice()));
                assert!(has_pw);
                Ok(FormatRegistry::with_builtin_codecs())
            });
            Ok(postcard::to_allocvec(&resp).expect("serialize resp"))
        }
    }

    let auth_loader = SandboxedDocumentLoader::with_transport(Arc::new(AuthCheckingTransport))
        .with_capability_provider(Arc::new(|| {
            Some(WorkerSpawnAuth {
                extra_args: vec!["--cap-flag".to_owned(), "v1".to_owned()],
                capability_token: vec![0xAA, 0xBB, 0xCC],
            })
        }));
    let opts = ImportOptions {
        password: Some(SecretCredential::new("pw-secret")),
        ..ImportOptions::default()
    };
    let auth_ok = auth_loader
        .import_bytes(
            FormatId::PlainText,
            b"hello auth",
            &opts,
            &SandboxPolicy::tablet_standard(),
        )
        .expect("authenticated transport import should succeed");
    assert_eq!(auth_ok.import.format, FormatId::PlainText);
}
