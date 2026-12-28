//! Sandbox/in-process import, cached PDF/DOCX export, visual diff budget, and error classification.

use std::io::Cursor;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

const APPCONTAINER_RETRY_BACKOFFS_MS: [u64; 2] = [250, 500];

use rocx_contracts::{ResourceLimits, TelemetryLogRecord, TelemetryOperation};
use rocx_fidelity_core::visual::{
    RenderedBaseline, VisualCompareOptions, VisualComparison, compare_pdf_against_baseline,
    prepare_baseline_pdf,
};
use rocx_fonts::{DiscoveryMode, FontRegistry, ShapedTextMeasurer};
use rocx_io::{
    ExportContext, ExportOptions, FormatId, ImportOptions, PdfExportOptions,
    export_document_to_pdf_with_diagnostics,
};
use rocx_layout::{IncrementalLayoutCache, LayoutOptions, layout_document_incremental};
use rocx_recovery::append_telemetry_record;
use rocx_sandbox::{
    SandboxError, SandboxFailureKind, SandboxPolicy, SandboxedDocumentLoader, SandboxedImportResult,
};
use rocx_store::{OoxmlPackage, validate_package_invariants};
use zip::ZipArchive;

use super::{ImportBackend, PdfSandboxOutcome, PipelineShared};
use crate::discovery::DiscoveredPdf;

pub(super) struct ImportOutcome {
    pub(super) sandbox_outcome: PdfSandboxOutcome,
    pub(super) detail: Option<String>,
    pub(super) duration_ms: u64,
    pub(super) warning_count: usize,
    pub(super) imported: Option<ImportedArtifact>,
}

pub(super) struct ImportedArtifact {
    pub(super) package: OoxmlPackage,
    pub(super) sandboxed: Option<SandboxedImportResult>,
}

pub(super) struct CachedPdfExport {
    pub(super) bytes: Vec<u8>,
    pub(super) duration_ms: u64,
}

pub(super) struct CachedDocxExport {
    pub(super) path: PathBuf,
    pub(super) invariants_ok: bool,
    pub(super) invariant_err: Option<String>,
    pub(super) duration_ms: u64,
}

/// Returns `true` when `err` indicates transient Windows AppContainer slot contention.
pub(super) fn is_transient_appcontainer_contention(err: &SandboxError) -> bool {
    err.kind == SandboxFailureKind::SandboxUnavailable
        && err.detail.contains("AppContainer")
        && err.detail.contains("timed out waiting for")
}

fn run_sandboxed_import(
    worker_exe: &Path,
    bytes: &[u8],
    opts: &ImportOptions,
    timeout: Duration,
    gate: &Mutex<()>,
) -> Result<(SandboxedImportResult, u64), SandboxError> {
    let _guard = if cfg!(windows) {
        Some(gate.lock().unwrap_or_else(PoisonError::into_inner))
    } else {
        None
    };
    let mut policy = SandboxPolicy::standard();
    if timeout < policy.wall_timeout {
        policy.wall_timeout = timeout;
    }
    let loader = SandboxedDocumentLoader::with_worker_exe(worker_exe.to_path_buf());
    let start = Instant::now();
    for backoff_ms in APPCONTAINER_RETRY_BACKOFFS_MS {
        match loader.import_bytes(FormatId::Pdf, bytes, opts, &policy) {
            Ok(res) => return Ok((res, start.elapsed().as_millis() as u64)),
            Err(err) if is_transient_appcontainer_contention(&err) => {
                std::thread::sleep(Duration::from_millis(backoff_ms));
            }
            Err(err) => return Err(err),
        }
    }
    loader
        .import_bytes(FormatId::Pdf, bytes, opts, &policy)
        .map(|res| (res, start.elapsed().as_millis() as u64))
}

pub(super) fn import_pdf_once(
    raw_bytes: &[u8],
    pdf: &DiscoveredPdf,
    shared: &PipelineShared<'_>,
) -> ImportOutcome {
    let timeout = Duration::from_secs(shared.opts.timeout_secs);
    let import_opts = ImportOptions {
        limits: ResourceLimits::DEFAULT,
        source_path: Some(pdf.path.clone()),
        ..ImportOptions::default()
    };

    let result = catch_unwind(AssertUnwindSafe(|| match shared.backend {
        ImportBackend::Sandboxed { worker_exe } => run_sandboxed_import(
            worker_exe,
            raw_bytes,
            &import_opts,
            timeout,
            shared.sandbox_import_gate,
        )
        .map(|(res, elapsed_ms)| {
            let warnings = res.import.warnings.len();
            let package = res.import.package.clone();
            (
                elapsed_ms,
                warnings,
                ImportedArtifact {
                    package,
                    sandboxed: Some(res),
                },
            )
        })
        .map_err(|err| classify_sandbox_error(&err)),
        ImportBackend::InProcess => {
            let start = Instant::now();
            shared
                .formats
                .import_bytes(&FormatId::Pdf, raw_bytes, &import_opts)
                .map(|res| {
                    (
                        start.elapsed().as_millis() as u64,
                        res.warnings.len(),
                        ImportedArtifact {
                            package: res.package,
                            sandboxed: None,
                        },
                    )
                })
                .map_err(|err| classify_io_error(&err.to_string()))
        }
    }));

    match result {
        Ok(Ok((duration_ms, warning_count, imported))) => ImportOutcome {
            sandbox_outcome: PdfSandboxOutcome::Ok,
            detail: None,
            duration_ms,
            warning_count,
            imported: Some(imported),
        },
        Ok(Err((outcome, detail))) => ImportOutcome {
            sandbox_outcome: outcome,
            detail: Some(detail),
            duration_ms: 0,
            warning_count: 0,
            imported: None,
        },
        Err(_) => ImportOutcome {
            sandbox_outcome: PdfSandboxOutcome::CrashOrError,
            detail: Some("panic during PDF import".to_owned()),
            duration_ms: 0,
            warning_count: 0,
            imported: None,
        },
    }
}

pub(super) fn reload_pdf_bytes(
    bytes: &[u8],
    shared: &PipelineShared<'_>,
) -> Result<OoxmlPackage, String> {
    let opts = ImportOptions {
        limits: ResourceLimits::DEFAULT,
        ..ImportOptions::default()
    };
    let timeout = Duration::from_secs(shared.opts.timeout_secs);
    let res = catch_unwind(AssertUnwindSafe(|| match shared.backend {
        ImportBackend::Sandboxed { worker_exe } => run_sandboxed_import(
            worker_exe,
            bytes,
            &opts,
            timeout,
            shared.sandbox_import_gate,
        )
        .map(|(r, _)| r.import.package)
        .map_err(|e| e.detail),
        ImportBackend::InProcess => shared
            .formats
            .import_bytes(&FormatId::Pdf, bytes, &opts)
            .map(|r| r.package)
            .map_err(|e| e.to_string()),
    }));
    res.map_err(|_| "panic during PDF reload".to_owned())?
}

pub(super) fn export_pdf_and_log(
    artifact: &ImportedArtifact,
    shared: &PipelineShared<'_>,
) -> Result<CachedPdfExport, String> {
    let start = Instant::now();
    let res = catch_unwind(AssertUnwindSafe(|| {
        let fonts = font_registry_for_artifact(artifact, shared);
        let measurer = ShapedTextMeasurer::new(Arc::clone(&fonts));
        let layout_opts = LayoutOptions {
            preprobed_media: artifact
                .sandboxed
                .as_ref()
                .map(|s| s.preprobed_media.as_ref()),
            strict_sandbox_media: artifact.sandboxed.is_some(),
            ..LayoutOptions::default()
        };
        let mut cache = IncrementalLayoutCache::new();
        let layout = layout_document_incremental(
            &artifact.package,
            &measurer,
            None,
            &layout_opts,
            &mut cache,
            None,
        )
        .map_err(|err| format!("layout failed: {err}"))?;
        let page_count = layout.pages.len();
        let ctx = ExportContext {
            package: &artifact.package,
            layout: Some(&layout),
            fonts: Some(fonts.as_ref()),
        };
        let pdf_opts = PdfExportOptions {
            preprobed_media: artifact
                .sandboxed
                .as_ref()
                .map(|s| Arc::clone(&s.preprobed_media)),
            strict_sandbox_media: artifact.sandboxed.is_some(),
            predecoded_media: artifact
                .sandboxed
                .as_ref()
                .map(|s| Arc::clone(&s.predecoded_media)),
            strict_predecoded_media: artifact.sandboxed.is_some(),
            ..PdfExportOptions::default()
        };
        let export_opts = ExportOptions {
            limits: ResourceLimits::DEFAULT,
            pdf: pdf_opts,
            ..ExportOptions::default()
        };
        let (bytes, _warnings, diagnostics) =
            export_document_to_pdf_with_diagnostics(&ctx, &export_opts)
                .map_err(|err| err.to_string())?;
        let record = TelemetryLogRecord::new(
            TelemetryOperation::PdfExport,
            "pdf",
            "pdf",
            page_count,
            &diagnostics,
        );
        {
            let _guard = shared
                .telemetry_lock
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let _ = append_telemetry_record(shared.log_dir, &record);
        }
        Ok(CachedPdfExport {
            bytes,
            duration_ms: start.elapsed().as_millis() as u64,
        })
    }));
    res.map_err(|_| "panic during layout or PDF export".to_owned())?
}

pub(super) fn export_docx_cached(
    artifact: &ImportedArtifact,
    fixture_work: &Path,
    shared: &PipelineShared<'_>,
) -> Result<CachedDocxExport, String> {
    let start = Instant::now();
    let fonts = font_registry_for_artifact(artifact, shared);
    let ctx = ExportContext {
        package: &artifact.package,
        layout: None,
        fonts: Some(fonts.as_ref()),
    };
    let export_opts = ExportOptions {
        limits: ResourceLimits::DEFAULT,
        ..ExportOptions::default()
    };
    let exported = shared
        .formats
        .export_bytes(&FormatId::Docx, &ctx, &export_opts)
        .map_err(|err| err.to_string())?;
    let mut invariant_err = validate_docx_zip(&exported.bytes).err();
    if invariant_err.is_none()
        && let Err(err) = validate_package_invariants(&artifact.package)
    {
        invariant_err = Some(err.to_string());
    }
    let path = fixture_work.join("from_pdf.docx");
    std::fs::write(&path, &exported.bytes)
        .map_err(|err| format!("write `{}`: {err}", path.display()))?;
    Ok(CachedDocxExport {
        path,
        invariants_ok: invariant_err.is_none(),
        invariant_err,
        duration_ms: start.elapsed().as_millis() as u64,
    })
}

pub(super) fn validate_docx_zip(bytes: &[u8]) -> Result<(), String> {
    let mut archive = ZipArchive::new(Cursor::new(bytes))
        .map_err(|err| format!("invalid generated docx zip: {err}"))?;
    archive
        .by_name("word/document.xml")
        .map_err(|_| "generated docx missing word/document.xml".to_owned())?;
    Ok(())
}

fn font_registry_for_artifact(
    artifact: &ImportedArtifact,
    shared: &PipelineShared<'_>,
) -> Arc<FontRegistry> {
    let Some(sb) = &artifact.sandboxed else {
        return Arc::clone(&shared.base_fonts);
    };
    if sb.validated_embedded_fonts.is_empty() {
        return Arc::clone(&shared.base_fonts);
    }
    let mode = if shared.opts.bundled_fonts_only {
        DiscoveryMode::BundledOnly
    } else {
        DiscoveryMode::BundledAndSystem
    };
    let mut cloned = FontRegistry::new(mode);
    for font in sb.validated_embedded_fonts.values() {
        let _ = cloned.register_font_bytes(font.family_name.as_deref(), font.sfnt_bytes.clone(), 0);
    }
    Arc::new(cloned)
}

pub(super) fn prepare_baseline_guarded(
    raw_bytes: &[u8],
    dpi: u32,
) -> Result<RenderedBaseline, String> {
    catch_unwind(AssertUnwindSafe(|| prepare_baseline_pdf(raw_bytes, dpi)))
        .map_err(|_| "panic while rasterizing baseline PDF".to_owned())?
}

pub(super) fn compare_with_shared_budget(
    base: &RenderedBaseline,
    rt_bytes: &[u8],
    diff_dir: &Path,
    shared: &PipelineShared<'_>,
) -> Result<VisualComparison, String> {
    let vis_opts = VisualCompareOptions {
        dpi: shared.opts.dpi,
        ssim_floor: shared.opts.ssim_floor,
        worst_tile_ssim_floor: shared.opts.worst_tile_ssim_floor,
        max_x_shift_pt: shared.opts.max_x_shift_pt,
        save_all_diffs: shared.opts.save_all_diffs,
        diff_dir,
        report_root: &shared.opts.output_dir,
    };
    let mut budget_guard = shared
        .diff_budget
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    catch_unwind(AssertUnwindSafe(|| {
        compare_pdf_against_baseline(base, rt_bytes, &vis_opts, budget_guard.as_mut())
    }))
    .map_err(|_| "panic during PDF visual comparison".to_owned())?
}

pub(super) fn classify_sandbox_error(err: &SandboxError) -> (PdfSandboxOutcome, String) {
    let detail = err.detail.clone();
    match err.kind {
        SandboxFailureKind::TimedOut => (PdfSandboxOutcome::Timeout, detail),
        SandboxFailureKind::MemoryLimitExceeded => (PdfSandboxOutcome::LimitExceeded, detail),
        SandboxFailureKind::WorkerIoError => classify_io_error(&detail),
        SandboxFailureKind::WorkerCrashed
        | SandboxFailureKind::ProtocolViolation
        | SandboxFailureKind::SandboxUnavailable
        | SandboxFailureKind::Cancelled => (PdfSandboxOutcome::CrashOrError, detail),
    }
}

pub(super) fn classify_io_error(detail: &str) -> (PdfSandboxOutcome, String) {
    let lower = detail.to_ascii_lowercase();
    let outcome = if lower.contains("encrypted") || lower.contains("password") {
        PdfSandboxOutcome::Encrypted
    } else if lower.contains("limit")
        || lower.contains("exceed")
        || lower.contains("budget")
        || lower.contains("pixel")
        || lower.contains("inflate")
    {
        PdfSandboxOutcome::LimitExceeded
    } else if lower.contains("invalid")
        || lower.contains("corrupt")
        || lower.contains("malformed")
        || lower.contains("truncat")
        || lower.contains("unsupported")
        || lower.contains("unrecognized")
        || lower.contains("zero pages")
        || lower.contains("missing %pdf-")
    {
        PdfSandboxOutcome::UnsupportedOrCorrupt
    } else {
        PdfSandboxOutcome::CrashOrError
    };
    (outcome, detail.to_owned())
}
