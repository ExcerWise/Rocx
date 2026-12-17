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
mod tests;
