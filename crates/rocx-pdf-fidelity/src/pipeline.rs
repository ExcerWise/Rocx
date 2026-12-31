//! Per-PDF execution pipeline coordinating sandbox import, traits, telemetry, export, and interop.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use rocx_fidelity_core::engines::{EngineHandle, EngineRuntime};
use rocx_fidelity_core::schema::{SchemaCheckResult, ValidatorSession, validate_single_ooxml};
use rocx_fidelity_core::visual::RenderedBaseline;
use rocx_fonts::FontRegistry;
use rocx_io::FormatRegistry;
use serde::{Deserialize, Serialize};

mod backend;
use self::backend::{
    CachedDocxExport, CachedPdfExport, ImportOutcome, ImportedArtifact, compare_with_shared_budget,
    export_docx_cached, export_pdf_and_log, import_pdf_once, prepare_baseline_guarded,
    reload_pdf_bytes,
};
#[cfg(test)]
use self::backend::{
    classify_io_error, classify_sandbox_error, is_transient_appcontainer_contention,
    validate_docx_zip,
};

use crate::args::{PdfFidelityOptions, PdfTestMode};
use crate::baseline::{
    PdfBaselineEntry, PdfBaselineFile, PdfCaseResult, PdfCaseVerdict, PdfThresholds,
    evaluate_docx_schema, evaluate_first_import_text, evaluate_sandbox_stress,
    evaluate_text_roundtrip, evaluate_visual,
};
use crate::discovery::DiscoveredPdf;
use crate::text_metrics::{compare_first_import_text, compare_roundtrip_text};
use crate::traits::{PdfTraits, classify_pdf_traits, fallback_traits};

/// Normalized outcome of importing a PDF under the sandbox or in-process backend.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PdfSandboxOutcome {
    Ok,
    Encrypted,
    LimitExceeded,
    UnsupportedOrCorrupt,
    Timeout,
    CrashOrError,
}

impl PdfSandboxOutcome {
    /// Short stable label for reports and clustering.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Ok => "ok",
            Self::Encrypted => "encrypted",
            Self::LimitExceeded => "limit_exceeded",
            Self::UnsupportedOrCorrupt => "unsupported_or_corrupt",
            Self::Timeout => "timeout",
            Self::CrashOrError => "crash_or_error",
        }
    }
}

/// Strategy used to import untrusted PDFs into an [`OoxmlPackage`].
#[derive(Debug, Clone)]
pub enum ImportBackend {
    Sandboxed { worker_exe: PathBuf },
    InProcess,
}

/// Shared execution resources across worker threads.
pub struct PipelineShared<'a> {
    pub opts: &'a PdfFidelityOptions,
    pub thresholds: PdfThresholds,
    pub backend: &'a ImportBackend,
    pub engines: &'a [EngineHandle],
    pub baseline: &'a PdfBaselineFile,
    pub work_root: &'a Path,
    pub log_dir: &'a Path,
    pub formats: FormatRegistry,
    pub base_fonts: Arc<FontRegistry>,
    pub diff_budget: &'a Mutex<Option<usize>>,
    pub telemetry_lock: &'a Mutex<()>,
    pub word_runtime: &'a Mutex<EngineRuntime>,
    /// Shared persistent `OoxmlValidator --serve` daemon prewarmed before parallel execution.
    pub validator: &'a Mutex<ValidatorSession>,
    /// Serializes Windows AppContainer sandbox imports inside this process so worker
    /// threads do not starve each other on slot 0 while other pipeline stages run in parallel.
    pub sandbox_import_gate: &'a Mutex<()>,
}

/// Per-worker reusable runtime state for non-Word external engines.
#[derive(Default)]
pub struct WorkerState {
    pub local_runtime: EngineRuntime,
}

/// Builds a stable case key matching `xtask fidelity` conventions.
#[must_use]
pub fn case_key(fixture_id: &str, engine: &str, mode: PdfTestMode) -> String {
    format!("{fixture_id}::{engine}::{}", mode.as_str())
}

/// Replaces path separators and unsafe characters to build a bounded work-directory slug.
#[must_use]
pub fn sanitize_slug(id: &str) -> String {
    let mut out = String::with_capacity(id.len().min(80));
    for ch in id.chars() {
        if out.len() >= 80 {
            break;
        }
        if ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_') {
            out.push(ch);
        } else {
            out.push('_');
        }
    }
    let trimmed = out.trim_matches('_');
    if trimmed.is_empty() {
        "pdf".to_owned()
    } else {
        trimmed.to_owned()
    }
}

/// Executes all requested modes for a single [`DiscoveredPdf`], reusing parsed and exported artifacts.
pub fn run_pdf_fixture(
    pdf: &DiscoveredPdf,
    shared: &PipelineShared<'_>,
    worker: &mut WorkerState,
) -> Vec<PdfCaseResult> {
    let raw_bytes = match std::fs::read(&pdf.path) {
        Ok(b) => b,
        Err(err) => {
            return emit_read_failure(pdf, shared, &err.to_string());
        }
    };
    let slug = sanitize_slug(&pdf.id);
    let fixture_work = shared.work_root.join(&slug);
    let _ = std::fs::create_dir_all(&fixture_work);

    let import = import_pdf_once(&raw_bytes, pdf, shared);
    let is_encrypted = import.sandbox_outcome == PdfSandboxOutcome::Encrypted;
    let baseline_res = if import.imported.is_some() {
        Some(prepare_baseline_guarded(&raw_bytes, shared.opts.dpi))
    } else {
        None
    };
    let traits = match (&baseline_res, is_encrypted) {
        (Some(Ok(base)), false) => {
            classify_pdf_traits(&raw_bytes, base, pdf.country_code.as_deref())
        }
        _ => fallback_traits(is_encrypted, pdf.country_code.as_deref()),
    };

    let mut out = Vec::new();
    let mut cached_pdf: Option<Result<CachedPdfExport, String>> = None;
    let mut cached_docx: Option<Result<CachedDocxExport, String>> = None;

    for &mode in &shared.opts.modes {
        if mode == PdfTestMode::DocxInterop {
            out.extend(run_interop_cases(
                pdf,
                &import,
                baseline_res.as_ref(),
                &traits,
                &fixture_work,
                &mut cached_docx,
                shared,
                worker,
            ));
            continue;
        }
        let ctx = ModeEvalContext {
            pdf,
            import: &import,
            baseline_res: baseline_res.as_ref(),
            traits: &traits,
            fixture_work: &fixture_work,
        };
        out.push(run_single_mode(
            mode,
            &ctx,
            &mut cached_pdf,
            &mut cached_docx,
            shared,
            worker,
        ));
    }

    if shared.opts.clean_work && fixture_work.exists() {
        let _ = std::fs::remove_dir_all(&fixture_work);
    }
    out
}

struct ModeEvalContext<'a> {
    pdf: &'a DiscoveredPdf,
    import: &'a ImportOutcome,
    baseline_res: Option<&'a Result<RenderedBaseline, String>>,
    traits: &'a PdfTraits,
    fixture_work: &'a Path,
}

fn emit_read_failure(
    pdf: &DiscoveredPdf,
    shared: &PipelineShared<'_>,
    err: &str,
) -> Vec<PdfCaseResult> {
    let traits = fallback_traits(false, pdf.country_code.as_deref());
    shared
        .opts
        .modes
        .iter()
        .map(|&mode| PdfCaseResult {
            key: case_key(&pdf.id, "rocx", mode),
            fixture: pdf.id.clone(),
            engine: "rocx".to_owned(),
            mode: mode.as_str().to_owned(),
            verdict: PdfCaseVerdict::Fail,
            reasons: vec![format!("read pdf failed: {err}")],
            parity_debt: Vec::new(),
            duration_ms: 0,
            size_bytes: Some(pdf.size_bytes),
            country_code: pdf.country_code.clone(),
            traits: traits.tags.clone(),
            pdf_traits: Some(traits.clone()),
            sandbox_outcome: Some(PdfSandboxOutcome::UnsupportedOrCorrupt),
            warning_count: None,
            visual: None,
            first_import_text: None,
            text_roundtrip: None,
            schema: None,
            docx_invariants_ok: None,
        })
        .collect()
}

fn run_single_mode(
    mode: PdfTestMode,
    ctx: &ModeEvalContext<'_>,
    cached_pdf: &mut Option<Result<CachedPdfExport, String>>,
    cached_docx: &mut Option<Result<CachedDocxExport, String>>,
    shared: &PipelineShared<'_>,
    worker: &mut WorkerState,
) -> PdfCaseResult {
    let key = case_key(&ctx.pdf.id, "rocx", mode);
    let base_entry = lookup_baseline(shared, &key);

    if mode == PdfTestMode::SandboxStress {
        let (verdict, reasons) = evaluate_sandbox_stress(
            ctx.import.sandbox_outcome,
            ctx.import.detail.as_deref(),
            base_entry,
        );
        return make_case(
            ctx,
            key,
            "rocx",
            mode,
            verdict,
            reasons,
            Vec::new(),
            ctx.import.duration_ms,
        );
    }

    if let Some(skipped) = skip_if_unimported(ctx, &key, mode) {
        return skipped;
    }
    let Some(artifact) = ctx.import.imported.as_ref() else {
        return make_case(
            ctx,
            key,
            "rocx",
            mode,
            PdfCaseVerdict::Fail,
            vec![
                ctx.import
                    .detail
                    .clone()
                    .unwrap_or_else(|| "import failed".to_owned()),
            ],
            Vec::new(),
            ctx.import.duration_ms,
        );
    };

    match mode {
        PdfTestMode::TraitsTelemetry => {
            run_traits_telemetry(ctx, artifact, key, cached_pdf, shared)
        }
        PdfTestMode::FirstImportText => {
            run_first_import_text(ctx, artifact, key, base_entry, shared)
        }
        PdfTestMode::VisualParity => {
            run_visual_parity(ctx, artifact, key, cached_pdf, base_entry, shared)
        }
        PdfTestMode::TextRoundtrip => {
            run_text_roundtrip(ctx, artifact, key, cached_pdf, base_entry, shared)
        }
        PdfTestMode::DocxSchema => {
            run_docx_schema(ctx, artifact, key, cached_docx, base_entry, shared, worker)
        }
        PdfTestMode::SandboxStress | PdfTestMode::DocxInterop => unreachable!(),
    }
}

fn skip_if_unimported(
    ctx: &ModeEvalContext<'_>,
    key: &str,
    mode: PdfTestMode,
) -> Option<PdfCaseResult> {
    match ctx.import.sandbox_outcome {
        PdfSandboxOutcome::Ok => None,
        PdfSandboxOutcome::Encrypted => Some(make_case(
            ctx,
            key.to_owned(),
            "rocx",
            mode,
            PdfCaseVerdict::Skipped,
            vec!["encrypted/password-protected PDF".to_owned()],
            Vec::new(),
            ctx.import.duration_ms,
        )),
        PdfSandboxOutcome::LimitExceeded => Some(make_case(
            ctx,
            key.to_owned(),
            "rocx",
            mode,
            PdfCaseVerdict::Skipped,
            vec![format!(
                "exceeded document resource limit: {}",
                ctx.import.detail.as_deref().unwrap_or("limit exceeded")
            )],
            Vec::new(),
            ctx.import.duration_ms,
        )),
        PdfSandboxOutcome::UnsupportedOrCorrupt => Some(make_case(
            ctx,
            key.to_owned(),
            "rocx",
            mode,
            PdfCaseVerdict::Skipped,
            vec![format!(
                "corrupt/unsupported PDF: {}",
                ctx.import.detail.as_deref().unwrap_or("unsupported")
            )],
            Vec::new(),
            ctx.import.duration_ms,
        )),
        PdfSandboxOutcome::Timeout | PdfSandboxOutcome::CrashOrError => None,
    }
}

fn run_traits_telemetry(
    ctx: &ModeEvalContext<'_>,
    artifact: &ImportedArtifact,
    key: String,
    cached_pdf: &mut Option<Result<CachedPdfExport, String>>,
    shared: &PipelineShared<'_>,
) -> PdfCaseResult {
    let exported = cached_pdf.get_or_insert_with(|| export_pdf_and_log(artifact, shared));
    match exported {
        Ok(exp) => make_case(
            ctx,
            key,
            "rocx",
            PdfTestMode::TraitsTelemetry,
            PdfCaseVerdict::Pass,
            Vec::new(),
            Vec::new(),
            exp.duration_ms,
        ),
        Err(err) => make_case(
            ctx,
            key,
            "rocx",
            PdfTestMode::TraitsTelemetry,
            PdfCaseVerdict::Fail,
            vec![format!("pdf export telemetry failed: {err}")],
            Vec::new(),
            0,
        ),
    }
}

fn run_first_import_text(
    ctx: &ModeEvalContext<'_>,
    artifact: &ImportedArtifact,
    key: String,
    base_entry: Option<&PdfBaselineEntry>,
    shared: &PipelineShared<'_>,
) -> PdfCaseResult {
    let start = Instant::now();
    let Some(Ok(base)) = ctx.baseline_res else {
        return make_case(
            ctx,
            key,
            "rocx",
            PdfTestMode::FirstImportText,
            PdfCaseVerdict::Skipped,
            vec!["source PDF unreadable by baseline extractor".to_owned()],
            Vec::new(),
            start.elapsed().as_millis() as u64,
        );
    };
    let joined = base.texts.join(" ");
    let cmp = compare_first_import_text(&joined, &artifact.package);
    let (verdict, reasons, debt) = evaluate_first_import_text(&cmp, base_entry, &shared.thresholds);
    let mut case = make_case(
        ctx,
        key,
        "rocx",
        PdfTestMode::FirstImportText,
        verdict,
        reasons,
        debt,
        start.elapsed().as_millis() as u64,
    );
    case.first_import_text = Some(cmp);
    case
}

fn run_visual_parity(
    ctx: &ModeEvalContext<'_>,
    artifact: &ImportedArtifact,
    key: String,
    cached_pdf: &mut Option<Result<CachedPdfExport, String>>,
    base_entry: Option<&PdfBaselineEntry>,
    shared: &PipelineShared<'_>,
) -> PdfCaseResult {
    let Some(Ok(base)) = ctx.baseline_res else {
        return make_case(
            ctx,
            key,
            "rocx",
            PdfTestMode::VisualParity,
            PdfCaseVerdict::Skipped,
            vec!["source PDF unreadable for visual baseline".to_owned()],
            Vec::new(),
            0,
        );
    };
    let exp = match cached_pdf.get_or_insert_with(|| export_pdf_and_log(artifact, shared)) {
        Ok(e) => e,
        Err(err) => {
            return make_case(
                ctx,
                key,
                "rocx",
                PdfTestMode::VisualParity,
                PdfCaseVerdict::Fail,
                vec![format!("pdf export failed: {err}")],
                Vec::new(),
                0,
            );
        }
    };
    let diff_dir = shared
        .opts
        .output_dir
        .join("diffs")
        .join(sanitize_slug(&ctx.pdf.id))
        .join("rocx")
        .join("visual-parity");
    let visual = match compare_with_shared_budget(base, &exp.bytes, &diff_dir, shared) {
        Ok(v) => v,
        Err(err) => {
            return make_case(
                ctx,
                key,
                "rocx",
                PdfTestMode::VisualParity,
                PdfCaseVerdict::Fail,
                vec![format!("visual compare failed: {err}")],
                Vec::new(),
                exp.duration_ms,
            );
        }
    };
    let (verdict, reasons, debt) = evaluate_visual(
        &visual,
        ctx.traits.scanned_or_image_only,
        base_entry,
        &shared.thresholds,
    );
    let mut case = make_case(
        ctx,
        key,
        "rocx",
        PdfTestMode::VisualParity,
        verdict,
        reasons,
        debt,
        exp.duration_ms,
    );
    case.visual = Some(visual);
    case
}

fn run_text_roundtrip(
    ctx: &ModeEvalContext<'_>,
    artifact: &ImportedArtifact,
    key: String,
    cached_pdf: &mut Option<Result<CachedPdfExport, String>>,
    base_entry: Option<&PdfBaselineEntry>,
    shared: &PipelineShared<'_>,
) -> PdfCaseResult {
    let start = Instant::now();
    let exp = match cached_pdf.get_or_insert_with(|| export_pdf_and_log(artifact, shared)) {
        Ok(e) => e,
        Err(err) => {
            return make_case(
                ctx,
                key,
                "rocx",
                PdfTestMode::TextRoundtrip,
                PdfCaseVerdict::Fail,
                vec![format!("pdf export failed: {err}")],
                Vec::new(),
                0,
            );
        }
    };
    let reloaded = match reload_pdf_bytes(&exp.bytes, shared) {
        Ok(pkg) => pkg,
        Err(err) => {
            return make_case(
                ctx,
                key,
                "rocx",
                PdfTestMode::TextRoundtrip,
                PdfCaseVerdict::Fail,
                vec![format!("pdf reload failed: {err}")],
                Vec::new(),
                start.elapsed().as_millis() as u64,
            );
        }
    };
    let cmp = compare_roundtrip_text(&artifact.package, &reloaded);
    let (verdict, reasons, debt) = evaluate_text_roundtrip(&cmp, base_entry);
    let mut case = make_case(
        ctx,
        key,
        "rocx",
        PdfTestMode::TextRoundtrip,
        verdict,
        reasons,
        debt,
        start.elapsed().as_millis() as u64,
    );
    case.text_roundtrip = Some(cmp);
    case
}

fn run_docx_schema(
    ctx: &ModeEvalContext<'_>,
    artifact: &ImportedArtifact,
    key: String,
    cached_docx: &mut Option<Result<CachedDocxExport, String>>,
    base_entry: Option<&PdfBaselineEntry>,
    shared: &PipelineShared<'_>,
    worker: &mut WorkerState,
) -> PdfCaseResult {
    let exp = match cached_docx
        .get_or_insert_with(|| export_docx_cached(artifact, ctx.fixture_work, shared))
    {
        Ok(e) => e,
        Err(err) => {
            return make_case(
                ctx,
                key,
                "rocx",
                PdfTestMode::DocxSchema,
                PdfCaseVerdict::Fail,
                vec![format!("docx export failed: {err}")],
                Vec::new(),
                0,
            );
        }
    };
    let schema: Option<SchemaCheckResult> = if shared.opts.schema_check {
        let timeout = Duration::from_secs(shared.opts.timeout_secs);
        let needs_start = !shared
            .validator
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .is_running();
        if needs_start {
            // Strict lock order (`sandbox_import_gate` -> `validator`) avoids spawning `dotnet`
            // while a sandboxed worker holds inheritable pipe handles on Windows.
            let _gate = shared
                .sandbox_import_gate
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let mut validator = shared
                .validator
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let _ = validator.prewarm(timeout);
        }
        let mut validator = shared
            .validator
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let _ = worker;
        Some(validate_single_ooxml(&exp.path, timeout, &mut validator))
    } else {
        None
    };
    let (verdict, reasons, debt) = evaluate_docx_schema(
        exp.invariants_ok,
        exp.invariant_err.as_deref(),
        schema.as_ref(),
        base_entry,
    );
    let mut case = make_case(
        ctx,
        key,
        "rocx",
        PdfTestMode::DocxSchema,
        verdict,
        reasons,
        debt,
        exp.duration_ms,
    );
    case.schema = schema;
    case.docx_invariants_ok = Some(exp.invariants_ok);
    case
}

#[allow(clippy::too_many_arguments)]
fn run_interop_cases(
    pdf: &DiscoveredPdf,
    import: &ImportOutcome,
    baseline_res: Option<&Result<RenderedBaseline, String>>,
    traits: &PdfTraits,
    fixture_work: &Path,
    cached_docx: &mut Option<Result<CachedDocxExport, String>>,
    shared: &PipelineShared<'_>,
    worker: &mut WorkerState,
) -> Vec<PdfCaseResult> {
    let ctx = ModeEvalContext {
        pdf,
        import,
        baseline_res,
        traits,
        fixture_work,
    };
    let mut out = Vec::new();
    for engine in shared.engines {
        let key = case_key(&pdf.id, engine.kind.as_str(), PdfTestMode::DocxInterop);
        if let Some(skipped) = skip_if_unimported(&ctx, &key, PdfTestMode::DocxInterop) {
            out.push(skipped);
            continue;
        }
        let Some(artifact) = import.imported.as_ref() else {
            out.push(make_case(
                &ctx,
                key,
                engine.kind.as_str(),
                PdfTestMode::DocxInterop,
                PdfCaseVerdict::Fail,
                vec![
                    import
                        .detail
                        .clone()
                        .unwrap_or_else(|| "import failed".to_owned()),
                ],
                Vec::new(),
                import.duration_ms,
            ));
            continue;
        };
        out.push(run_single_interop_engine(
            &ctx,
            artifact,
            engine,
            key,
            cached_docx,
            shared,
            worker,
        ));
    }
    out
}

fn run_single_interop_engine(
    ctx: &ModeEvalContext<'_>,
    artifact: &ImportedArtifact,
    engine: &EngineHandle,
    key: String,
    cached_docx: &mut Option<Result<CachedDocxExport, String>>,
    shared: &PipelineShared<'_>,
    worker: &mut WorkerState,
) -> PdfCaseResult {
    let start = Instant::now();
    let Some(Ok(base)) = ctx.baseline_res else {
        return make_case(
            ctx,
            key,
            engine.kind.as_str(),
            PdfTestMode::DocxInterop,
            PdfCaseVerdict::Skipped,
            vec!["source PDF unreadable for interop baseline".to_owned()],
            Vec::new(),
            0,
        );
    };
    let docx = match cached_docx
        .get_or_insert_with(|| export_docx_cached(artifact, ctx.fixture_work, shared))
    {
        Ok(e) => e,
        Err(err) => {
            return make_case(
                ctx,
                key,
                engine.kind.as_str(),
                PdfTestMode::DocxInterop,
                PdfCaseVerdict::Fail,
                vec![format!("docx export failed: {err}")],
                Vec::new(),
                0,
            );
        }
    };
    let eng_dir = ctx.fixture_work.join(engine.kind.as_str());
    let out_pdf = eng_dir.join("interop.pdf");
    let timeout = Duration::from_secs(shared.opts.timeout_secs);
    let render_res = if engine.kind == rocx_fidelity_core::engines::EngineKind::Word {
        let needs_start = !shared
            .word_runtime
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .is_word_running();
        if needs_start {
            let _gate = shared
                .sandbox_import_gate
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let mut rt = shared
                .word_runtime
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let _ = rt.prewarm_word(engine, timeout);
        }
        let mut rt = shared
            .word_runtime
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        rt.convert_to_pdf(engine, &docx.path, &out_pdf, &eng_dir, timeout)
    } else {
        worker
            .local_runtime
            .convert_to_pdf(engine, &docx.path, &out_pdf, &eng_dir, timeout)
    };
    if let Err(err) = render_res {
        return make_case(
            ctx,
            key,
            engine.kind.as_str(),
            PdfTestMode::DocxInterop,
            PdfCaseVerdict::Fail,
            vec![format!("{} render failed: {err}", engine.kind.as_str())],
            Vec::new(),
            start.elapsed().as_millis() as u64,
        );
    }
    let pdf_bytes = match std::fs::read(&out_pdf) {
        Ok(b) => b,
        Err(err) => {
            return make_case(
                ctx,
                key,
                engine.kind.as_str(),
                PdfTestMode::DocxInterop,
                PdfCaseVerdict::Fail,
                vec![format!("read interop pdf: {err}")],
                Vec::new(),
                start.elapsed().as_millis() as u64,
            );
        }
    };
    let diff_dir = shared
        .opts
        .output_dir
        .join("diffs")
        .join(sanitize_slug(&ctx.pdf.id))
        .join(engine.kind.as_str())
        .join("docx-interop");
    let visual = match compare_with_shared_budget(base, &pdf_bytes, &diff_dir, shared) {
        Ok(v) => v,
        Err(err) => {
            return make_case(
                ctx,
                key,
                engine.kind.as_str(),
                PdfTestMode::DocxInterop,
                PdfCaseVerdict::Fail,
                vec![format!("interop visual compare failed: {err}")],
                Vec::new(),
                start.elapsed().as_millis() as u64,
            );
        }
    };
    let base_entry = lookup_baseline(shared, &key);
    let (verdict, reasons, debt) = evaluate_visual(
        &visual,
        ctx.traits.scanned_or_image_only,
        base_entry,
        &shared.thresholds,
    );
    let mut case = make_case(
        ctx,
        key,
        engine.kind.as_str(),
        PdfTestMode::DocxInterop,
        verdict,
        reasons,
        debt,
        start.elapsed().as_millis() as u64,
    );
    case.visual = Some(visual);
    case
}

fn lookup_baseline<'a>(shared: &'a PipelineShared<'_>, key: &str) -> Option<&'a PdfBaselineEntry> {
    if shared.opts.update_baseline || shared.opts.strict_floors {
        None
    } else {
        shared.baseline.entries.get(key)
    }
}

#[allow(clippy::too_many_arguments)]
fn make_case(
    ctx: &ModeEvalContext<'_>,
    key: String,
    engine: &str,
    mode: PdfTestMode,
    verdict: PdfCaseVerdict,
    reasons: Vec<String>,
    parity_debt: Vec<String>,
    duration_ms: u64,
) -> PdfCaseResult {
    PdfCaseResult {
        key,
        fixture: ctx.pdf.id.clone(),
        engine: engine.to_owned(),
        mode: mode.as_str().to_owned(),
        verdict,
        reasons,
        parity_debt,
        duration_ms,
        size_bytes: Some(ctx.pdf.size_bytes),
        country_code: ctx.pdf.country_code.clone(),
        traits: ctx.traits.tags.clone(),
        pdf_traits: Some(ctx.traits.clone()),
        sandbox_outcome: Some(ctx.import.sandbox_outcome),
        warning_count: Some(ctx.import.warning_count),
        visual: None,
        first_import_text: None,
        text_roundtrip: None,
        schema: None,
        docx_invariants_ok: None,
    }
}

#[cfg(test)]
mod tests;
