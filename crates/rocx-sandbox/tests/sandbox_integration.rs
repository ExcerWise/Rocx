#![cfg(feature = "test-probes")]

//! Live OS-confined worker integration tests: fidelity, confinement, hard-kill, and retry.

use std::net::TcpListener;
use std::time::{Duration, Instant};

use rocx_contracts::{PartId, ResourceLimits};
use rocx_io::{CancellationToken, FormatId, ImportOptions};
use rocx_sandbox::{
    RetryTier, SandboxFailureKind, SandboxPolicy, SandboxedDocumentLoader, SelfTestKind,
};
use rocx_store::{
    OoxmlPackage, REL_TYPE_IMAGE, TargetMode, add_relationship, canonical_ooxml_hash,
    ensure_raw_part,
};

fn build_sample_png_bytes() -> Vec<u8> {
    // Minimal valid 1x1 RGBA PNG.
    vec![
        0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44,
        0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1F,
        0x15, 0xC4, 0x89, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9C, 0x63, 0xF8,
        0xCF, 0xC0, 0xF0, 0x1F, 0x00, 0x05, 0x00, 0x01, 0xFF, 0x89, 0x99, 0x3D, 0x1D, 0x00, 0x00,
        0x00, 0x00, 0x49, 0x45, 0x4E, 0x44, 0xAE, 0x42, 0x60, 0x82,
    ]
}

#[test]
fn confined_worker_imports_docx_with_embedded_raster_and_svg_matching_oracle() {
    let mut pkg = OoxmlPackage::new_blank();
    let main_id = pkg.main_part_id().clone();
    let png_id = PartId::new("word/media/pixel.png").unwrap();
    let svg_id = PartId::new("word/media/vector.svg").unwrap();
    let svg_bytes = br##"<svg xmlns="http://www.w3.org/2000/svg" width="32" height="16"><rect width="32" height="16" fill="#336699"/></svg>"##;

    ensure_raw_part(
        &mut pkg,
        png_id.clone(),
        "image/png",
        build_sample_png_bytes(),
    )
    .unwrap();
    ensure_raw_part(
        &mut pkg,
        svg_id.clone(),
        "image/svg+xml",
        svg_bytes.to_vec(),
    )
    .unwrap();
    add_relationship(
        &mut pkg,
        Some(&main_id),
        REL_TYPE_IMAGE,
        "media/pixel.png",
        TargetMode::Internal,
    )
    .unwrap();
    add_relationship(
        &mut pkg,
        Some(&main_id),
        REL_TYPE_IMAGE,
        "media/vector.svg",
        TargetMode::Internal,
    )
    .unwrap();

    let docx_bytes = pkg.to_bytes().expect("serialize docx");
    let expected_hash = canonical_ooxml_hash(pkg.main_part());

    let loader = SandboxedDocumentLoader::new();
    let res = loader
        .import_bytes(
            FormatId::Docx,
            &docx_bytes,
            &ImportOptions::default(),
            &SandboxPolicy::standard(),
        )
        .expect("sandboxed docx import");

    assert_eq!(
        canonical_ooxml_hash(res.import.package.main_part()),
        expected_hash
    );
    assert!(res.predecoded_media.contains_key(&png_id));
    assert!(res.predecoded_media.contains_key(&svg_id));
    assert!(res.preprobed_media.contains_key(&png_id));
    assert!(res.preprobed_media.contains_key(&svg_id));

    // Also verify skip_embedded_media recovery path.
    let skipped = loader
        .import_bytes(
            FormatId::Docx,
            &docx_bytes,
            &ImportOptions::default(),
            &SandboxPolicy::standard().with_skip_embedded_media(true),
        )
        .expect("skip media import");
    assert!(skipped.predecoded_media.is_empty());
    assert!(!skipped.import.warnings.is_empty());
}

#[test]
fn confined_worker_imports_plain_text_markdown_html_and_rtf() {
    let loader = SandboxedDocumentLoader::new();
    let policy = SandboxPolicy::standard();
    let opts = ImportOptions::default();

    for (fmt, payload) in [
        (FormatId::PlainText, b"Hello sandboxed world".as_slice()),
        (
            FormatId::Markdown,
            b"# Heading\n\nParagraph text".as_slice(),
        ),
        (
            FormatId::Html,
            b"<!DOCTYPE html><html><body><p>HTML body</p></body></html>".as_slice(),
        ),
        (
            FormatId::Rtf,
            br"{\rtf1\ansi{\fonttbl\f0 Arial;}\pard Hello RTF\par}".as_slice(),
        ),
    ] {
        let out = loader
            .import_bytes(fmt.clone(), payload, &opts, &policy)
            .unwrap_or_else(|e| panic!("failed importing {fmt:?}: {e}"));
        assert_eq!(out.import.format, fmt);
        out.import
            .package
            .validate_deserialized_invariants(&ResourceLimits::DEFAULT)
            .expect("valid package invariants");
    }
}

#[test]
fn os_confinement_blocks_host_filesystem_network_and_child_spawn() {
    let loader = SandboxedDocumentLoader::new();
    let policy = SandboxPolicy::standard();
    let opts = ImportOptions::default();

    let temp_dir = std::env::temp_dir();
    let secret_path = temp_dir.join(format!("rocx_sandbox_secret_{}.txt", std::process::id()));
    let write_probe_path = temp_dir.join(format!("rocx_sandbox_write_{}.txt", std::process::id()));
    std::fs::write(&secret_path, b"CONFIDENTIAL_HOST_SECRET").expect("create host secret");

    // 1. Read host file -> blocked or worker killed by OS.
    match loader.run_self_test(
        SelfTestKind::AttemptFileRead(secret_path.to_string_lossy().into_owned()),
        &opts,
        &policy,
    ) {
        Ok((blocked, detail)) => assert!(blocked, "host file read was NOT blocked: {detail}"),
        Err(err) => assert_eq!(err.kind, SandboxFailureKind::WorkerCrashed),
    }

    // 1b. Host file metadata/existence probe -> blocked or worker killed by OS.
    match loader.run_self_test(
        SelfTestKind::AttemptFileMetadata(secret_path.to_string_lossy().into_owned()),
        &opts,
        &policy,
    ) {
        Ok((blocked, detail)) => {
            assert!(blocked, "host file metadata was NOT blocked: {detail}")
        }
        Err(err) => assert_eq!(err.kind, SandboxFailureKind::WorkerCrashed),
    }

    // 1c. Parent environment variables outside minimal OS defaults must not leak into worker.
    let os_default_keys = [
        "LOCALAPPDATA",
        "PATH",
        "SYSTEMDRIVE",
        "SYSTEMROOT",
        "TEMP",
        "TMP",
        "USERPROFILE",
        "WINDIR",
    ];
    let leaked_probe_key = std::env::var_os("CARGO_MANIFEST_DIR")
        .filter(|v| !v.is_empty())
        .map(|_| "CARGO_MANIFEST_DIR".to_owned())
        .or_else(|| {
            std::env::vars()
                .find(|(k, v)| {
                    !v.is_empty() && !os_default_keys.iter().any(|d| k.eq_ignore_ascii_case(d))
                })
                .map(|(k, _)| k)
        })
        .expect("parent process has at least one non-OS-default env var");
    let (env_blocked, env_detail) = loader
        .run_self_test(
            SelfTestKind::AttemptReadEnvVar(leaked_probe_key),
            &opts,
            &policy,
        )
        .expect("env var probe completes cleanly");
    assert!(
        env_blocked,
        "parent env var leaked into worker: {env_detail}"
    );
    for user_key in ["USERNAME", "USER"] {
        if std::env::var_os(user_key).is_some_and(|v| !v.is_empty()) {
            let (user_blocked, user_detail) = loader
                .run_self_test(
                    SelfTestKind::AttemptReadEnvVar(user_key.to_owned()),
                    &opts,
                    &policy,
                )
                .expect("user env var probe completes cleanly");
            assert!(
                user_blocked,
                "parent {user_key} env var leaked into worker: {user_detail}"
            );
        }
    }

    // 2. Write host file -> blocked or killed; file must not exist.
    match loader.run_self_test(
        SelfTestKind::AttemptFileWrite(write_probe_path.to_string_lossy().into_owned()),
        &opts,
        &policy,
    ) {
        Ok((blocked, detail)) => assert!(blocked, "host file write was NOT blocked: {detail}"),
        Err(err) => assert_eq!(err.kind, SandboxFailureKind::WorkerCrashed),
    }
    assert!(
        !write_probe_path.exists(),
        "confined worker must never create host files"
    );

    // 3. TCP loopback connect to live parent listener -> blocked or killed by OS.
    let parent_listener = TcpListener::bind(("127.0.0.1", 0)).expect("bind test loopback listener");
    let probe_port = parent_listener.local_addr().expect("listener addr").port();
    match loader.run_self_test(SelfTestKind::AttemptTcpConnect(probe_port), &opts, &policy) {
        Ok((blocked, detail)) => assert!(blocked, "TCP connect was NOT blocked: {detail}"),
        Err(err) => assert_eq!(err.kind, SandboxFailureKind::WorkerCrashed),
    }
    drop(parent_listener);

    // 4. Child process spawn -> blocked or killed by OS.
    match loader.run_self_test(SelfTestKind::AttemptSpawnChild, &opts, &policy) {
        Ok((blocked, detail)) => assert!(blocked, "child process spawn was NOT blocked: {detail}"),
        Err(err) => assert_eq!(err.kind, SandboxFailureKind::WorkerCrashed),
    }

    let _ = std::fs::remove_file(&secret_path);
    let _ = std::fs::remove_file(&write_probe_path);
}

#[test]
fn supervisor_hard_kills_timeout_stack_overflow_oom_and_cancellation() {
    let loader = SandboxedDocumentLoader::new();
    let opts = ImportOptions::default();

    // 1. Infinite loop -> hard-killed at wall_timeout.
    let short_timeout = SandboxPolicy::standard().with_wall_timeout(Duration::from_millis(400));
    let timeout_err = loader
        .run_self_test(SelfTestKind::InfiniteLoop, &opts, &short_timeout)
        .expect_err("infinite loop must time out");
    assert_eq!(timeout_err.kind, SandboxFailureKind::TimedOut);
    assert!(timeout_err.suggests_elevated_limits());

    // 2. Stack overflow -> worker aborts cleanly, parent survives with WorkerCrashed.
    let stack_err = loader
        .run_self_test(
            SelfTestKind::StackOverflow,
            &opts,
            &SandboxPolicy::standard(),
        )
        .expect_err("stack overflow must crash worker only");
    assert_eq!(stack_err.kind, SandboxFailureKind::WorkerCrashed);
    assert!(stack_err.suggests_skip_media());

    // 3. Runaway allocation -> killed by OS memory limit or RSS watchdog.
    let tight_mem = SandboxPolicy::standard()
        .with_max_memory_bytes(48 * 1024 * 1024)
        .with_wall_timeout(Duration::from_secs(10));
    let oom_err = loader
        .run_self_test(
            SelfTestKind::RunawayAllocation(4 * 1024 * 1024),
            &opts,
            &tight_mem,
        )
        .expect_err("runaway allocation must be killed");
    assert!(
        matches!(
            oom_err.kind,
            SandboxFailureKind::MemoryLimitExceeded | SandboxFailureKind::WorkerCrashed
        ),
        "unexpected OOM classification: {oom_err:?}"
    );

    // 4. Cooperative cancellation -> immediate hard kill.
    let cancel = CancellationToken::new();
    let cancel_bg = cancel.clone();
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(120));
        cancel_bg.cancel();
    });
    let cancel_opts = ImportOptions {
        cancel,
        ..ImportOptions::default()
    };
    let cancel_err = loader
        .run_self_test(
            SelfTestKind::InfiniteLoop,
            &cancel_opts,
            &SandboxPolicy::for_tier(RetryTier::Elevated),
        )
        .expect_err("cancellation must hard-kill worker");
    assert_eq!(cancel_err.kind, SandboxFailureKind::Cancelled);
}

#[test]
fn os_cpu_limit_kills_spinning_worker_before_wall_timeout() {
    let loader = SandboxedDocumentLoader::new();
    let opts = ImportOptions::default();
    let cpu_bounded = SandboxPolicy::standard()
        .with_max_cpu_seconds(1)
        .with_wall_timeout(Duration::from_secs(10));

    let started = Instant::now();
    let cpu_err = loader
        .run_self_test(SelfTestKind::InfiniteLoop, &opts, &cpu_bounded)
        .expect_err("spinning worker must be killed by OS CPU limit");
    let elapsed = started.elapsed();

    assert!(
        elapsed < Duration::from_secs(6),
        "CPU limit did not preempt 10s wall timeout (elapsed {elapsed:?})"
    );
    assert_eq!(cpu_err.kind, SandboxFailureKind::MemoryLimitExceeded);
    assert_eq!(
        cpu_err.exit_status.as_deref(),
        Some("killed by OS resource limit")
    );
}
