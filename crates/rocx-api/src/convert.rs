//! Sandboxed headless multi-format document conversion pipeline (`.docx`, `.dotx`, `.md`, `.odt`, `.rtf`, `.txt`, `.html`, `.epub`, `.pdf`).

use std::path::Path;
use std::sync::Arc;

use rocx_commands::CommandError;
use rocx_commands::sandbox::{
    ensure_safe_read_leaf, ensure_safe_write_leaf, read_bounded_regular_file, write_atomic_bytes,
};
use rocx_contracts::{EngineError, MarkupViewMode, TelemetryLogRecord, TelemetryOperation};
use rocx_fonts::{DiscoveryMode, FontRegistry, ShapedTextMeasurer};
use rocx_io::{
    ExportContext, ExportOptions, FormatId, FormatRegistry, ImportOptions, PdfExportOptions,
};
use rocx_layout::{IncrementalLayoutCache, LayoutOptions, layout_document_incremental};
use rocx_recovery::{append_telemetry_record, resolve_telemetry_log_dir};
use rocx_sandbox::{SandboxPolicy, SandboxedDocumentLoader};

use crate::backend::default_profile_dir;

use crate::error::ApiError;
pub use crate::types::{ConvertFormat, ConvertOptions, ConvertReport};

/// Runtime registries and font configurators supplied to headless conversion entrypoints.
#[derive(Clone, Copy)]
pub struct ConvertRuntime<'a> {
    /// Format registry supplying importers and exporters.
    pub registry: &'a FormatRegistry,
    /// Optional font configurator invoked before PDF layout rendering.
    pub configure_fonts: Option<&'a dyn Fn(&mut FontRegistry)>,
}

impl std::fmt::Debug for ConvertRuntime<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ConvertRuntime")
            .field("registry", &self.registry)
            .field("has_configure_fonts", &self.configure_fonts.is_some())
            .finish()
    }
}

impl<'a> ConvertRuntime<'a> {
    /// Builds a [`ConvertRuntime`] wrapping `registry` with no custom font configurator.
    #[must_use]
    pub const fn new(registry: &'a FormatRegistry) -> Self {
        Self {
            registry,
            configure_fonts: None,
        }
    }

    /// Attaches a font-registry configurator callback invoked prior to PDF layout.
    #[must_use]
    pub const fn with_font_configurator(
        mut self,
        configure_fonts: &'a dyn Fn(&mut FontRegistry),
    ) -> Self {
        self.configure_fonts = Some(configure_fonts);
        self
    }
}

/// Converts in-memory `bytes` from `input_format` into `output_format` using `opts`.
///
/// Enforces `opts.resource_limits.max_package_bytes` on `bytes`, opens templates according to
/// `opts.template_open_mode`, computes incremental layout under `opts.markup_mode`,
/// `opts.markup_filter`, and `opts.bundled_fonts_only` when targeting PDF, and propagates
/// `opts.markdown_options`, `opts.pdf_author`, and `opts.pdf_title`.
///
/// # Errors
///
/// Returns [`ApiError`] when `bytes` exceed `opts.resource_limits.max_package_bytes`, import or
/// layout fails, or export fails.
pub fn convert_bytes(
    input_format: ConvertFormat,
    bytes: &[u8],
    output_format: ConvertFormat,
    opts: &ConvertOptions,
) -> Result<(Vec<u8>, ConvertReport), ApiError> {
    let registry = FormatRegistry::with_builtin_codecs();
    let runtime = ConvertRuntime::new(&registry);
    convert_bytes_with_registry(input_format, bytes, output_format, opts, &runtime)
}

/// Converts in-memory `bytes` from `input_format` into `output_format` using `opts` and `runtime`.
///
/// Allows edition wrappers to supply an extended [`FormatRegistry`] and font configurator without
/// duplicating the sandboxed conversion pipeline.
///
/// # Errors
///
/// Returns [`ApiError`] when `bytes` exceed `opts.resource_limits.max_package_bytes`, import or
/// layout fails, or export fails.
pub fn convert_bytes_with_registry(
    input_format: ConvertFormat,
    bytes: &[u8],
    output_format: ConvertFormat,
    opts: &ConvertOptions,
    runtime: &ConvertRuntime<'_>,
) -> Result<(Vec<u8>, ConvertReport), ApiError> {
    let max_bytes = opts.resource_limits.max_package_bytes;
    if bytes.len() > max_bytes {
        return Err(ApiError::Command(CommandError::Engine(
            EngineError::ResourceLimitExceeded(format!(
                "input size {} bytes exceeds max_package_bytes {max_bytes}",
                bytes.len()
            )),
        )));
    }

    let import_opts = ImportOptions {
        limits: opts.resource_limits,
        template_open_mode: opts.template_open_mode,
        ..ImportOptions::default()
    };
    let sandbox_policy = SandboxPolicy::for_tier(opts.sandbox_tier)
        .with_skip_embedded_media(opts.skip_embedded_media);
    let sandboxed = SandboxedDocumentLoader::new()
        .import_bytes(
            input_format.to_format_id(),
            bytes,
            &import_opts,
            &sandbox_policy,
        )
        .map_err(CommandError::from)?;
    let import_result = sandboxed.import;

    let (fonts, layout) = if output_format == ConvertFormat::Pdf {
        let discovery_mode = if opts.bundled_fonts_only {
            DiscoveryMode::BundledOnly
        } else {
            DiscoveryMode::BundledAndSystem
        };
        let mut font_reg = FontRegistry::new(discovery_mode);
        if let Some(configure) = runtime.configure_fonts {
            configure(&mut font_reg);
        }
        for font in sandboxed.validated_embedded_fonts.values() {
            let _ = font_reg.register_font_bytes(
                font.family_name.as_deref(),
                font.sfnt_bytes.clone(),
                0,
            );
        }
        let font_registry = Arc::new(font_reg);
        let measurer = ShapedTextMeasurer::new(Arc::clone(&font_registry));
        let layout_opts = LayoutOptions {
            markup_mode: opts.markup_mode,
            markup_filter: opts.markup_filter.clone(),
            preprobed_media: Some(sandboxed.preprobed_media.as_ref()),
            strict_sandbox_media: true,
            default_section_size: opts.default_paper_size,
            ..LayoutOptions::default()
        };
        let mut cache = IncrementalLayoutCache::new();
        let doc_layout = layout_document_incremental(
            &import_result.package,
            &measurer,
            None,
            &layout_opts,
            &mut cache,
            None,
        )
        .map_err(CommandError::from)?;
        (Some(font_registry), Some(doc_layout))
    } else {
        (None, None)
    };

    let page_count = layout.as_ref().map(|doc| doc.pages.len());
    let ctx = ExportContext {
        package: &import_result.package,
        layout: layout.as_ref(),
        fonts: fonts.as_deref(),
    };
    let mut export_opts = build_export_options(opts);
    if output_format == ConvertFormat::Pdf {
        export_opts.pdf.preprobed_media = Some(sandboxed.preprobed_media);
        export_opts.pdf.strict_sandbox_media = true;
        export_opts.pdf.predecoded_media = Some(sandboxed.predecoded_media);
        export_opts.pdf.strict_predecoded_media = true;
    }
    let artifact = runtime
        .registry
        .export_bytes(&output_format.to_format_id(), &ctx, &export_opts)
        .map_err(CommandError::from)?;

    let max_warnings = opts.resource_limits.max_warnings;
    let mut warnings = import_result.warnings;
    warnings.truncate(max_warnings);
    let remaining = max_warnings.saturating_sub(warnings.len());
    warnings.extend(artifact.warnings.into_iter().take(remaining));

    let bytes_written = artifact.bytes.len();
    let diagnostics = artifact.diagnostics;
    if output_format == ConvertFormat::Pdf || !diagnostics.is_empty() {
        record_convert_telemetry(
            input_format.to_format_id().as_str(),
            output_format.to_format_id().as_str(),
            page_count.unwrap_or(0),
            &diagnostics,
        );
    }
    let report = ConvertReport {
        input_format,
        output_format,
        bytes_written,
        page_count,
        warnings,
        diagnostics,
    };
    Ok((artifact.bytes, report))
}

fn record_convert_telemetry(
    source_format: &str,
    target_format: &str,
    page_count: usize,
    diagnostics: &rocx_contracts::FidelityDiagnostics,
) {
    let profile_dir = if cfg!(test) {
        None
    } else {
        default_profile_dir().ok()
    };
    let Some(log_dir) = resolve_telemetry_log_dir(profile_dir.as_deref()) else {
        return;
    };
    let record = TelemetryLogRecord::new(
        TelemetryOperation::Convert,
        source_format,
        target_format,
        page_count,
        diagnostics,
    );
    let _ = append_telemetry_record(&log_dir, &record);
}

/// Converts a document on disk from `input_path` to `output_path` within `opts.sandbox`.
///
/// Validates `input_path` via [`rocx_commands::PathSandbox::resolve_read_path`] and `output_path`
/// via [`rocx_commands::PathSandbox::resolve_write_path`], rejects symlinks/reparse points and
/// non-regular files, reads input bounded by `opts.resource_limits.max_package_bytes`, infers
/// omitted formats from path extensions and magic bytes, and writes output atomically via a unique
/// temporary file in the target directory.
///
/// # Errors
///
/// Returns [`ApiError`] on sandbox violations, symlink escapes, non-regular inputs/outputs,
/// oversized files, unrecognizable formats, or conversion/I/O failures.
pub fn convert_file(
    input_path: &Path,
    output_path: &Path,
    input_format: Option<ConvertFormat>,
    output_format: Option<ConvertFormat>,
    opts: &ConvertOptions,
) -> Result<ConvertReport, ApiError> {
    let registry = FormatRegistry::with_builtin_codecs();
    let runtime = ConvertRuntime::new(&registry);
    convert_file_with_registry(
        input_path,
        output_path,
        input_format,
        output_format,
        opts,
        &runtime,
    )
}

/// Converts a document on disk from `input_path` to `output_path` using `opts` and `runtime`.
///
/// # Errors
///
/// Returns [`ApiError`] on sandbox violations, symlink escapes, non-regular inputs/outputs,
/// oversized files, unrecognizable formats, or conversion/I/O failures.
pub fn convert_file_with_registry(
    input_path: &Path,
    output_path: &Path,
    input_format: Option<ConvertFormat>,
    output_format: Option<ConvertFormat>,
    opts: &ConvertOptions,
    runtime: &ConvertRuntime<'_>,
) -> Result<ConvertReport, ApiError> {
    let resolved_in = opts.sandbox.resolve_read_path(input_path)?;
    ensure_safe_read_leaf(input_path)?;
    let pre_verified_out = opts.sandbox.resolve_write_path(output_path)?;
    ensure_safe_write_leaf(&opts.sandbox, &pre_verified_out)?;
    let out_fmt = resolve_output_format(output_path, output_format)?;

    let bytes = read_bounded_regular_file(&resolved_in, opts.resource_limits.max_package_bytes)?;
    let in_fmt = resolve_input_format_with_registry(input_path, &bytes, input_format, runtime.registry)?;
    let (out_bytes, report) =
        convert_bytes_with_registry(in_fmt, &bytes, out_fmt, opts, runtime)?;
    let _written_path = write_atomic_bytes(&opts.sandbox, output_path, &out_bytes)?;
    Ok(report)
}

fn build_export_options(opts: &ConvertOptions) -> ExportOptions {
    let show_comment_highlights = matches!(
        opts.markup_mode,
        MarkupViewMode::AllMarkup | MarkupViewMode::SimpleMarkup
    ) && opts.markup_filter.show_comments;
    ExportOptions {
        limits: opts.resource_limits,
        markdown: opts.markdown_options.clone(),
        pdf: PdfExportOptions {
            author: opts.pdf_author.clone(),
            title: opts.pdf_title.clone(),
            markup_mode: opts.markup_mode,
            markup_filter: opts.markup_filter.clone(),
            show_comment_highlights,
            default_paper_size: opts.default_paper_size,
            ..PdfExportOptions::default()
        },
        ..ExportOptions::default()
    }
}

fn resolve_output_format(
    output_path: &Path,
    explicit: Option<ConvertFormat>,
) -> Result<ConvertFormat, ApiError> {
    if let Some(fmt) = explicit {
        return Ok(fmt);
    }
    ConvertFormat::from_path(output_path).ok_or_else(|| {
        ApiError::InvalidArgument(format!(
            "cannot infer output format from `{}`",
            output_path.display()
        ))
    })
}

fn resolve_input_format_with_registry(
    input_path: &Path,
    bytes: &[u8],
    explicit: Option<ConvertFormat>,
    registry: &FormatRegistry,
) -> Result<ConvertFormat, ApiError> {
    if let Some(fmt) = explicit {
        return Ok(fmt);
    }
    let ext = input_path.extension().and_then(|s| s.to_str());
    match registry.detect_format(bytes, ext, None) {
        Some(FormatId::Docx) => Ok(ConvertFormat::Docx),
        Some(FormatId::Dotx) => Ok(ConvertFormat::Dotx),
        Some(FormatId::Docm) => Ok(ConvertFormat::Docm),
        Some(FormatId::Dotm) => Ok(ConvertFormat::Dotm),
        Some(FormatId::Doc) => Ok(ConvertFormat::Doc),
        Some(FormatId::Markdown) => Ok(ConvertFormat::Markdown),
        Some(FormatId::Odt) => Ok(ConvertFormat::Odt),
        Some(FormatId::Fodt) => Ok(ConvertFormat::Fodt),
        Some(FormatId::Hwpx) => Ok(ConvertFormat::Hwpx),
        Some(FormatId::Pdf) => Ok(ConvertFormat::Pdf),
        Some(FormatId::Rtf) => Ok(ConvertFormat::Rtf),
        Some(FormatId::PlainText) => Ok(ConvertFormat::PlainText),
        Some(FormatId::Html) => Ok(ConvertFormat::Html),
        Some(FormatId::Epub) => Ok(ConvertFormat::Epub),
        Some(FormatId::Wpd) => Ok(ConvertFormat::Wpd),
        Some(FormatId::Custom(_)) | None => Err(ApiError::InvalidArgument(format!(
            "cannot recognize input document format for `{}`",
            input_path.display()
        ))),
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicU64, Ordering};

    use rocx_commands::{CommandError, PathSandbox};
    use rocx_contracts::{EngineError, MarkupFilter, MarkupViewMode, ResourceLimits};
    use rocx_io::{FormatId, IoError, MarkdownExportOptions, TemplateOpenMode};
    use rocx_store::{
        OoxmlPackage, PackageKind, embedded_default_normal_dotx, read_zip_bounded,
        validate_package_invariants,
    };

    use super::{ConvertOptions, ConvertReport, convert_bytes, convert_file};
    use crate::{ApiConfig, ApiError, ConvertFormat, DocxClient, SetSelectionParams};

    static TEMP_SEQ: AtomicU64 = AtomicU64::new(1);

    struct TempDirGuard(PathBuf);

    impl TempDirGuard {
        fn new(prefix: &str) -> Self {
            let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
            let dir = std::env::temp_dir().join(format!(
                "rust_docx_api_convert_{prefix}_{}_{}",
                std::process::id(),
                seq
            ));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).expect("create temp dir");
            Self(dir)
        }

        fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for TempDirGuard {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[cfg(windows)]
    fn create_dir_link(target_dir: &Path, link_dir: &Path) {
        let output = std::process::Command::new("cmd")
            .args([
                "/C",
                "mklink",
                "/J",
                &link_dir.to_string_lossy(),
                &target_dir.to_string_lossy(),
            ])
            .output()
            .expect("invoke mklink /J");
        assert!(
            output.status.success(),
            "mklink /J failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }

    #[cfg(unix)]
    fn create_dir_link(target_dir: &Path, link_dir: &Path) {
        std::os::unix::fs::symlink(target_dir, link_dir).expect("create symlink");
    }

    #[cfg(unix)]
    fn create_file_symlink_if_supported(target_file: &Path, link_file: &Path) -> bool {
        std::os::unix::fs::symlink(target_file, link_file).is_ok()
    }

    #[cfg(windows)]
    fn create_file_symlink_if_supported(target_file: &Path, link_file: &Path) -> bool {
        std::os::windows::fs::symlink_file(target_file, link_file).is_ok()
    }

    fn assert_keep_standard_ooxml_bytes(bytes: &[u8], expected_kind: PackageKind) -> OoxmlPackage {
        let zip = read_zip_bounded(bytes, &ResourceLimits::DEFAULT).expect("read zip");
        assert!(
            !zip.entries.iter().any(|e| {
                let low = e.key.to_ascii_lowercase();
                low.contains("version") || low.contains("customxml")
            }),
            "Keep-Standard violation: unexpected custom part in zip"
        );
        for odf_part in [
            "mimetype",
            "content.xml",
            "styles.xml",
            "meta.xml",
            "settings.xml",
            "META-INF/manifest.xml",
        ] {
            assert!(
                zip.get(odf_part).is_none(),
                "Keep-Standard violation: unexpected ODF entry `{odf_part}` in zip"
            );
        }
        let (pkg, _) =
            OoxmlPackage::from_bytes(bytes, &ResourceLimits::DEFAULT).expect("parse ooxml");
        assert_eq!(pkg.package_kind(), expected_kind);
        assert!(pkg.raw_parts().is_empty());
        validate_package_invariants(&pkg).expect("validate package invariants");
        pkg
    }

    fn build_tracked_docx_bytes() -> Vec<u8> {
        let mut client = DocxClient::new_blank(ApiConfig::default()).expect("new blank");
        client.insert_text("Base ").expect("insert base");
        client.set_track_changes(true).expect("enable tracking");
        client
            .set_selection(SetSelectionParams::at_paragraph(0, 5))
            .expect("caret at end");
        client.insert_text("added ").expect("tracked insert");
        client
            .set_selection(SetSelectionParams::range_in_paragraph(0, 0, 4))
            .expect("select Base");
        client.delete_backward().expect("tracked delete");
        client
            .set_selection(SetSelectionParams::at_paragraph(0, 0))
            .expect("caret at start");
        client.create_comment("Check wording").expect("comment");
        client
            .session()
            .expect("headless session")
            .package()
            .to_bytes()
            .expect("serialize tracked docx")
    }

    fn verify_format_helpers_and_defaults() {
        assert_eq!(
            ConvertFormat::from_extension("docx"),
            Some(ConvertFormat::Docx)
        );
        assert_eq!(
            ConvertFormat::from_extension(".DOTX"),
            Some(ConvertFormat::Dotx)
        );
        assert_eq!(
            ConvertFormat::from_extension("markdown"),
            Some(ConvertFormat::Markdown)
        );
        assert_eq!(ConvertFormat::from_extension("..docx"), None);
        assert_eq!(ConvertFormat::from_extension("."), None);
        assert_eq!(
            ConvertFormat::from_path(Path::new("report.md")),
            Some(ConvertFormat::Markdown)
        );
        assert_eq!(
            ConvertFormat::from_extension("odt"),
            Some(ConvertFormat::Odt)
        );
        assert_eq!(
            ConvertFormat::from_extension(".ODT"),
            Some(ConvertFormat::Odt)
        );
        assert_eq!(ConvertFormat::from_extension("..odt"), None);
        assert_eq!(
            ConvertFormat::from_path(Path::new("notes.odt")),
            Some(ConvertFormat::Odt)
        );
        assert_eq!(ConvertFormat::Odt.to_format_id(), FormatId::Odt);
        assert_eq!(ConvertFormat::Odt.as_str(), "odt");
        assert_eq!(ConvertFormat::Odt.extension(), "odt");
        assert_eq!(ConvertFormat::Odt.to_string(), "odt");
        assert_eq!(ConvertFormat::Pdf.to_format_id(), FormatId::Pdf);

        let defaults = ConvertOptions::default();
        assert!(defaults.bundled_fonts_only);
        assert_eq!(defaults.markup_mode, MarkupViewMode::NoMarkup);
        assert_eq!(
            defaults.template_open_mode,
            TemplateOpenMode::OpenAsNewDocument
        );
    }

    fn verify_markdown_and_docx_round_trip(work_dir: &Path) {
        let opts = ConvertOptions {
            sandbox: PathSandbox::confined(
                vec![work_dir.to_path_buf()],
                vec![work_dir.to_path_buf()],
            ),
            markdown_options: MarkdownExportOptions {
                escape_markdown: false,
                ..MarkdownExportOptions::default()
            },
            ..ConvertOptions::default()
        };

        let md_bytes = b"# Quarterly Report\n\nAlpha *beta* item.\n";
        let (docx_bytes, md_to_docx_report): (Vec<u8>, ConvertReport) = convert_bytes(
            ConvertFormat::Markdown,
            md_bytes,
            ConvertFormat::Docx,
            &opts,
        )
        .expect("md -> docx bytes");
        assert_eq!(md_to_docx_report.input_format, ConvertFormat::Markdown);
        assert_eq!(md_to_docx_report.output_format, ConvertFormat::Docx);
        assert_eq!(md_to_docx_report.bytes_written, docx_bytes.len());
        assert_eq!(md_to_docx_report.page_count, None);
        let _ = assert_keep_standard_ooxml_bytes(&docx_bytes, PackageKind::Document);

        let (roundtrip_md, docx_to_md_report) = convert_bytes(
            ConvertFormat::Docx,
            &docx_bytes,
            ConvertFormat::Markdown,
            &opts,
        )
        .expect("docx -> md bytes");
        assert_eq!(docx_to_md_report.page_count, None);
        let md_text = std::str::from_utf8(&roundtrip_md).expect("utf8 md");
        assert!(md_text.contains("# Quarterly Report"));
        assert!(md_text.contains("Alpha"));

        let md_in = work_dir.join("input.md");
        let docx_out = work_dir.join("from_md.docx");
        let md_out = work_dir.join("roundtrip.md");
        std::fs::write(&md_in, md_bytes).expect("write input.md");

        let f_docx_rep =
            convert_file(&md_in, &docx_out, None, None, &opts).expect("convert_file md -> docx");
        assert_eq!(f_docx_rep.input_format, ConvertFormat::Markdown);
        assert_eq!(f_docx_rep.output_format, ConvertFormat::Docx);
        assert_eq!(f_docx_rep.page_count, None);
        let disk_docx = std::fs::read(&docx_out).expect("read from_md.docx");
        assert_eq!(f_docx_rep.bytes_written, disk_docx.len());
        let _ = assert_keep_standard_ooxml_bytes(&disk_docx, PackageKind::Document);

        let f_md_rep =
            convert_file(&docx_out, &md_out, None, None, &opts).expect("convert_file docx -> md");
        assert_eq!(f_md_rep.output_format, ConvertFormat::Markdown);
        let disk_md = std::fs::read_to_string(&md_out).expect("read roundtrip.md");
        assert!(disk_md.contains("# Quarterly Report"));
    }

    fn verify_pdf_markup_modes_and_round_trip(work_dir: &Path) {
        let tracked_docx = build_tracked_docx_bytes();

        let all_opts = ConvertOptions {
            sandbox: PathSandbox::confined(
                vec![work_dir.to_path_buf()],
                vec![work_dir.to_path_buf()],
            ),
            markup_mode: MarkupViewMode::AllMarkup,
            markup_filter: MarkupFilter::default(),
            bundled_fonts_only: true,
            pdf_author: Some("Alice Reviewer".to_owned()),
            pdf_title: Some("Tracked Spec".to_owned()),
            ..ConvertOptions::default()
        };
        let (all_pdf, all_rep) = convert_bytes(
            ConvertFormat::Docx,
            &tracked_docx,
            ConvertFormat::Pdf,
            &all_opts,
        )
        .expect("docx -> pdf AllMarkup");
        assert!(all_pdf.starts_with(b"%PDF-1."));
        assert!(all_pdf.windows(5).any(|w| w == b"%%EOF"));
        assert!(all_rep.page_count.is_some_and(|n| n >= 1));
        assert_eq!(all_rep.bytes_written, all_pdf.len());

        let no_opts = ConvertOptions {
            markup_mode: MarkupViewMode::NoMarkup,
            ..all_opts.clone()
        };
        let (no_pdf, no_rep) = convert_bytes(
            ConvertFormat::Docx,
            &tracked_docx,
            ConvertFormat::Pdf,
            &no_opts,
        )
        .expect("docx -> pdf NoMarkup");
        assert!(no_pdf.starts_with(b"%PDF-1."));
        assert!(no_rep.page_count.is_some_and(|n| n >= 1));
        assert_ne!(
            all_pdf, no_pdf,
            "AllMarkup PDF output must differ from NoMarkup on tracked .docx"
        );

        let mut hidden_authors = BTreeSet::new();
        hidden_authors.insert("Author".to_owned());
        let filtered_opts = ConvertOptions {
            markup_filter: MarkupFilter {
                hidden_authors,
                show_comments: false,
                ..MarkupFilter::default()
            },
            ..all_opts.clone()
        };
        let (filtered_pdf, _) = convert_bytes(
            ConvertFormat::Docx,
            &tracked_docx,
            ConvertFormat::Pdf,
            &filtered_opts,
        )
        .expect("docx -> pdf filtered");
        assert_ne!(
            all_pdf, filtered_pdf,
            "MarkupFilter must propagate into PDF layout/paint"
        );

        let renamed_meta_opts = ConvertOptions {
            pdf_author: Some("Bob Author".to_owned()),
            pdf_title: Some("Different Title".to_owned()),
            bundled_fonts_only: false,
            ..all_opts.clone()
        };
        let (renamed_meta_pdf, _) = convert_bytes(
            ConvertFormat::Docx,
            &tracked_docx,
            ConvertFormat::Pdf,
            &renamed_meta_opts,
        )
        .expect("docx -> pdf metadata override");
        assert_ne!(
            all_pdf, renamed_meta_pdf,
            "pdf_author/pdf_title must propagate into PDF metadata"
        );

        let (pdf_to_docx, pdf_imp_rep) =
            convert_bytes(ConvertFormat::Pdf, &no_pdf, ConvertFormat::Docx, &no_opts)
                .expect("pdf -> docx");
        assert_eq!(pdf_imp_rep.input_format, ConvertFormat::Pdf);
        assert_eq!(pdf_imp_rep.output_format, ConvertFormat::Docx);
        assert_eq!(pdf_imp_rep.page_count, None);
        let _ = assert_keep_standard_ooxml_bytes(&pdf_to_docx, PackageKind::Document);

        let pdf_file = work_dir.join("tracked.pdf");
        let pdf_docx_out = work_dir.join("from_pdf.docx");
        std::fs::write(&pdf_file, &no_pdf).expect("write tracked.pdf");
        let file_rep = convert_file(&pdf_file, &pdf_docx_out, None, None, &no_opts)
            .expect("convert_file pdf -> docx");
        assert_eq!(file_rep.input_format, ConvertFormat::Pdf);
        let disk_from_pdf = std::fs::read(&pdf_docx_out).expect("read from_pdf.docx");
        let _ = assert_keep_standard_ooxml_bytes(&disk_from_pdf, PackageKind::Document);

        verify_extensionless_magic_bytes_and_warning_cap(
            work_dir,
            &no_pdf,
            &disk_from_pdf,
            &no_opts,
        );
    }

    fn verify_extensionless_magic_bytes_and_warning_cap(
        work_dir: &Path,
        pdf_bytes: &[u8],
        docx_bytes: &[u8],
        opts: &ConvertOptions,
    ) {
        let extless_pdf = work_dir.join("extensionless_pdf");
        let extless_docx_out = work_dir.join("from_extless_pdf.docx");
        std::fs::write(&extless_pdf, pdf_bytes).expect("write extensionless_pdf");
        let pdf_rep = convert_file(&extless_pdf, &extless_docx_out, None, None, opts)
            .expect("extensionless PDF magic detection succeeds");
        assert_eq!(pdf_rep.input_format, ConvertFormat::Pdf);

        let extless_docx = work_dir.join("extensionless_docx");
        let extless_md_out = work_dir.join("from_extless_docx.md");
        std::fs::write(&extless_docx, docx_bytes).expect("write extensionless_docx");
        let docx_rep = convert_file(&extless_docx, &extless_md_out, None, None, opts)
            .expect("extensionless DOCX magic detection succeeds");
        assert_eq!(docx_rep.input_format, ConvertFormat::Docx);

        let multi_warn_md = b"![a](https://evil.example/a.png) ![b](https://evil.example/b.png) ![c](https://evil.example/c.png)\n";
        let uncapped = convert_bytes(
            ConvertFormat::Markdown,
            multi_warn_md,
            ConvertFormat::Docx,
            opts,
        )
        .expect("uncapped md -> docx");
        assert!(uncapped.1.warnings.len() >= 3);

        let capped_opts = ConvertOptions {
            resource_limits: ResourceLimits {
                max_warnings: 1,
                ..opts.resource_limits
            },
            ..opts.clone()
        };
        let capped = convert_bytes(
            ConvertFormat::Markdown,
            multi_warn_md,
            ConvertFormat::Docx,
            &capped_opts,
        )
        .expect("capped md -> docx");
        assert_eq!(capped.1.warnings.len(), 1);
    }

    fn verify_dotx_conversions(work_dir: &Path) {
        let dotx_bytes = embedded_default_normal_dotx()
            .to_bytes()
            .expect("normal dotx bytes");
        let opts = ConvertOptions {
            sandbox: PathSandbox::confined(
                vec![work_dir.to_path_buf()],
                vec![work_dir.to_path_buf()],
            ),
            template_open_mode: TemplateOpenMode::OpenAsNewDocument,
            ..ConvertOptions::default()
        };

        let (docx_from_dotx, rep) =
            convert_bytes(ConvertFormat::Dotx, &dotx_bytes, ConvertFormat::Docx, &opts)
                .expect("dotx -> docx");
        assert_eq!(rep.input_format, ConvertFormat::Dotx);
        assert_eq!(rep.output_format, ConvertFormat::Docx);
        assert_eq!(rep.page_count, None);
        let _ = assert_keep_standard_ooxml_bytes(&docx_from_dotx, PackageKind::Document);

        let dotx_in = work_dir.join("corp.dotx");
        let docx_out = work_dir.join("from_dotx.docx");
        std::fs::write(&dotx_in, &dotx_bytes).expect("write corp.dotx");
        let file_rep = convert_file(&dotx_in, &docx_out, None, None, &opts)
            .expect("convert_file dotx -> docx");
        assert_eq!(file_rep.input_format, ConvertFormat::Dotx);
        assert_eq!(file_rep.output_format, ConvertFormat::Docx);
        let disk_bytes = std::fs::read(&docx_out).expect("read from_dotx.docx");
        let _ = assert_keep_standard_ooxml_bytes(&disk_bytes, PackageKind::Document);

        let edit_tpl_opts = ConvertOptions {
            template_open_mode: TemplateOpenMode::EditTemplate,
            ..opts
        };
        let (dotx_roundtrip, _) = convert_bytes(
            ConvertFormat::Dotx,
            &dotx_bytes,
            ConvertFormat::Dotx,
            &edit_tpl_opts,
        )
        .expect("dotx -> dotx EditTemplate");
        let _ = assert_keep_standard_ooxml_bytes(&dotx_roundtrip, PackageKind::Template);
    }

    fn verify_odt_conversions(work_dir: &Path) {
        let opts = ConvertOptions {
            sandbox: PathSandbox::confined(
                vec![work_dir.to_path_buf()],
                vec![work_dir.to_path_buf()],
            ),
            bundled_fonts_only: true,
            markdown_options: MarkdownExportOptions {
                escape_markdown: false,
                ..MarkdownExportOptions::default()
            },
            ..ConvertOptions::default()
        };

        let mut client = DocxClient::new_blank(ApiConfig::default()).expect("blank");
        client.insert_text("ODT Heading ").expect("insert text");
        client
            .execute_json(
                "insert.equation",
                serde_json::json!({ "linearText": "a+b=c" }),
            )
            .expect("insert equation");
        let docx_bytes = client
            .session()
            .expect("session")
            .package()
            .to_bytes()
            .expect("docx bytes");

        let (odt_bytes, docx_to_odt) =
            convert_bytes(ConvertFormat::Docx, &docx_bytes, ConvertFormat::Odt, &opts)
                .expect("docx -> odt");
        assert_eq!(docx_to_odt.input_format, ConvertFormat::Docx);
        assert_eq!(docx_to_odt.output_format, ConvertFormat::Odt);
        assert_eq!(docx_to_odt.page_count, None);
        assert!(rocx_io::odt::package::sniff_odt_zip_magic(&odt_bytes));
        assert!(
            !docx_to_odt.warnings.is_empty(),
            "export warnings from ExportArtifact must be preserved in ConvertReport"
        );

        let (roundtrip_docx, odt_to_docx) =
            convert_bytes(ConvertFormat::Odt, &odt_bytes, ConvertFormat::Docx, &opts)
                .expect("odt -> docx");
        assert_eq!(odt_to_docx.input_format, ConvertFormat::Odt);
        assert_eq!(odt_to_docx.output_format, ConvertFormat::Docx);
        let _ = assert_keep_standard_ooxml_bytes(&roundtrip_docx, PackageKind::Document);

        let (md_from_odt, odt_to_md) = convert_bytes(
            ConvertFormat::Odt,
            &odt_bytes,
            ConvertFormat::Markdown,
            &opts,
        )
        .expect("odt -> md");
        assert_eq!(odt_to_md.output_format, ConvertFormat::Markdown);
        let md_text = std::str::from_utf8(&md_from_odt).expect("utf8 md");
        assert!(md_text.contains("ODT Heading"));

        let (pdf_from_odt, odt_to_pdf) =
            convert_bytes(ConvertFormat::Odt, &odt_bytes, ConvertFormat::Pdf, &opts)
                .expect("odt -> pdf");
        assert_eq!(odt_to_pdf.output_format, ConvertFormat::Pdf);
        assert!(odt_to_pdf.page_count.is_some_and(|n| n >= 1));
        assert!(pdf_from_odt.starts_with(b"%PDF-1."));

        let extless_odt = work_dir.join("extensionless_odt");
        let docx_from_extless = work_dir.join("from_extless_odt.docx");
        std::fs::write(&extless_odt, &odt_bytes).expect("write extensionless odt");
        let file_rep = convert_file(&extless_odt, &docx_from_extless, None, None, &opts)
            .expect("extensionless ODT magic detection succeeds");
        assert_eq!(file_rep.input_format, ConvertFormat::Odt);
        assert_eq!(file_rep.output_format, ConvertFormat::Docx);
        let disk_docx = std::fs::read(&docx_from_extless).expect("read from_extless_odt.docx");
        let _ = assert_keep_standard_ooxml_bytes(&disk_docx, PackageKind::Document);
    }

    #[test]
    fn convert_bytes_and_files_round_trip_docx_md_pdf_and_dotx() {
        verify_format_helpers_and_defaults();
        let temp = TempDirGuard::new("round_trip");
        let work_dir = temp.path().join("work");
        std::fs::create_dir_all(&work_dir).expect("create work dir");

        verify_markdown_and_docx_round_trip(&work_dir);
        verify_pdf_markup_modes_and_round_trip(&work_dir);
        verify_dotx_conversions(&work_dir);
        verify_odt_conversions(&work_dir);
    }

    fn verify_sandbox_and_symlink_denials(
        read_dir: &Path,
        write_dir: &Path,
        outside_dir: &Path,
        opts: &ConvertOptions,
    ) {
        let valid_md = read_dir.join("valid.md");
        let outside_md = outside_dir.join("secret.md");
        std::fs::write(&valid_md, b"# Allowed\n").expect("write valid.md");
        std::fs::write(&outside_md, b"# Secret\n").expect("write secret.md");

        let read_err = convert_file(
            &outside_md,
            &write_dir.join("from_outside.docx"),
            None,
            None,
            opts,
        )
        .expect_err("out-of-root read must fail");
        assert!(matches!(
            read_err,
            ApiError::Command(CommandError::SandboxViolation(_))
        ));

        let write_outside = outside_dir.join("evil.docx");
        let write_err = convert_file(&valid_md, &write_outside, None, None, opts)
            .expect_err("out-of-root write must fail");
        assert!(matches!(
            write_err,
            ApiError::Command(CommandError::SandboxViolation(_))
        ));
        assert!(!write_outside.exists());

        let write_outside_unknown = outside_dir.join("evil.unknown");
        let write_unknown_err = convert_file(&valid_md, &write_outside_unknown, None, None, opts)
            .expect_err("out-of-root write with unknown extension must fail as SandboxViolation");
        assert!(matches!(
            write_unknown_err,
            ApiError::Command(CommandError::SandboxViolation(_))
        ));

        let write_in_readonly = read_dir.join("wrong_root.docx");
        let ro_err = convert_file(&valid_md, &write_in_readonly, None, None, opts)
            .expect_err("write to read-only root must fail");
        assert!(matches!(
            ro_err,
            ApiError::Command(CommandError::SandboxViolation(_))
        ));

        let traversal_err = convert_file(
            &read_dir.join("../outside/secret.md"),
            &write_dir.join("trav.docx"),
            None,
            None,
            opts,
        )
        .expect_err("traversal must fail");
        assert!(matches!(
            traversal_err,
            ApiError::Command(CommandError::SandboxViolation(_))
        ));

        let read_link_dir = read_dir.join("escape_read");
        create_dir_link(outside_dir, &read_link_dir);
        let junc_read_err = convert_file(
            &read_link_dir.join("secret.md"),
            &write_dir.join("junc_read.docx"),
            None,
            None,
            opts,
        )
        .expect_err("junction read escape must fail");
        assert!(matches!(
            junc_read_err,
            ApiError::Command(CommandError::SandboxViolation(_))
        ));

        let write_link_dir = write_dir.join("escape_write");
        create_dir_link(outside_dir, &write_link_dir);
        let junc_write_target = write_link_dir.join("pwned.docx");
        let junc_write_err = convert_file(&valid_md, &junc_write_target, None, None, opts)
            .expect_err("junction write escape must fail");
        assert!(matches!(
            junc_write_err,
            ApiError::Command(CommandError::SandboxViolation(_))
        ));
        assert!(!outside_dir.join("pwned.docx").exists());

        verify_optional_file_symlinks(&valid_md, &outside_md, read_dir, write_dir, opts);
    }

    fn verify_optional_file_symlinks(
        valid_md: &Path,
        outside_md: &Path,
        read_dir: &Path,
        write_dir: &Path,
        opts: &ConvertOptions,
    ) {
        let leaf_read_link = read_dir.join("leaf_read.md");
        if create_file_symlink_if_supported(outside_md, &leaf_read_link) {
            let err = convert_file(
                &leaf_read_link,
                &write_dir.join("leaf_read_out.docx"),
                None,
                None,
                opts,
            )
            .expect_err("leaf read symlink must fail");
            assert!(matches!(
                err,
                ApiError::Command(CommandError::SandboxViolation(_))
            ));
        }

        let in_sandbox_read_link = read_dir.join("in_sandbox_leaf.md");
        if create_file_symlink_if_supported(valid_md, &in_sandbox_read_link) {
            let err = convert_file(
                &in_sandbox_read_link,
                &write_dir.join("in_sandbox_out.docx"),
                None,
                None,
                opts,
            )
            .expect_err("in-sandbox leaf read symlink must fail");
            assert!(matches!(
                err,
                ApiError::Command(CommandError::SandboxViolation(_))
            ));
            let open_err = DocxClient::open(
                &in_sandbox_read_link,
                ApiConfig {
                    sandbox: opts.sandbox.clone(),
                    ..ApiConfig::default()
                },
            )
            .expect_err("DocxClient::open must reject in-sandbox leaf symlink");
            assert!(matches!(
                open_err,
                ApiError::Command(CommandError::SandboxViolation(_))
            ));
        }

        let real_target = write_dir.join("real_target.docx");
        std::fs::write(&real_target, b"keep-me").expect("write real_target.docx");
        let leaf_write_link = write_dir.join("leaf_write.docx");
        if create_file_symlink_if_supported(&real_target, &leaf_write_link) {
            let err = convert_file(valid_md, &leaf_write_link, None, None, opts)
                .expect_err("leaf write symlink must fail");
            assert!(matches!(
                err,
                ApiError::Command(CommandError::SandboxViolation(_))
            ));
            assert_eq!(std::fs::read(&real_target).expect("read"), b"keep-me");
        }
    }

    fn verify_non_regular_size_caps_and_atomic_replace(
        read_dir: &Path,
        write_dir: &Path,
        opts: &ConvertOptions,
    ) {
        let sub_in_dir = read_dir.join("subdir");
        std::fs::create_dir_all(&sub_in_dir).expect("create subdir");
        let dir_err = convert_file(
            &sub_in_dir,
            &write_dir.join("dir_out.docx"),
            Some(ConvertFormat::Markdown),
            None,
            opts,
        )
        .expect_err("directory input must fail");
        assert!(matches!(
            dir_err,
            ApiError::Command(CommandError::Io(IoError::InvalidInput(_)))
        ));

        let sub_out_dir = write_dir.join("out_dir");
        std::fs::create_dir_all(&sub_out_dir).expect("create out_dir");
        let dir_out_err = convert_file(
            &read_dir.join("valid.md"),
            &sub_out_dir,
            None,
            Some(ConvertFormat::Docx),
            opts,
        )
        .expect_err("directory output target must fail");
        assert!(matches!(
            dir_out_err,
            ApiError::Command(CommandError::SandboxViolation(_))
        ));

        let unknown_out_err = convert_file(
            &read_dir.join("valid.md"),
            &write_dir.join("out.unknown"),
            None,
            None,
            opts,
        )
        .expect_err("unknown output extension must fail");
        assert!(matches!(unknown_out_err, ApiError::InvalidArgument(_)));

        let big_md = read_dir.join("oversized.md");
        std::fs::write(&big_md, b"# Way too large for tiny budget\n").expect("write oversized.md");
        let tiny_opts = ConvertOptions {
            resource_limits: ResourceLimits {
                max_package_bytes: 8,
                ..ResourceLimits::DEFAULT
            },
            ..opts.clone()
        };
        let size_out = write_dir.join("never_created.docx");
        let size_err = convert_file(&big_md, &size_out, None, None, &tiny_opts)
            .expect_err("oversized file must fail");
        assert!(matches!(
            size_err,
            ApiError::Command(CommandError::Engine(EngineError::ResourceLimitExceeded(_)))
        ));
        assert!(!size_out.exists());

        let valid_md = read_dir.join("valid.md");
        let nested_dir = write_dir.join("nested/auto_created");
        let target_out = nested_dir.join("atomic.docx");
        std::fs::create_dir_all(&nested_dir).expect("create nested dir");
        std::fs::write(&target_out, b"stale-content").expect("seed stale output");

        let rep = convert_file(&valid_md, &target_out, None, None, opts)
            .expect("atomic replacement succeeds");
        let replaced = std::fs::read(&target_out).expect("read replaced");
        assert_eq!(rep.bytes_written, replaced.len());
        let _ = assert_keep_standard_ooxml_bytes(&replaced, PackageKind::Document);

        let brand_new_nested = write_dir.join("fresh_dir/sub/new.docx");
        let fresh_rep = convert_file(&valid_md, &brand_new_nested, None, None, opts)
            .expect("nested parent dir creation succeeds");
        assert_eq!(
            fresh_rep.bytes_written,
            std::fs::read(&brand_new_nested).expect("read fresh").len()
        );

        let corrupt_docx = read_dir.join("corrupt.docx");
        std::fs::write(&corrupt_docx, b"not-a-valid-docx").expect("write corrupt.docx");
        let preserve_out = nested_dir.join("preserve.md");
        std::fs::write(&preserve_out, b"original-md").expect("seed preserve.md");
        let _ = convert_file(
            &corrupt_docx,
            &preserve_out,
            Some(ConvertFormat::Docx),
            Some(ConvertFormat::Markdown),
            opts,
        )
        .expect_err("corrupt input must fail without clobbering output");
        assert_eq!(
            std::fs::read(&preserve_out).expect("read preserve.md"),
            b"original-md"
        );

        let mut names: Vec<String> = std::fs::read_dir(&nested_dir)
            .expect("read nested dir")
            .map(|e| e.expect("entry").file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        assert_eq!(
            names,
            vec!["atomic.docx".to_owned(), "preserve.md".to_owned()]
        );
    }

    #[test]
    fn convert_file_enforces_sandbox_symlinks_size_caps_and_atomic_write() {
        let temp = TempDirGuard::new("sandbox");
        let read_dir = temp.path().join("read");
        let write_dir = temp.path().join("write");
        let outside_dir = temp.path().join("outside");
        std::fs::create_dir_all(&read_dir).expect("create read");
        std::fs::create_dir_all(&write_dir).expect("create write");
        std::fs::create_dir_all(&outside_dir).expect("create outside");

        let opts = ConvertOptions {
            sandbox: PathSandbox::confined(vec![read_dir.clone()], vec![write_dir.clone()]),
            ..ConvertOptions::default()
        };

        verify_sandbox_and_symlink_denials(&read_dir, &write_dir, &outside_dir, &opts);
        verify_non_regular_size_caps_and_atomic_replace(&read_dir, &write_dir, &opts);
    }

    #[test]
    fn api_converts_rtf_txt_html_epub_roundtrip_and_export() {
        for (ext, expected_fmt, expected_str) in [
            ("doc", ConvertFormat::Doc, "doc"),
            ("fodt", ConvertFormat::Fodt, "fodt"),
            ("hwpx", ConvertFormat::Hwpx, "hwpx"),
            ("wpd", ConvertFormat::Wpd, "wpd"),
            (".WP", ConvertFormat::Wpd, "wpd"),
            ("rtf", ConvertFormat::Rtf, "rtf"),
            (".RTF", ConvertFormat::Rtf, "rtf"),
            ("txt", ConvertFormat::PlainText, "txt"),
            (".TXT", ConvertFormat::PlainText, "txt"),
            ("html", ConvertFormat::Html, "html"),
            ("htm", ConvertFormat::Html, "html"),
            ("epub", ConvertFormat::Epub, "epub"),
        ] {
            assert_eq!(ConvertFormat::from_extension(ext), Some(expected_fmt));
            assert_eq!(expected_fmt.as_str(), expected_str);
        }
        assert_eq!(ConvertFormat::Doc.to_format_id(), FormatId::Doc);
        assert_eq!(ConvertFormat::Fodt.to_format_id(), FormatId::Fodt);
        assert_eq!(ConvertFormat::Hwpx.to_format_id(), FormatId::Hwpx);
        assert_eq!(ConvertFormat::Wpd.to_format_id(), FormatId::Wpd);
        assert_eq!(ConvertFormat::Rtf.to_format_id(), FormatId::Rtf);
        assert_eq!(ConvertFormat::PlainText.to_format_id(), FormatId::PlainText);
        assert_eq!(ConvertFormat::Html.to_format_id(), FormatId::Html);
        assert_eq!(ConvertFormat::Epub.to_format_id(), FormatId::Epub);

        let temp = TempDirGuard::new("m20_formats");
        let work_dir = temp.path().join("work");
        std::fs::create_dir_all(&work_dir).expect("create work dir");
        let opts = ConvertOptions {
            sandbox: PathSandbox::confined(vec![work_dir.clone()], vec![work_dir.clone()]),
            ..ConvertOptions::default()
        };

        let mut client = DocxClient::new_blank(ApiConfig {
            sandbox: opts.sandbox.clone(),
            ..ApiConfig::default()
        })
        .expect("blank client");
        client
            .insert_text("Hello M20 Interop World")
            .expect("insert text");
        let src_docx = work_dir.join("source.docx");
        client.save_as(&src_docx).expect("save source.docx");
        let docx_bytes = std::fs::read(&src_docx).expect("read source.docx");

        for (fmt, ext) in [
            (ConvertFormat::Fodt, "fodt"),
            (ConvertFormat::Hwpx, "hwpx"),
            (ConvertFormat::Rtf, "rtf"),
            (ConvertFormat::PlainText, "txt"),
            (ConvertFormat::Html, "html"),
            (ConvertFormat::Epub, "epub"),
        ] {
            let (out_bytes, rep) =
                convert_bytes(ConvertFormat::Docx, &docx_bytes, fmt, &opts).expect("docx -> fmt");
            assert_eq!(rep.output_format, fmt);
            assert!(!out_bytes.is_empty());

            let (rt_docx, rt_rep) =
                convert_bytes(fmt, &out_bytes, ConvertFormat::Docx, &opts).expect("fmt -> docx");
            assert_eq!(rt_rep.input_format, fmt);
            let _ = assert_keep_standard_ooxml_bytes(&rt_docx, PackageKind::Document);

            let disk_out = work_dir.join(format!("via_file.{ext}"));
            let file_rep = convert_file(&src_docx, &disk_out, None, Some(fmt), &opts)
                .expect("convert_file docx -> fmt");
            assert_eq!(file_rep.output_format, fmt);
            assert!(disk_out.exists());

            let roundtrip_out = work_dir.join(format!("from_{ext}.docx"));
            let back_rep = convert_file(&disk_out, &roundtrip_out, None, None, &opts)
                .expect("convert_file fmt -> docx");
            assert_eq!(back_rep.input_format, fmt);

            let exp_out = work_dir.join(format!("exported.{ext}"));
            let exp_rep = client
                .export_file(&exp_out, Some(fmt))
                .expect("DocxClient::export_file");
            assert!(exp_rep.bytes > 0);
            assert!(exp_out.exists());
        }

        assert!(
            convert_bytes(ConvertFormat::Docx, &docx_bytes, ConvertFormat::Doc, &opts).is_err(),
            "import-only DOC must reject export"
        );
        assert!(
            convert_bytes(ConvertFormat::Docx, &docx_bytes, ConvertFormat::Wpd, &opts).is_err(),
            "import-only WPD must reject export"
        );
    }

    #[test]
    fn convert_with_registry_invokes_font_configurator_on_pdf_export() {
        use std::sync::atomic::{AtomicBool, Ordering as AtomicOrdering};

        use rocx_io::FormatRegistry;

        use super::{ConvertRuntime, convert_bytes_with_registry};

        let registry = FormatRegistry::with_builtin_codecs();
        let called = AtomicBool::new(false);
        let configure = |fonts: &mut rocx_fonts::FontRegistry| {
            called.store(true, AtomicOrdering::SeqCst);
            let _ = fonts.register_metric_twin_alias("HookTestSans", "Carlito", None);
        };
        let runtime = ConvertRuntime::new(&registry).with_font_configurator(&configure);
        let opts = ConvertOptions {
            bundled_fonts_only: true,
            ..ConvertOptions::default()
        };

        let (pdf_bytes, report) = convert_bytes_with_registry(
            ConvertFormat::Markdown,
            b"# Hook Test\n\nBody.\n",
            ConvertFormat::Pdf,
            &opts,
            &runtime,
        )
        .expect("convert markdown to pdf via ConvertRuntime");
        assert!(called.load(AtomicOrdering::SeqCst));
        assert!(pdf_bytes.starts_with(b"%PDF-1."));
        assert_eq!(report.output_format, ConvertFormat::Pdf);
        let serialized = serde_json::to_string(&report).expect("serialize ConvertReport");
        assert!(!serialized.contains("Hook Test"));
    }

    #[test]
    fn convert_telemetry_writes_clean_jsonl_when_log_dir_resolved() {
        use rocx_contracts::{FidelityDiagnosticKind, FidelityDiagnostics};

        let dir = std::env::temp_dir().join(format!(
            "rocx-api-telemetry-test-{}",
            std::process::id()
        ));
        let log_dir = dir.join("logs");
        let _ = std::fs::remove_dir_all(&dir);

        let mut diag = FidelityDiagnostics::new();
        diag.record(
            FidelityDiagnosticKind::UnsupportedBorderStyle,
            "border_fallback_solid",
        );
        let record = super::TelemetryLogRecord::new(
            super::TelemetryOperation::Convert,
            "docx",
            "pdf",
            2,
            &diag,
        );
        let written = super::append_telemetry_record(&log_dir, &record).expect("write log");
        let raw = std::fs::read_to_string(&written).expect("read telemetry");
        let parsed: super::TelemetryLogRecord = serde_json::from_str(raw.trim()).expect("parse");
        assert_eq!(parsed.source_format, "docx");
        assert_eq!(parsed.target_format, "pdf");
        assert_eq!(parsed.page_count, 2);
        assert_eq!(parsed.diagnostics.len(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
