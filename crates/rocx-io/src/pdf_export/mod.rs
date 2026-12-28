//! Hardened `krilla 0.8.2` vector and semantic PDF exporter.

pub mod flattened;
pub mod fonts;
pub mod forms;
mod ocr_layer;
pub mod semantic;
pub mod writer;

pub use flattened::{FlattenedPageBitmap, export_flattened_redacted_pdf};

use std::collections::{BTreeMap, BTreeSet};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Arc;

use krilla::configure::{Accessibility, Archival, ConfigurationBuilder, ValidationError};
use krilla::error::KrillaError;
use krilla::image::Image as KrillaImage;
use krilla::tagging::TagTree;
use krilla::{Document, SerializeSettings};
use rocx_contracts::{
    FidelityDiagnosticKind, FidelityDiagnostics, ImportWarning, ImportWarningKind, MarkupFilter,
    MarkupViewMode, PageSize,
};
use rocx_fonts::{
    CachedBorrowedTextMeasurer, DiscoveryMode, FontKey, FontRegistry, ShapedTextMeasurer,
};
use rocx_layout::{DocumentLayout, LayoutOptions, MediaProbeMap, layout_document_full};
use rocx_paint_ir::painter::PaintOptions;
use rocx_paint_ir::{
    PageDisplayList, PagePdfSemantics, PredecodedMediaCache, paint_document_layout_with_diagnostics,
};

use crate::error::IoError;
use crate::limits::{MAX_FONT_OUTLINE_RETRIES, MAX_PDF_PAGES};
use crate::pdf_export::fonts::{CidEmbedContext, PdfFontCache};
use crate::pdf_export::semantic::{
    PageTagSession, ParagraphOriginIndex, build_fallback_ua_outline, build_pdf_metadata,
    build_pdf_outline, emit_page_link_annotations, index_paragraph_origins,
};
use crate::pdf_export::writer::{
    PdfPageWriter, panic_message, validate_page_complexity, validate_page_settings,
};
use crate::registry::{DocumentExporter, ExportArtifact, ExportContext, ExportOptions, FormatId};

/// Compliance profile targeted during PDF export.
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum PdfComplianceProfile {
    /// Standard PDF output without archival or accessibility validator restrictions.
    #[default]
    Standard = 0,
    /// Archival PDF/A-2b profile.
    PdfA2b = 1,
    /// Accessible tagged PDF/UA-1 profile.
    PdfUa1 = 2,
}

/// Options controlling PDF export fidelity, metadata, tagging, outline, and link annotations.
#[derive(Debug, Clone, PartialEq)]
pub struct PdfExportOptions {
    /// Explicit PDF document title override (falls back to `docProps/core.xml` `dc:title`).
    pub title: Option<String>,
    /// Explicit PDF author override (falls back to `docProps/core.xml` `dc:creator`).
    pub author: Option<String>,
    /// Explicit PDF subject override (falls back to `docProps/core.xml` `dc:subject`).
    pub subject: Option<String>,
    /// Explicit PDF keywords override (falls back to `docProps/core.xml` `cp:keywords`).
    pub keywords: Option<String>,
    /// Explicit BCP-47 / RFC 3066 document language tag (falls back to package metadata).
    pub language: Option<String>,
    /// Embeds CID-keyed subsetted OpenType fonts with `ToUnicode` CMap when `true`.
    pub embed_subset_fonts: bool,
    /// Emits hierarchical PDF document outline (`/Outlines`) from `DocumentLayout::toc_entries`.
    pub include_outline: bool,
    /// Emits PDF structure tree tags (`/StructTreeRoot`) from [`PagePdfSemantics`].
    pub include_tags: bool,
    /// Emits external URI and internal `#bookmark` PDF link annotations.
    pub include_links: bool,
    /// Bounded outline-fallback retries when `krilla` rejects an unsubsettable font (`KrillaError::Font`).
    pub max_font_outline_retries: usize,
    /// Markup view mode used when laying out documents without a precomputed `ctx.layout`.
    pub markup_mode: MarkupViewMode,
    /// Reviewer and category visibility filter used when laying out documents without a precomputed `ctx.layout`.
    pub markup_filter: MarkupFilter,
    /// Paints semi-transparent comment highlight rectangles behind commented spans when `true`.
    pub show_comment_highlights: bool,
    /// Scales pages to paint right-margin comment balloons in `AllMarkup` mode when comments exist (`true` by default).
    pub show_comment_balloons: bool,
    /// Emits ISO 32000-1 §7.5.6 incremental `/AcroForm` and `/Widget` annotations for document
    /// form content controls (`PlainText`, `RichText`, `Checkbox`, `Dropdown`, `ComboBox`, `Date`)
    /// when `true` and form fields exist (zero byte change on non-form PDFs).
    pub interactive_forms: bool,
    /// Optional sandbox-verified pre-probed media dimensions used when laying out documents without `ctx.layout`.
    pub preprobed_media: Option<Arc<MediaProbeMap>>,
    /// When `true`, layout skips raw image/SVG probing and relies strictly on `preprobed_media`.
    pub strict_sandbox_media: bool,
    /// Optional sandbox-verified pre-decoded media cache forwarded to painting.
    pub predecoded_media: Option<Arc<PredecodedMediaCache>>,
    /// When `true`, painting skips raw image/SVG decoding and relies strictly on `predecoded_media`.
    pub strict_predecoded_media: bool,
    /// PDF compliance profile targeted by extension or archival exporters.
    pub compliance_profile: PdfComplianceProfile,
    /// Optional fallback paper size when sections omit `w:pgSz` (`None` uses Letter).
    pub default_paper_size: Option<PageSize>,
}

impl Default for PdfExportOptions {
    fn default() -> Self {
        Self {
            title: None,
            author: None,
            subject: None,
            keywords: None,
            language: None,
            embed_subset_fonts: true,
            include_outline: true,
            include_tags: true,
            include_links: true,
            max_font_outline_retries: MAX_FONT_OUTLINE_RETRIES,
            markup_mode: MarkupViewMode::NoMarkup,
            markup_filter: MarkupFilter::default(),
            show_comment_highlights: false,
            show_comment_balloons: true,
            interactive_forms: true,
            preprobed_media: None,
            strict_sandbox_media: false,
            predecoded_media: None,
            strict_predecoded_media: false,
            compliance_profile: PdfComplianceProfile::Standard,
            default_paper_size: None,
        }
    }
}

/// Built-in PDF document exporter backed by `krilla`.
#[derive(Debug, Clone, Copy, Default)]
pub struct PdfExporter;

impl DocumentExporter for PdfExporter {
    fn format(&self) -> FormatId {
        FormatId::Pdf
    }

    fn is_lossy(&self) -> bool {
        true
    }

    fn export(
        &self,
        ctx: &ExportContext<'_>,
        opts: &ExportOptions,
    ) -> Result<ExportArtifact, IoError> {
        let (bytes, warnings, diagnostics) = export_document_to_pdf_with_diagnostics(ctx, opts)?;
        Ok(ExportArtifact {
            bytes,
            format: FormatId::Pdf,
            warnings,
            diagnostics,
            sidecar_media: Vec::new(),
        })
    }
}

/// Renders raw [`PageDisplayList`] slices into PDF bytes using outlined glyphs.
///
/// Preserves exact byte compatibility for callers without semantic sidecars (`rocx-print`).
pub fn export_display_lists_to_pdf(
    pages: &[PageDisplayList],
    fonts: &FontRegistry,
) -> Result<Vec<u8>, IoError> {
    if pages.is_empty() {
        return Err(IoError::PdfExport(
            "cannot render PDF from zero pages".to_owned(),
        ));
    }

    match catch_unwind(AssertUnwindSafe(|| render_raw_pages_inner(pages, fonts))) {
        Ok(result) => result,
        Err(payload) => Err(IoError::PdfExport(format!(
            "PDF serialization panicked: {}",
            panic_message(payload.as_ref())
        ))),
    }
}

fn render_raw_pages_inner(
    pages: &[PageDisplayList],
    fonts: &FontRegistry,
) -> Result<Vec<u8>, IoError> {
    let mut doc = Document::new();
    let mut image_cache: BTreeMap<u64, KrillaImage> = BTreeMap::new();

    for page in pages {
        let (width_f32, height_f32, settings) = validate_page_settings(page)?;
        let mut pdf_page = doc.start_page_with(settings);
        {
            let mut surface = pdf_page.surface();
            {
                let mut writer = PdfPageWriter::new(
                    &mut surface,
                    fonts,
                    page,
                    (width_f32, height_f32),
                    &mut image_cache,
                    None,
                    None,
                );
                writer.replay_page(&page.commands, None)?;
            }
            surface.finish();
        }
        pdf_page.finish();
    }

    doc.finish()
        .map_err(|err| IoError::PdfExport(err.to_string()))
}

/// Exports the canonical package (and optional precomputed layout/fonts) into a hardened PDF.
pub fn export_document_to_pdf(
    ctx: &ExportContext<'_>,
    opts: &ExportOptions,
) -> Result<(Vec<u8>, Vec<ImportWarning>), IoError> {
    let (bytes, warnings, _) = export_document_to_pdf_with_diagnostics(ctx, opts)?;
    Ok((bytes, warnings))
}

/// Exports the canonical package into a hardened PDF and collects PII-free [`FidelityDiagnostics`].
pub fn export_document_to_pdf_with_diagnostics(
    ctx: &ExportContext<'_>,
    opts: &ExportOptions,
) -> Result<(Vec<u8>, Vec<ImportWarning>, FidelityDiagnostics), IoError> {
    opts.cancel.check()?;

    let owned_fonts = if ctx.fonts.is_none() {
        Some(Arc::new(FontRegistry::new(DiscoveryMode::BundledOnly)))
    } else {
        None
    };
    let fonts: &FontRegistry = match (ctx.fonts, owned_fonts.as_deref()) {
        (Some(provided), _) => provided,
        (None, Some(created)) => created,
        (None, None) => {
            return Err(IoError::PdfExport(
                "missing font registry for PDF export".to_owned(),
            ));
        }
    };

    let owned_layout = match ctx.layout {
        Some(_) => None,
        None => Some(compute_export_layout(
            ctx.package,
            fonts,
            owned_fonts.as_ref(),
            &opts.pdf,
        )?),
    };
    let layout: &DocumentLayout = match (ctx.layout, owned_layout.as_ref()) {
        (Some(provided), _) => provided,
        (None, Some(computed)) => computed,
        (None, None) => {
            return Err(IoError::PdfExport(
                "missing document layout for PDF export".to_owned(),
            ));
        }
    };

    opts.cancel.check()?;
    let paint_opts = PaintOptions {
        markup_mode: layout.markup_mode,
        show_comment_highlights: opts.pdf.show_comment_highlights,
        show_comment_balloons: opts.pdf.show_comment_balloons
            && layout.markup_mode == MarkupViewMode::AllMarkup,
        dark_canvas: false,
        predecoded_media: opts.pdf.predecoded_media.clone(),
        strict_predecoded_media: opts.pdf.strict_predecoded_media,
        ..PaintOptions::default()
    };
    let (pages, semantics, mut diagnostics) =
        paint_document_layout_with_diagnostics(layout, ctx.package, fonts, &paint_opts)?;

    if pages.is_empty() {
        return Err(IoError::PdfExport(
            "cannot export PDF from zero pages".to_owned(),
        ));
    }
    if pages.len() > MAX_PDF_PAGES {
        return Err(IoError::LimitExceeded(format!(
            "PDF page count {} exceeds {MAX_PDF_PAGES}",
            pages.len()
        )));
    }
    for page in &pages {
        validate_page_complexity(page)?;
    }

    let origins = index_paragraph_origins(layout);
    let max_retries = opts
        .pdf
        .max_font_outline_retries
        .min(MAX_FONT_OUTLINE_RETRIES);
    let mut outlined_fonts: BTreeSet<FontKey> = BTreeSet::new();
    let mut warnings: Vec<ImportWarning> = Vec::new();
    let mut retry_diagnostics = FidelityDiagnostics::new();
    let mut font_cache = PdfFontCache::default();

    let input = SemanticRenderInput {
        ctx,
        layout,
        fonts,
        pages: &pages,
        semantics: &semantics,
        origins: &origins,
        opts,
    };

    for attempt in 0..=max_retries {
        opts.cancel.check()?;
        let mut attempt_diagnostics = FidelityDiagnostics::new();
        let render_res = catch_unwind(AssertUnwindSafe(|| {
            render_semantic_attempt(
                &input,
                &mut font_cache,
                &outlined_fonts,
                &mut attempt_diagnostics,
            )
        }));

        let inner = match render_res {
            Ok(res) => res?,
            Err(payload) => {
                return Err(IoError::PdfExport(format!(
                    "PDF export panicked: {}",
                    panic_message(payload.as_ref())
                )));
            }
        };

        match inner {
            Ok(bytes) => {
                let is_compliance = opts.pdf.compliance_profile != PdfComplianceProfile::Standard;
                let final_bytes = if is_compliance {
                    if opts.pdf.interactive_forms && forms::has_form_widgets(layout) {
                        warnings.push(ImportWarning {
                            kind: ImportWarningKind::Loss,
                            part: None,
                            message:
                                "interactive PDF form widgets were flattened for compliance export"
                                    .to_owned(),
                        });
                    }
                    bytes
                } else if opts.pdf.interactive_forms {
                    forms::append_acroform_incremental(&bytes, layout)?
                } else {
                    bytes
                };
                diagnostics.merge(&retry_diagnostics);
                diagnostics.merge(&attempt_diagnostics);
                return Ok((final_bytes, warnings, diagnostics));
            }
            Err(KrillaError::Font(bad_font, msg)) if attempt < max_retries => {
                let Some(bad_key) = font_cache.resolve_key_for_krilla_font(&bad_font) else {
                    return Err(IoError::PdfExport(format!("failed to embed font: {msg}")));
                };
                if !outlined_fonts.insert(bad_key) {
                    return Err(IoError::PdfExport(format!(
                        "repeated outline fallback failure for font {}: {msg}",
                        bad_key.0
                    )));
                }
                retry_diagnostics.record(
                    FidelityDiagnosticKind::FontOutlineFallbackUnsubsettable,
                    "krilla_font_retry",
                );
                warnings.push(ImportWarning {
                    kind: ImportWarningKind::Loss,
                    part: None,
                    message: format!(
                        "font {} could not be subset-embedded and fell back to outlines: {msg}",
                        bad_key.0
                    ),
                });
            }
            Err(KrillaError::Validation(errors)) => {
                return Err(IoError::PdfExport(format_validation_errors(&errors)));
            }
            Err(err) => return Err(IoError::PdfExport(format!("krilla PDF error: {err:?}"))),
        }
    }

    Err(IoError::PdfExport(
        "exhausted PDF font outline fallback retries".to_owned(),
    ))
}

fn format_validation_errors(errors: &[(ValidationError, krilla::configure::Validators)]) -> String {
    let mut parts = Vec::with_capacity(errors.len());
    for (err, _) in errors {
        let label = match err {
            ValidationError::NoDocumentTitle => "missing document title".to_owned(),
            ValidationError::NoDocumentLanguage => "missing document language".to_owned(),
            ValidationError::MissingAltText(_) => "figure or formula missing alt text".to_owned(),
            ValidationError::MissingAnnotationAltText(_) => {
                "link annotation missing alt text".to_owned()
            }
            ValidationError::MissingDocumentOutline => "missing document outline".to_owned(),
            ValidationError::MissingHeadingTitle => "heading missing title".to_owned(),
            ValidationError::MissingTagging => "document tagging is required".to_owned(),
            ValidationError::MissingDocumentDate => "missing document date".to_owned(),
            ValidationError::RestrictedLicense(_) => "font license restricts embedding".to_owned(),
            other => format!("{other:?}"),
        };
        if !parts.contains(&label) {
            parts.push(label);
        }
    }
    format!("PDF compliance validation failed: {}", parts.join("; "))
}

fn build_serialize_settings(pdf_opts: &PdfExportOptions) -> Result<SerializeSettings, IoError> {
    match pdf_opts.compliance_profile {
        PdfComplianceProfile::Standard => Ok(SerializeSettings {
            compress_content_streams: true,
            enable_tagging: pdf_opts.include_tags,
            ..SerializeSettings::default()
        }),
        PdfComplianceProfile::PdfA2b => {
            let configuration = ConfigurationBuilder::new()
                .with_archival_validator(Archival::A2_B)
                .finish()
                .map_err(|err| IoError::PdfExport(format!("invalid PDF/A-2b config: {err:?}")))?;
            Ok(SerializeSettings {
                compress_content_streams: true,
                no_device_cs: true,
                xmp_metadata: true,
                enable_tagging: pdf_opts.include_tags,
                configuration,
                ..SerializeSettings::default()
            })
        }
        PdfComplianceProfile::PdfUa1 => {
            let configuration = ConfigurationBuilder::new()
                .with_accessibility_validator(Accessibility::UA1)
                .finish()
                .map_err(|err| IoError::PdfExport(format!("invalid PDF/UA-1 config: {err:?}")))?;
            Ok(SerializeSettings {
                compress_content_streams: true,
                xmp_metadata: true,
                enable_tagging: true,
                configuration,
                ..SerializeSettings::default()
            })
        }
    }
}

fn compute_export_layout(
    pkg: &rocx_store::OoxmlPackage,
    fonts: &FontRegistry,
    owned_fonts: Option<&Arc<FontRegistry>>,
    pdf_opts: &PdfExportOptions,
) -> Result<DocumentLayout, IoError> {
    let layout_opts = LayoutOptions {
        markup_mode: pdf_opts.markup_mode,
        markup_filter: pdf_opts.markup_filter.clone(),
        preprobed_media: pdf_opts.preprobed_media.as_deref(),
        strict_sandbox_media: pdf_opts.strict_sandbox_media,
        default_section_size: pdf_opts.default_paper_size,
        ..LayoutOptions::default()
    };
    if let Some(arc) = owned_fonts {
        let measurer = ShapedTextMeasurer::new(Arc::clone(arc));
        layout_document_full(pkg, &measurer, None, &layout_opts)
    } else {
        let measurer = CachedBorrowedTextMeasurer::new(fonts);
        layout_document_full(pkg, &measurer, None, &layout_opts)
    }
    .map_err(|err| IoError::PdfExport(err.to_string()))
}

struct SemanticRenderInput<'a> {
    ctx: &'a ExportContext<'a>,
    layout: &'a DocumentLayout,
    fonts: &'a FontRegistry,
    pages: &'a [PageDisplayList],
    semantics: &'a [PagePdfSemantics],
    origins: &'a ParagraphOriginIndex,
    opts: &'a ExportOptions,
}

fn render_semantic_attempt(
    input: &SemanticRenderInput<'_>,
    font_cache: &mut PdfFontCache,
    outlined_fonts: &BTreeSet<FontKey>,
    attempt_diagnostics: &mut FidelityDiagnostics,
) -> Result<Result<Vec<u8>, KrillaError>, IoError> {
    let settings = build_serialize_settings(&input.opts.pdf)?;
    let is_compliance = input.opts.pdf.compliance_profile != PdfComplianceProfile::Standard;
    let is_ua1 = input.opts.pdf.compliance_profile == PdfComplianceProfile::PdfUa1;
    let enable_tagging = input.opts.pdf.include_tags || is_ua1;
    let embed_subset_fonts = input.opts.pdf.embed_subset_fonts || is_compliance;

    let mut doc = Document::new_with(settings);
    let resolved_meta = build_pdf_metadata(input.ctx.package, &input.opts.pdf, &input.opts.limits)?;
    doc.set_metadata(resolved_meta.metadata);

    if input.opts.pdf.include_outline || is_ua1 {
        let outline = build_pdf_outline(input.layout, input.origins)
            .or_else(|| is_ua1.then(|| build_fallback_ua_outline(resolved_meta.title.as_deref())));
        if let Some(outline) = outline {
            doc.set_outline(outline);
        }
    }

    let mut image_cache: BTreeMap<u64, KrillaImage> = BTreeMap::new();
    let mut tag_tree = TagTree::new().with_lang(resolved_meta.language);
    let ocr_by_page = ocr_layer::collect_ocr_layer_text_by_page(
        input.ctx.package,
        input.origins,
        input.layout,
        input.semantics,
    );

    for (page_idx, (page, page_sem)) in input.pages.iter().zip(input.semantics.iter()).enumerate() {
        input.opts.cancel.check()?;
        let (width_f32, height_f32, page_settings) = validate_page_settings(page)?;
        let mut pdf_page = doc.start_page_with(page_settings);

        let link_slots = if input.opts.pdf.include_links {
            emit_page_link_annotations(
                &mut pdf_page,
                &page_sem.links,
                input.layout,
                input.origins,
                enable_tagging,
                is_ua1,
            )
        } else {
            Vec::new()
        };

        let mut tag_session = enable_tagging.then(|| {
            PageTagSession::new_with_outlined_fonts(page_sem, link_slots, outlined_fonts)
                .with_require_heading_title(is_ua1)
        });

        let mut ocr_tag_groups = Vec::new();
        {
            let mut surface = pdf_page.surface();
            {
                let cid_ctx = CidEmbedContext {
                    font_cache,
                    outlined_fonts,
                    embed_subset_fonts,
                };
                let mut writer = PdfPageWriter::new(
                    &mut surface,
                    input.fonts,
                    page,
                    (width_f32, height_f32),
                    &mut image_cache,
                    Some(cid_ctx),
                    Some(page_sem),
                )
                .with_compliance_profile(input.opts.pdf.compliance_profile);
                writer.replay_page(&page.commands, tag_session.as_mut())?;
                attempt_diagnostics.merge(&writer.take_diagnostics());
            }
            if let Some(ocr_paras) = ocr_by_page.get(&page_idx) {
                let page_has_visible_text = !page_sem.run_texts.is_empty();
                ocr_tag_groups = ocr_layer::emit_ocr_layer_on_page(
                    &mut surface,
                    input.fonts,
                    font_cache,
                    outlined_fonts,
                    embed_subset_fonts,
                    enable_tagging,
                    ocr_paras,
                    page_has_visible_text,
                    &input.opts.cancel,
                )?;
            }
            surface.finish();
        }
        pdf_page.finish();

        if let Some(session) = tag_session {
            session.finish_into_with_ocr(&mut tag_tree, ocr_tag_groups);
        }
    }

    if enable_tagging {
        semantic::join_fragments(&mut tag_tree.children);
        doc.set_tag_tree(tag_tree);
    }

    Ok(doc.finish())
}

#[cfg(test)]
mod tests;
