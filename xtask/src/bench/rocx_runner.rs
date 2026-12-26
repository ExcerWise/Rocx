//! Production OS-sandboxed Rocx benchmark runner (`rocx-sandbox-worker.exe` per file).

use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use rocx_contracts::ResourceLimits;
use rocx_fonts::{DiscoveryMode, FontRegistry, ShapedTextMeasurer};
use rocx_io::{
    ExportContext, ExportOptions, FormatId, FormatRegistry, ImportOptions, PdfExportOptions,
};
use rocx_layout::{IncrementalLayoutCache, LayoutOptions, layout_document_incremental};
use rocx_sandbox::{SandboxError, SandboxFailureKind, SandboxPolicy, SandboxedDocumentLoader};

use super::types::{BenchEngine, BenchFormat, BenchResultRecord, ManifestEntry, OutcomeCode};
use super::validate::{validate_docx_file, validate_pdf_file};

/// Warm Rocx runtime sharing a single `FontRegistry` while spawning a confined worker per document.
pub struct RocxBenchRunner {
    loader: SandboxedDocumentLoader,
    formats: FormatRegistry,
    fonts: Arc<FontRegistry>,
    open_timeout: Duration,
    measure_paginate: bool,
    limits: ResourceLimits,
    version: String,
}

impl RocxBenchRunner {
    /// Initializes a warm Rocx runner pointing at `worker_exe`.
    pub fn new(
        worker_exe: PathBuf,
        open_timeout: Duration,
        measure_paginate: bool,
    ) -> Result<Self, String> {
        if !worker_exe.is_file() {
            return Err(format!(
                "sandbox worker executable not found at {}",
                worker_exe.display()
            ));
        }
        let fonts = Arc::new(FontRegistry::new(DiscoveryMode::BundledAndSystem));
        // Warm font cache once before timing begins.
        let _ = fonts.resolve(&rocx_fonts::FontResolveQuery {
            family: "Calibri",
            weight: rocx_fonts::FontWeight::NORMAL,
            italic: false,
            fallback_chain: &[],
        });

        Ok(Self {
            loader: SandboxedDocumentLoader::with_worker_exe(worker_exe),
            formats: FormatRegistry::with_builtin_codecs(),
            fonts,
            open_timeout,
            measure_paginate,
            limits: ResourceLimits::DEFAULT,
            version: format!("Rocx {}", env!("CARGO_PKG_VERSION")),
        })
    }

    /// Runs Open, optional layout probe, Save `.docx`, and Export `.pdf` on one manifest entry.
    pub fn run_one(
        &self,
        entry: &ManifestEntry,
        input_path: &Path,
        scratch_dir: &Path,
        block_index: usize,
    ) -> BenchResultRecord {
        let mut rec = base_record(entry, block_index, &self.version);
        let bytes = match read_bounded(input_path, self.limits.max_package_bytes) {
            Ok(b) => b,
            Err((outcome, msg)) => {
                rec.outcome = outcome;
                rec.error_detail = Some(msg);
                return rec;
            }
        };

        let ext = input_path.extension().and_then(|s| s.to_str());
        let Some(format) = self.formats.detect_format(&bytes, ext, None) else {
            rec.outcome = OutcomeCode::UnsupportedOrCorrupt;
            rec.error_detail = Some("unrecognized document format".to_owned());
            return rec;
        };

        if !matches!(format, FormatId::Doc | FormatId::Docx | FormatId::Pdf) {
            rec.outcome = OutcomeCode::UnsupportedOrCorrupt;
            rec.error_detail = Some(format!("unexpected detected format: {}", format.as_str()));
            return rec;
        }

        let mut policy = SandboxPolicy::standard();
        if self.open_timeout < policy.wall_timeout {
            policy.wall_timeout = self.open_timeout;
        }
        let import_opts = ImportOptions {
            limits: self.limits,
            source_path: Some(input_path.to_path_buf()),
            ..ImportOptions::default()
        };

        let open_start = Instant::now();
        let sandboxed = match self
            .loader
            .import_bytes(format, &bytes, &import_opts, &policy)
        {
            Ok(res) => res,
            Err(err) => {
                let (outcome, detail) = classify_sandbox_error(&err);
                rec.outcome = outcome;
                rec.error_detail = Some(detail);
                rec.open_ms = Some(round_ms(open_start.elapsed()));
                return rec;
            }
        };
        rec.open_ms = Some(round_ms(open_start.elapsed()));

        let pkg = &sandboxed.import.package;
        let out_docx = scratch_dir.join(format!("rocx-{}.docx", entry.file_id));
        let out_pdf = scratch_dir.join(format!("rocx-{}.pdf", entry.file_id));

        if let Err(err) = self.save_docx_stage(pkg, &out_docx, &mut rec) {
            cleanup_pair(&out_docx, &out_pdf);
            rec.outcome = OutcomeCode::CrashOrError;
            rec.error_detail = Some(err);
            return rec;
        }

        if let Err((outcome, err)) = self.export_pdf_stage(&sandboxed, &out_pdf, &mut rec) {
            cleanup_pair(&out_docx, &out_pdf);
            rec.outcome = outcome;
            rec.error_detail = Some(err);
            return rec;
        }

        match (validate_docx_file(&out_docx), validate_pdf_file(&out_pdf)) {
            (Ok(docx_len), Ok((pdf_len, pages))) => {
                rec.output_docx_bytes = Some(docx_len);
                rec.output_pdf_bytes = Some(pdf_len);
                rec.output_pages = Some(pages);
                rec.outcome = OutcomeCode::Ok;
            }
            (Err(msg), _) | (_, Err(msg)) => {
                rec.outcome = OutcomeCode::CrashOrError;
                rec.error_detail = Some(msg);
            }
        }

        cleanup_pair(&out_docx, &out_pdf);
        rec
    }

    fn save_docx_stage(
        &self,
        pkg: &rocx_store::OoxmlPackage,
        out_docx: &Path,
        rec: &mut BenchResultRecord,
    ) -> Result<(), String> {
        let ctx = ExportContext {
            package: pkg,
            layout: None,
            fonts: Some(self.fonts.as_ref()),
        };
        let opts = ExportOptions {
            limits: self.limits,
            ..ExportOptions::default()
        };
        let start = Instant::now();
        let artifact = self
            .formats
            .export_bytes(&FormatId::Docx, &ctx, &opts)
            .map_err(|err| format!("docx export failed: {err}"))?;
        write_scratch(out_docx, &artifact.bytes)?;
        rec.save_docx_ms = Some(round_ms(start.elapsed()));
        Ok(())
    }

    fn export_pdf_stage(
        &self,
        sandboxed: &rocx_sandbox::SandboxedImportResult,
        out_pdf: &Path,
        rec: &mut BenchResultRecord,
    ) -> Result<(), (OutcomeCode, String)> {
        let font_registry = if sandboxed.validated_embedded_fonts.is_empty() {
            Arc::clone(&self.fonts)
        } else {
            let mut cloned = FontRegistry::new(DiscoveryMode::BundledAndSystem);
            for font in sandboxed.validated_embedded_fonts.values() {
                let _ = cloned.register_font_bytes(
                    font.family_name.as_deref(),
                    font.sfnt_bytes.clone(),
                    0,
                );
            }
            Arc::new(cloned)
        };

        let start = Instant::now();
        let measurer = ShapedTextMeasurer::new(Arc::clone(&font_registry));
        let layout_opts = LayoutOptions {
            preprobed_media: Some(sandboxed.preprobed_media.as_ref()),
            strict_sandbox_media: true,
            ..LayoutOptions::default()
        };
        let mut cache = IncrementalLayoutCache::new();
        let layout = layout_document_incremental(
            &sandboxed.import.package,
            &measurer,
            None,
            &layout_opts,
            &mut cache,
            None,
        )
        .map_err(|err| (OutcomeCode::CrashOrError, format!("layout failed: {err}")))?;
        let layout_elapsed = start.elapsed();
        if self.measure_paginate {
            rec.paginate_ms = Some(round_ms(layout_elapsed));
        }

        let ctx = ExportContext {
            package: &sandboxed.import.package,
            layout: Some(&layout),
            fonts: Some(font_registry.as_ref()),
        };
        let opts = ExportOptions {
            limits: self.limits,
            pdf: PdfExportOptions {
                preprobed_media: Some(Arc::clone(&sandboxed.preprobed_media)),
                strict_sandbox_media: true,
                predecoded_media: Some(Arc::clone(&sandboxed.predecoded_media)),
                strict_predecoded_media: true,
                ..PdfExportOptions::default()
            },
            ..ExportOptions::default()
        };
        let artifact = self
            .formats
            .export_bytes(&FormatId::Pdf, &ctx, &opts)
            .map_err(|err| classify_io_error(&err.to_string()))?;
        write_scratch(out_pdf, &artifact.bytes).map_err(|msg| (OutcomeCode::CrashOrError, msg))?;
        rec.export_pdf_ms = Some(round_ms(start.elapsed()));
        Ok(())
    }
}

fn base_record(entry: &ManifestEntry, block_index: usize, version: &str) -> BenchResultRecord {
    BenchResultRecord {
        file_id: entry.file_id.clone(),
        format: entry.format,
        size_bytes: entry.size_bytes,
        size_bucket: entry.size_bucket,
        engine: BenchEngine::Rocx,
        block_index,
        outcome: OutcomeCode::CrashOrError,
        open_ms: None,
        paginate_ms: None,
        save_docx_ms: None,
        export_pdf_ms: None,
        close_ms: None,
        recycle_ms: None,
        recycled: false,
        output_docx_bytes: None,
        output_pdf_bytes: None,
        output_pages: None,
        word_page_count: None,
        working_set_bytes: None,
        peak_working_set_bytes: None,
        engine_version: Some(version.to_owned()),
        dialog_title: None,
        error_detail: None,
    }
}

fn read_bounded(path: &Path, max_bytes: usize) -> Result<Vec<u8>, (OutcomeCode, String)> {
    let meta = fs::metadata(path).map_err(|err| {
        (
            OutcomeCode::UnsupportedOrCorrupt,
            format!("stat input: {err}"),
        )
    })?;
    if meta.len() > max_bytes as u64 {
        return Err((
            OutcomeCode::LimitExceeded,
            format!(
                "input size {} exceeds max_package_bytes {max_bytes}",
                meta.len()
            ),
        ));
    }
    let mut file = File::open(path).map_err(|err| {
        (
            OutcomeCode::UnsupportedOrCorrupt,
            format!("open input: {err}"),
        )
    })?;
    let mut buf = Vec::with_capacity(meta.len() as usize);
    file.read_to_end(&mut buf).map_err(|err| {
        (
            OutcomeCode::UnsupportedOrCorrupt,
            format!("read input: {err}"),
        )
    })?;
    Ok(buf)
}

fn write_scratch(path: &Path, bytes: &[u8]) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|err| format!("create scratch dir: {err}"))?;
    }
    fs::write(path, bytes).map_err(|err| format!("write scratch {}: {err}", path.display()))
}

fn cleanup_pair(docx: &Path, pdf: &Path) {
    let _ = fs::remove_file(docx);
    let _ = fs::remove_file(pdf);
}

fn classify_sandbox_error(err: &SandboxError) -> (OutcomeCode, String) {
    let detail = err.detail.clone();
    match err.kind {
        SandboxFailureKind::TimedOut => (OutcomeCode::Timeout, detail),
        SandboxFailureKind::MemoryLimitExceeded => (OutcomeCode::LimitExceeded, detail),
        SandboxFailureKind::WorkerIoError => classify_io_error(&detail),
        SandboxFailureKind::WorkerCrashed
        | SandboxFailureKind::ProtocolViolation
        | SandboxFailureKind::SandboxUnavailable
        | SandboxFailureKind::Cancelled => (OutcomeCode::CrashOrError, detail),
    }
}

fn classify_io_error(detail: &str) -> (OutcomeCode, String) {
    let lower = detail.to_ascii_lowercase();
    let outcome = if lower.contains("encrypted") || lower.contains("password") {
        OutcomeCode::Encrypted
    } else if lower.contains("limit")
        || lower.contains("exceed")
        || lower.contains("budget")
        || lower.contains("pixel")
        || lower.contains("inflate")
    {
        OutcomeCode::LimitExceeded
    } else if lower.contains("invalid")
        || lower.contains("corrupt")
        || lower.contains("malformed")
        || lower.contains("truncat")
        || lower.contains("unsupported")
        || lower.contains("unrecognized")
        || lower.contains("missing")
    {
        OutcomeCode::UnsupportedOrCorrupt
    } else {
        OutcomeCode::CrashOrError
    };
    (outcome, detail.to_owned())
}

fn round_ms(d: Duration) -> f64 {
    (d.as_secs_f64() * 1_000.0 * 1_000.0).round() / 1_000.0
}

#[allow(dead_code)]
fn _assert_format_copy(f: BenchFormat) -> BenchFormat {
    f
}
