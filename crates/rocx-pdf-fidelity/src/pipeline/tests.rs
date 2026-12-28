use rocx_sandbox::{RetryTier, SandboxError, SandboxFailureKind};

use super::{
    PdfSandboxOutcome, case_key, classify_io_error, classify_sandbox_error,
    is_transient_appcontainer_contention, sanitize_slug, validate_docx_zip,
};
use crate::args::PdfTestMode;

fn sandbox_err(kind: SandboxFailureKind, detail: &str) -> SandboxError {
    SandboxError {
        kind,
        detail: detail.to_owned(),
        exit_status: None,
        tier: RetryTier::Standard,
        skip_embedded_media: false,
    }
}

#[test]
fn key_slug_and_io_error_classification_work() {
    assert_eq!(
        case_key("AD/uni/a.pdf", "rocx", PdfTestMode::VisualParity),
        "AD/uni/a.pdf::rocx::visual-parity"
    );
    assert_eq!(sanitize_slug("AD/uni/a b.pdf"), "AD_uni_a_b_pdf");
    assert_eq!(sanitize_slug("///"), "pdf");
    assert_eq!(
        classify_io_error("EncryptedDocumentUnsupported").0,
        PdfSandboxOutcome::Encrypted
    );
    assert_eq!(
        classify_io_error("exceeds MAX_PDF_PAGES limit").0,
        PdfSandboxOutcome::LimitExceeded
    );
    assert_eq!(
        classify_io_error("corrupted pdf header").0,
        PdfSandboxOutcome::UnsupportedOrCorrupt
    );
    assert_eq!(
        classify_io_error("PDF import error: missing %PDF- header within leading 1024 bytes").0,
        PdfSandboxOutcome::UnsupportedOrCorrupt
    );
    assert_eq!(
        classify_io_error("unexpected internal failure").0,
        PdfSandboxOutcome::CrashOrError
    );
}

#[test]
fn sandbox_error_and_docx_zip_validation_cover_edge_cases() {
    assert_eq!(
        classify_sandbox_error(&sandbox_err(SandboxFailureKind::TimedOut, "slow")).0,
        PdfSandboxOutcome::Timeout
    );
    assert_eq!(
        classify_sandbox_error(&sandbox_err(SandboxFailureKind::MemoryLimitExceeded, "oom")).0,
        PdfSandboxOutcome::LimitExceeded
    );
    assert_eq!(
        classify_sandbox_error(&sandbox_err(
            SandboxFailureKind::WorkerIoError,
            "password required"
        ))
        .0,
        PdfSandboxOutcome::Encrypted
    );
    assert_eq!(
        classify_sandbox_error(&sandbox_err(SandboxFailureKind::WorkerCrashed, "segfault")).0,
        PdfSandboxOutcome::CrashOrError
    );
    assert!(validate_docx_zip(b"not a zip").is_err());
}

#[test]
fn detects_transient_appcontainer_slot_contention_only() {
    assert!(is_transient_appcontainer_contention(&sandbox_err(
        SandboxFailureKind::SandboxUnavailable,
        "failed to apply OS confinement: timed out waiting for in-process AppContainer slot 0"
    )));
    assert!(is_transient_appcontainer_contention(&sandbox_err(
        SandboxFailureKind::SandboxUnavailable,
        "timed out waiting for AppContainer mutex slot 0 (wait result 0x00000102)"
    )));
    assert!(!is_transient_appcontainer_contention(&sandbox_err(
        SandboxFailureKind::SandboxUnavailable,
        "sandbox worker executable not found"
    )));
    assert!(!is_transient_appcontainer_contention(&sandbox_err(
        SandboxFailureKind::TimedOut,
        "timed out waiting for in-process AppContainer slot 0"
    )));
}
