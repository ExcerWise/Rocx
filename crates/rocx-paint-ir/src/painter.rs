//! Full `DocumentLayout` to `PageDisplayList` painter preserving authentic Word Z-order.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use rocx_contracts::{
    AuthorColorIndex, DocumentViewMode, EmphasisMark, FidelityDiagnosticKind, FidelityDiagnostics,
    FontVariationCoord, GridConfig, MarkupViewMode, NodeId, PartId, RedactionStyle,
    RevisionDecoration, RevisionKind, ShapeStrokeDash,
};
use rocx_fonts::{
    FontFallbackSpec, FontRegistry, ShapingOptions, VerticalLayoutMode, VerticalRunOrientation,
    segment_paragraph_runs, shape_run,
};
use rocx_layout::{
    AnchorPlacement, AttachmentCardKind, BlockBox, BorderBox, BorderEdgeKind, CompatibilityProfile,
    CropRectFraction, DiagramShapeBox, DocumentLayout, DrawingBox, FormattingMarkBox,
    FormattingMarkKind, InlineAttachmentCard, LineBox, ListMarkerImage, MAX_INK_POINTS,
    MAX_INK_STROKES, MathLayoutBox, PageBackground, PageLayout,
    ParagraphBox, PositionedProofSpan, PositionedRun, PositionedRunKind, RgbColor, RubyLayoutBox,
    SdtControlBox,
    SelectionRect, ShadingBox, ShadingKind, ShadingPatternSpec, ShapeFill, StyleCascade,
    SubDocumentBox, TabLeaderBox, TableBox, ThemeCatalog, UnderlineStyle, VmlBackgroundFill,
    WatermarkBox, build_language_short_badges, normalize_bcp47_tag,
    resolve_document_main_language,
};
use rocx_proof::ProofSeverity;
use rocx_store::{
    OoxmlElement, OoxmlPackage, TargetMode, ops::find_element_in_part, part_name_key,
};

pub use crate::PaintError;
use crate::effects::{RunEffectPaintInput, paint_styled_glyph_run};
use crate::images::{
    apply_image_effects, decode_raster_image, drawing_placement_transform, hash_image_effects,
    parse_svg_tree, translate_svg_tree_to_commands,
};
use crate::semantics::SemanticCollector;
pub use crate::semantics::{
    GlyphRunSemantics, PagePdfSemantics, PdfBlockRole, PdfLinkTarget, PdfSemanticNode,
};
use crate::wordart::{
    WarpedGlyphsInput, WordArtWarpContext, paint_warped_run, paint_warped_run_glyphs,
};
use crate::{
    BrushFillPath, BrushStrokePath, BrushStrokeStyle, ClipPathCommand, DisplayCommand,
    PageDisplayList, PaintBrush, PaintFillRule, PositionedGlyph, PredecodedMediaCache,
    PredecodedMediaEntry, RasterImageData, Rgba8, StrokeCap, StrokeDash, StrokeJoin,
    VariableGlyphRun, pack_synthesis_flags,
};

const MAX_BLOCK_DEPTH: usize = 32;
const MAX_PAINT_MEDIA_CACHE_ENTRIES: usize = 512;
const MAX_TAB_LEADER_GLYPHS: usize = 8_192;
const MAX_WAVE_HALF_PERIODS: f64 = 16_384.0;
const WAVE_HALF_PERIOD_PT: f64 = 2.0;
const WAVE_AMPLITUDE_PT: f64 = 1.0;
const SELECTION_HIGHLIGHT_RGBA: Rgba8 = Rgba8::rgba(51, 144, 255, 84);
const SPELL_ERROR_RGBA: Rgba8 = Rgba8::rgb(209, 52, 56);
const GRAMMAR_WARNING_RGBA: Rgba8 = Rgba8::rgb(43, 87, 154);
const STYLE_SUGGESTION_RGBA: Rgba8 = Rgba8::rgb(138, 136, 134);
const CHANGE_BAR_WIDTH_PT: f64 = 2.0;
const CHANGE_BAR_OFFSET_PT: f64 = 10.0;
const FORMAT_CHANGE_TINT_ALPHA: u8 = 28;
const COMMENT_HIGHLIGHT_ALPHA: u8 = 44;
const ACTIVE_COMMENT_HIGHLIGHT_ALPHA: u8 = 96;
const FORMATTING_MARK_RGBA: Rgba8 = Rgba8::rgba(72, 128, 200, 180);
const MAX_BREAK_DASH_SEGMENTS: usize = 512;
const MAX_VISUAL_AID_LINES_PER_AXIS: usize = 512;
const MAX_BREAK_LABELS_PER_PAGE: usize = 64;
const REDACTION_WHITE_BORDER_RGBA: Rgba8 = Rgba8::rgb(64, 64, 64);
const REDACTION_BORDER_WIDTH_PT: f64 = 0.75;
const REDACTION_PREVIEW_BLACK_FILL_RGBA: Rgba8 = Rgba8::rgba(0, 0, 0, 88);
const REDACTION_PREVIEW_WHITE_FILL_RGBA: Rgba8 = Rgba8::rgba(255, 255, 255, 144);
const REDACTION_PREVIEW_HATCH_RGBA: Rgba8 = Rgba8::rgba(185, 28, 28, 176);
const REDACTION_PREVIEW_BORDER_RGBA: Rgba8 = Rgba8::rgba(185, 28, 28, 210);
const REDACTION_HATCH_STEP_PT: f64 = 6.0;
const MAX_REDACTION_HATCH_LINES: usize = 512;

/// Charcoal sheet backdrop (`#1E1E1E`) used when `PaintOptions::dark_canvas` is enabled on white paper.
pub const DARK_CANVAS_PAPER_RGBA: Rgba8 = Rgba8::rgb(0x1E, 0x1E, 0x1E);

/// Deterministic accessible 8-color reviewer markup palette with high contrast on white paper.
pub const AUTHOR_MARKUP_PALETTE: [Rgba8; 8] = [
    Rgba8::rgb(181, 18, 27),  // Crimson Red
    Rgba8::rgb(18, 84, 168),  // Royal Blue
    Rgba8::rgb(16, 124, 16),  // Forest Green
    Rgba8::rgb(116, 39, 116), // Deep Purple
    Rgba8::rgb(179, 71, 0),   // Burnt Orange
    Rgba8::rgb(0, 118, 128),  // Deep Teal
    Rgba8::rgb(164, 38, 110), // Plum Magenta
    Rgba8::rgb(122, 72, 24),  // Saddle Brown
];

/// Deterministic accessible 12-hue Style Spotlight palette with high contrast on white paper.
pub const STYLE_SPOTLIGHT_PALETTE: [Rgba8; 12] = [
    Rgba8::rgb(29, 78, 216),  // Royal Blue
    Rgba8::rgb(185, 28, 28),  // Crimson
    Rgba8::rgb(4, 120, 87),   // Emerald
    Rgba8::rgb(180, 83, 9),   // Amber
    Rgba8::rgb(109, 40, 217), // Violet
    Rgba8::rgb(15, 118, 110), // Teal
    Rgba8::rgb(190, 24, 93),  // Rose
    Rgba8::rgb(67, 56, 202),  // Indigo
    Rgba8::rgb(77, 124, 15),  // Olive
    Rgba8::rgb(14, 116, 144), // Cyan
    Rgba8::rgb(194, 65, 12),  // Coral
    Rgba8::rgb(134, 25, 143), // Plum
];

/// Returns a deterministic Style Spotlight color for `style_id` using FNV-1a hashing.
#[must_use]
pub fn style_spotlight_color(style_id: &str) -> Rgba8 {
    const FNV_OFFSET: u64 = 0xcbf2_9ce4_8422_2325;
    const FNV_PRIME: u64 = 0x0100_0000_01b3;
    let mut hash = FNV_OFFSET;
    for &b in style_id.as_bytes() {
        hash ^= u64::from(b);
        hash = hash.wrapping_mul(FNV_PRIME);
    }
    STYLE_SPOTLIGHT_PALETTE[(hash as usize) % STYLE_SPOTLIGHT_PALETTE.len()]
}

/// Deterministic accessible 12-hue Language Tag palette for non-main document languages.
pub const LANGUAGE_TAG_PALETTE: [Rgba8; 12] = [
    Rgba8::rgb(13, 148, 136),  // Teal
    Rgba8::rgb(217, 119, 6),   // Amber
    Rgba8::rgb(147, 51, 234),  // Purple
    Rgba8::rgb(225, 29, 72),   // Rose
    Rgba8::rgb(5, 150, 105),   // Emerald
    Rgba8::rgb(37, 99, 235),   // Cobalt
    Rgba8::rgb(234, 88, 12),   // Orange
    Rgba8::rgb(192, 38, 211),  // Fuchsia
    Rgba8::rgb(101, 163, 13),  // Lime
    Rgba8::rgb(2, 132, 199),   // Sky
    Rgba8::rgb(185, 28, 28),   // Crimson
    Rgba8::rgb(79, 70, 229),   // Indigo
];

/// Returns the deterministic Language Tag color at `index` (wrapped modulo 12).
#[must_use]
pub const fn language_tag_color(index: usize) -> Rgba8 {
    LANGUAGE_TAG_PALETTE[index % LANGUAGE_TAG_PALETTE.len()]
}

/// Assigns a distinct palette color to each unique non-main BCP-47 tag in sorted order.
#[must_use]
pub fn language_tag_color_map(non_main_langs: &[String]) -> BTreeMap<String, Rgba8> {
    let mut unique = BTreeSet::new();
    for raw in non_main_langs {
        unique.insert(normalize_bcp47_tag(raw));
    }
    unique
        .into_iter()
        .enumerate()
        .map(|(idx, tag)| (tag, language_tag_color(idx)))
        .collect()
}

/// Returns the deterministic reviewer markup color for `idx` (wrapped modulo 8).
#[must_use]
pub const fn author_markup_color(idx: AuthorColorIndex) -> Rgba8 {
    AUTHOR_MARKUP_PALETTE[idx.index() as usize]
}

/// Returns the semi-transparent comment highlight fill color for `idx`.
///
/// Uses stronger opacity when `selected` is `true` for the active comment thread.
#[must_use]
pub const fn comment_highlight_fill(idx: AuthorColorIndex, selected: bool) -> Rgba8 {
    let base = author_markup_color(idx);
    let alpha = if selected {
        ACTIVE_COMMENT_HIGHLIGHT_ALPHA
    } else {
        COMMENT_HIGHLIGHT_ALPHA
    };
    Rgba8::rgba(base.r, base.g, base.b, alpha)
}

/// Options controlling optional overlays, markup visuals, and page paper background when painting layout output.
#[derive(Debug, Clone, PartialEq)]
pub struct PaintOptions {
    /// Emits `DisplayCommand::SpellSquiggle` overlays when `true`.
    pub include_proofing_squiggles: bool,
    /// Selection rectangles rendered above text and behind proofing squiggles.
    pub include_selection_highlights: Vec<SelectionRect>,
    /// Paper background color painted behind each page.
    pub paper_color: Rgba8,
    /// Markup view mode controlling revision decorations, margin change bars, and comment overlays.
    pub markup_mode: MarkupViewMode,
    /// Paints semi-transparent `comment_highlight_fill` rectangles behind text runs when `true`.
    ///
    /// Suppressed automatically in [`MarkupViewMode::NoMarkup`] and [`MarkupViewMode::Original`].
    pub show_comment_highlights: bool,
    /// Scales pages to make room for right-margin comment balloons with dashed connectors when `true`.
    ///
    /// Defaults to `false` for interactive canvas rendering (where a desktop side pane is used)
    /// and is enabled during `AllMarkup` PDF/print export when comments exist on the page.
    pub show_comment_balloons: bool,
    /// Optional active comment identifier (`w:id`) highlighted with stronger opacity.
    pub active_comment_id: Option<String>,
    /// Emits non-printing formatting mark vector glyphs when `true`.
    pub show_formatting_marks: bool,
    /// Renders a display-only dark charcoal document canvas (`#1E1E1E` sheet + adapted ink/borders)
    /// without mutating document XML, Print Preview, native printing, or PDF export.
    pub dark_canvas: bool,
    /// Non-printing canvas visual aids (gridlines, baseline grid, text/table boundaries, break labels).
    pub visual_aids: VisualAidPaintConfig,
    /// Emits canvas-only interactive form chrome (placeholder muting, focus/design borders,
    /// dropdown/date chevrons, validation error outlines) without affecting Print/PDF streams.
    pub show_form_chrome: bool,
    /// Renders bounding frames around every form content control when Form Design Mode is active.
    pub form_design_mode: bool,
    /// Optional focused `<w:sdt>` [`NodeId`] highlighted with an active focus outline.
    pub focused_sdt_id: Option<NodeId>,
    /// Topmost per-page redaction rectangles `(page_index, rect_pt, style)` painted at the end of each page.
    pub redaction_rects: Vec<(usize, kurbo::Rect, RedactionStyle)>,
    /// When `true`, paints redaction marks as semi-transparent hatched preview overlays instead of opaque bars.
    pub redaction_preview_mode: bool,
    /// Optional pre-decoded raster and pre-translated SVG media produced by an isolated sandbox worker.
    pub predecoded_media: Option<Arc<PredecodedMediaCache>>,
    /// When `true`, refuses to invoke raster or SVG decoders on unverified raw package bytes.
    pub strict_predecoded_media: bool,
}

/// Configuration for non-printing canvas visual aids painted behind or alongside page content.
///
/// All flags default to `false` so [`PaintOptions::default`], Print Preview, PDF export,
/// native printing, and template thumbnails emit zero visual aids.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct VisualAidPaintConfig {
    /// Paints a crisp hairline layout grid across `content_rect` at `grid_spacing_pt`.
    pub show_gridlines: bool,
    /// Layout grid spacing in typographic points (`4.0..=144.0`).
    pub grid_spacing_pt: f32,
    /// Paints horizontal typographic baseline register lines across the body area at `baseline_step_pt`.
    pub show_baseline_grid: bool,
    /// Baseline grid vertical step in typographic points (`4.0..=144.0`).
    pub baseline_step_pt: f32,
    /// Paints subtle corner margin crop ticks and dashed column/header/footer boundary rules.
    pub show_text_boundaries: bool,
    /// Paints dotted gridlines on borderless `<w:tbl>` cells.
    pub show_table_boundaries: bool,
    /// Paints compact page/section break labels at break transitions.
    pub show_break_labels: bool,
    /// Paints non-printing Style Spotlight margin bars, index tags, and direct-formatting badges.
    pub show_style_spotlight: bool,
    /// Paints non-printing Language Tags (border badges + subtle colored text backgrounds).
    pub show_language_tags: bool,
}

impl VisualAidPaintConfig {
    const fn any_behind_text_enabled(self) -> bool {
        self.show_gridlines
            || self.show_baseline_grid
            || self.show_text_boundaries
            || self.show_table_boundaries
    }
}

impl Default for VisualAidPaintConfig {
    fn default() -> Self {
        Self {
            show_gridlines: false,
            grid_spacing_pt: GridConfig::DEFAULT_GRID_SPACING_PT,
            show_baseline_grid: false,
            baseline_step_pt: GridConfig::DEFAULT_BASELINE_STEP_PT,
            show_text_boundaries: false,
            show_table_boundaries: false,
            show_break_labels: false,
            show_style_spotlight: false,
            show_language_tags: false,
        }
    }
}

impl Default for PaintOptions {
    fn default() -> Self {
        Self {
            include_proofing_squiggles: false,
            include_selection_highlights: Vec::new(),
            paper_color: Rgba8::WHITE,
            markup_mode: MarkupViewMode::NoMarkup,
            show_comment_highlights: false,
            show_comment_balloons: false,
            active_comment_id: None,
            show_formatting_marks: false,
            dark_canvas: false,
            visual_aids: VisualAidPaintConfig::default(),
            show_form_chrome: false,
            form_design_mode: false,
            focused_sdt_id: None,
            redaction_rects: Vec::new(),
            redaction_preview_mode: false,
            predecoded_media: None,
            strict_predecoded_media: false,
        }
    }
}

#[derive(Clone)]
enum CachedMedia {
    Raster(Arc<RasterImageData>),
    Svg(Arc<usvg::Tree>),
    PretranslatedSvg {
        width_px: f64,
        height_px: f64,
        commands: Arc<[DisplayCommand]>,
    },
}

#[derive(Debug, Clone, Default)]
struct LanguageTagPaintState {
    main_language: String,
    colors: BTreeMap<String, Rgba8>,
    badges: BTreeMap<String, String>,
}

struct PaintCtx<'a> {
    pkg: &'a OoxmlPackage,
    fonts: &'a FontRegistry,
    options: &'a PaintOptions,
    view_mode: DocumentViewMode,
    page_background: Option<&'a PageBackground>,
    media_cache: BTreeMap<(String, String), CachedMedia>,
    filtered_raster_cache: BTreeMap<(String, String, u64), Arc<RasterImageData>>,
    semantics: Option<SemanticCollector<'a>>,
    diagnostics: Option<FidelityDiagnostics>,
    style_spotlight_indices: BTreeMap<String, usize>,
    language_tag: LanguageTagPaintState,
    line_number_color: Rgba8,
    active_text_warp: Option<WordArtWarpContext>,
}

impl PaintCtx<'_> {
    fn record_diag(&mut self, kind: FidelityDiagnosticKind, code: &'static str) {
        if let Some(diag) = self.diagnostics.as_mut() {
            diag.record(kind, code);
        }
    }
}

fn resolve_line_number_color(
    layout: &DocumentLayout,
    pkg: &OoxmlPackage,
    dark_canvas: bool,
) -> Rgba8 {
    let default_color = Rgba8::rgb(0x66, 0x66, 0x66);
    if !layout.pages.iter().any(|p| !p.line_numbers.is_empty()) {
        return default_color;
    }
    let compat = CompatibilityProfile::from_package(pkg);
    let theme = ThemeCatalog::from_package(pkg);
    let cascade = StyleCascade::from_package(pkg, &theme, &compat);
    let base = cascade
        .resolve_line_number_character_style()
        .and_then(|s| s.color)
        .map_or(default_color, rgb_to_rgba8);
    adapt_color_for_dark_canvas(base, dark_canvas)
}

const fn suppresses_page_chrome(mode: DocumentViewMode) -> bool {
    matches!(mode, DocumentViewMode::WebLayout | DocumentViewMode::Draft)
}

/// Converts a laid-out [`DocumentLayout`] into per-page [`PageDisplayList`]s.
///
/// Pages are painted in Word's canonical Z-order:
/// paper background -> page borders -> watermarks & behind-text floating anchors ->
/// headers/footers -> column separators & body columns -> footnote/endnote separators & notes ->
/// in-front floating anchors -> selection highlights -> proofing squiggles (when enabled).
pub fn paint_document_layout(
    layout: &DocumentLayout,
    pkg: &OoxmlPackage,
    fonts: &FontRegistry,
    options: &PaintOptions,
) -> Result<Vec<PageDisplayList>, PaintError> {
    let style_spotlight_indices = if options.visual_aids.show_style_spotlight {
        collect_document_style_spotlight_indices(layout)
    } else {
        BTreeMap::new()
    };
    let language_tag = if options.visual_aids.show_language_tags {
        build_language_tag_paint_state(layout, pkg)
    } else {
        LanguageTagPaintState::default()
    };
    let line_number_color = resolve_line_number_color(layout, pkg, options.dark_canvas);
    let mut ctx = PaintCtx {
        pkg,
        fonts,
        options,
        view_mode: layout.view_mode,
        page_background: layout.page_background.as_ref(),
        media_cache: BTreeMap::new(),
        filtered_raster_cache: BTreeMap::new(),
        semantics: None,
        diagnostics: None,
        style_spotlight_indices,
        language_tag,
        line_number_color,
        active_text_warp: None,
    };
    let mut pages = Vec::with_capacity(layout.pages.len());
    for page in layout.pages.iter() {
        pages.push(paint_single_page(&mut ctx, page)?);
    }
    Ok(pages)
}

/// Converts a single laid-out page at `page_index` into a [`PageDisplayList`] without semantic sidecars.
pub fn paint_single_page_layout(
    layout: &DocumentLayout,
    page_index: usize,
    pkg: &OoxmlPackage,
    fonts: &FontRegistry,
    options: &PaintOptions,
) -> Result<PageDisplayList, PaintError> {
    let page = layout.pages.get(page_index).ok_or_else(|| {
        PaintError::Engine(rocx_contracts::EngineError::InvalidDimension(format!(
            "page_index {page_index} out of bounds ({} pages)",
            layout.pages.len()
        )))
    })?;
    let style_spotlight_indices = if options.visual_aids.show_style_spotlight {
        collect_document_style_spotlight_indices(layout)
    } else {
        BTreeMap::new()
    };
    let language_tag = if options.visual_aids.show_language_tags {
        build_language_tag_paint_state(layout, pkg)
    } else {
        LanguageTagPaintState::default()
    };
    let line_number_color = resolve_line_number_color(layout, pkg, options.dark_canvas);
    let mut ctx = PaintCtx {
        pkg,
        fonts,
        options,
        view_mode: layout.view_mode,
        page_background: layout.page_background.as_ref(),
        media_cache: BTreeMap::new(),
        filtered_raster_cache: BTreeMap::new(),
        semantics: None,
        diagnostics: None,
        style_spotlight_indices,
        language_tag,
        line_number_color,
        active_text_warp: None,
    };
    paint_single_page(&mut ctx, page)
}

/// Converts a laid-out [`DocumentLayout`] into per-page [`PageDisplayList`]s plus [`PagePdfSemantics`] sidecars.
pub fn paint_document_layout_with_semantics(
    layout: &DocumentLayout,
    pkg: &OoxmlPackage,
    fonts: &FontRegistry,
    options: &PaintOptions,
) -> Result<(Vec<PageDisplayList>, Vec<PagePdfSemantics>), PaintError> {
    let (pages, semantics, _) =
        paint_document_layout_with_semantics_inner(layout, pkg, fonts, options, false)?;
    Ok((pages, semantics))
}

/// Converts a laid-out [`DocumentLayout`] into per-page [`PageDisplayList`]s, [`PagePdfSemantics`]
/// sidecars, and PII-free [`FidelityDiagnostics`] counters.
pub fn paint_document_layout_with_diagnostics(
    layout: &DocumentLayout,
    pkg: &OoxmlPackage,
    fonts: &FontRegistry,
    options: &PaintOptions,
) -> Result<(Vec<PageDisplayList>, Vec<PagePdfSemantics>, FidelityDiagnostics), PaintError> {
    paint_document_layout_with_semantics_inner(layout, pkg, fonts, options, true)
}

fn paint_document_layout_with_semantics_inner(
    layout: &DocumentLayout,
    pkg: &OoxmlPackage,
    fonts: &FontRegistry,
    options: &PaintOptions,
    collect_diagnostics: bool,
) -> Result<(Vec<PageDisplayList>, Vec<PagePdfSemantics>, FidelityDiagnostics), PaintError> {
    let style_spotlight_indices = if options.visual_aids.show_style_spotlight {
        collect_document_style_spotlight_indices(layout)
    } else {
        BTreeMap::new()
    };
    let language_tag = if options.visual_aids.show_language_tags {
        build_language_tag_paint_state(layout, pkg)
    } else {
        LanguageTagPaintState::default()
    };
    let line_number_color = resolve_line_number_color(layout, pkg, options.dark_canvas);
    let mut ctx = PaintCtx {
        pkg,
        fonts,
        options,
        view_mode: layout.view_mode,
        page_background: layout.page_background.as_ref(),
        media_cache: BTreeMap::new(),
        filtered_raster_cache: BTreeMap::new(),
        semantics: Some(SemanticCollector::new(layout, pkg)),
        diagnostics: collect_diagnostics.then(FidelityDiagnostics::new),
        style_spotlight_indices,
        language_tag,
        line_number_color,
        active_text_warp: None,
    };
    let mut pages = Vec::with_capacity(layout.pages.len());
    let mut semantics = Vec::with_capacity(layout.pages.len());
    for page in layout.pages.iter() {
        if let Some(sem) = ctx.semantics.as_mut() {
            sem.start_page();
        }
        pages.push(paint_single_page(&mut ctx, page)?);
        if let Some(sem) = ctx.semantics.as_mut() {
            semantics.push(sem.finish_page());
        }
    }
    Ok((pages, semantics, ctx.diagnostics.unwrap_or_default()))
}

fn paint_single_page(
    ctx: &mut PaintCtx<'_>,
    page: &PageLayout,
) -> Result<PageDisplayList, PaintError> {
    let mut list = PageDisplayList::new(page.page_index, page.width_pt, page.height_pt)?;
    list.paper_tray_id = page.paper_tray_id;
    let suppress_chrome = suppresses_page_chrome(ctx.view_mode);
    let has_balloons = !suppress_chrome
        && ctx.options.show_comment_balloons
        && ctx.options.markup_mode == MarkupViewMode::AllMarkup
        && !page.comment_balloons.is_empty();
    let markup_w = if has_balloons {
        (page.width_pt * 0.24).clamp(130.0, 185.0)
    } else {
        0.0
    };
    let content_scale = if has_balloons {
        (page.width_pt - markup_w) / page.width_pt
    } else {
        1.0
    };

    if has_balloons {
        let outer_start = list.commands.len();
        let page_rect = kurbo::Rect::new(0.0, 0.0, page.width_pt, page.height_pt);
        list.push(DisplayCommand::FillRect {
            rect: page_rect,
            color: adapt_paper_color_for_dark_canvas(ctx.options.paper_color, ctx.options.dark_canvas),
        });
        if let Some(sem) = ctx.semantics.as_mut() {
            sem.record_artifact_span(outer_start, list.commands.len());
        }
        list.push(DisplayCommand::PushTransform(kurbo::Affine::scale(
            content_scale,
        )));
    }

    paint_page_backdrop_and_chrome(ctx, page, suppress_chrome, &mut list)?;
    paint_floating_anchors(ctx, &page.floating_anchors, true, &mut list)?;
    paint_page_comment_highlights(ctx, page, &mut list);
    if !suppress_chrome {
        paint_page_headers_and_footers(ctx, page, &mut list)?;
    }

    // 5. Column separators and body column flow blocks.
    let dark_canvas = ctx.options.dark_canvas;
    let csep_start = list.commands.len();
    for sep in page.column_separators.iter() {
        paint_border_box(sep, suppress_chrome, dark_canvas, ctx.diagnostics.as_mut(), &mut list);
    }
    if let Some(sem) = ctx.semantics.as_mut() {
        sem.record_artifact_span(csep_start, list.commands.len());
    }
    for col in page.columns.iter() {
        paint_blocks(ctx, &col.blocks, 0, &mut list)?;
    }

    // 6. Footnote/endnote separators and note blocks.
    let nsep_start = list.commands.len();
    for sep in page.note_separators.iter() {
        paint_border_box(sep, suppress_chrome, dark_canvas, ctx.diagnostics.as_mut(), &mut list);
    }
    if let Some(sem) = ctx.semantics.as_mut() {
        sem.record_artifact_span(nsep_start, list.commands.len());
    }
    paint_blocks(ctx, &page.note_separator_blocks, 0, &mut list)?;
    paint_blocks(ctx, &page.footnotes, 0, &mut list)?;
    paint_blocks(ctx, &page.endnotes, 0, &mut list)?;

    // 7. In-front floating anchors.
    paint_floating_anchors(ctx, &page.floating_anchors, false, &mut list)?;

    // 7b. Page-level borders when `zOrder="front"` (OOXML default).
    if !suppress_chrome && page.page_borders_in_front && !page.page_borders.is_empty() {
        let pborder_start = list.commands.len();
        for border in page.page_borders.iter() {
            paint_page_border_box(
                border,
                page.width_pt,
                page.height_pt,
                dark_canvas,
                ctx.diagnostics.as_mut(),
                &mut list,
            );
        }
        if let Some(sem) = ctx.semantics.as_mut() {
            sem.record_artifact_span(pborder_start, list.commands.len());
        }
    }

    // 8. Selection highlights, margin change bars, proofing squiggles, and formatting/break overlays.
    paint_page_overlays(ctx, page, suppress_chrome, &mut list);

    if has_balloons {
        list.push(DisplayCommand::PopTransform);
        paint_comment_balloons_margin(ctx, page, markup_w, content_scale, &mut list);
    }

    Ok(list)
}

fn paint_comment_balloons_margin(
    ctx: &mut PaintCtx<'_>,
    page: &PageLayout,
    markup_w: f64,
    scale: f64,
    list: &mut PageDisplayList,
) {
    let start_idx = list.commands.len();
    let dark = ctx.options.dark_canvas;
    let divider_x = (page.width_pt - markup_w).max(0.0);
    let divider_color = adapt_color_for_dark_canvas(Rgba8::rgb(0xCC, 0xCC, 0xCC), dark);
    list.push(DisplayCommand::FillRect {
        rect: kurbo::Rect::new(divider_x, 0.0, divider_x + 0.5, page.height_pt),
        color: divider_color,
    });

    let card_x0 = (divider_x + 8.0).min(page.width_pt - 24.0);
    let card_x1 = (page.width_pt - 8.0).max(card_x0 + 24.0);
    let mut ordered: Vec<&rocx_layout::CommentBalloonBox> = page.comment_balloons.iter().collect();
    ordered.sort_by(|a, b| {
        a.anchor_y_pt
            .total_cmp(&b.anchor_y_pt)
            .then_with(|| a.comment_id.cmp(&b.comment_id))
    });

    let mut cursor_y = (18.0 * scale).max(12.0);
    for balloon in ordered {
        let card_h = (balloon.content_height_pt + 10.0).max(24.0);
        let anchor_y_scaled = (balloon.anchor_y_pt * scale).clamp(12.0, page.height_pt - card_h - 6.0);
        let card_y0 = anchor_y_scaled.max(cursor_y);
        let card_y1 = (card_y0 + card_h).min(page.height_pt - 6.0);
        if card_y1 <= card_y0 + 12.0 {
            continue;
        }
        cursor_y = card_y1 + 6.0;

        let accent = author_markup_color(balloon.author_color);
        let tint = Rgba8::rgba(accent.r, accent.g, accent.b, if dark { 42 } else { 22 });
        let card_rect = kurbo::Rect::new(card_x0, card_y0, card_x1, card_y1);

        // Dashed connector line from anchor position on scaled page to balloon left edge.
        let src_x = (balloon.anchor_x_pt * scale).clamp(0.0, divider_x);
        let src_y = (balloon.anchor_y_pt * scale).clamp(0.0, page.height_pt);
        let elbow_x = (divider_x + 2.0).min(card_x0);
        let mut conn = kurbo::BezPath::new();
        conn.move_to((src_x, src_y));
        conn.line_to((elbow_x, src_y));
        conn.line_to((card_x0, (card_y0 + 10.0).min(card_y1)));
        list.push(DisplayCommand::StrokePathStyled {
            path: conn,
            color: accent,
            width_pt: 0.75,
            dash: StrokeDash::Dashed,
        });

        list.push(DisplayCommand::FillRect {
            rect: card_rect,
            color: tint,
        });
        list.push(DisplayCommand::StrokeRect {
            rect: card_rect,
            color: accent,
            width_pt: 0.75,
        });

        let text_dx = (card_x0 + 5.0) as f32;
        let text_dy = (card_y0 + 5.0) as f32;
        let mut cur_line_baseline_y: Option<f64> = None;
        let mut line_link_floor = ctx
            .semantics
            .as_ref()
            .map_or(0, SemanticCollector::link_count);
        for run in balloon.runs.iter() {
            if f64::from(text_dy) + run.baseline_y_pt > card_y1 - 1.5 {
                continue;
            }
            if cur_line_baseline_y.is_none_or(|prev| (run.baseline_y_pt - prev).abs() > 0.5) {
                cur_line_baseline_y = Some(run.baseline_y_pt);
                line_link_floor = ctx
                    .semantics
                    .as_ref()
                    .map_or(0, SemanticCollector::link_count);
            }
            let color = adapt_color_for_dark_canvas(rgb_to_rgba8(run.color), dark);
            let flags = pack_synthesis_flags(run.synthesis);
            let glyphs: Vec<PositionedGlyph> = run
                .glyphs
                .iter()
                .map(|g| PositionedGlyph {
                    glyph_id: g.glyph_id,
                    x: g.x_pt + text_dx,
                    y: g.y_pt + text_dy,
                })
                .collect();
            let glyph_cmd_idx = list.commands.len();
            push_glyph_run(
                run.font_key.0,
                run.font_size_pt,
                color,
                flags,
                run.variation_coords(),
                glyphs,
                list,
            );
            let mut shifted_run = run.clone();
            shifted_run.x_pt += f64::from(text_dx);
            shifted_run.baseline_y_pt += f64::from(text_dy);
            paint_run_decorations(&shifted_run, color, 0.0, dark, list);
            if list.commands.len() > glyph_cmd_idx
                && let Some(sem) = ctx.semantics.as_mut()
            {
                sem.record_glyph_run(&shifted_run, glyph_cmd_idx);
                sem.record_link_run(
                    &shifted_run,
                    false,
                    glyph_cmd_idx,
                    list.commands.len(),
                    line_link_floor,
                );
            }
        }
    }
    if let Some(sem) = ctx.semantics.as_mut() {
        sem.record_artifact_span(start_idx, list.commands.len());
    }
}

fn paint_page_backdrop_and_chrome(
    ctx: &mut PaintCtx<'_>,
    page: &PageLayout,
    suppress_chrome: bool,
    list: &mut PageDisplayList,
) -> Result<(), PaintError> {
    let dark_canvas = ctx.options.dark_canvas;
    // 1. Paper backdrop (and document `<w:background>` / `<v:background>` when active).
    let backdrop_start = list.commands.len();
    let page_rect = kurbo::Rect::new(0.0, 0.0, page.width_pt, page.height_pt);
    list.push(DisplayCommand::FillRect {
        rect: page_rect,
        color: adapt_paper_color_for_dark_canvas(ctx.options.paper_color, dark_canvas),
    });
    if !suppress_chrome && !dark_canvas && let Some(bg) = ctx.page_background {
        paint_page_background(ctx, page_rect, bg, list)?;
    }
    if let Some(sem) = ctx.semantics.as_mut() {
        sem.record_artifact_span(backdrop_start, list.commands.len());
    }
    if !suppress_chrome && !page.page_borders_in_front && !page.page_borders.is_empty() {
        // 2. Back page-level borders (`w:pgBorders/@w:zOrder="back"`).
        let pborder_start = list.commands.len();
        for border in page.page_borders.iter() {
            paint_page_border_box(
                border,
                page.width_pt,
                page.height_pt,
                dark_canvas,
                ctx.diagnostics.as_mut(),
                list,
            );
        }
        if let Some(sem) = ctx.semantics.as_mut() {
            sem.record_artifact_span(pborder_start, list.commands.len());
        }
    }

    // 2b. Behind-text canvas visual aids (gridlines, baseline grid, text & table boundaries).
    if ctx.view_mode != DocumentViewMode::Outline
        && ctx.options.visual_aids.any_behind_text_enabled()
    {
        let aid_start = list.commands.len();
        paint_page_visual_aids_behind_text(ctx, page, suppress_chrome, list);
        if let Some(sem) = ctx.semantics.as_mut() {
            sem.record_artifact_span(aid_start, list.commands.len());
        }
    }

    if !suppress_chrome {
        // 3. Watermark backdrops.
        let wm_start = list.commands.len();
        for wm in page.watermarks.iter() {
            paint_watermark(wm, ctx.fonts, dark_canvas, list)?;
        }
        if let Some(sem) = ctx.semantics.as_mut() {
            sem.record_artifact_span(wm_start, list.commands.len());
        }
    }
    Ok(())
}

fn paint_page_comment_highlights(
    ctx: &mut PaintCtx<'_>,
    page: &PageLayout,
    list: &mut PageDisplayList,
) {
    if !shows_markup_overlays(ctx.options.markup_mode) {
        return;
    }
    if let Some(sem) = ctx.semantics.as_mut() {
        sem.record_comment_anchors(&page.comment_anchors);
    }
    if ctx.options.show_comment_highlights {
        let hl_start = list.commands.len();
        paint_comment_highlights(ctx.options, page, list);
        if let Some(sem) = ctx.semantics.as_mut() {
            sem.record_artifact_span(hl_start, list.commands.len());
        }
    }
}

fn paint_page_headers_and_footers(
    ctx: &mut PaintCtx<'_>,
    page: &PageLayout,
    list: &mut PageDisplayList,
) -> Result<(), PaintError> {
    let hf_start = list.commands.len();
    if let Some(sem) = ctx.semantics.as_mut() {
        sem.begin_scope(PdfBlockRole::Artifact, hf_start, None);
    }
    for hf in page.headers.iter().chain(page.footers.iter()) {
        paint_blocks(ctx, &hf.blocks, 0, list)?;
    }
    if let Some(sem) = ctx.semantics.as_mut() {
        sem.end_scope(PdfBlockRole::Artifact, list.commands.len());
    }
    Ok(())
}

fn paint_page_overlays(
    ctx: &mut PaintCtx<'_>,
    page: &PageLayout,
    suppress_chrome: bool,
    list: &mut PageDisplayList,
) {
    let dark_canvas = ctx.options.dark_canvas;
    let overlay_start = list.commands.len();
    paint_selection_highlights(ctx.options, page.page_index, list);
    if shows_markup_overlays(ctx.options.markup_mode) {
        paint_page_change_bars(ctx, page, list);
    }
    if !suppress_chrome && !page.line_numbers.is_empty() {
        paint_page_line_numbers(ctx, page, list);
    }
    if ctx.options.include_proofing_squiggles {
        paint_page_squiggles(page, suppress_chrome, dark_canvas, list);
    }
    if ctx.options.show_formatting_marks {
        paint_page_formatting_marks(page, suppress_chrome, dark_canvas, list);
    }
    if ctx.view_mode == DocumentViewMode::Draft {
        paint_draft_break_rules(page, ctx.options.show_formatting_marks, dark_canvas, list);
    }
    if ctx.view_mode != DocumentViewMode::Outline && ctx.options.visual_aids.show_break_labels {
        paint_page_break_labels(ctx, page, list);
    }
    if ctx.view_mode != DocumentViewMode::Outline && ctx.options.visual_aids.show_style_spotlight {
        paint_page_style_spotlight(ctx, page, list);
    }
    if ctx.view_mode != DocumentViewMode::Outline && ctx.options.visual_aids.show_language_tags {
        paint_page_language_tags(ctx, page, list);
    }
    if ctx.options.show_form_chrome
        && ctx.view_mode != DocumentViewMode::Outline
        && !suppress_chrome
    {
        paint_page_form_chrome(ctx.options, page, list);
    }
    paint_page_redaction_overlays(ctx.options, page.page_index, list);
    if let Some(sem) = ctx.semantics.as_mut() {
        sem.record_artifact_span(overlay_start, list.commands.len());
    }
}

fn collect_sdt_controls_from_blocks<'a>(
    blocks: &'a [BlockBox],
    depth: usize,
    out: &mut Vec<&'a SdtControlBox>,
) {
    if depth > MAX_BLOCK_DEPTH {
        return;
    }
    for blk in blocks {
        match blk {
            BlockBox::Paragraph(p) => out.extend(p.sdt_controls.iter()),
            BlockBox::Table(t) => {
                for row in t.rows.iter() {
                    for cell in row.cells.iter() {
                        collect_sdt_controls_from_blocks(&cell.blocks, depth + 1, out);
                    }
                }
            }
            _ => {}
        }
    }
}

fn paint_page_form_chrome(options: &PaintOptions, page: &PageLayout, list: &mut PageDisplayList) {
    let mut controls = Vec::new();
    for hdr in page.headers.iter() {
        collect_sdt_controls_from_blocks(&hdr.blocks, 0, &mut controls);
    }
    for col in page.columns.iter() {
        collect_sdt_controls_from_blocks(&col.blocks, 0, &mut controls);
    }
    collect_sdt_controls_from_blocks(&page.note_separator_blocks, 0, &mut controls);
    collect_sdt_controls_from_blocks(&page.footnotes, 0, &mut controls);
    collect_sdt_controls_from_blocks(&page.endnotes, 0, &mut controls);
    for ftr in page.footers.iter() {
        collect_sdt_controls_from_blocks(&ftr.blocks, 0, &mut controls);
    }
    for ctl in controls {
        paint_single_form_control_chrome(options, ctl, list);
    }
}

fn paint_single_form_control_chrome(
    options: &PaintOptions,
    ctl: &SdtControlBox,
    list: &mut PageDisplayList,
) {
    if !is_finite_positive_rect(ctl.rect) {
        return;
    }
    let frame = kurbo::Rect::new(
        ctl.rect.x0 - 1.5,
        ctl.rect.y0 - 0.5,
        ctl.rect.x1 + 1.5,
        ctl.rect.y1 + 0.5,
    );
    let has_error = ctl.validation_error.is_some();
    let is_focused = options.focused_sdt_id == Some(ctl.node_id);
    let dark = options.dark_canvas;

    if has_error {
        let err_color = if dark {
            Rgba8::rgb(244, 102, 102)
        } else {
            Rgba8::rgb(211, 47, 47)
        };
        list.push(DisplayCommand::StrokeRect {
            rect: frame,
            color: err_color,
            width_pt: 1.25,
        });
    } else if is_focused {
        let focus_fill = if dark {
            Rgba8::rgba(100, 165, 255, 28)
        } else {
            Rgba8::rgba(26, 115, 232, 22)
        };
        let focus_border = if dark {
            Rgba8::rgb(100, 165, 255)
        } else {
            Rgba8::rgb(26, 115, 232)
        };
        fill_positive_rect(frame, focus_fill, list);
        list.push(DisplayCommand::StrokeRect {
            rect: frame,
            color: focus_border,
            width_pt: 1.0,
        });
    } else if options.form_design_mode {
        let design_border = if dark {
            Rgba8::rgba(145, 160, 180, 185)
        } else {
            Rgba8::rgba(95, 110, 130, 185)
        };
        list.push(DisplayCommand::StrokeRect {
            rect: frame,
            color: design_border,
            width_pt: 0.75,
        });
    }

    if matches!(
        ctl.control_kind.as_ref(),
        "dropDownList" | "comboBox" | "date"
    ) && frame.width() >= 14.0
    {
        let cy = (frame.y0 + frame.y1) * 0.5;
        let rx = frame.x1 - 3.0;
        let mut tri = kurbo::BezPath::new();
        tri.move_to((rx - 6.0, cy - 1.5));
        tri.line_to((rx, cy - 1.5));
        tri.line_to((rx - 3.0, cy + 2.5));
        tri.close_path();
        let chevron_color = if dark {
            Rgba8::rgba(185, 195, 210, 210)
        } else {
            Rgba8::rgba(90, 100, 115, 210)
        };
        list.push(DisplayCommand::FillPath {
            path: tri,
            color: chevron_color,
        });
    }
}

fn paint_page_line_numbers(ctx: &PaintCtx<'_>, page: &PageLayout, list: &mut PageDisplayList) {
    for ln in page.line_numbers.iter() {
        if !ln.x_pt.is_finite() || !ln.baseline_y_pt.is_finite() {
            continue;
        }
        let fallback = FontFallbackSpec {
            ascii: Some(ln.font_family.as_ref()),
            h_ansi: Some(ln.font_family.as_ref()),
            east_asia: None,
            cs: None,
            hint: None,
        };
        let opts = ShapingOptions {
            font_size_pt: f64::from(ln.font_size_pt),
            ..ShapingOptions::default()
        };
        let script_runs = segment_paragraph_runs(ln.text.as_ref(), false, &fallback);
        let mut pen_x = ln.x_pt;
        for sr in script_runs {
            let slice = &ln.text[sr.byte_range];
            if let Ok(shaped) = shape_run(ctx.fonts, slice, &fallback, false, sr.script, &opts) {
                emit_shaped_watermark_run(
                    &shaped,
                    pen_x,
                    ln.baseline_y_pt,
                    ln.font_size_pt,
                    ctx.line_number_color,
                    list,
                );
                pen_x += shaped.width_pt;
            }
        }
    }
}

fn sanitize_spacing_pt(raw: f32, default_pt: f32) -> f64 {
    if raw.is_finite() {
        f64::from(raw.clamp(GridConfig::MIN_SPACING_PT, GridConfig::MAX_SPACING_PT))
    } else {
        f64::from(default_pt)
    }
}

fn is_finite_positive_rect(rect: kurbo::Rect) -> bool {
    rect.x0.is_finite()
        && rect.y0.is_finite()
        && rect.x1.is_finite()
        && rect.y1.is_finite()
        && rect.x1 > rect.x0 + 0.5
        && rect.y1 > rect.y0 + 0.5
}

fn clamped_visual_aid_area(page: &PageLayout) -> Option<kurbo::Rect> {
    if !page.width_pt.is_finite()
        || !page.height_pt.is_finite()
        || page.width_pt <= 1.0
        || page.height_pt <= 1.0
    {
        return None;
    }
    let page_rect = kurbo::Rect::new(0.0, 0.0, page.width_pt, page.height_pt);
    let candidate = if is_finite_positive_rect(page.content_rect) {
        kurbo::Rect::new(
            page.content_rect.x0.clamp(0.0, page.width_pt),
            page.content_rect.y0.clamp(0.0, page.height_pt),
            page.content_rect.x1.clamp(0.0, page.width_pt),
            page.content_rect.y1.clamp(0.0, page.height_pt),
        )
    } else {
        page_rect
    };
    is_finite_positive_rect(candidate).then_some(candidate)
}

fn paint_page_visual_aids_behind_text(
    ctx: &PaintCtx<'_>,
    page: &PageLayout,
    suppress_chrome: bool,
    list: &mut PageDisplayList,
) {
    let aids = ctx.options.visual_aids;
    let dark = ctx.options.dark_canvas;
    if let Some(area) = clamped_visual_aid_area(page) {
        if aids.show_gridlines {
            paint_layout_gridlines(area, aids.grid_spacing_pt, dark, list);
        }
        if aids.show_baseline_grid {
            paint_baseline_grid(area, aids.baseline_step_pt, dark, list);
        }
        if aids.show_text_boundaries {
            paint_text_boundaries(page, area, suppress_chrome, dark, list);
        }
    }
    if aids.show_table_boundaries {
        paint_table_boundaries(page, suppress_chrome, dark, list);
    }
}

fn paint_layout_gridlines(
    area: kurbo::Rect,
    spacing_pt: f32,
    dark_canvas: bool,
    list: &mut PageDisplayList,
) {
    let step = sanitize_spacing_pt(spacing_pt, GridConfig::DEFAULT_GRID_SPACING_PT);
    let mut path = kurbo::BezPath::new();
    for k in 0..MAX_VISUAL_AID_LINES_PER_AXIS {
        let x = area.x0 + (k as f64) * step;
        if x > area.x1 + 0.01 {
            break;
        }
        path.move_to((x, area.y0));
        path.line_to((x, area.y1));
    }
    for k in 0..MAX_VISUAL_AID_LINES_PER_AXIS {
        let y = area.y0 + (k as f64) * step;
        if y > area.y1 + 0.01 {
            break;
        }
        path.move_to((area.x0, y));
        path.line_to((area.x1, y));
    }
    if !path.is_empty() {
        let color = if dark_canvas {
            Rgba8::rgba(148, 163, 184, 72)
        } else {
            Rgba8::rgba(148, 163, 184, 96)
        };
        list.push(DisplayCommand::StrokePath {
            path,
            color,
            width_pt: 0.5,
        });
    }
}

fn paint_baseline_grid(
    area: kurbo::Rect,
    step_pt: f32,
    dark_canvas: bool,
    list: &mut PageDisplayList,
) {
    let step = sanitize_spacing_pt(step_pt, GridConfig::DEFAULT_BASELINE_STEP_PT);
    let mut path = kurbo::BezPath::new();
    for k in 1..=MAX_VISUAL_AID_LINES_PER_AXIS {
        let y = area.y0 + (k as f64) * step;
        if y > area.y1 + 0.01 {
            break;
        }
        path.move_to((area.x0, y));
        path.line_to((area.x1, y));
    }
    if !path.is_empty() {
        let color = if dark_canvas {
            Rgba8::rgba(96, 165, 250, 88)
        } else {
            Rgba8::rgba(59, 130, 246, 84)
        };
        list.push(DisplayCommand::StrokePath {
            path,
            color,
            width_pt: 0.5,
        });
    }
}

fn append_rect_outline_to_path(rect: kurbo::Rect, path: &mut kurbo::BezPath) {
    if !is_finite_positive_rect(rect) {
        return;
    }
    path.move_to((rect.x0, rect.y0));
    path.line_to((rect.x1, rect.y0));
    path.line_to((rect.x1, rect.y1));
    path.line_to((rect.x0, rect.y1));
    path.close_path();
}

fn paint_text_boundaries(
    page: &PageLayout,
    area: kurbo::Rect,
    suppress_chrome: bool,
    dark_canvas: bool,
    list: &mut PageDisplayList,
) {
    let color = if dark_canvas {
        Rgba8::rgba(156, 163, 175, 130)
    } else {
        Rgba8::rgba(140, 146, 156, 150)
    };
    let tick = 10.0_f64;
    let mut ticks = kurbo::BezPath::new();
    let corners = [
        (area.x0, area.y0, -1.0, -1.0),
        (area.x1, area.y0, 1.0, -1.0),
        (area.x0, area.y1, -1.0, 1.0),
        (area.x1, area.y1, 1.0, 1.0),
    ];
    for (cx, cy, sx, sy) in corners {
        let hx = (cx + sx * tick).clamp(0.0, page.width_pt);
        if (hx - cx).abs() > 1.0 {
            ticks.move_to((cx, cy));
            ticks.line_to((hx, cy));
        }
        let vy = (cy + sy * tick).clamp(0.0, page.height_pt);
        if (vy - cy).abs() > 1.0 {
            ticks.move_to((cx, cy));
            ticks.line_to((cx, vy));
        }
    }
    if !ticks.is_empty() {
        list.push(DisplayCommand::StrokePath {
            path: ticks,
            color,
            width_pt: 0.65,
        });
    }

    let mut rules = kurbo::BezPath::new();
    for col in page.columns.iter() {
        append_rect_outline_to_path(col.rect, &mut rules);
    }
    if !suppress_chrome {
        for hf in page.headers.iter().chain(page.footers.iter()) {
            append_rect_outline_to_path(hf.rect, &mut rules);
        }
    }
    if !rules.is_empty() {
        list.push(DisplayCommand::StrokePathStyled {
            path: rules,
            color,
            width_pt: 0.6,
            dash: StrokeDash::Dashed,
        });
    }
}

fn paint_table_boundaries(
    page: &PageLayout,
    suppress_chrome: bool,
    dark_canvas: bool,
    list: &mut PageDisplayList,
) {
    let mut path = kurbo::BezPath::new();
    let mut seen_edges = BTreeSet::new();
    if !suppress_chrome {
        for hf in page.headers.iter().chain(page.footers.iter()) {
            collect_table_boundaries_in_blocks(&hf.blocks, 0, &mut seen_edges, &mut path);
        }
    }
    for col in page.columns.iter() {
        collect_table_boundaries_in_blocks(&col.blocks, 0, &mut seen_edges, &mut path);
    }
    collect_table_boundaries_in_blocks(&page.note_separator_blocks, 0, &mut seen_edges, &mut path);
    collect_table_boundaries_in_blocks(&page.footnotes, 0, &mut seen_edges, &mut path);
    collect_table_boundaries_in_blocks(&page.endnotes, 0, &mut seen_edges, &mut path);
    for anchor in page.floating_anchors.iter() {
        if let Some(drawing) = &anchor.drawing {
            collect_table_boundaries_in_blocks(
                &drawing.textbox_blocks,
                0,
                &mut seen_edges,
                &mut path,
            );
        }
    }
    if !path.is_empty() {
        let color = if dark_canvas {
            Rgba8::rgba(148, 163, 184, 120)
        } else {
            Rgba8::rgba(148, 163, 184, 150)
        };
        list.push(DisplayCommand::StrokePathStyled {
            path,
            color,
            width_pt: 0.55,
            dash: StrokeDash::Dotted,
        });
    }
}

fn collect_table_boundaries_in_blocks(
    blocks: &[BlockBox],
    depth: usize,
    seen_edges: &mut BTreeSet<(i64, i64, i64, i64)>,
    path: &mut kurbo::BezPath,
) {
    if depth >= MAX_BLOCK_DEPTH {
        return;
    }
    for block in blocks {
        match block {
            BlockBox::Paragraph(para) => {
                collect_table_boundaries_in_para(para, depth, seen_edges, path);
            }
            BlockBox::Table(table) => {
                collect_borderless_table_edges(table, seen_edges, path);
                for row in table.rows.iter() {
                    for cell in row.cells.iter() {
                        collect_table_boundaries_in_blocks(
                            &cell.blocks,
                            depth + 1,
                            seen_edges,
                            path,
                        );
                    }
                }
            }
            BlockBox::SubDocument(_) => {}
        }
    }
}

fn collect_table_boundaries_in_para(
    para: &ParagraphBox,
    depth: usize,
    seen_edges: &mut BTreeSet<(i64, i64, i64, i64)>,
    path: &mut kurbo::BezPath,
) {
    for line in para.lines.iter() {
        for sp in line.spacers.iter() {
            if let rocx_layout::InlineSpacerKind::InlineDrawing(Some(db)) = &sp.kind {
                collect_table_boundaries_in_blocks(&db.textbox_blocks, depth + 1, seen_edges, path);
            }
        }
    }
}

fn is_visible_border(border: &BorderBox) -> bool {
    if !border.width_pt.is_finite() || border.width_pt <= 0.0 {
        return false;
    }
    let val = border.style_val.as_ref();
    !val.eq_ignore_ascii_case("none") && !val.eq_ignore_ascii_case("nil")
}

fn border_covers_horizontal_edge(border: &BorderBox, y: f64, x0: f64, x1: f64) -> bool {
    let r = border.rect;
    let mid_y = (r.y0 + r.y1) * 0.5;
    (mid_y - y).abs() <= 2.0 && r.x1.min(x1) - r.x0.max(x0) > 1.0
}

fn border_covers_vertical_edge(border: &BorderBox, x: f64, y0: f64, y1: f64) -> bool {
    let r = border.rect;
    let mid_x = (r.x0 + r.x1) * 0.5;
    (mid_x - x).abs() <= 2.0 && r.y1.min(y1) - r.y0.max(y0) > 1.0
}

fn push_unique_segment(
    seen_edges: &mut BTreeSet<(i64, i64, i64, i64)>,
    path: &mut kurbo::BezPath,
    a: (f64, f64),
    b: (f64, f64),
) {
    let ka = ((a.0 * 10.0).round() as i64, (a.1 * 10.0).round() as i64);
    let kb = ((b.0 * 10.0).round() as i64, (b.1 * 10.0).round() as i64);
    let key = if ka <= kb {
        (ka.0, ka.1, kb.0, kb.1)
    } else {
        (kb.0, kb.1, ka.0, ka.1)
    };
    if seen_edges.insert(key) {
        path.move_to(a);
        path.line_to(b);
    }
}

fn collect_borderless_table_edges(
    table: &TableBox,
    seen_edges: &mut BTreeSet<(i64, i64, i64, i64)>,
    path: &mut kurbo::BezPath,
) {
    let visible: Vec<&BorderBox> = table
        .borders
        .iter()
        .filter(|b| b.edge == BorderEdgeKind::TableCell && is_visible_border(b))
        .collect();
    for row in table.rows.iter() {
        for cell in row.cells.iter() {
            let r = cell.rect;
            if !is_finite_positive_rect(r) {
                continue;
            }
            if !visible
                .iter()
                .any(|b| border_covers_horizontal_edge(b, r.y0, r.x0, r.x1))
            {
                push_unique_segment(seen_edges, path, (r.x0, r.y0), (r.x1, r.y0));
            }
            if !visible
                .iter()
                .any(|b| border_covers_horizontal_edge(b, r.y1, r.x0, r.x1))
            {
                push_unique_segment(seen_edges, path, (r.x0, r.y1), (r.x1, r.y1));
            }
            if !visible
                .iter()
                .any(|b| border_covers_vertical_edge(b, r.x0, r.y0, r.y1))
            {
                push_unique_segment(seen_edges, path, (r.x0, r.y0), (r.x0, r.y1));
            }
            if !visible
                .iter()
                .any(|b| border_covers_vertical_edge(b, r.x1, r.y0, r.y1))
            {
                push_unique_segment(seen_edges, path, (r.x1, r.y0), (r.x1, r.y1));
            }
        }
    }
}

#[derive(Clone, Copy)]
struct BreakLabelCandidate {
    label: &'static str,
    x0: f64,
    x1: f64,
    y_pt: f64,
}

fn paint_page_break_labels(ctx: &PaintCtx<'_>, page: &PageLayout, list: &mut PageDisplayList) {
    let mut items = Vec::new();
    for col in page.columns.iter() {
        collect_break_labels_in_blocks(&col.blocks, 0, &mut items);
        if items.len() >= MAX_BREAK_LABELS_PER_PAGE {
            break;
        }
    }
    for pair in page.columns.windows(2) {
        if items.len() >= MAX_BREAK_LABELS_PER_PAGE {
            break;
        }
        let is_new_band = pair[1].column_index == 0
            && pair[1].rect.y0.is_finite()
            && pair[0].rect.y1.is_finite()
            && pair[1].rect.y0 >= pair[0].rect.y1 - 0.5;
        if is_new_band
            && !column_ends_with_section_break(&pair[0])
            && let Some(span) = finite_rect_x_span(pair[0].rect)
        {
            items.push(BreakLabelCandidate {
                label: "Section Break",
                x0: span.0,
                x1: span.1,
                y_pt: pair[0].rect.y1,
            });
        }
    }
    for item in items.into_iter().take(MAX_BREAK_LABELS_PER_PAGE) {
        emit_break_label_pill(ctx.fonts, item, ctx.options.dark_canvas, list);
    }
}

fn collect_break_labels_in_blocks(
    blocks: &[BlockBox],
    depth: usize,
    out: &mut Vec<BreakLabelCandidate>,
) {
    if depth >= MAX_BLOCK_DEPTH || out.len() >= MAX_BREAK_LABELS_PER_PAGE {
        return;
    }
    for block in blocks {
        if out.len() >= MAX_BREAK_LABELS_PER_PAGE {
            break;
        }
        match block {
            BlockBox::Paragraph(para) => collect_break_labels_in_para(para, depth, out),
            BlockBox::Table(table) => {
                for row in table.rows.iter() {
                    for cell in row.cells.iter() {
                        collect_break_labels_in_blocks(&cell.blocks, depth + 1, out);
                    }
                }
            }
            BlockBox::SubDocument(_) => {}
        }
    }
}

fn collect_break_labels_in_para(
    para: &ParagraphBox,
    depth: usize,
    out: &mut Vec<BreakLabelCandidate>,
) {
    let para_span = finite_rect_x_span(para.content_rect).unwrap_or((72.0, 216.0));
    if para.lines.is_empty() {
        if (para.utf16_len > 0 || para.page_break_before) && para.empty_baseline_y_pt.is_finite() {
            out.push(BreakLabelCandidate {
                label: "Page Break",
                x0: para_span.0,
                x1: para_span.1,
                y_pt: para.empty_baseline_y_pt - 3.0,
            });
        }
        return;
    }
    if para.page_break_before
        && !para.lines[0]
            .formatting_marks
            .iter()
            .any(|m| m.kind == FormattingMarkKind::PageBreak)
        && para.content_rect.y0.is_finite()
    {
        out.push(BreakLabelCandidate {
            label: "Page Break",
            x0: para_span.0,
            x1: para_span.1,
            y_pt: para.content_rect.y0 + 3.0,
        });
    }
    for line in para.lines.iter() {
        let (x0, x1) = resolve_line_rule_span(line, para).unwrap_or(para_span);
        for mark in line.formatting_marks.iter() {
            let label = match mark.kind {
                FormattingMarkKind::PageBreak => Some("Page Break"),
                FormattingMarkKind::SectionBreak => Some("Section Break"),
                _ => None,
            };
            if let Some(lbl) = label
                && mark.baseline_y_pt.is_finite()
            {
                out.push(BreakLabelCandidate {
                    label: lbl,
                    x0,
                    x1,
                    y_pt: mark.baseline_y_pt - mark.font_size_pt.clamp(6.0, 24.0) * 0.25,
                });
            }
        }
        for sp in line.spacers.iter() {
            if sp.kind == rocx_layout::InlineSpacerKind::ColumnBreak && sp.y_pt.is_finite() {
                out.push(BreakLabelCandidate {
                    label: "Column Break",
                    x0,
                    x1,
                    y_pt: sp.y_pt + sp.height_pt * 0.5,
                });
            } else if let rocx_layout::InlineSpacerKind::InlineDrawing(Some(db)) = &sp.kind {
                collect_break_labels_in_blocks(&db.textbox_blocks, depth + 1, out);
            }
        }
    }
}

fn shape_ui_label_runs(
    fonts: &FontRegistry,
    label: &str,
    font_size_pt: f32,
) -> (Vec<rocx_fonts::ShapedRun>, f64, f64, f64) {
    let fallback = FontFallbackSpec::default();
    let script_runs = segment_paragraph_runs(label, false, &fallback);
    let mut shaped_runs = Vec::new();
    let mut text_w = 0.0_f64;
    let mut max_asc = 5.5_f64;
    let mut max_desc = 1.5_f64;
    for sr in script_runs {
        let slice = &label[sr.byte_range];
        let opts = ShapingOptions {
            font_size_pt: f64::from(font_size_pt),
            ..ShapingOptions::default()
        };
        if let Ok(shaped) = shape_run(fonts, slice, &fallback, false, sr.script, &opts) {
            text_w += shaped.width_pt;
            max_asc = max_asc.max(shaped.ascent_pt);
            max_desc = max_desc.max(shaped.descent_pt);
            shaped_runs.push(shaped);
        }
    }
    (shaped_runs, text_w, max_asc, max_desc)
}

fn emit_break_label_pill(
    fonts: &FontRegistry,
    item: BreakLabelCandidate,
    dark_canvas: bool,
    list: &mut PageDisplayList,
) {
    if !item.x0.is_finite()
        || !item.x1.is_finite()
        || !item.y_pt.is_finite()
        || item.x1 <= item.x0 + 1.0
    {
        return;
    }
    let accent = if dark_canvas {
        Rgba8::rgba(125, 180, 245, 210)
    } else {
        Rgba8::rgba(59, 130, 246, 200)
    };
    let pill_bg = if dark_canvas {
        Rgba8::rgba(30, 58, 95, 235)
    } else {
        Rgba8::rgba(239, 246, 255, 235)
    };

    let mut rule = kurbo::BezPath::new();
    rule.move_to((item.x0, item.y_pt));
    rule.line_to((item.x1, item.y_pt));
    list.push(DisplayCommand::StrokePathStyled {
        path: rule,
        color: accent,
        width_pt: 0.75,
        dash: StrokeDash::Dashed,
    });

    let font_size_pt = 7.5_f32;
    let (shaped_runs, text_w, max_asc, max_desc) =
        shape_ui_label_runs(fonts, item.label, font_size_pt);

    let pill_w = (text_w.max(42.0) + 10.0).min((item.x1 - item.x0).max(24.0));
    let pill_h = (max_asc + max_desc + 3.0).clamp(10.0, 16.0);
    let pill_x0 = (item.x0 + (item.x1 - item.x0 - pill_w) * 0.5).max(item.x0);
    let pill_y0 = (item.y_pt - pill_h * 0.5).max(1.0);
    let pill_rect = kurbo::Rect::new(pill_x0, pill_y0, pill_x0 + pill_w, pill_y0 + pill_h);

    list.push(DisplayCommand::FillRect {
        rect: pill_rect,
        color: pill_bg,
    });
    list.push(DisplayCommand::StrokeRect {
        rect: pill_rect,
        color: accent,
        width_pt: 0.5,
    });

    if !shaped_runs.is_empty() {
        let mut pen_x = pill_x0 + ((pill_w - text_w) * 0.5).max(3.0);
        let baseline_y = pill_y0 + (pill_h + max_asc - max_desc) * 0.5;
        for shaped in shaped_runs {
            emit_shaped_watermark_run(&shaped, pen_x, baseline_y, font_size_pt, accent, list);
            pen_x += shaped.width_pt;
        }
    }
}

fn effective_para_style_id(para: &ParagraphBox) -> &str {
    para.style_id
        .as_deref()
        .filter(|s| !s.is_empty())
        .unwrap_or("Normal")
}

fn collect_document_style_spotlight_indices(layout: &DocumentLayout) -> BTreeMap<String, usize> {
    let mut map = BTreeMap::new();
    for page in layout.pages.iter() {
        for col in page.columns.iter() {
            collect_block_style_ids(&col.blocks, 0, &mut map);
        }
        collect_block_style_ids(&page.footnotes, 0, &mut map);
        collect_block_style_ids(&page.endnotes, 0, &mut map);
    }
    map
}

fn collect_block_style_ids(blocks: &[BlockBox], depth: usize, map: &mut BTreeMap<String, usize>) {
    if depth >= MAX_BLOCK_DEPTH {
        return;
    }
    for block in blocks {
        match block {
            BlockBox::Paragraph(para) => {
                let style_id = effective_para_style_id(para);
                if !map.contains_key(style_id) {
                    let next = map.len() + 1;
                    map.insert(style_id.to_owned(), next);
                }
            }
            BlockBox::Table(table) => {
                for row in table.rows.iter() {
                    for cell in row.cells.iter() {
                        collect_block_style_ids(&cell.blocks, depth + 1, map);
                    }
                }
            }
            BlockBox::SubDocument(_) => {}
        }
    }
}

fn paint_page_style_spotlight(ctx: &PaintCtx<'_>, page: &PageLayout, list: &mut PageDisplayList) {
    for col in page.columns.iter() {
        paint_spotlight_blocks(ctx, page, &col.blocks, 0, list);
    }
    paint_spotlight_blocks(ctx, page, &page.footnotes, 0, list);
    paint_spotlight_blocks(ctx, page, &page.endnotes, 0, list);
}

fn paint_spotlight_blocks(
    ctx: &PaintCtx<'_>,
    page: &PageLayout,
    blocks: &[BlockBox],
    depth: usize,
    list: &mut PageDisplayList,
) {
    if depth >= MAX_BLOCK_DEPTH {
        return;
    }
    for block in blocks {
        match block {
            BlockBox::Paragraph(para) => paint_paragraph_spotlight(ctx, page, para, list),
            BlockBox::Table(table) => {
                for row in table.rows.iter() {
                    for cell in row.cells.iter() {
                        paint_spotlight_blocks(ctx, page, &cell.blocks, depth + 1, list);
                    }
                }
            }
            BlockBox::SubDocument(_) => {}
        }
    }
}

fn paragraph_spotlight_span(para: &ParagraphBox, page_height_pt: f64) -> Option<(f64, f64)> {
    let mut y0 = f64::INFINITY;
    let mut y1 = f64::NEG_INFINITY;
    for line in para.lines.iter() {
        if line.rect.y0.is_finite() && line.rect.y1.is_finite() {
            y0 = y0.min(line.rect.y0.min(line.rect.y1));
            y1 = y1.max(line.rect.y0.max(line.rect.y1));
        }
    }
    if !y0.is_finite() || !y1.is_finite() {
        if para.empty_baseline_y_pt.is_finite() && para.empty_line_height_pt.is_finite() {
            let h = para.empty_line_height_pt.clamp(8.0, 48.0);
            y0 = para.empty_baseline_y_pt - h * 0.78;
            y1 = y0 + h;
        } else if para.content_rect.y0.is_finite() && para.content_rect.y1.is_finite() {
            y0 = para.content_rect.y0.min(para.content_rect.y1);
            y1 = para.content_rect.y0.max(para.content_rect.y1);
        }
    }
    if !y0.is_finite() || !y1.is_finite() || !page_height_pt.is_finite() {
        return None;
    }
    let cy0 = y0.clamp(1.0, (page_height_pt - 2.0).max(1.0));
    let cy1 = y1.clamp(cy0 + 2.0, page_height_pt.max(cy0 + 2.0));
    Some((cy0, cy1))
}

fn paint_paragraph_spotlight(
    ctx: &PaintCtx<'_>,
    page: &PageLayout,
    para: &ParagraphBox,
    list: &mut PageDisplayList,
) {
    let Some((y0, y1)) = paragraph_spotlight_span(para, page.height_pt) else {
        return;
    };
    let anchor_x = if page.content_rect.x0.is_finite() {
        page.content_rect.x0
    } else if para.content_rect.x0.is_finite() {
        para.content_rect.x0
    } else {
        72.0
    };
    let bar_w = 2.5_f64;
    let bar_x0 = (anchor_x - 6.0)
        .max(2.0)
        .min((page.width_pt - bar_w - 1.0).max(2.0));
    let style_id = effective_para_style_id(para);
    let accent =
        adapt_color_for_dark_canvas(style_spotlight_color(style_id), ctx.options.dark_canvas);
    fill_positive_rect(
        kurbo::Rect::new(bar_x0, y0, bar_x0 + bar_w, y1),
        accent,
        list,
    );

    let index = ctx
        .style_spotlight_indices
        .get(style_id)
        .copied()
        .unwrap_or(1);
    let tag = format!("{index}");
    let tag_rect = emit_style_spotlight_tag(
        ctx.fonts,
        &tag,
        (bar_x0, y0),
        accent,
        ctx.options.dark_canvas,
        list,
    );

    if paragraph_has_direct_formatting(ctx.pkg, para) {
        emit_direct_override_indicators(para, page.height_pt, accent, tag_rect, list);
    }
}

fn emit_style_spotlight_tag(
    fonts: &FontRegistry,
    tag: &str,
    bar_origin: (f64, f64),
    accent: Rgba8,
    dark_canvas: bool,
    list: &mut PageDisplayList,
) -> kurbo::Rect {
    let font_size_pt = 6.5_f32;
    let fallback = FontFallbackSpec::default();
    let script_runs = segment_paragraph_runs(tag, false, &fallback);
    let mut shaped_runs = Vec::new();
    let mut text_w = 0.0_f64;
    let mut max_asc = 4.8_f64;
    let mut max_desc = 1.2_f64;
    for sr in script_runs {
        let slice = &tag[sr.byte_range];
        let opts = ShapingOptions {
            font_size_pt: f64::from(font_size_pt),
            ..ShapingOptions::default()
        };
        if let Ok(shaped) = shape_run(fonts, slice, &fallback, false, sr.script, &opts) {
            text_w += shaped.width_pt;
            max_asc = max_asc.max(shaped.ascent_pt);
            max_desc = max_desc.max(shaped.descent_pt);
            shaped_runs.push(shaped);
        }
    }

    let pill_w = (text_w + 6.0).clamp(11.0, 26.0);
    let pill_h = (max_asc + max_desc + 2.5).clamp(9.0, 13.0);
    let pill_x0 = (bar_origin.0 - pill_w - 6.0).max(1.5);
    let pill_y0 = bar_origin.1.max(1.0);
    let pill_rect = kurbo::Rect::new(pill_x0, pill_y0, pill_x0 + pill_w, pill_y0 + pill_h);
    let pill_bg = if dark_canvas {
        Rgba8::rgba(accent.r / 4, accent.g / 4, accent.b / 4, 235)
    } else {
        Rgba8::rgba(255, 255, 255, 238)
    };

    list.push(DisplayCommand::FillRect {
        rect: pill_rect,
        color: pill_bg,
    });
    list.push(DisplayCommand::StrokeRect {
        rect: pill_rect,
        color: accent,
        width_pt: 0.6,
    });
    let mut pen_x = pill_x0 + ((pill_w - text_w) * 0.5).max(2.0);
    let baseline_y = pill_y0 + (pill_h + max_asc - max_desc) * 0.5;
    for shaped in shaped_runs {
        emit_shaped_watermark_run(&shaped, pen_x, baseline_y, font_size_pt, accent, list);
        pen_x += shaped.width_pt;
    }
    pill_rect
}

fn build_language_tag_paint_state(
    layout: &DocumentLayout,
    pkg: &OoxmlPackage,
) -> LanguageTagPaintState {
    let main_language = resolve_document_main_language(pkg);
    let mut foreign = BTreeSet::new();
    for page in layout.pages.iter() {
        for col in page.columns.iter() {
            collect_foreign_langs_from_blocks(&col.blocks, 0, &main_language, &mut foreign);
        }
        collect_foreign_langs_from_blocks(&page.footnotes, 0, &main_language, &mut foreign);
        collect_foreign_langs_from_blocks(&page.endnotes, 0, &main_language, &mut foreign);
        for hf in page.headers.iter().chain(page.footers.iter()) {
            collect_foreign_langs_from_blocks(&hf.blocks, 0, &main_language, &mut foreign);
        }
    }
    let unique: Vec<String> = foreign.into_iter().collect();
    let colors = language_tag_color_map(&unique);
    let badges = build_language_short_badges(&unique);
    LanguageTagPaintState {
        main_language,
        colors,
        badges,
    }
}

fn collect_foreign_langs_from_blocks(
    blocks: &[BlockBox],
    depth: usize,
    main_language: &str,
    out: &mut BTreeSet<String>,
) {
    if depth >= MAX_BLOCK_DEPTH {
        return;
    }
    for block in blocks {
        match block {
            BlockBox::Paragraph(para) => {
                for line in para.lines.iter() {
                    for span in line.language_spans.iter() {
                        let norm = normalize_bcp47_tag(span.lang.as_ref());
                        if norm != main_language {
                            out.insert(norm);
                        }
                    }
                }
            }
            BlockBox::Table(table) => {
                for row in table.rows.iter() {
                    for cell in row.cells.iter() {
                        collect_foreign_langs_from_blocks(
                            &cell.blocks,
                            depth + 1,
                            main_language,
                            out,
                        );
                    }
                }
            }
            BlockBox::SubDocument(_) => {}
        }
    }
}

fn run_non_main_language(
    line: &LineBox,
    run: &PositionedRun,
    main_language: &str,
) -> Option<String> {
    if matches!(
        run.kind,
        PositionedRunKind::Hidden | PositionedRunKind::ListMarker | PositionedRunKind::SyntheticHyphen
    ) || run.width_pt <= 0.0
        || run.utf16_len == 0
    {
        return None;
    }
    let r_start = run.utf16_start;
    let r_end = r_start.saturating_add(run.utf16_len);
    for span in line.language_spans.iter() {
        let s_start = span.utf16_start;
        let s_end = s_start.saturating_add(span.utf16_len);
        if r_start < s_end && s_start < r_end {
            let norm = normalize_bcp47_tag(span.lang.as_ref());
            if norm != main_language {
                return Some(norm);
            }
            return None;
        }
    }
    None
}

fn flush_lang_bg_rect(
    rect: kurbo::Rect,
    base: Rgba8,
    dark_canvas: bool,
    list: &mut PageDisplayList,
) {
    let adapted = adapt_color_for_dark_canvas(base, dark_canvas);
    let alpha = if dark_canvas { 58 } else { 38 };
    fill_positive_rect(rect, Rgba8::rgba(adapted.r, adapted.g, adapted.b, alpha), list);
}

fn paint_line_language_backgrounds(
    ctx: &PaintCtx<'_>,
    line: &LineBox,
    list: &mut PageDisplayList,
) {
    if ctx.language_tag.colors.is_empty() {
        return;
    }
    let mut active: Option<(String, kurbo::Rect, Rgba8)> = None;
    for run in line.runs.iter() {
        let Some(lang) = run_non_main_language(line, run, &ctx.language_tag.main_language) else {
            if let Some((_, rect, color)) = active.take() {
                flush_lang_bg_rect(rect, color, ctx.options.dark_canvas, list);
            }
            continue;
        };
        let Some(&color) = ctx.language_tag.colors.get(&lang) else {
            continue;
        };
        let Some(r) = positioned_run_page_rect(run, line.vertical_mode.is_vertical_flow()) else {
            continue;
        };
        let asc = run.ascent_pt.max(f64::from(run.font_size_pt) * 0.75);
        let r = kurbo::Rect::new(r.x0, r.y0 - 0.5, r.x1.max(r.x0 + asc * 0.1), r.y1 + 0.5);
        match &mut active {
            Some((cur_lang, cur_rect, _))
                if *cur_lang == lang && r.x0 <= cur_rect.x1 + 1.5 && cur_rect.x0 <= r.x1 + 1.5 =>
            {
                cur_rect.x0 = cur_rect.x0.min(r.x0);
                cur_rect.x1 = cur_rect.x1.max(r.x1);
                cur_rect.y0 = cur_rect.y0.min(r.y0);
                cur_rect.y1 = cur_rect.y1.max(r.y1);
            }
            _ => {
                if let Some((_, prev_rect, prev_color)) = active.take() {
                    flush_lang_bg_rect(prev_rect, prev_color, ctx.options.dark_canvas, list);
                }
                active = Some((lang, r, color));
            }
        }
    }
    if let Some((_, rect, color)) = active {
        flush_lang_bg_rect(rect, color, ctx.options.dark_canvas, list);
    }
}

fn paint_page_language_tags(ctx: &PaintCtx<'_>, page: &PageLayout, list: &mut PageDisplayList) {
    if ctx.language_tag.colors.is_empty() {
        return;
    }
    let mut occupied_pills: Vec<(f64, f64)> = Vec::new();
    for col in page.columns.iter() {
        paint_language_tag_blocks(ctx, page, &col.blocks, 0, &mut occupied_pills, list);
    }
    paint_language_tag_blocks(ctx, page, &page.footnotes, 0, &mut occupied_pills, list);
    paint_language_tag_blocks(ctx, page, &page.endnotes, 0, &mut occupied_pills, list);
}

fn paint_language_tag_blocks(
    ctx: &PaintCtx<'_>,
    page: &PageLayout,
    blocks: &[BlockBox],
    depth: usize,
    occupied_pills: &mut Vec<(f64, f64)>,
    list: &mut PageDisplayList,
) {
    if depth >= MAX_BLOCK_DEPTH {
        return;
    }
    for block in blocks {
        match block {
            BlockBox::Paragraph(para) => {
                paint_paragraph_language_tags(ctx, page, para, occupied_pills, list);
            }
            BlockBox::Table(table) => {
                for row in table.rows.iter() {
                    for cell in row.cells.iter() {
                        paint_language_tag_blocks(
                            ctx,
                            page,
                            &cell.blocks,
                            depth + 1,
                            occupied_pills,
                            list,
                        );
                    }
                }
            }
            BlockBox::SubDocument(_) => {}
        }
    }
}

fn line_non_main_languages(ctx: &PaintCtx<'_>, line: &LineBox) -> Vec<String> {
    let mut langs = Vec::new();
    for run in line.runs.iter() {
        if let Some(norm) = run_non_main_language(line, run, &ctx.language_tag.main_language)
            && !langs.contains(&norm)
        {
            langs.push(norm);
        }
    }
    langs
}

fn collect_paragraph_lang_spans(
    ctx: &PaintCtx<'_>,
    para: &ParagraphBox,
    page_height_pt: f64,
) -> Vec<(f64, f64, String)> {
    let mut finished: Vec<(f64, f64, String)> = Vec::new();
    let mut open: Vec<(f64, f64, String)> = Vec::new();

    for line in para.lines.iter() {
        if !line.rect.y0.is_finite() || !line.rect.y1.is_finite() || !page_height_pt.is_finite() {
            continue;
        }
        let ly0 = line.rect.y0.min(line.rect.y1).clamp(1.0, (page_height_pt - 2.0).max(1.0));
        let ly1 = line.rect.y0.max(line.rect.y1).clamp(ly0 + 2.0, page_height_pt.max(ly0 + 2.0));
        let langs = line_non_main_languages(ctx, line);

        let mut next_open = Vec::new();
        for (oy0, oy1, olang) in open {
            if langs.contains(&olang) {
                next_open.push((oy0.min(ly0), oy1.max(ly1), olang));
            } else {
                finished.push((oy0, oy1, olang));
            }
        }
        for lang in langs {
            if !next_open.iter().any(|(_, _, l)| *l == lang) {
                next_open.push((ly0, ly1, lang));
            }
        }
        open = next_open;
    }
    finished.extend(open);
    finished
}

fn paint_paragraph_language_tags(
    ctx: &PaintCtx<'_>,
    page: &PageLayout,
    para: &ParagraphBox,
    occupied_pills: &mut Vec<(f64, f64)>,
    list: &mut PageDisplayList,
) {
    let spans = collect_paragraph_lang_spans(ctx, para, page.height_pt);
    if spans.is_empty() {
        return;
    }
    let place_right = ctx.options.visual_aids.show_style_spotlight;
    let bar_w = 2.5_f64;
    let bar_x0 = if place_right {
        let right_x = if page.content_rect.x1.is_finite() {
            page.content_rect.x1
        } else if para.content_rect.x1.is_finite() {
            para.content_rect.x1
        } else {
            (page.width_pt - 72.0).max(72.0)
        };
        (right_x + 3.5).min((page.width_pt - bar_w - 1.0).max(2.0))
    } else {
        let left_x = if page.content_rect.x0.is_finite() {
            page.content_rect.x0
        } else if para.content_rect.x0.is_finite() {
            para.content_rect.x0
        } else {
            72.0
        };
        (left_x - 6.0)
            .max(2.0)
            .min((page.width_pt - bar_w - 1.0).max(2.0))
    };

    for (y0, y1, lang) in spans {
        let Some(&base_color) = ctx.language_tag.colors.get(&lang) else {
            continue;
        };
        let accent = adapt_color_for_dark_canvas(base_color, ctx.options.dark_canvas);
        fill_positive_rect(kurbo::Rect::new(bar_x0, y0, bar_x0 + bar_w, y1), accent, list);
        let badge = ctx
            .language_tag
            .badges
            .get(&lang)
            .map_or(lang.as_str(), String::as_str);
        emit_language_tag_badge(
            ctx,
            page.width_pt,
            page.height_pt,
            badge,
            (bar_x0, bar_w, y0),
            place_right,
            accent,
            occupied_pills,
            list,
        );
    }
}

#[allow(clippy::too_many_arguments)]
fn emit_language_tag_badge(
    ctx: &PaintCtx<'_>,
    page_width_pt: f64,
    page_height_pt: f64,
    tag: &str,
    bar_geom: (f64, f64, f64),
    place_right: bool,
    accent: Rgba8,
    occupied_pills: &mut Vec<(f64, f64)>,
    list: &mut PageDisplayList,
) {
    let (bar_x0, bar_w, bar_y0) = bar_geom;
    let font_size_pt = 6.5_f32;
    let fallback = FontFallbackSpec::default();
    let script_runs = segment_paragraph_runs(tag, false, &fallback);
    let mut shaped_runs = Vec::new();
    let mut text_w = 0.0_f64;
    let mut max_asc = 4.8_f64;
    let mut max_desc = 1.2_f64;
    for sr in script_runs {
        let slice = &tag[sr.byte_range];
        let opts = ShapingOptions {
            font_size_pt: f64::from(font_size_pt),
            ..ShapingOptions::default()
        };
        if let Ok(shaped) = shape_run(ctx.fonts, slice, &fallback, false, sr.script, &opts) {
            text_w += shaped.width_pt;
            max_asc = max_asc.max(shaped.ascent_pt);
            max_desc = max_desc.max(shaped.descent_pt);
            shaped_runs.push(shaped);
        }
    }

    let pill_w = (text_w + 6.0).clamp(14.0, 38.0);
    let pill_h = (max_asc + max_desc + 2.5).clamp(9.0, 13.0);
    let pill_x0 = if place_right {
        (bar_x0 + bar_w + 4.0).min((page_width_pt - pill_w - 1.5).max(1.5))
    } else {
        (bar_x0 - pill_w - 6.0).max(1.5)
    };
    let mut pill_y0 = bar_y0.max(1.0);
    for &(oy0, oy1) in occupied_pills.iter() {
        if pill_y0 < oy1 + 1.0 && pill_y0 + pill_h > oy0 - 1.0 {
            pill_y0 = (oy1 + 1.5).min((page_height_pt - pill_h - 1.0).max(1.0));
        }
    }
    occupied_pills.push((pill_y0, pill_y0 + pill_h));

    let pill_rect = kurbo::Rect::new(pill_x0, pill_y0, pill_x0 + pill_w, pill_y0 + pill_h);
    let pill_bg = if ctx.options.dark_canvas {
        Rgba8::rgba(accent.r / 4, accent.g / 4, accent.b / 4, 235)
    } else {
        Rgba8::rgba(255, 255, 255, 238)
    };
    list.push(DisplayCommand::FillRect {
        rect: pill_rect,
        color: pill_bg,
    });
    list.push(DisplayCommand::StrokeRect {
        rect: pill_rect,
        color: accent,
        width_pt: 0.6,
    });
    let mut pen_x = pill_x0 + ((pill_w - text_w) * 0.5).max(2.0);
    let baseline_y = pill_y0 + (pill_h + max_asc - max_desc) * 0.5;
    for shaped in shaped_runs {
        emit_shaped_watermark_run(&shaped, pen_x, baseline_y, font_size_pt, accent, list);
        pen_x += shaped.width_pt;
    }
}

fn emit_direct_override_indicators(
    para: &ParagraphBox,
    page_height_pt: f64,
    accent: Rgba8,
    tag_rect: kurbo::Rect,
    list: &mut PageDisplayList,
) {
    let badge = kurbo::Rect::new(
        (tag_rect.x1 - 2.5).max(tag_rect.x0),
        tag_rect.y0,
        tag_rect.x1,
        (tag_rect.y0 + 2.5).min(tag_rect.y1),
    );
    fill_positive_rect(badge, accent, list);

    let mut emitted_line = false;
    for line in para.lines.iter() {
        let Some((x0, x1)) = resolve_line_rule_span(line, para) else {
            continue;
        };
        if !line.baseline_y_pt.is_finite() || x1 <= x0 + 1.0 {
            continue;
        }
        let y =
            (line.baseline_y_pt + line.descent_pt.max(1.5)).min((page_height_pt - 1.0).max(1.0));
        let mut path = kurbo::BezPath::new();
        path.move_to((x0, y));
        path.line_to((x1, y));
        list.push(DisplayCommand::StrokePathStyled {
            path,
            color: accent,
            width_pt: 0.75,
            dash: StrokeDash::Dotted,
        });
        emitted_line = true;
    }
    if !emitted_line
        && let Some((x0, x1)) = finite_rect_x_span(para.content_rect)
        && para.empty_baseline_y_pt.is_finite()
    {
        let y = (para.empty_baseline_y_pt + 2.0).min((page_height_pt - 1.0).max(1.0));
        let mut path = kurbo::BezPath::new();
        path.move_to((x0, y));
        path.line_to((x1, y));
        list.push(DisplayCommand::StrokePathStyled {
            path,
            color: accent,
            width_pt: 0.75,
            dash: StrokeDash::Dotted,
        });
    }
}

fn paragraph_has_direct_formatting(pkg: &OoxmlPackage, para: &ParagraphBox) -> bool {
    let Some(part) = pkg.part(&para.part_id) else {
        return false;
    };
    let Some(p_elem) = find_element_in_part(part, para.paragraph_id) else {
        return false;
    };
    element_has_direct_ppr_override(p_elem) || element_has_direct_rpr_override(p_elem, 0)
}

fn is_ignored_ppr_child(local: &str) -> bool {
    matches!(local, "pStyle" | "rPr" | "sectPr" | "pPrChange")
}

fn is_ignored_rpr_child(local: &str) -> bool {
    matches!(local, "rStyle" | "rPrChange" | "noProof" | "lang")
}

fn element_has_direct_ppr_override(p_elem: &OoxmlElement) -> bool {
    for child in &p_elem.children {
        let Some(ppr) = child.as_element() else {
            continue;
        };
        if !ppr.is_wml("pPr") {
            continue;
        }
        for prop in &ppr.children {
            let Some(el) = prop.as_element() else {
                continue;
            };
            if el.is_wml("rPr") {
                if el
                    .children
                    .iter()
                    .filter_map(|c| c.as_element())
                    .any(|r| !is_ignored_rpr_child(&r.local_name))
                {
                    return true;
                }
            } else if !is_ignored_ppr_child(&el.local_name) {
                return true;
            }
        }
    }
    false
}

fn element_has_direct_rpr_override(elem: &OoxmlElement, depth: usize) -> bool {
    if depth >= MAX_BLOCK_DEPTH {
        return false;
    }
    for child in &elem.children {
        let Some(ce) = child.as_element() else {
            continue;
        };
        if ce.is_wml("r") {
            for r_child in &ce.children {
                if let Some(rpr) = r_child.as_element()
                    && rpr.is_wml("rPr")
                    && rpr
                        .children
                        .iter()
                        .filter_map(|c| c.as_element())
                        .any(|prop| !is_ignored_rpr_child(&prop.local_name))
                {
                    return true;
                }
            }
        } else if !ce.is_wml("pPr") && element_has_direct_rpr_override(ce, depth + 1) {
            return true;
        }
    }
    false
}

fn paint_floating_anchors(
    ctx: &mut PaintCtx<'_>,
    anchors: &[AnchorPlacement],
    behind_doc: bool,
    list: &mut PageDisplayList,
) -> Result<(), PaintError> {
    for anchor in anchors {
        if anchor.behind_doc == behind_doc
            && let Some(drawing) = &anchor.drawing
        {
            paint_drawing_box(ctx, drawing, 0, list)?;
        }
    }
    Ok(())
}

fn paint_watermark(
    wm: &WatermarkBox,
    fonts: &FontRegistry,
    dark_canvas: bool,
    list: &mut PageDisplayList,
) -> Result<(), PaintError> {
    if wm.text.is_empty() || wm.font_size_pt <= 0.0 || !wm.font_size_pt.is_finite() {
        return Ok(());
    }
    let fallback = FontFallbackSpec {
        ascii: Some(wm.font_family.as_ref()),
        h_ansi: Some(wm.font_family.as_ref()),
        ..FontFallbackSpec::default()
    };
    let script_runs = segment_paragraph_runs(&wm.text, false, &fallback);
    if script_runs.is_empty() {
        return Ok(());
    }

    let mut shaped_runs = Vec::with_capacity(script_runs.len());
    let mut total_w = 0.0_f64;
    let mut max_asc = 0.0_f64;
    let mut max_desc = 0.0_f64;
    for sr in script_runs {
        let slice = &wm.text[sr.byte_range];
        let is_rtl = (sr.bidi_level % 2) == 1;
        let opts = ShapingOptions {
            font_size_pt: f64::from(wm.font_size_pt),
            ..ShapingOptions::default()
        };
        let shaped = shape_run(fonts, slice, &fallback, is_rtl, sr.script, &opts)
            .map_err(|err| PaintError::FontShaping(err.to_string()))?;
        total_w += shaped.width_pt;
        max_asc = max_asc.max(shaped.ascent_pt);
        max_desc = max_desc.max(shaped.descent_pt);
        shaped_runs.push(shaped);
    }

    let center = wm.rect.center();
    let start_x = center.x - total_w * 0.5;
    let baseline_y = center.y + (max_asc - max_desc) * 0.5;
    let color = adapt_color_for_dark_canvas(rgb_to_rgba8(wm.color), dark_canvas);
    let has_rotation = wm.rotation_deg.abs() > 1e-6;
    let opacity = wm.opacity.clamp(0.0, 1.0);
    let has_opacity = opacity < 1.0 - f32::EPSILON;

    if has_rotation {
        let rot = kurbo::Affine::translate((center.x, center.y))
            * kurbo::Affine::rotate(wm.rotation_deg.to_radians())
            * kurbo::Affine::translate((-center.x, -center.y));
        list.push(DisplayCommand::PushTransform(rot));
    }
    if has_opacity {
        list.push(DisplayCommand::PushOpacity(opacity));
    }

    let mut pen_x = start_x;
    for shaped in shaped_runs {
        emit_shaped_watermark_run(&shaped, pen_x, baseline_y, wm.font_size_pt, color, list);
        pen_x += shaped.width_pt;
    }

    if has_opacity {
        list.push(DisplayCommand::PopOpacity);
    }
    if has_rotation {
        list.push(DisplayCommand::PopTransform);
    }
    Ok(())
}

fn emit_shaped_watermark_run(
    shaped: &rocx_fonts::ShapedRun,
    start_x: f64,
    baseline_y: f64,
    size_pt: f32,
    color: Rgba8,
    list: &mut PageDisplayList,
) {
    if shaped.font_spans.is_empty() {
        let mut glyph_x = start_x;
        let mut glyphs = Vec::with_capacity(shaped.glyphs.len());
        for g in &shaped.glyphs {
            glyphs.push(PositionedGlyph {
                glyph_id: g.glyph_id,
                x: (glyph_x + g.x_offset_pt) as f32,
                y: (baseline_y - g.y_offset_pt) as f32,
            });
            glyph_x += g.x_advance_pt;
        }
        push_glyph_run(
            shaped.font_key.0,
            size_pt,
            color,
            pack_synthesis_flags(shaped.synthesis),
            &[],
            glyphs,
            list,
        );
        return;
    }
    let mut span_cursor = start_x;
    for span in &shaped.font_spans {
        let slice = shaped
            .glyphs
            .get(span.glyph_start..span.glyph_end)
            .unwrap_or(&[]);
        if slice.is_empty() {
            continue;
        }
        let mut glyphs = Vec::with_capacity(slice.len());
        for g in slice {
            glyphs.push(PositionedGlyph {
                glyph_id: g.glyph_id,
                x: (span_cursor + g.x_offset_pt) as f32,
                y: (baseline_y - g.y_offset_pt) as f32,
            });
            span_cursor += g.x_advance_pt;
        }
        push_glyph_run(
            span.font_key.0,
            size_pt,
            color,
            pack_synthesis_flags(span.synthesis),
            &[],
            glyphs,
            list,
        );
    }
}

fn find_para_shading(para: &ParagraphBox) -> Option<&ShadingBox> {
    para.shadings
        .iter()
        .find(|s| s.kind == ShadingKind::Paragraph && s.rect.width() > 0.0 && s.rect.height() > 0.0)
}

fn paint_blocks(
    ctx: &mut PaintCtx<'_>,
    blocks: &[BlockBox],
    depth: usize,
    list: &mut PageDisplayList,
) -> Result<(), PaintError> {
    if depth >= MAX_BLOCK_DEPTH {
        return Ok(());
    }
    let mut idx = 0usize;
    while idx < blocks.len() {
        if let BlockBox::Paragraph(first_para) = &blocks[idx]
            && let Some(first_sh) = find_para_shading(first_para)
        {
            let mut cur_y0 = first_sh.rect.y0;
            let mut cur_y1 = first_sh.rect.y1;
            let mut end = idx + 1;
            while end < blocks.len() {
                let BlockBox::Paragraph(next_para) = &blocks[end] else {
                    break;
                };
                let Some(next_sh) = find_para_shading(next_para) else {
                    break;
                };
                if next_sh.color != first_sh.color
                    || next_sh.pattern != first_sh.pattern
                    || (next_sh.rect.x0 - first_sh.rect.x0).abs() > 0.05
                    || (next_sh.rect.x1 - first_sh.rect.x1).abs() > 0.05
                    || next_sh.rect.y0 < cur_y0 - 0.05
                    || next_sh.rect.y0 > cur_y1 + 0.05
                {
                    break;
                }
                cur_y0 = cur_y0.min(next_sh.rect.y0);
                cur_y1 = cur_y1.max(next_sh.rect.y1);
                end += 1;
            }
            if end - idx >= 2 {
                let merged_rect =
                    kurbo::Rect::new(first_sh.rect.x0, cur_y0, first_sh.rect.x1, cur_y1);
                paint_shading_box(
                    merged_rect,
                    first_sh.color,
                    first_sh.pattern,
                    ctx.options.dark_canvas,
                    ctx.diagnostics.as_mut(),
                    list,
                );
                for blk in &blocks[idx..end] {
                    if let BlockBox::Paragraph(para) = blk {
                        paint_paragraph(ctx, para, depth, true, list)?;
                    }
                }
                idx = end;
                continue;
            }
        }
        match &blocks[idx] {
            BlockBox::Paragraph(para) => paint_paragraph(ctx, para, depth, false, list)?,
            BlockBox::Table(table) => paint_table(ctx, table, depth, list)?,
            BlockBox::SubDocument(subdoc) => paint_subdocument(ctx, subdoc, list),
        }
        idx += 1;
    }
    Ok(())
}

fn format_subdocument_card_label(subdoc: &SubDocumentBox) -> String {
    let char_count = subdoc.target_path.chars().count();
    let target = if char_count > 68 {
        let prefix: String = subdoc.target_path.chars().take(65).collect();
        format!("{prefix}...")
    } else {
        subdoc.target_path.clone()
    };
    if subdoc.locked {
        format!("Subdocument (Locked): {target} [{}]", subdoc.rel_id)
    } else {
        format!("Subdocument: {target} [{}]", subdoc.rel_id)
    }
}

fn paint_subdocument(ctx: &mut PaintCtx<'_>, subdoc: &SubDocumentBox, list: &mut PageDisplayList) {
    let r = subdoc.rect;
    if !r.x0.is_finite() || !r.y0.is_finite() || r.width() <= 2.0 || r.height() <= 2.0 {
        return;
    }
    let start_idx = list.commands.len();
    if let Some(sem) = ctx.semantics.as_mut() {
        sem.begin_scope(PdfBlockRole::Paragraph, start_idx, None);
    }

    let dark = ctx.options.dark_canvas;
    let (fill, border, accent) = match (subdoc.locked, dark) {
        (true, true) => (
            Rgba8::rgba(52, 44, 34, 232),
            Rgba8::rgba(217, 166, 78, 220),
            Rgba8::rgba(245, 158, 11, 235),
        ),
        (true, false) => (
            Rgba8::rgba(254, 249, 239, 240),
            Rgba8::rgba(217, 155, 56, 220),
            Rgba8::rgba(217, 119, 6, 225),
        ),
        (false, true) => (
            Rgba8::rgba(36, 44, 58, 232),
            Rgba8::rgba(110, 148, 198, 220),
            Rgba8::rgba(96, 165, 250, 235),
        ),
        (false, false) => (
            Rgba8::rgba(244, 247, 251, 240),
            Rgba8::rgba(148, 163, 184, 220),
            Rgba8::rgba(37, 99, 235, 220),
        ),
    };
    let text_color = adapt_color_for_dark_canvas(Rgba8::rgb(0x1E, 0x29, 0x3B), dark);

    fill_positive_rect(r, fill, list);
    list.push(DisplayCommand::StrokeRect {
        rect: r,
        color: border,
        width_pt: 0.75,
    });
    fill_positive_rect(
        kurbo::Rect::new(r.x0, r.y0, (r.x0 + 3.5).min(r.x1), r.y1),
        accent,
        list,
    );

    let label = format_subdocument_card_label(subdoc);
    let font_size_pt = 9.0_f32;
    let (shaped_runs, _, max_asc, max_desc) = shape_ui_label_runs(ctx.fonts, &label, font_size_pt);
    if !shaped_runs.is_empty() {
        let mut pen_x = r.x0 + 10.0;
        let baseline_y = r.y0 + (r.height() + max_asc - max_desc) * 0.5;
        let max_x = r.x1 - 6.0;
        for shaped in shaped_runs {
            if pen_x >= max_x {
                break;
            }
            emit_shaped_watermark_run(&shaped, pen_x, baseline_y, font_size_pt, text_color, list);
            pen_x += shaped.width_pt;
        }
    }

    if let Some(sem) = ctx.semantics.as_mut() {
        sem.end_scope(PdfBlockRole::Paragraph, list.commands.len());
    }
}

fn format_table_alt_text(
    caption: Option<&str>,
    description: Option<&str>,
) -> Option<Arc<str>> {
    match (
        caption.map(str::trim).filter(|s| !s.is_empty()),
        description.map(str::trim).filter(|s| !s.is_empty()),
    ) {
        (Some(c), Some(d)) => Some(Arc::from(format!("{c}: {d}"))),
        (Some(c), None) => Some(Arc::from(c)),
        (None, Some(d)) => Some(Arc::from(d)),
        (None, None) => None,
    }
}

fn paint_table(
    ctx: &mut PaintCtx<'_>,
    table: &TableBox,
    depth: usize,
    list: &mut PageDisplayList,
) -> Result<(), PaintError> {
    let tbl_start = list.commands.len();
    if let Some(sem) = ctx.semantics.as_mut() {
        let alt = format_table_alt_text(table.caption.as_deref(), table.description.as_deref());
        sem.begin_scope(PdfBlockRole::Table, tbl_start, alt);
    }
    let dark_canvas = ctx.options.dark_canvas;
    for sh in table.shadings.iter() {
        paint_shading_box(sh.rect, sh.color, sh.pattern, dark_canvas, ctx.diagnostics.as_mut(), list);
    }
    for row in table.rows.iter() {
        let row_start = list.commands.len();
        let is_header = row.is_repeated_header
            || ctx
                .semantics
                .as_ref()
                .is_some_and(|sem| sem.is_table_header_row(&table.part_id, row.node_id));
        if let Some(sem) = ctx.semantics.as_mut() {
            sem.begin_scope(PdfBlockRole::TableRow, row_start, None);
        }
        for cell in row.cells.iter() {
            let cell_start = list.commands.len();
            if let Some(sem) = ctx.semantics.as_mut() {
                sem.begin_scope(PdfBlockRole::TableCell { is_header }, cell_start, None);
            }
            paint_table_cell_revision_overlay(cell, dark_canvas, list);
            paint_blocks(ctx, &cell.blocks, depth + 1, list)?;
            if let Some(sem) = ctx.semantics.as_mut() {
                sem.end_scope(PdfBlockRole::TableCell { is_header }, list.commands.len());
            }
        }
        if let Some(sem) = ctx.semantics.as_mut() {
            sem.end_scope(PdfBlockRole::TableRow, list.commands.len());
        }
    }
    let suppress_shadow = suppresses_page_chrome(ctx.view_mode);
    for border in table.borders.iter() {
        paint_border_box(border, suppress_shadow, dark_canvas, ctx.diagnostics.as_mut(), list);
    }
    if let Some(sem) = ctx.semantics.as_mut() {
        sem.end_scope(PdfBlockRole::Table, list.commands.len());
    }
    Ok(())
}

fn span_overlaps_inline_sdt(controls: &[SdtControlBox], start: u32, len: u32) -> bool {
    let end = start.saturating_add(len);
    controls.iter().any(|c| {
        c.utf16_range
            .is_some_and(|(s, e)| s < e && start < e && end > s)
    })
}

fn run_is_placeholder(controls: &[SdtControlBox], run: &PositionedRun) -> bool {
    let run_end = run.utf16_start.saturating_add(run.utf16_len);
    controls.iter().any(|c| {
        c.is_placeholder
            && match c.utf16_range {
                None => true,
                Some((s, e)) => s < e && run.utf16_start < e && run_end > s,
            }
    })
}

fn placeholder_ink_color(dark_canvas: bool) -> Rgba8 {
    if dark_canvas {
        Rgba8::rgba(160, 168, 180, 220)
    } else {
        Rgba8::rgba(118, 124, 134, 230)
    }
}

fn paint_paragraph(
    ctx: &mut PaintCtx<'_>,
    para: &ParagraphBox,
    depth: usize,
    skip_para_shading: bool,
    list: &mut PageDisplayList,
) -> Result<(), PaintError> {
    let suppress_shadow = suppresses_page_chrome(ctx.view_mode);
    let dark_canvas = ctx.options.dark_canvas;
    let para_start = list.commands.len();
    let has_block_form = para.sdt_controls.iter().any(|c| c.utf16_range.is_none());
    let para_role = ctx.semantics.as_mut().map(|sem| sem.paragraph_role(para));
    if let (Some(sem), Some(role)) = (ctx.semantics.as_mut(), para_role) {
        if has_block_form {
            sem.begin_scope(PdfBlockRole::Form, para_start, None);
        }
        sem.begin_scope(role, para_start, None);
    }
    for sh in para.shadings.iter() {
        if skip_para_shading && sh.kind == ShadingKind::Paragraph {
            continue;
        }
        paint_shading_box(sh.rect, sh.color, sh.pattern, dark_canvas, ctx.diagnostics.as_mut(), list);
    }
    for border in para.borders.iter() {
        paint_border_box(border, suppress_shadow, dark_canvas, ctx.diagnostics.as_mut(), list);
    }
    for line in para.lines.iter() {
        paint_paragraph_line(ctx, para, line, has_block_form, depth, list)?;
    }
    if let (Some(sem), Some(role)) = (ctx.semantics.as_mut(), para_role) {
        let end_idx = list.commands.len();
        sem.end_scope(role, end_idx);
        if has_block_form {
            sem.end_scope(PdfBlockRole::Form, end_idx);
        }
    }
    Ok(())
}

fn paint_paragraph_line(
    ctx: &mut PaintCtx<'_>,
    para: &ParagraphBox,
    line: &LineBox,
    has_block_form: bool,
    depth: usize,
    list: &mut PageDisplayList,
) -> Result<(), PaintError> {
    let suppress_shadow = suppresses_page_chrome(ctx.view_mode);
    let dark_canvas = ctx.options.dark_canvas;
    for sh in line.shadings.iter() {
        paint_shading_box(sh.rect, sh.color, sh.pattern, dark_canvas, ctx.diagnostics.as_mut(), list);
    }
    if ctx.view_mode != DocumentViewMode::Outline && ctx.options.visual_aids.show_language_tags {
        paint_line_language_backgrounds(ctx, line, list);
    }
    let line_link_floor = ctx
        .semantics
        .as_ref()
        .map_or(0, SemanticCollector::link_count);
    if let Some(bullet_img) = line.list_bullet_image.as_deref() {
        paint_list_bullet_image(ctx, bullet_img, list)?;
    }
    for run in line.runs.iter() {
        let inline_form = !has_block_form
            && (run.kind == PositionedRunKind::SdtControl
                || span_overlaps_inline_sdt(&para.sdt_controls, run.utf16_start, run.utf16_len));
        let muted_ph = ctx.options.show_form_chrome && run_is_placeholder(&para.sdt_controls, run);
        let run_start = list.commands.len();
        if inline_form && let Some(sem) = ctx.semantics.as_mut() {
            sem.begin_scope(PdfBlockRole::Form, run_start, None);
        }
        let mut env = RunPaintEnv {
            options: ctx.options,
            fonts: Some(ctx.fonts),
            semantics: ctx.semantics.as_mut(),
            active_warp: ctx.active_text_warp.as_mut(),
        };
        paint_run_inner(
            &mut env,
            run,
            line.vertical_mode,
            line_link_floor,
            muted_ph,
            list,
        );
        if inline_form && let Some(sem) = ctx.semantics.as_mut() {
            sem.end_scope(PdfBlockRole::Form, list.commands.len());
        }
    }
    for ib in line.inline_borders.iter() {
        paint_border_box(ib, suppress_shadow, dark_canvas, ctx.diagnostics.as_mut(), list);
    }
    for tl in line.tab_leaders.iter() {
        paint_tab_leader(tl, line.vertical_mode.is_vertical_flow(), dark_canvas, list);
    }
    for spacer in line.spacers.iter() {
        paint_paragraph_spacer(ctx, para, spacer, has_block_form, depth, list)?;
    }
    Ok(())
}

fn paint_paragraph_spacer(
    ctx: &mut PaintCtx<'_>,
    para: &ParagraphBox,
    spacer: &rocx_layout::InlineSpacerBox,
    has_block_form: bool,
    depth: usize,
    list: &mut PageDisplayList,
) -> Result<(), PaintError> {
    let sp_form = !has_block_form
        && spacer.utf16_len > 0
        && span_overlaps_inline_sdt(&para.sdt_controls, spacer.utf16_start, spacer.utf16_len);
    let sp_start = list.commands.len();
    if sp_form && let Some(sem) = ctx.semantics.as_mut() {
        sem.begin_scope(PdfBlockRole::Form, sp_start, None);
    }
    match &spacer.kind {
        rocx_layout::InlineSpacerKind::InlineDrawing(Some(db)) => {
            paint_drawing_box(ctx, db, depth + 1, list)?;
        }
        rocx_layout::InlineSpacerKind::AttachmentCard(card) => {
            paint_attachment_card(card, false, ctx.options.dark_canvas, list);
        }
        rocx_layout::InlineSpacerKind::Equation(Some(mb)) => {
            paint_math_box(ctx, mb, list);
        }
        rocx_layout::InlineSpacerKind::Ruby(Some(rb)) => {
            paint_ruby_box(ctx, rb, list);
        }
        _ => {}
    }
    if sp_form && let Some(sem) = ctx.semantics.as_mut() {
        sem.end_scope(PdfBlockRole::Form, list.commands.len());
    }
    Ok(())
}

#[cfg(test)]
fn paint_run(
    ctx: &mut PaintCtx<'_>,
    run: &PositionedRun,
    line_link_floor: usize,
    list: &mut PageDisplayList,
) {
    let mut env = RunPaintEnv {
        options: ctx.options,
        fonts: Some(ctx.fonts),
        semantics: ctx.semantics.as_mut(),
        active_warp: ctx.active_text_warp.as_mut(),
    };
    paint_run_inner(
        &mut env,
        run,
        VerticalLayoutMode::Horizontal,
        line_link_floor,
        false,
        list,
    );
}

pub(crate) fn positioned_run_page_rect(
    run: &PositionedRun,
    is_vertical_flow: bool,
) -> Option<kurbo::Rect> {
    if !run.x_pt.is_finite()
        || !run.baseline_y_pt.is_finite()
        || !run.width_pt.is_finite()
        || run.width_pt <= 0.0
    {
        return None;
    }
    let asc = run.ascent_pt.max(0.0);
    let desc = run.descent_pt.max(0.0);
    if !is_vertical_flow {
        return Some(kurbo::Rect::new(
            run.x_pt,
            run.baseline_y_pt - asc,
            run.x_pt + run.width_pt,
            run.baseline_y_pt + desc,
        ));
    }
    Some(match run.vertical_orientation {
        VerticalRunOrientation::Horizontal => kurbo::Rect::new(
            run.x_pt,
            run.baseline_y_pt - asc,
            run.x_pt + run.width_pt,
            run.baseline_y_pt + desc,
        ),
        VerticalRunOrientation::RotatedCw90 => kurbo::Rect::new(
            run.x_pt - desc,
            run.baseline_y_pt,
            run.x_pt + asc,
            run.baseline_y_pt + run.width_pt,
        ),
        VerticalRunOrientation::RotatedCcw90 => kurbo::Rect::new(
            run.x_pt - asc,
            run.baseline_y_pt - run.width_pt,
            run.x_pt + desc,
            run.baseline_y_pt,
        ),
        VerticalRunOrientation::UprightVertical => {
            let half_w = 0.5 * (asc + desc).max(f64::from(run.font_size_pt));
            kurbo::Rect::new(
                run.x_pt - half_w,
                run.baseline_y_pt,
                run.x_pt + half_w,
                run.baseline_y_pt + run.width_pt,
            )
        }
    })
}

struct RunPaintEnv<'a, 's> {
    options: &'a PaintOptions,
    fonts: Option<&'a FontRegistry>,
    semantics: Option<&'a mut SemanticCollector<'s>>,
    active_warp: Option<&'a mut WordArtWarpContext>,
}

fn emit_run_glyphs_with_effects(
    env: &mut RunPaintEnv<'_, '_>,
    run: &PositionedRun,
    glyphs: &[PositionedGlyph],
    color: Rgba8,
    list: &mut PageDisplayList,
) -> Option<usize> {
    let dark_canvas = env.options.dark_canvas;
    if let (Some(warp_ctx), Some(fonts)) = (env.active_warp.as_deref_mut(), env.fonts) {
        return paint_warped_run(warp_ctx, fonts, run, glyphs, color, dark_canvas, list);
    }
    if let Some(fonts) = env.fonts {
        let input = RunEffectPaintInput {
            run,
            glyphs,
            base_color: color,
            fonts,
            dark_canvas,
        };
        return paint_styled_glyph_run(&input, list);
    }
    let cmd_idx = list.commands.len();
    push_glyph_run(
        run.font_key.0,
        run.font_size_pt,
        color,
        pack_synthesis_flags(run.synthesis),
        run.variation_coords(),
        glyphs.to_vec(),
        list,
    );
    (list.commands.len() > cmd_idx).then_some(cmd_idx)
}

fn paint_run_inner(
    env: &mut RunPaintEnv<'_, '_>,
    run: &PositionedRun,
    line_vertical_mode: VerticalLayoutMode,
    line_link_floor: usize,
    muted_placeholder: bool,
    list: &mut PageDisplayList,
) {
    if run.kind == PositionedRunKind::Hidden {
        return;
    }
    let dark_canvas = env.options.dark_canvas;
    let cmd_start = list.commands.len();
    let active_rev = (env.options.markup_mode == MarkupViewMode::AllMarkup)
        .then_some(run.revision_decoration)
        .flatten();
    let color = if muted_placeholder && active_rev.is_none() {
        placeholder_ink_color(dark_canvas)
    } else {
        adapt_color_for_dark_canvas(
            revision_glyph_color(rgb_to_rgba8(run.color), active_rev),
            dark_canvas,
        )
    };
    let shift = if run.baseline_shift_pt.is_finite() {
        run.baseline_shift_pt
    } else {
        0.0
    };
    let is_vflow = line_vertical_mode.is_vertical_flow();
    if is_vflow && run.vertical_orientation.is_rotated() {
        paint_rotated_vertical_run(env, run, active_rev, color, shift, list);
    } else if is_vflow && run.vertical_orientation == VerticalRunOrientation::UprightVertical {
        paint_upright_vertical_run(env, run, active_rev, color, shift, list);
    } else if !is_vflow
        && line_vertical_mode == VerticalLayoutMode::HorizontalRotatedCcw
        && run.vertical_orientation == VerticalRunOrientation::RotatedCcw90
    {
        paint_lrtbv_rotated_run(env, run, active_rev, color, shift, list);
    } else {
        let is_warped = env.active_warp.is_some();
        if let Some(dec) = active_rev {
            paint_revision_format_tint(run, dec, shift, dark_canvas, list);
        }
        if !run.glyphs.is_empty() {
            let glyphs: Vec<PositionedGlyph> = run
                .glyphs
                .iter()
                .map(|g| PositionedGlyph {
                    glyph_id: g.glyph_id,
                    x: g.x_pt,
                    y: g.y_pt - shift,
                })
                .collect();
            if let Some(glyph_cmd_idx) = emit_run_glyphs_with_effects(env, run, &glyphs, color, list)
                && let Some(sem) = env.semantics.as_deref_mut()
            {
                sem.record_glyph_run(run, glyph_cmd_idx);
            }
        }
        if !is_warped {
            paint_run_decorations(run, color, shift, dark_canvas, list);
            paint_emphasis_marks_horizontal(run, color, shift, list);
        }
        if let Some(dec) = active_rev {
            paint_revision_decoration(run, dec, shift, dark_canvas, list);
        }
    }
    if let Some(sem) = env.semantics.as_deref_mut() {
        sem.record_link_run(run, is_vflow, cmd_start, list.commands.len(), line_link_floor);
    }
}

fn build_local_horizontal_run(run: &PositionedRun) -> PositionedRun {
    let mut local = run.clone();
    local.x_pt = 0.0;
    local.baseline_y_pt = 0.0;
    local.vertical_orientation = VerticalRunOrientation::Horizontal;
    local
}

fn paint_rotated_vertical_run(
    env: &mut RunPaintEnv<'_, '_>,
    run: &PositionedRun,
    active_rev: Option<RevisionDecoration>,
    color: Rgba8,
    shift: f32,
    list: &mut PageDisplayList,
) {
    let dark_canvas = env.options.dark_canvas;
    let is_cw = run.vertical_orientation == VerticalRunOrientation::RotatedCw90;
    let angle = if is_cw {
        std::f64::consts::FRAC_PI_2
    } else {
        -std::f64::consts::FRAC_PI_2
    };
    let bx = run.x_pt;
    let by = run.baseline_y_pt;
    if !(bx.is_finite() && by.is_finite()) {
        return;
    }
    let local = build_local_horizontal_run(run);
    let run_xf = kurbo::Affine::translate((bx, by)) * kurbo::Affine::rotate(angle);
    if env.active_warp.is_some() {
        paint_rotated_vertical_warped(env, run, &local, (bx, by, is_cw, run_xf), (active_rev, color, shift), list);
        return;
    }
    list.push(DisplayCommand::PushTransform(run_xf));
    if let Some(dec) = active_rev {
        paint_revision_format_tint(&local, dec, shift, dark_canvas, list);
    }
    if !run.glyphs.is_empty() {
        let glyphs: Vec<PositionedGlyph> = run
            .glyphs
            .iter()
            .map(|g| {
                let (lx, ly) = rotated_local_xy(bx, by, is_cw, g.x_pt, g.y_pt);
                PositionedGlyph {
                    glyph_id: g.glyph_id,
                    x: lx as f32,
                    y: (ly as f32) - shift,
                }
            })
            .collect();
        if let Some(glyph_cmd_idx) = emit_run_glyphs_with_effects(env, &local, &glyphs, color, list)
            && let Some(sem) = env.semantics.as_deref_mut()
        {
            sem.record_glyph_run(run, glyph_cmd_idx);
        }
    }
    paint_run_decorations(&local, color, shift, dark_canvas, list);
    paint_emphasis_marks_rotated(run, (bx, by, is_cw), color, shift, list);
    if let Some(dec) = active_rev {
        paint_revision_decoration(&local, dec, shift, dark_canvas, list);
    }
    list.push(DisplayCommand::PopTransform);
}

fn rotated_local_xy(bx: f64, by: f64, is_cw: bool, gx: f32, gy: f32) -> (f64, f64) {
    if is_cw {
        (f64::from(gy) - by, bx - f64::from(gx))
    } else {
        (by - f64::from(gy), f64::from(gx) - bx)
    }
}

fn paint_rotated_vertical_warped(
    env: &mut RunPaintEnv<'_, '_>,
    run: &PositionedRun,
    local: &PositionedRun,
    geom: (f64, f64, bool, kurbo::Affine),
    style: (Option<RevisionDecoration>, Rgba8, f32),
    list: &mut PageDisplayList,
) {
    let (bx, by, is_cw, run_xf) = geom;
    let (active_rev, color, shift) = style;
    let dark_canvas = env.options.dark_canvas;
    if let Some(dec) = active_rev {
        list.push(DisplayCommand::PushTransform(run_xf));
        paint_revision_format_tint(local, dec, shift, dark_canvas, list);
        paint_revision_decoration(local, dec, shift, dark_canvas, list);
        list.push(DisplayCommand::PopTransform);
    }
    if let (Some(warp_ctx), Some(fonts)) = (env.active_warp.as_deref_mut(), env.fonts)
        && !run.glyphs.is_empty()
    {
        let mapped: Vec<(u32, kurbo::Affine)> = run
            .glyphs
            .iter()
            .filter(|g| g.x_pt.is_finite() && g.y_pt.is_finite())
            .map(|g| {
                let (lx, ly) = rotated_local_xy(bx, by, is_cw, g.x_pt, g.y_pt);
                let page_xf = run_xf * kurbo::Affine::translate((lx, ly - f64::from(shift)));
                (g.glyph_id, page_xf)
            })
            .collect();
        let input = WarpedGlyphsInput {
            run: local,
            glyphs: &mapped,
            base_color: color,
            dark_canvas,
        };
        if let Some(glyph_cmd_idx) = paint_warped_run_glyphs(warp_ctx, fonts, &input, list)
            && let Some(sem) = env.semantics.as_deref_mut()
        {
            sem.record_glyph_run(run, glyph_cmd_idx);
        }
    }
}

fn paint_upright_vertical_run(
    env: &mut RunPaintEnv<'_, '_>,
    run: &PositionedRun,
    active_rev: Option<RevisionDecoration>,
    color: Rgba8,
    shift: f32,
    list: &mut PageDisplayList,
) {
    let dark_canvas = env.options.dark_canvas;
    let is_warped = env.active_warp.is_some();
    if let Some(dec) = active_rev
        && matches!(
            dec.kind,
            RevisionKind::FormatChange | RevisionKind::TableCellMerge
        )
        && let Some(rect) = positioned_run_page_rect(run, true)
    {
        let rev_color =
            adapt_color_for_dark_canvas(author_markup_color(dec.author_color), dark_canvas);
        fill_positive_rect(
            rect,
            Rgba8::rgba(rev_color.r, rev_color.g, rev_color.b, FORMAT_CHANGE_TINT_ALPHA),
            list,
        );
    }
    if !run.glyphs.is_empty() {
        let glyphs: Vec<PositionedGlyph> = run
            .glyphs
            .iter()
            .map(|g| PositionedGlyph {
                glyph_id: g.glyph_id,
                x: g.x_pt + shift,
                y: g.y_pt,
            })
            .collect();
        if let Some(glyph_cmd_idx) = emit_run_glyphs_with_effects(env, run, &glyphs, color, list)
            && let Some(sem) = env.semantics.as_deref_mut()
        {
            sem.record_glyph_run(run, glyph_cmd_idx);
        }
    }
    let has_line_deco =
        !is_warped && (run.underline != UnderlineStyle::None || run.strike || run.double_strike);
    if (has_line_deco || active_rev.is_some())
        && run.width_pt > 0.0
        && run.x_pt.is_finite()
        && run.baseline_y_pt.is_finite()
    {
        let size = f64::from(run.font_size_pt.max(1.0));
        let local = build_local_horizontal_run(run);
        let origin = (run.x_pt + size * 0.28, run.baseline_y_pt + run.width_pt);
        list.push(DisplayCommand::PushTransform(
            kurbo::Affine::translate(origin) * kurbo::Affine::rotate(-std::f64::consts::FRAC_PI_2),
        ));
        if has_line_deco {
            paint_run_decorations(&local, color, shift, dark_canvas, list);
        }
        if let Some(dec) = active_rev {
            paint_revision_decoration(&local, dec, shift, dark_canvas, list);
        }
        list.push(DisplayCommand::PopTransform);
    }
    if !is_warped {
        paint_emphasis_marks_upright_vertical(run, color, shift, list);
    }
}

fn paint_lrtbv_rotated_run(
    env: &mut RunPaintEnv<'_, '_>,
    run: &PositionedRun,
    active_rev: Option<RevisionDecoration>,
    color: Rgba8,
    shift: f32,
    list: &mut PageDisplayList,
) {
    let dark_canvas = env.options.dark_canvas;
    if let Some(dec) = active_rev {
        paint_revision_format_tint(run, dec, shift, dark_canvas, list);
    }
    let size = f64::from(run.font_size_pt.max(1.0));
    if env.active_warp.is_some() {
        if let (Some(warp_ctx), Some(fonts)) = (env.active_warp.as_deref_mut(), env.fonts)
            && !run.glyphs.is_empty()
        {
            let mapped: Vec<(u32, kurbo::Affine)> = run
                .glyphs
                .iter()
                .filter(|g| g.x_pt.is_finite() && g.y_pt.is_finite())
                .map(|g| {
                    let half_adv = f64::from(g.advance_pt).max(size * 0.5) * 0.5;
                    let gx = f64::from(g.x_pt);
                    let gy = f64::from(g.y_pt) - f64::from(shift);
                    let cx = gx + half_adv;
                    let cy = gy - size * 0.35;
                    let page_xf = kurbo::Affine::translate((cx, cy))
                        * kurbo::Affine::rotate(-std::f64::consts::FRAC_PI_2)
                        * kurbo::Affine::translate((-half_adv, size * 0.35));
                    (g.glyph_id, page_xf)
                })
                .collect();
            let input = WarpedGlyphsInput {
                run,
                glyphs: &mapped,
                base_color: color,
                dark_canvas,
            };
            if let Some(glyph_cmd_idx) = paint_warped_run_glyphs(warp_ctx, fonts, &input, list)
                && let Some(sem) = env.semantics.as_deref_mut()
            {
                sem.record_glyph_run(run, glyph_cmd_idx);
            }
        }
    } else {
        for (idx, g) in run.glyphs.iter().enumerate() {
            let half_adv = f64::from(g.advance_pt).max(size * 0.5) * 0.5;
            let gx = f64::from(g.x_pt);
            let gy = f64::from(g.y_pt) - f64::from(shift);
            let cx = gx + half_adv;
            let cy = gy - size * 0.35;
            list.push(DisplayCommand::PushTransform(
                kurbo::Affine::translate((cx, cy)) * kurbo::Affine::rotate(-std::f64::consts::FRAC_PI_2),
            ));
            let single = [PositionedGlyph {
                glyph_id: g.glyph_id,
                x: (-half_adv) as f32,
                y: (size * 0.35) as f32,
            }];
            if let Some(glyph_cmd_idx) = emit_run_glyphs_with_effects(env, run, &single, color, list)
                && let Some(sem) = env.semantics.as_deref_mut()
            {
                sem.record_single_glyph_from_run(run, idx, glyph_cmd_idx);
            }
            list.push(DisplayCommand::PopTransform);
        }
        paint_run_decorations(run, color, shift, dark_canvas, list);
        paint_emphasis_marks_horizontal(run, color, shift, list);
    }
    if let Some(dec) = active_rev {
        paint_revision_decoration(run, dec, shift, dark_canvas, list);
    }
}

const fn revision_glyph_color(base: Rgba8, rev: Option<RevisionDecoration>) -> Rgba8 {
    let Some(dec) = rev else {
        return base;
    };
    match dec.kind {
        RevisionKind::FormatChange | RevisionKind::NumberingChange | RevisionKind::TableCellMerge => {
            base
        }
        RevisionKind::Insertion
        | RevisionKind::Deletion
        | RevisionKind::MoveFrom
        | RevisionKind::MoveTo
        | RevisionKind::ParagraphMarkInsert
        | RevisionKind::ParagraphMarkDelete
        | RevisionKind::TableRowInsert
        | RevisionKind::TableRowDelete
        | RevisionKind::TableCellInsert
        | RevisionKind::TableCellDelete
        | RevisionKind::CustomXmlInsert
        | RevisionKind::CustomXmlDelete
        | RevisionKind::CustomXmlMoveFrom
        | RevisionKind::CustomXmlMoveTo => author_markup_color(dec.author_color),
    }
}

fn paint_table_cell_revision_overlay(
    cell: &rocx_layout::TableCellBox,
    dark_canvas: bool,
    list: &mut PageDisplayList,
) {
    let Some(dec) = cell.revision_decoration else {
        return;
    };
    let r = cell.rect;
    if !r.x0.is_finite()
        || !r.y0.is_finite()
        || !r.x1.is_finite()
        || !r.y1.is_finite()
        || r.width() <= 0.0
        || r.height() <= 0.0
    {
        return;
    }
    let rev_color = adapt_color_for_dark_canvas(author_markup_color(dec.author_color), dark_canvas);
    let (alpha, dash) = match dec.kind {
        RevisionKind::TableCellInsert => (24u8, StrokeDash::Solid),
        RevisionKind::TableCellDelete => (28u8, StrokeDash::Dashed),
        RevisionKind::TableCellMerge => (20u8, StrokeDash::Dotted),
        _ => (20u8, StrokeDash::Dotted),
    };
    fill_positive_rect(
        r,
        Rgba8::rgba(rev_color.r, rev_color.g, rev_color.b, alpha),
        list,
    );
    let inset = 0.75_f64.min(r.width() * 0.25).min(r.height() * 0.25);
    let inner = kurbo::Rect::new(r.x0 + inset, r.y0 + inset, r.x1 - inset, r.y1 - inset);
    if inner.width() > 0.0 && inner.height() > 0.0 {
        let mut rect_path = kurbo::BezPath::new();
        rect_path.move_to((inner.x0, inner.y0));
        rect_path.line_to((inner.x1, inner.y0));
        rect_path.line_to((inner.x1, inner.y1));
        rect_path.line_to((inner.x0, inner.y1));
        rect_path.close_path();
        list.push(DisplayCommand::StrokePathStyled {
            path: rect_path,
            color: rev_color,
            width_pt: 1.0,
            dash,
        });
    }
    if dec.kind == RevisionKind::TableCellDelete {
        let mut cross = kurbo::BezPath::new();
        cross.move_to((r.x0, r.y0));
        cross.line_to((r.x1, r.y1));
        cross.move_to((r.x0, r.y1));
        cross.line_to((r.x1, r.y0));
        list.push(DisplayCommand::StrokePathStyled {
            path: cross,
            color: rev_color,
            width_pt: 0.75,
            dash: StrokeDash::Solid,
        });
    }
}

fn paint_revision_format_tint(
    run: &PositionedRun,
    dec: RevisionDecoration,
    baseline_shift_pt: f32,
    dark_canvas: bool,
    list: &mut PageDisplayList,
) {
    if !matches!(
        dec.kind,
        RevisionKind::FormatChange | RevisionKind::NumberingChange | RevisionKind::TableCellMerge
    ) || run.width_pt <= 0.0
        || !run.width_pt.is_finite()
        || !run.x_pt.is_finite()
        || !run.baseline_y_pt.is_finite()
    {
        return;
    }
    let rev_color = adapt_color_for_dark_canvas(author_markup_color(dec.author_color), dark_canvas);
    let eff_baseline_y = run.baseline_y_pt - f64::from(baseline_shift_pt);
    let y0 = eff_baseline_y - run.ascent_pt.max(0.0);
    let y1 = eff_baseline_y + run.descent_pt.max(0.0);
    if y0.is_finite() && y1.is_finite() {
        fill_positive_rect(
            kurbo::Rect::new(run.x_pt, y0, run.x_pt + run.width_pt, y1),
            Rgba8::rgba(
                rev_color.r,
                rev_color.g,
                rev_color.b,
                FORMAT_CHANGE_TINT_ALPHA,
            ),
            list,
        );
    }
}

fn paint_revision_decoration(
    run: &PositionedRun,
    dec: RevisionDecoration,
    baseline_shift_pt: f32,
    dark_canvas: bool,
    list: &mut PageDisplayList,
) {
    if run.width_pt <= 0.0
        || !run.width_pt.is_finite()
        || !run.x_pt.is_finite()
        || !run.baseline_y_pt.is_finite()
    {
        return;
    }
    let x0 = run.x_pt;
    let x1 = run.x_pt + run.width_pt;
    let size = f64::from(run.font_size_pt.max(1.0));
    let eff_baseline_y = run.baseline_y_pt - f64::from(baseline_shift_pt);
    let rev_color = adapt_color_for_dark_canvas(author_markup_color(dec.author_color), dark_canvas);
    let base_thick = (size * 0.065).clamp(0.5, 2.5);
    let ul_offset = if run.underline != UnderlineStyle::None {
        1.5
    } else {
        0.0
    };
    let ul_y = eff_baseline_y + (size * 0.14).max(1.2) + ul_offset;
    let strike_y = eff_baseline_y - size * 0.28;

    match dec.kind {
        RevisionKind::Insertion
        | RevisionKind::ParagraphMarkInsert
        | RevisionKind::TableRowInsert
        | RevisionKind::TableCellInsert
        | RevisionKind::CustomXmlInsert => {
            emit_horizontal_styled(
                x0,
                x1,
                ul_y,
                rev_color,
                base_thick as f32,
                StrokeDash::Solid,
                list,
            );
        }
        RevisionKind::Deletion
        | RevisionKind::ParagraphMarkDelete
        | RevisionKind::TableRowDelete
        | RevisionKind::TableCellDelete
        | RevisionKind::CustomXmlDelete => {
            emit_horizontal_styled(
                x0,
                x1,
                strike_y,
                rev_color,
                base_thick as f32,
                StrokeDash::Solid,
                list,
            );
        }
        RevisionKind::MoveTo | RevisionKind::CustomXmlMoveTo => {
            emit_horizontal_styled(
                x0,
                x1,
                ul_y,
                rev_color,
                (base_thick * 2.0) as f32,
                StrokeDash::Double,
                list,
            );
        }
        RevisionKind::MoveFrom | RevisionKind::CustomXmlMoveFrom => {
            emit_horizontal_styled(
                x0,
                x1,
                strike_y,
                rev_color,
                (base_thick * 2.0) as f32,
                StrokeDash::Double,
                list,
            );
        }
        RevisionKind::FormatChange
        | RevisionKind::NumberingChange
        | RevisionKind::TableCellMerge => {
            emit_horizontal_styled(
                x0,
                x1,
                ul_y,
                rev_color,
                base_thick as f32,
                StrokeDash::Dotted,
                list,
            );
        }
    }
}

pub(crate) fn push_glyph_run(
    font_key: u64,
    size_pt: f32,
    color: Rgba8,
    synthesis_flags: u8,
    variations: &[FontVariationCoord],
    glyphs: Vec<PositionedGlyph>,
    list: &mut PageDisplayList,
) {
    if glyphs.is_empty() {
        return;
    }
    if !variations.is_empty() {
        let encoded = variations
            .iter()
            .map(|coord| (u32::from_be_bytes(coord.tag), coord.value))
            .collect();
        list.push(DisplayCommand::DrawGlyphRunVariable(Box::new(
            VariableGlyphRun {
                font_key,
                size_pt,
                color,
                synthesis_flags,
                variations: encoded,
                glyphs,
            },
        )));
    } else if synthesis_flags == 0 {
        list.push(DisplayCommand::DrawGlyphRun {
            font_key,
            size_pt,
            color,
            glyphs,
        });
    } else {
        list.push(DisplayCommand::DrawGlyphRunStyled {
            font_key,
            size_pt,
            color,
            synthesis_flags,
            glyphs,
        });
    }
}

fn paint_run_decorations(
    run: &PositionedRun,
    fg_color: Rgba8,
    baseline_shift_pt: f32,
    dark_canvas: bool,
    list: &mut PageDisplayList,
) {
    if run.width_pt <= 0.0 || !run.width_pt.is_finite() {
        return;
    }
    let x0 = run.x_pt;
    let x1 = run.x_pt + run.width_pt;
    let size = f64::from(run.font_size_pt.max(1.0));
    let eff_baseline_y = run.baseline_y_pt - f64::from(baseline_shift_pt);

    if run.underline != UnderlineStyle::None {
        let ul_color = run.underline_color.map_or(fg_color, |c| {
            adapt_color_for_dark_canvas(rgb_to_rgba8(c), dark_canvas)
        });
        let ul_y = eff_baseline_y + (size * 0.14).max(1.2);
        paint_underline(run.underline, x0, x1, ul_y, size, ul_color, list);
    }

    if run.double_strike {
        let mid_y = eff_baseline_y - size * 0.28;
        let thick = ((size * 0.06).clamp(0.5, 2.0) * 1.8) as f32;
        emit_horizontal_styled(x0, x1, mid_y, fg_color, thick, StrokeDash::Double, list);
    } else if run.strike {
        let y = eff_baseline_y - size * 0.28;
        let thick = (size * 0.06).clamp(0.5, 2.0);
        emit_horizontal_solid(x0, x1, y, fg_color, thick, list);
    }
}

fn paint_underline(
    style: UnderlineStyle,
    x0: f64,
    x1: f64,
    y: f64,
    font_size_pt: f64,
    color: Rgba8,
    list: &mut PageDisplayList,
) {
    let base_thick = (font_size_pt * 0.065).clamp(0.5, 2.5);
    match style {
        UnderlineStyle::None => {}
        UnderlineStyle::Single | UnderlineStyle::Words => {
            emit_horizontal_solid(x0, x1, y, color, base_thick, list);
        }
        UnderlineStyle::Thick => {
            emit_horizontal_solid(x0, x1, y, color, base_thick * 1.8, list);
        }
        UnderlineStyle::Double => {
            emit_horizontal_styled(
                x0,
                x1,
                y,
                color,
                (base_thick * 2.0) as f32,
                StrokeDash::Double,
                list,
            );
        }
        UnderlineStyle::Dotted => {
            emit_horizontal_styled(
                x0,
                x1,
                y,
                color,
                base_thick as f32,
                StrokeDash::Dotted,
                list,
            );
        }
        UnderlineStyle::DottedHeavy => {
            emit_horizontal_styled(
                x0,
                x1,
                y,
                color,
                (base_thick * 1.8) as f32,
                StrokeDash::Dotted,
                list,
            );
        }
        UnderlineStyle::Dash | UnderlineStyle::DashLong => {
            emit_horizontal_styled(
                x0,
                x1,
                y,
                color,
                base_thick as f32,
                StrokeDash::Dashed,
                list,
            );
        }
        UnderlineStyle::DashedHeavy | UnderlineStyle::DashLongHeavy => {
            emit_horizontal_styled(
                x0,
                x1,
                y,
                color,
                (base_thick * 1.8) as f32,
                StrokeDash::Dashed,
                list,
            );
        }
        UnderlineStyle::DotDash | UnderlineStyle::DotDotDash => {
            emit_horizontal_styled(
                x0,
                x1,
                y,
                color,
                base_thick as f32,
                StrokeDash::DashDot,
                list,
            );
        }
        UnderlineStyle::DashDotHeavy | UnderlineStyle::DashDotDotHeavy => {
            emit_horizontal_styled(
                x0,
                x1,
                y,
                color,
                (base_thick * 1.8) as f32,
                StrokeDash::DashDot,
                list,
            );
        }
        UnderlineStyle::Wave => {
            emit_wave_stroke(x0, x1, y, color, base_thick.max(0.75), list);
        }
        UnderlineStyle::WavyHeavy => {
            emit_wave_stroke(x0, x1, y, color, (base_thick * 1.8).max(1.25), list);
        }
        UnderlineStyle::WavyDouble => {
            let stroke_w = (base_thick * 0.8).max(0.55);
            let gap = (base_thick * 1.1).max(1.0);
            emit_wave_stroke(x0, x1, y - gap, color, stroke_w, list);
            emit_wave_stroke(x0, x1, y + gap, color, stroke_w, list);
        }
    }
}

fn emit_wave_stroke(
    x0: f64,
    x1: f64,
    mid_y: f64,
    color: Rgba8,
    width_pt: f64,
    list: &mut PageDisplayList,
) {
    let Some(path) = build_wave_underline_path(x0, x1, mid_y) else {
        return;
    };
    list.push(DisplayCommand::StrokePath {
        path,
        color,
        width_pt,
    });
}

fn build_wave_underline_path(x0: f64, x1: f64, mid_y: f64) -> Option<kurbo::BezPath> {
    if !x0.is_finite() || !x1.is_finite() || !mid_y.is_finite() || x1 <= x0 {
        return None;
    }
    let steps_f = ((x1 - x0) / WAVE_HALF_PERIOD_PT).ceil();
    let mut path = kurbo::BezPath::new();
    if !steps_f.is_finite() || steps_f > MAX_WAVE_HALF_PERIODS {
        path.move_to((x0, mid_y));
        path.line_to((x1, mid_y));
        return Some(path);
    }
    let steps = (steps_f as usize).max(1);
    path.move_to((x0, mid_y));
    for k in 1..=steps {
        let next_x = (x0 + (k as f64) * WAVE_HALF_PERIOD_PT).min(x1);
        let prev_x = x0 + ((k - 1) as f64) * WAVE_HALF_PERIOD_PT;
        let prev_y = wave_y_at(k - 1, mid_y);
        let target_y = wave_y_at(k, mid_y);
        let y = if k == steps && next_x < prev_x + WAVE_HALF_PERIOD_PT {
            let t = ((next_x - prev_x) / WAVE_HALF_PERIOD_PT).clamp(0.0, 1.0);
            prev_y + (target_y - prev_y) * t
        } else {
            target_y
        };
        path.line_to((next_x, y));
    }
    Some(path)
}

const fn wave_y_at(step: usize, mid_y: f64) -> f64 {
    if step == 0 {
        mid_y
    } else if step.is_multiple_of(2) {
        mid_y + WAVE_AMPLITUDE_PT
    } else {
        mid_y - WAVE_AMPLITUDE_PT
    }
}

fn emit_horizontal_solid(
    x0: f64,
    x1: f64,
    y: f64,
    color: Rgba8,
    width_pt: f64,
    list: &mut PageDisplayList,
) {
    let mut path = kurbo::BezPath::new();
    path.move_to((x0, y));
    path.line_to((x1, y));
    list.push(DisplayCommand::StrokePath {
        path,
        color,
        width_pt,
    });
}

fn emit_horizontal_styled(
    x0: f64,
    x1: f64,
    y: f64,
    color: Rgba8,
    width_pt: f32,
    dash: StrokeDash,
    list: &mut PageDisplayList,
) {
    let mut path = kurbo::BezPath::new();
    path.move_to((x0, y));
    path.line_to((x1, y));
    list.push(DisplayCommand::StrokePathStyled {
        path,
        color,
        width_pt,
        dash,
    });
}

fn paint_tab_leader(
    tl: &TabLeaderBox,
    is_vertical_flow: bool,
    dark_canvas: bool,
    list: &mut PageDisplayList,
) {
    if tl.glyph_count == 0
        || !tl.font_size_pt.is_finite()
        || tl.font_size_pt <= 0.0
        || !tl.advance_pt.is_finite()
        || tl.advance_pt <= 0.0
        || !tl.rect.x0.is_finite()
        || !tl.rect.y0.is_finite()
        || !tl.offset_pt.is_finite()
        || !tl.baseline_y_pt.is_finite()
    {
        return;
    }
    let count = tl.glyph_count.min(MAX_TAB_LEADER_GLYPHS);
    let mut glyphs = Vec::with_capacity(count);
    let vert = is_vertical_flow;
    if vert {
        list.push(DisplayCommand::PushTransform(
            kurbo::Affine::translate((tl.baseline_y_pt, tl.rect.y0))
                * kurbo::Affine::rotate(std::f64::consts::FRAC_PI_2),
        ));
    }
    let y = if vert { 0.0 } else { tl.baseline_y_pt as f32 };
    let x_base = if vert { 0.0 } else { tl.rect.x0 };
    for i in 0..count {
        let x = x_base + tl.offset_pt + (i as f64) * tl.advance_pt;
        glyphs.push(PositionedGlyph {
            glyph_id: tl.glyph_id,
            x: x as f32,
            y,
        });
    }
    push_glyph_run(
        tl.font_key.0,
        tl.font_size_pt,
        adapt_color_for_dark_canvas(rgb_to_rgba8(tl.color), dark_canvas),
        pack_synthesis_flags(tl.synthesis),
        &[],
        glyphs,
        list,
    );
    if vert {
        list.push(DisplayCommand::PopTransform);
    }
}

fn paint_page_border_box(
    border: &BorderBox,
    page_w: f64,
    page_h: f64,
    dark_canvas: bool,
    diagnostics: Option<&mut FidelityDiagnostics>,
    list: &mut PageDisplayList,
) {
    let cast_shadow = is_page_border_shadow_side(border, page_w, page_h);
    paint_border_box_inner(border, !cast_shadow, dark_canvas, diagnostics, list);
}

fn is_page_border_shadow_side(border: &BorderBox, page_w: f64, page_h: f64) -> bool {
    let r = border.rect;
    let is_horizontal = if (r.width() - r.height()).abs() > 1e-6 && border.width_pt > 0.0 {
        let h_err = (r.height() - border.width_pt).abs();
        let v_err = (r.width() - border.width_pt).abs();
        if (h_err - v_err).abs() > 1e-6 {
            h_err < v_err
        } else {
            r.width() >= r.height()
        }
    } else {
        r.width() >= r.height()
    };
    if is_horizontal {
        (r.y0 + r.y1) * 0.5 >= page_h * 0.5
    } else {
        (r.x0 + r.x1) * 0.5 >= page_w * 0.5
    }
}

fn paint_border_box(
    border: &BorderBox,
    suppress_shadow: bool,
    dark_canvas: bool,
    diagnostics: Option<&mut FidelityDiagnostics>,
    list: &mut PageDisplayList,
) {
    let side_suppress = match border.edge {
        BorderEdgeKind::Top
        | BorderEdgeKind::Left
        | BorderEdgeKind::Between
        | BorderEdgeKind::Bar
        | BorderEdgeKind::ColumnSeparator
        | BorderEdgeKind::NoteSeparator => true,
        BorderEdgeKind::Bottom
        | BorderEdgeKind::Right
        | BorderEdgeKind::PageBorder
        | BorderEdgeKind::InlineRun
        | BorderEdgeKind::TableCell
        | BorderEdgeKind::TableCellTl2Br
        | BorderEdgeKind::TableCellTr2Bl => false,
    };
    paint_border_box_inner(
        border,
        suppress_shadow || side_suppress,
        dark_canvas,
        diagnostics,
        list,
    );
}

fn is_supported_border_style(style_lc: &str) -> bool {
    matches!(
        style_lc,
        "single"
            | "dotted"
            | "dashed"
            | "dashsmallgap"
            | "dotdash"
            | "dashdotstroked"
            | "dotdotdash"
            | "double"
            | "triple"
            | "thinthicksmallgap"
            | "thinthickmediumgap"
            | "thinthicklargegap"
            | "thickthinsmallgap"
            | "thickthinmediumgap"
            | "thickthinlargegap"
            | "thinthickthinsmallgap"
            | "thinthickthinmediumgap"
            | "thinthickthinlargegap"
            | "inset"
            | "outset"
            | "wave"
            | "doublewave"
    )
}

fn paint_border_box_inner(
    border: &BorderBox,
    suppress_shadow: bool,
    dark_canvas: bool,
    diagnostics: Option<&mut FidelityDiagnostics>,
    list: &mut PageDisplayList,
) {
    if border.width_pt <= 0.0 || !border.width_pt.is_finite() {
        return;
    }
    let val = border.style_val.as_ref();
    if val.eq_ignore_ascii_case("none") || val.eq_ignore_ascii_case("nil") {
        return;
    }
    let path = border_rect_to_path(border);
    let color = adapt_color_for_dark_canvas(rgb_to_rgba8(border.color), dark_canvas);
    if border.edge == BorderEdgeKind::PageBorder
        && crate::art_borders::paint_art_border_edge(border, color, list)
    {
        return;
    }
    if let Some(diag) = diagnostics
        && !is_supported_border_style(&val.to_ascii_lowercase())
    {
        diag.record(
            FidelityDiagnosticKind::UnsupportedBorderStyle,
            "border_fallback_solid",
        );
    }

    if border.shadow && !suppress_shadow {
        let shadow_color = Rgba8::rgba(0, 0, 0, 96);
        let shadow_w = border.width_pt.clamp(0.75, 2.5);
        let offset = border.width_pt.clamp(1.0, 2.5);
        let shadow_path = if border.edge == BorderEdgeKind::InlineRun {
            let r = border.rect;
            let mut sp = kurbo::BezPath::new();
            sp.move_to((r.x0 + offset, r.y1 + offset));
            sp.line_to((r.x1 + offset, r.y1 + offset));
            sp.line_to((r.x1 + offset, r.y0 + offset));
            sp
        } else {
            kurbo::Affine::translate((offset, offset)) * path.clone()
        };
        emit_border_stroke(
            shadow_path,
            shadow_color,
            shadow_w,
            border_style_to_dash(val),
            list,
        );
    }
    emit_styled_border_geometry(val, &path, color, border.width_pt, list);
}

fn linear_segment_endpoints(path: &kurbo::BezPath) -> Option<(kurbo::Point, kurbo::Point)> {
    let els = path.elements();
    if els.len() == 2
        && let (kurbo::PathEl::MoveTo(p0), kurbo::PathEl::LineTo(p1)) = (els[0], els[1])
    {
        return Some((p0, p1));
    }
    None
}

fn offset_segment_path(
    p0: kurbo::Point,
    p1: kurbo::Point,
    nx: f64,
    ny: f64,
    off: f64,
) -> kurbo::BezPath {
    let mut bp = kurbo::BezPath::new();
    bp.move_to((p0.x + nx * off, p0.y + ny * off));
    bp.line_to((p1.x + nx * off, p1.y + ny * off));
    bp
}

fn tint_border_color(c: Rgba8, lighten: bool) -> Rgba8 {
    if lighten {
        Rgba8::rgba(
            c.r.saturating_add(((255 - c.r) as f32 * 0.55) as u8),
            c.g.saturating_add(((255 - c.g) as f32 * 0.55) as u8),
            c.b.saturating_add(((255 - c.b) as f32 * 0.55) as u8),
            c.a,
        )
    } else {
        Rgba8::rgba(
            (c.r as f32 * 0.55) as u8,
            (c.g as f32 * 0.55) as u8,
            (c.b as f32 * 0.55) as u8,
            c.a,
        )
    }
}

fn build_wave_segment_path(
    p0: kurbo::Point,
    p1: kurbo::Point,
    nx: f64,
    ny: f64,
    amp: f64,
    half_period: f64,
    offset: f64,
) -> kurbo::BezPath {
    let dx = p1.x - p0.x;
    let dy = p1.y - p0.y;
    let len = dx.hypot(dy);
    let mut bp = kurbo::BezPath::new();
    if len <= 1e-3 || half_period <= 1e-3 {
        bp.move_to((p0.x + nx * offset, p0.y + ny * offset));
        bp.line_to((p1.x + nx * offset, p1.y + ny * offset));
        return bp;
    }
    let ux = dx / len;
    let uy = dy / len;
    let steps = ((len / half_period).ceil() as usize).clamp(2, 512);
    let step = len / steps as f64;
    bp.move_to((p0.x + nx * offset, p0.y + ny * offset));
    for i in 1..=steps {
        let t = i as f64 * step;
        let peak = if i == steps {
            0.0
        } else if i % 2 == 1 {
            amp
        } else {
            -amp
        };
        let off = offset + peak;
        bp.line_to((p0.x + ux * t + nx * off, p0.y + uy * t + ny * off));
    }
    bp
}

fn emit_styled_border_geometry(
    val: &str,
    path: &kurbo::BezPath,
    color: Rgba8,
    w: f64,
    list: &mut PageDisplayList,
) {
    let style_lc = val.to_ascii_lowercase();
    if let Some((p0, p1)) = linear_segment_endpoints(path) {
        let dx = p1.x - p0.x;
        let dy = p1.y - p0.y;
        let len = dx.hypot(dy);
        let (nx, ny) = if len > 1e-6 {
            if dy.abs() < 1e-6 {
                (0.0, 1.0)
            } else if dx.abs() < 1e-6 {
                (1.0, 0.0)
            } else {
                (-dy / len, dx / len)
            }
        } else {
            (0.0, 1.0)
        };
        match style_lc.as_str() {
            "triple" => {
                let sw = (w * 0.45).max(0.45);
                let step = (w * 0.9).max(sw * 1.6);
                for off in [-step, 0.0, step] {
                    let seg = offset_segment_path(p0, p1, nx, ny, off);
                    emit_border_stroke(seg, color, sw, StrokeDash::Solid, list);
                }
                return;
            }
            "thinthicksmallgap" | "thinthickmediumgap" | "thinthicklargegap" => {
                let w_thin = (w * 0.35).max(0.45);
                let w_thick = w.max(0.9);
                let gap_mult = if style_lc.contains("large") {
                    2.4
                } else if style_lc.contains("medium") {
                    1.5
                } else {
                    0.8
                };
                let sep = 0.5 * (w_thin + w_thick) + gap_mult * w_thin;
                emit_border_stroke(
                    offset_segment_path(p0, p1, nx, ny, -0.5 * sep),
                    color,
                    w_thin,
                    StrokeDash::Solid,
                    list,
                );
                emit_border_stroke(
                    offset_segment_path(p0, p1, nx, ny, 0.5 * sep),
                    color,
                    w_thick,
                    StrokeDash::Solid,
                    list,
                );
                return;
            }
            "thickthinsmallgap" | "thickthinmediumgap" | "thickthinlargegap" => {
                let w_thin = (w * 0.35).max(0.45);
                let w_thick = w.max(0.9);
                let gap_mult = if style_lc.contains("large") {
                    2.4
                } else if style_lc.contains("medium") {
                    1.5
                } else {
                    0.8
                };
                let sep = 0.5 * (w_thin + w_thick) + gap_mult * w_thin;
                emit_border_stroke(
                    offset_segment_path(p0, p1, nx, ny, -0.5 * sep),
                    color,
                    w_thick,
                    StrokeDash::Solid,
                    list,
                );
                emit_border_stroke(
                    offset_segment_path(p0, p1, nx, ny, 0.5 * sep),
                    color,
                    w_thin,
                    StrokeDash::Solid,
                    list,
                );
                return;
            }
            "thinthickthinsmallgap" | "thinthickthinmediumgap" | "thinthickthinlargegap" => {
                let w_thin = (w * 0.3).max(0.4);
                let w_thick = (w * 0.85).max(0.8);
                let gap_mult = if style_lc.contains("large") {
                    1.8
                } else if style_lc.contains("medium") {
                    1.2
                } else {
                    0.7
                };
                let sep = 0.5 * (w_thin + w_thick) + gap_mult * w_thin;
                emit_border_stroke(
                    offset_segment_path(p0, p1, nx, ny, -sep),
                    color,
                    w_thin,
                    StrokeDash::Solid,
                    list,
                );
                emit_border_stroke(
                    offset_segment_path(p0, p1, nx, ny, 0.0),
                    color,
                    w_thick,
                    StrokeDash::Solid,
                    list,
                );
                emit_border_stroke(
                    offset_segment_path(p0, p1, nx, ny, sep),
                    color,
                    w_thin,
                    StrokeDash::Solid,
                    list,
                );
                return;
            }
            "inset" | "outset" => {
                let sw = (w * 0.55).max(0.5);
                let (c0, c1) = if style_lc == "inset" {
                    (tint_border_color(color, false), tint_border_color(color, true))
                } else {
                    (tint_border_color(color, true), tint_border_color(color, false))
                };
                emit_border_stroke(
                    offset_segment_path(p0, p1, nx, ny, -0.5 * sw),
                    c0,
                    sw,
                    StrokeDash::Solid,
                    list,
                );
                emit_border_stroke(
                    offset_segment_path(p0, p1, nx, ny, 0.5 * sw),
                    c1,
                    sw,
                    StrokeDash::Solid,
                    list,
                );
                return;
            }
            "wave" => {
                let amp = (w * 0.6).clamp(0.75, 2.2);
                let half_p = (w * 1.5).clamp(1.8, 4.5);
                let sw = (w * 0.55).max(0.5);
                let wp = build_wave_segment_path(p0, p1, nx, ny, amp, half_p, 0.0);
                emit_border_stroke(wp, color, sw, StrokeDash::Solid, list);
                return;
            }
            "doublewave" => {
                let amp = (w * 0.45).clamp(0.6, 1.8);
                let half_p = (w * 1.4).clamp(1.6, 4.0);
                let sw = (w * 0.45).max(0.45);
                for off in [-amp * 1.1, amp * 1.1] {
                    let wp = build_wave_segment_path(p0, p1, nx, ny, amp, half_p, off);
                    emit_border_stroke(wp, color, sw, StrokeDash::Solid, list);
                }
                return;
            }
            _ => {}
        }
    }
    let dash = border_style_to_dash(val);
    emit_border_stroke(path.clone(), color, w, dash, list);
}

fn emit_border_stroke(
    path: kurbo::BezPath,
    color: Rgba8,
    width_pt: f64,
    dash: StrokeDash,
    list: &mut PageDisplayList,
) {
    if dash == StrokeDash::Solid {
        list.push(DisplayCommand::StrokePath {
            path,
            color,
            width_pt,
        });
    } else {
        list.push(DisplayCommand::StrokePathStyled {
            path,
            color,
            width_pt: width_pt as f32,
            dash,
        });
    }
}

fn border_rect_to_path(border: &BorderBox) -> kurbo::BezPath {
    let r = border.rect;
    let mut path = kurbo::BezPath::new();
    match border.edge {
        BorderEdgeKind::InlineRun => {
            path.move_to((r.x0, r.y0));
            path.line_to((r.x1, r.y0));
            path.line_to((r.x1, r.y1));
            path.line_to((r.x0, r.y1));
            path.close_path();
        }
        BorderEdgeKind::Top
        | BorderEdgeKind::Bottom
        | BorderEdgeKind::Between
        | BorderEdgeKind::NoteSeparator => {
            let mid_y = (r.y0 + r.y1) * 0.5;
            path.move_to((r.x0, mid_y));
            path.line_to((r.x1, mid_y));
        }
        BorderEdgeKind::Left
        | BorderEdgeKind::Right
        | BorderEdgeKind::Bar
        | BorderEdgeKind::ColumnSeparator => {
            let mid_x = (r.x0 + r.x1) * 0.5;
            path.move_to((mid_x, r.y0));
            path.line_to((mid_x, r.y1));
        }
        BorderEdgeKind::TableCellTl2Br => {
            path.move_to((r.x0, r.y0));
            path.line_to((r.x1, r.y1));
        }
        BorderEdgeKind::TableCellTr2Bl => {
            path.move_to((r.x1, r.y0));
            path.line_to((r.x0, r.y1));
        }
        BorderEdgeKind::PageBorder | BorderEdgeKind::TableCell => {
            let is_horizontal = if (r.width() - r.height()).abs() > 1e-6 && border.width_pt > 0.0 {
                let h_err = (r.height() - border.width_pt).abs();
                let v_err = (r.width() - border.width_pt).abs();
                if (h_err - v_err).abs() > 1e-6 {
                    h_err < v_err
                } else {
                    r.width() >= r.height()
                }
            } else {
                r.width() >= r.height()
            };
            if is_horizontal {
                let mid_y = (r.y0 + r.y1) * 0.5;
                path.move_to((r.x0, mid_y));
                path.line_to((r.x1, mid_y));
            } else {
                let mid_x = (r.x0 + r.x1) * 0.5;
                path.move_to((mid_x, r.y0));
                path.line_to((mid_x, r.y1));
            }
        }
    }
    path
}

fn border_style_to_dash(style: &str) -> StrokeDash {
    match style.to_ascii_lowercase().as_str() {
        "dotted" => StrokeDash::Dotted,
        "dashed" | "dashsmallgap" => StrokeDash::Dashed,
        "dotdash" | "dashdotstroked" | "dotdotdash" => StrokeDash::DashDot,
        "double" | "triple" | "thinthicksmallgap" | "thickthinsmallgap" => StrokeDash::Double,
        _ => StrokeDash::Solid,
    }
}

fn paint_drawing_box(
    ctx: &mut PaintCtx<'_>,
    drawing: &DrawingBox,
    depth: usize,
    list: &mut PageDisplayList,
) -> Result<(), PaintError> {
    if depth >= MAX_BLOCK_DEPTH {
        return Ok(());
    }
    let fig_start = list.commands.len();
    let (drawing_role, alt_text) = ctx
        .semantics
        .as_ref()
        .map_or((PdfBlockRole::Figure, None), |sem| {
            sem.drawing_semantics(&drawing.part_id, drawing.node_id)
        });
    if let Some(sem) = ctx.semantics.as_mut() {
        sem.begin_scope(drawing_role, fig_start, alt_text);
    }
    let blip_handled_by_fill = matches!(drawing.shape_fill.as_deref(), Some(ShapeFill::Blip { .. }));
    let media_rel = (!blip_handled_by_fill)
        .then_some(drawing.embed_rel_id.as_deref())
        .flatten();

    // `DrawingBox::vector_path` already includes `rotation_deg`, `flip_h`, and `flip_v`
    // applied by `rocx-layout`; do not double-transform or emit empty transform wrappers.
    let dark_canvas = ctx.options.dark_canvas;
    if let Some(extras) = drawing.style_extras.as_deref() {
        if let Some(fill) = drawing.shape_fill.as_deref()
            && matches!(
                fill,
                ShapeFill::Blip { .. } | ShapeFill::VmlPatternImage { .. }
            )
        {
            paint_shape_fill_with_extras(
                ctx,
                drawing.rect,
                drawing.vector_path.as_ref(),
                extras,
                fill,
                list,
            )?;
        }
        record_pattern_fallback_diag(
            ctx,
            drawing.shape_fill.as_deref(),
            extras.stroke_fill.as_ref(),
        );
        let args = crate::shape_paint::ShapePaintArgs {
            rect: drawing.rect,
            vpath: drawing.vector_path.as_ref(),
            fill_color: drawing.fill_color,
            shape_fill: drawing.shape_fill.as_deref(),
            stroke_color: drawing.stroke_color,
            stroke_width_pt: drawing.stroke_width_pt,
            stroke_dash: drawing.stroke_dash,
            extras,
            dark_canvas,
        };
        if let Some(rel_id) = media_rel {
            crate::shape_paint::paint_shape_pre_media(args, list);
            paint_embedded_drawing_media(ctx, drawing, rel_id, list)?;
            crate::shape_paint::paint_shape_post_media(args, list);
        } else {
            crate::shape_paint::paint_shape_with_extras(args, list);
        }
    } else {
        if let Some(fill) = drawing.shape_fill.as_deref() {
            paint_shape_fill(ctx, drawing.rect, drawing.vector_path.as_ref(), fill, list)?;
        }
        if let Some(vpath) = &drawing.vector_path
            && drawing.shape_fill.is_none()
            && let Some(fill) = drawing.fill_color
        {
            list.push(DisplayCommand::FillPath {
                path: vpath.clone(),
                color: adapt_shading_for_dark_canvas(rgb_to_rgba8(fill), dark_canvas),
            });
        }
        if let Some(rel_id) = media_rel {
            paint_embedded_drawing_media(ctx, drawing, rel_id, list)?;
        }
        if let Some(vpath) = &drawing.vector_path
            && let Some(stroke) = drawing.stroke_color
            && drawing.stroke_width_pt > 0.0
            && drawing.stroke_width_pt.is_finite()
        {
            let color = adapt_color_for_dark_canvas(rgb_to_rgba8(stroke), dark_canvas);
            let cmd = match drawing.stroke_dash {
                ShapeStrokeDash::Solid => DisplayCommand::StrokePath {
                    path: vpath.clone(),
                    color,
                    width_pt: drawing.stroke_width_pt,
                },
                ShapeStrokeDash::Dash => DisplayCommand::StrokePathStyled {
                    path: vpath.clone(),
                    color,
                    width_pt: drawing.stroke_width_pt as f32,
                    dash: StrokeDash::Dashed,
                },
                ShapeStrokeDash::Dot => DisplayCommand::StrokePathStyled {
                    path: vpath.clone(),
                    color,
                    width_pt: drawing.stroke_width_pt as f32,
                    dash: StrokeDash::Dotted,
                },
                ShapeStrokeDash::DashDot => DisplayCommand::StrokePathStyled {
                    path: vpath.clone(),
                    color,
                    width_pt: drawing.stroke_width_pt as f32,
                    dash: StrokeDash::DashDot,
                },
            };
            list.push(cmd);
        }
    }

    if !drawing.diagram_shapes.is_empty() {
        paint_diagram_shapes_for_drawing(ctx, drawing, list)?;
    }

    if let Some(extras) = drawing.style_extras.as_deref()
        && !extras.ink_strokes.is_empty()
    {
        paint_ink_strokes_for_drawing(drawing, &extras.ink_strokes, dark_canvas, list);
    }

    if let Some(card) = &drawing.attachment_card {
        paint_attachment_card(card, true, dark_canvas, list);
    }

    if !drawing.textbox_blocks.is_empty() {
        let rotated = drawing.rotation_deg.abs() > 1e-6 && drawing.rotation_deg.is_finite();
        if rotated {
            let c = drawing.rect.center();
            let xf = kurbo::Affine::translate((c.x, c.y))
                * kurbo::Affine::rotate(drawing.rotation_deg.to_radians())
                * kurbo::Affine::translate((-c.x, -c.y));
            list.push(DisplayCommand::PushTransform(xf));
        }
        let prev_warp = ctx.active_text_warp.take();
        if let Some(warp) = drawing.text_warp.as_deref() {
            ctx.active_text_warp =
                WordArtWarpContext::from_blocks(warp, drawing.rect, &drawing.textbox_blocks);
        }
        let res = paint_blocks(ctx, &drawing.textbox_blocks, depth + 1, list);
        ctx.active_text_warp = prev_warp;
        if rotated {
            list.push(DisplayCommand::PopTransform);
        }
        res?;
    }
    if let Some(sem) = ctx.semantics.as_mut() {
        sem.end_scope(drawing_role, list.commands.len());
    }
    Ok(())
}

fn build_smoothed_ink_path(points: &[(f64, f64)]) -> kurbo::BezPath {
    let mut path = kurbo::BezPath::new();
    let Some(&first) = points.first() else {
        return path;
    };
    path.move_to(first);
    if points.len() == 1 {
        path.line_to((first.0 + 0.01, first.1));
        return path;
    }
    if points.len() == 2 {
        path.line_to(points[1]);
        return path;
    }
    for i in 1..points.len() - 1 {
        let p = points[i];
        let next = points[i + 1];
        let mid = ((p.0 + next.0) * 0.5, (p.1 + next.1) * 0.5);
        path.quad_to(p, mid);
    }
    if let Some(&last) = points.last() {
        path.line_to(last);
    }
    path
}

fn paint_ink_strokes_for_drawing(
    drawing: &DrawingBox,
    ink_strokes: &[rocx_layout::InkStroke],
    dark_canvas: bool,
    list: &mut PageDisplayList,
) {
    let mut total_pts = 0usize;
    let xf = drawing_placement_transform(
        drawing.rect,
        drawing.rotation_deg,
        drawing.flip_h,
        drawing.flip_v,
    ) * kurbo::Affine::translate((drawing.rect.x0, drawing.rect.y0));
    let layer_alpha = drawing.opacity.clamp(0.0, 1.0);
    if layer_alpha <= 0.0 {
        return;
    }
    for stroke in ink_strokes.iter().take(MAX_INK_STROKES) {
        if total_pts >= MAX_INK_POINTS || stroke.points_pt.is_empty() {
            break;
        }
        let rem = MAX_INK_POINTS.saturating_sub(total_pts);
        let take = stroke.points_pt.len().min(rem);
        total_pts = total_pts.saturating_add(take);

        let mut path = build_smoothed_ink_path(&stroke.points_pt[..take]);
        path.apply_affine(xf);

        let eff_alpha = (stroke.alpha.clamp(0.0, 1.0) * layer_alpha * 255.0).round() as u8;
        if eff_alpha == 0 {
            continue;
        }
        let base = adapt_color_for_dark_canvas(
            Rgba8::rgba(stroke.color.r, stroke.color.g, stroke.color.b, eff_alpha),
            dark_canvas,
        );
        let width_pt = if stroke.width_pt.is_finite() && stroke.width_pt > 0.0 {
            stroke.width_pt.clamp(0.25, 72.0) as f32
        } else {
            1.5
        };
        list.push(DisplayCommand::StrokePathBrush(Box::new(BrushStrokePath {
            path,
            style: BrushStrokeStyle {
                brush: PaintBrush::Solid(base),
                width_pt,
                miter_limit: 4.0,
                cap: StrokeCap::Round,
                join: StrokeJoin::Round,
                dash: StrokeDash::Solid,
                custom_dash: None,
            },
        })));
    }
}

fn smartart_run_color_for_fill(
    run_color: RgbColor,
    effective_fill: Option<Rgba8>,
    dark_canvas: bool,
) -> Rgba8 {
    let base = rgb_to_rgba8(run_color);
    let Some(bg) = effective_fill else {
        return adapt_color_for_dark_canvas(base, dark_canvas);
    };
    if !dark_canvas {
        return base;
    }
    let bg_lum = relative_luma(bg);
    if (bg_lum - relative_luma(base)).abs() >= 0.42 {
        return base;
    }
    let dark_ink = Rgba8::rgba(0x11, 0x18, 0x27, base.a);
    let light_ink = Rgba8::rgba(0xFF, 0xFF, 0xFF, base.a);
    if (bg_lum - relative_luma(dark_ink)).abs() >= (bg_lum - relative_luma(light_ink)).abs() {
        dark_ink
    } else {
        light_ink
    }
}

fn paint_diagram_run(
    run: &PositionedRun,
    effective_fill: Option<Rgba8>,
    dark_canvas: bool,
    warp: Option<(&FontRegistry, &mut WordArtWarpContext)>,
    semantics: Option<&mut SemanticCollector<'_>>,
    list: &mut PageDisplayList,
) {
    if run.kind == PositionedRunKind::Hidden || run.glyphs.is_empty() {
        return;
    }
    let color = smartart_run_color_for_fill(run.color, effective_fill, dark_canvas);
    let flags = pack_synthesis_flags(run.synthesis);
    let is_rotated = matches!(
        run.vertical_orientation,
        VerticalRunOrientation::RotatedCcw90 | VerticalRunOrientation::RotatedCw90
    ) && run.x_pt.is_finite()
        && run.baseline_y_pt.is_finite();
    let is_cw = run.vertical_orientation == VerticalRunOrientation::RotatedCw90;
    let glyphs: Vec<PositionedGlyph> = run
        .glyphs
        .iter()
        .map(|g| {
            if is_rotated && warp.is_none() {
                let (lx, ly) = rotated_local_xy(run.x_pt, run.baseline_y_pt, is_cw, g.x_pt, g.y_pt);
                PositionedGlyph {
                    glyph_id: g.glyph_id,
                    x: lx as f32,
                    y: ly as f32,
                }
            } else {
                PositionedGlyph {
                    glyph_id: g.glyph_id,
                    x: g.x_pt,
                    y: g.y_pt,
                }
            }
        })
        .collect();
    if let Some((freg, wctx)) = warp {
        if let Some(cmd_idx) = paint_warped_run(wctx, freg, run, &glyphs, color, dark_canvas, list)
            && let Some(sem) = semantics
        {
            sem.record_glyph_run(run, cmd_idx);
        }
        return;
    }
    if is_rotated {
        let angle = if is_cw {
            std::f64::consts::FRAC_PI_2
        } else {
            -std::f64::consts::FRAC_PI_2
        };
        let run_xf = kurbo::Affine::translate((run.x_pt, run.baseline_y_pt)) * kurbo::Affine::rotate(angle);
        list.push(DisplayCommand::PushTransform(run_xf));
    }
    let glyph_cmd_idx = list.commands.len();
    push_glyph_run(
        run.font_key.0,
        run.font_size_pt,
        color,
        flags,
        run.variation_coords(),
        glyphs,
        list,
    );
    if is_rotated {
        list.push(DisplayCommand::PopTransform);
    }
    if list.commands.len() > glyph_cmd_idx
        && let Some(sem) = semantics
    {
        sem.record_glyph_run(run, glyph_cmd_idx);
    }
}

pub(crate) fn shape_stroke_dash_to_ir(dash: ShapeStrokeDash) -> StrokeDash {
    match dash {
        ShapeStrokeDash::Solid => StrokeDash::Solid,
        ShapeStrokeDash::Dash => StrokeDash::Dashed,
        ShapeStrokeDash::Dot => StrokeDash::Dotted,
        ShapeStrokeDash::DashDot => StrokeDash::DashDot,
    }
}

fn rect_to_closed_path(r: kurbo::Rect) -> kurbo::BezPath {
    let mut bp = kurbo::BezPath::new();
    bp.move_to((r.x0, r.y0));
    bp.line_to((r.x1, r.y0));
    bp.line_to((r.x1, r.y1));
    bp.line_to((r.x0, r.y1));
    bp.close_path();
    bp
}

fn paint_diagram_shape_plain_fill(
    shape: &DiagramShapeBox,
    dark_canvas: bool,
    list: &mut PageDisplayList,
) {
    let Some(fill_color) = shape
        .fill_color
        .map(|c| adapt_shading_for_dark_canvas(rgb_to_rgba8(c), dark_canvas))
    else {
        return;
    };
    if let Some(vpath) = &shape.vector_path {
        list.push(DisplayCommand::FillPath {
            path: vpath.clone(),
            color: fill_color,
        });
    } else {
        fill_positive_rect(shape.rect, fill_color, list);
    }
}

fn paint_diagram_shape_plain_stroke(
    shape: &DiagramShapeBox,
    dark_canvas: bool,
    list: &mut PageDisplayList,
) {
    let Some(stroke) = shape.stroke_color else {
        return;
    };
    if !(shape.stroke_width_pt > 0.0 && shape.stroke_width_pt.is_finite()) {
        return;
    }
    let color = adapt_color_for_dark_canvas(rgb_to_rgba8(stroke), dark_canvas);
    if let Some(vpath) = &shape.vector_path {
        if shape.stroke_dash == ShapeStrokeDash::Solid {
            list.push(DisplayCommand::StrokePath {
                path: vpath.clone(),
                color,
                width_pt: shape.stroke_width_pt,
            });
        } else {
            list.push(DisplayCommand::StrokePathStyled {
                path: vpath.clone(),
                color,
                width_pt: shape.stroke_width_pt as f32,
                dash: shape_stroke_dash_to_ir(shape.stroke_dash),
            });
        }
    } else if shape.rect.width() > 0.0 && shape.rect.height() > 0.0 {
        if shape.stroke_dash == ShapeStrokeDash::Solid {
            list.push(DisplayCommand::StrokeRect {
                rect: shape.rect,
                color,
                width_pt: shape.stroke_width_pt,
            });
        } else {
            list.push(DisplayCommand::StrokePathStyled {
                path: rect_to_closed_path(shape.rect),
                color,
                width_pt: shape.stroke_width_pt as f32,
                dash: shape_stroke_dash_to_ir(shape.stroke_dash),
            });
        }
    }
}

fn paint_diagram_shape_runs(
    shape: &DiagramShapeBox,
    dark_canvas: bool,
    fonts: Option<&FontRegistry>,
    mut semantics: Option<&mut SemanticCollector<'_>>,
    list: &mut PageDisplayList,
) {
    let effective_fill = shape
        .fill_color
        .map(|c| adapt_shading_for_dark_canvas(rgb_to_rgba8(c), dark_canvas));
    let mut shape_warp = shape
        .text_warp
        .as_deref()
        .and_then(|w| WordArtWarpContext::from_runs(w, shape.rect, &shape.runs));
    for run in &shape.runs {
        let warp = fonts.zip(shape_warp.as_mut());
        paint_diagram_run(
            run,
            effective_fill,
            dark_canvas,
            warp,
            semantics.as_deref_mut(),
            list,
        );
    }
}

fn paint_single_diagram_shape(
    shape: &DiagramShapeBox,
    dark_canvas: bool,
    fonts: Option<&FontRegistry>,
    semantics: Option<&mut SemanticCollector<'_>>,
    list: &mut PageDisplayList,
) {
    if let Some(extras) = shape.style_extras.as_deref() {
        crate::shape_paint::paint_shape_with_extras(
            crate::shape_paint::ShapePaintArgs {
                rect: shape.rect,
                vpath: shape.vector_path.as_ref(),
                fill_color: shape.fill_color,
                shape_fill: shape.shape_fill.as_deref(),
                stroke_color: shape.stroke_color,
                stroke_width_pt: shape.stroke_width_pt,
                stroke_dash: shape.stroke_dash,
                extras,
                dark_canvas,
            },
            list,
        );
    } else {
        paint_diagram_shape_plain_fill(shape, dark_canvas, list);
        paint_diagram_shape_plain_stroke(shape, dark_canvas, list);
    }
    paint_diagram_shape_runs(shape, dark_canvas, fonts, semantics, list);
}

fn record_pattern_fallback_diag(
    ctx: &mut PaintCtx<'_>,
    shape_fill: Option<&ShapeFill>,
    stroke_fill: Option<&ShapeFill>,
) {
    for sf in [shape_fill, stroke_fill].into_iter().flatten() {
        if let ShapeFill::Pattern { preset, .. } = sf
            && !crate::fills::is_supported_preset_pattern(preset)
        {
            ctx.record_diag(
                FidelityDiagnosticKind::UnsupportedFillPattern,
                "pattern_fallback_pct",
            );
        }
    }
}

fn paint_diagram_shapes_for_drawing(
    ctx: &mut PaintCtx<'_>,
    drawing: &DrawingBox,
    list: &mut PageDisplayList,
) -> Result<(), PaintError> {
    let dark_canvas = ctx.options.dark_canvas;
    for shape in drawing.diagram_shapes.iter() {
        record_pattern_fallback_diag(
            ctx,
            shape.shape_fill.as_deref(),
            shape.style_extras.as_deref().and_then(|e| e.stroke_fill.as_ref()),
        );
        if let Some(shape_fill) = shape.shape_fill.as_deref() {
            if let Some(extras) = shape.style_extras.as_deref() {
                if matches!(
                    shape_fill,
                    ShapeFill::Blip { .. } | ShapeFill::VmlPatternImage { .. }
                ) {
                    paint_shape_fill_with_extras(
                        ctx,
                        shape.rect,
                        shape.vector_path.as_ref(),
                        extras,
                        shape_fill,
                        list,
                    )?;
                }
            } else {
                paint_shape_fill(
                    ctx,
                    shape.rect,
                    shape.vector_path.as_ref(),
                    shape_fill,
                    list,
                )?;
            }
        }
        if let Some(img) = &shape.image {
            let pic_drawing = DrawingBox {
                node_id: drawing.node_id,
                part_id: img
                    .source_part_id
                    .clone()
                    .unwrap_or_else(|| drawing.part_id.clone()),
                embed_rel_id: Some(img.embed_rel_id.clone()),
                rect: img.unrotated_image_rect.unwrap_or(shape.rect),
                rotation_deg: img.rotation_deg,
                flip_h: img.flip_h,
                flip_v: img.flip_v,
                opacity: img.opacity,
                crop: img.crop,
                vector_path: None,
                fill_color: None,
                stroke_color: None,
                stroke_width_pt: 0.0,
                textbox_blocks: Arc::from([]),
                image_effects: img.image_effects.map(Box::new),
                stroke_dash: ShapeStrokeDash::Solid,
                linked_txbx_id: None,
                linked_txbx_seq: None,
                has_overflow: false,
                diagram_shapes: Arc::from([]),
                attachment_card: None,
                shape_fill: None,
                text_warp: None,
                style_extras: None,
            };
            if let Some(extras) = shape.style_extras.as_deref() {
                let args = crate::shape_paint::ShapePaintArgs {
                    rect: shape.rect,
                    vpath: shape.vector_path.as_ref(),
                    fill_color: shape.fill_color,
                    shape_fill: shape.shape_fill.as_deref(),
                    stroke_color: shape.stroke_color,
                    stroke_width_pt: shape.stroke_width_pt,
                    stroke_dash: shape.stroke_dash,
                    extras,
                    dark_canvas,
                };
                crate::shape_paint::paint_shape_pre_media(args, list);
                paint_embedded_drawing_media(ctx, &pic_drawing, &img.embed_rel_id, list)?;
                crate::shape_paint::paint_shape_post_media(args, list);
            } else {
                paint_diagram_shape_plain_fill(shape, dark_canvas, list);
                paint_embedded_drawing_media(ctx, &pic_drawing, &img.embed_rel_id, list)?;
                paint_diagram_shape_plain_stroke(shape, dark_canvas, list);
                paint_diagram_shape_runs(
                    shape,
                    dark_canvas,
                    Some(ctx.fonts),
                    ctx.semantics.as_mut(),
                    list,
                );
            }
        } else {
            paint_single_diagram_shape(
                shape,
                dark_canvas,
                Some(ctx.fonts),
                ctx.semantics.as_mut(),
                list,
            );
        }
        if let Some(extras) = shape.style_extras.as_deref()
            && !extras.composite_textbox_blocks.is_empty()
        {
            let pushed_xf = extras.composite_textbox_transform.map(kurbo::Affine::new);
            if let Some(xf) = pushed_xf {
                list.push(DisplayCommand::PushTransform(xf));
            }
            let prev_warp = ctx.active_text_warp.take();
            if let Some(warp) = shape.text_warp.as_deref() {
                let warp_rect = extras.composite_textbox_rect.unwrap_or(shape.rect);
                ctx.active_text_warp = WordArtWarpContext::from_blocks(
                    warp,
                    warp_rect,
                    &extras.composite_textbox_blocks,
                );
            }
            let res = paint_blocks(ctx, &extras.composite_textbox_blocks, 1, list);
            ctx.active_text_warp = prev_warp;
            if pushed_xf.is_some() {
                list.push(DisplayCommand::PopTransform);
            }
            res?;
        }
    }
    Ok(())
}

fn paint_diagram_shape_slice(
    shapes: &[DiagramShapeBox],
    dark_canvas: bool,
    list: &mut PageDisplayList,
) {
    for shape in shapes {
        if let Some(shape_fill) = shape.shape_fill.as_deref()
            && shape.style_extras.is_none()
        {
            paint_procedural_shape_fill(shape.rect, shape.vector_path.as_ref(), shape_fill, list);
        }
        paint_single_diagram_shape(shape, dark_canvas, None, None, list);
    }
}

/// Paints synthesized SmartArt [`DiagramShapeBox`]es into an isolated preview [`PageDisplayList`]
/// for live UI rasterization via `rocx-render` (`vello_cpu`).
pub fn paint_diagram_shapes_preview(
    shapes: &[DiagramShapeBox],
    width_pt: f64,
    height_pt: f64,
    dark_canvas: bool,
) -> Result<PageDisplayList, PaintError> {
    let mut list = PageDisplayList::new(0, width_pt.max(1.0), height_pt.max(1.0))?;
    if dark_canvas {
        fill_positive_rect(
            kurbo::Rect::new(0.0, 0.0, list.width_pt, list.height_pt),
            DARK_CANVAS_PAPER_RGBA,
            &mut list,
        );
    }
    paint_diagram_shape_slice(shapes, dark_canvas, &mut list);
    Ok(list)
}

fn card_accent_color(card: &InlineAttachmentCard) -> Rgba8 {
    match card.kind {
        AttachmentCardKind::Video => Rgba8::rgb(0x25, 0x63, 0xEB),
        AttachmentCardKind::Audio => Rgba8::rgb(0x0D, 0x94, 0x88),
        AttachmentCardKind::OnlineMedia => Rgba8::rgb(0x4F, 0x46, 0xE5),
        AttachmentCardKind::OleObject => match card.kind_badge.as_ref() {
            "PDF" => Rgba8::rgb(0xDC, 0x26, 0x26),
            "XLSX" => Rgba8::rgb(0x15, 0x80, 0x3D),
            "PPTX" => Rgba8::rgb(0xC2, 0x41, 0x0C),
            "DOCX" => Rgba8::rgb(0x1D, 0x4E, 0xD8),
            _ => Rgba8::rgb(0x33, 0x41, 0x55),
        },
    }
}

fn rounded_card_path(rect: kurbo::Rect, radius: f64) -> kurbo::BezPath {
    kurbo::Shape::to_path(&kurbo::RoundedRect::from_rect(rect, radius), 0.25)
}

fn paint_ole_file_emblem(
    rect: kurbo::Rect,
    accent: Rgba8,
    dark_canvas: bool,
    list: &mut PageDisplayList,
) {
    let bx0 = rect.x0 + 10.0;
    let by0 = rect.y0 + 9.0;
    let bx1 = (bx0 + 26.0).min(rect.x1 - 8.0);
    let by1 = (by0 + 30.0).min(rect.y1 - 8.0);
    if bx1 <= bx0 + 8.0 || by1 <= by0 + 8.0 {
        return;
    }
    let fold = 7.0;
    let mut page = kurbo::BezPath::new();
    page.move_to((bx0, by0));
    page.line_to((bx1 - fold, by0));
    page.line_to((bx1, by0 + fold));
    page.line_to((bx1, by1));
    page.line_to((bx0, by1));
    page.close_path();
    let tint = Rgba8::rgba(
        accent.r,
        accent.g,
        accent.b,
        if dark_canvas { 56 } else { 28 },
    );
    list.push(DisplayCommand::FillPath {
        path: page.clone(),
        color: tint,
    });
    list.push(DisplayCommand::StrokePath {
        path: page,
        color: adapt_color_for_dark_canvas(accent, dark_canvas),
        width_pt: 1.2,
    });
    let mut corner = kurbo::BezPath::new();
    corner.move_to((bx1 - fold, by0));
    corner.line_to((bx1 - fold, by0 + fold));
    corner.line_to((bx1, by0 + fold));
    list.push(DisplayCommand::StrokePath {
        path: corner,
        color: adapt_color_for_dark_canvas(accent, dark_canvas),
        width_pt: 1.0,
    });
}

fn paint_media_center_emblem(
    rect: kurbo::Rect,
    kind: AttachmentCardKind,
    accent: Rgba8,
    list: &mut PageDisplayList,
) {
    let strip_h = 26.0_f64.min(rect.height() * 0.48).max(20.0);
    let stage_h = rect.height() - strip_h;
    if stage_h < 38.0 || rect.width() < 64.0 {
        return;
    }
    let cx = rect.x0 + rect.width() * 0.5;
    let cy = rect.y0 + stage_h * 0.5;
    let r = 16.0_f64.min(stage_h * 0.32);
    let badge_rect = kurbo::Rect::new(cx - r, cy - r, cx + r, cy + r);
    let circle_path = rounded_card_path(badge_rect, r);
    list.push(DisplayCommand::FillPath {
        path: circle_path.clone(),
        color: Rgba8::rgba(0x0F, 0x17, 0x2A, 200),
    });
    list.push(DisplayCommand::StrokePath {
        path: circle_path,
        color: accent,
        width_pt: 1.4,
    });
    let mut glyph = kurbo::BezPath::new();
    match kind {
        AttachmentCardKind::Video => {
            let tri = r * 0.45;
            glyph.move_to((cx - tri * 0.6, cy - tri));
            glyph.line_to((cx + tri * 1.0, cy));
            glyph.line_to((cx - tri * 0.6, cy + tri));
            glyph.close_path();
            list.push(DisplayCommand::FillPath {
                path: glyph,
                color: Rgba8::WHITE,
            });
        }
        AttachmentCardKind::OnlineMedia => {
            let d = r * 0.48;
            glyph.move_to((cx, cy - d));
            glyph.line_to((cx + d, cy));
            glyph.line_to((cx, cy + d));
            glyph.line_to((cx - d, cy));
            glyph.close_path();
            list.push(DisplayCommand::StrokePath {
                path: glyph,
                color: Rgba8::WHITE,
                width_pt: 1.5,
            });
        }
        AttachmentCardKind::Audio | AttachmentCardKind::OleObject => {
            let bar = r * 0.45;
            glyph.move_to((cx - bar, cy + bar * 0.35));
            glyph.line_to((cx - bar, cy - bar * 0.35));
            glyph.move_to((cx, cy + bar * 0.7));
            glyph.line_to((cx, cy - bar * 0.7));
            glyph.move_to((cx + bar, cy + bar * 0.45));
            glyph.line_to((cx + bar, cy - bar * 0.45));
            list.push(DisplayCommand::StrokePath {
                path: glyph,
                color: Rgba8::WHITE,
                width_pt: 1.8,
            });
        }
    }
}

fn paint_attachment_card(
    card: &InlineAttachmentCard,
    is_poster_overlay: bool,
    dark_canvas: bool,
    list: &mut PageDisplayList,
) {
    if card.rect.width() <= 1.0 || card.rect.height() <= 1.0 {
        return;
    }
    let accent = card_accent_color(card);
    let (run_bg, effective_dark) = if !is_poster_overlay {
        let card_bg = adapt_shading_for_dark_canvas(Rgba8::rgb(0xF8, 0xFA, 0xFC), dark_canvas);
        let card_path = rounded_card_path(card.rect, 6.0);
        list.push(DisplayCommand::FillPath {
            path: card_path.clone(),
            color: card_bg,
        });
        list.push(DisplayCommand::StrokePath {
            path: card_path,
            color: adapt_color_for_dark_canvas(Rgba8::rgb(0xCB, 0xD5, 0xE1), dark_canvas),
            width_pt: 1.0,
        });
        paint_ole_file_emblem(card.rect, accent, dark_canvas, list);
        (card_bg, dark_canvas)
    } else {
        let strip_h = 26.0_f64.min(card.rect.height() * 0.48).max(20.0);
        let strip_rect = kurbo::Rect::new(
            card.rect.x0 + 1.0,
            (card.rect.y1 - strip_h).max(card.rect.y0 + 1.0),
            (card.rect.x1 - 1.0).max(card.rect.x0 + 2.0),
            (card.rect.y1 - 1.0).max(card.rect.y0 + 2.0),
        );
        let strip_bg = Rgba8::rgba(0x0F, 0x17, 0x2A, 224);
        fill_positive_rect(strip_rect, strip_bg, list);
        paint_media_center_emblem(card.rect, card.kind, accent, list);
        (Rgba8::rgb(0x0F, 0x17, 0x2A), false)
    };

    for (idx, run) in card.runs.iter().enumerate() {
        if idx == 0 && !card.kind_badge.is_empty() && run.width_pt > 0.0 {
            let pill_rect = kurbo::Rect::new(
                run.x_pt - 4.0,
                run.baseline_y_pt - run.ascent_pt - 1.5,
                run.x_pt + run.width_pt + 4.0,
                run.baseline_y_pt + run.descent_pt + 1.0,
            );
            list.push(DisplayCommand::FillPath {
                path: rounded_card_path(pill_rect, 3.0),
                color: accent,
            });
            paint_diagram_run(run, Some(accent), false, None, None, list);
        } else {
            paint_diagram_run(run, Some(run_bg), effective_dark, None, None, list);
        }
    }
}

fn lookup_predecoded_media<'a>(
    cache: &'a PredecodedMediaCache,
    target: &PartId,
) -> Option<&'a PredecodedMediaEntry> {
    if let Some(entry) = cache.get(target) {
        return Some(entry);
    }
    let key = part_name_key(target.as_str());
    cache
        .iter()
        .find(|(k, _)| part_name_key(k.as_str()) == key)
        .map(|(_, v)| v)
}

fn load_cached_media_part_rel(
    ctx: &mut PaintCtx<'_>,
    part_id: &PartId,
    rel_id: &str,
) -> Result<Option<CachedMedia>, PaintError> {
    let key = (part_id.as_str().to_owned(), rel_id.to_owned());
    if !ctx.media_cache.contains_key(&key) {
        let Some(media) = load_media_from_package(ctx.options, ctx.pkg, part_id, rel_id)? else {
            if ctx.pkg.relationships().find_by_id(Some(part_id), rel_id).is_none() {
                ctx.record_diag(
                    FidelityDiagnosticKind::MissingMediaRelationship,
                    "unresolved_rel_id",
                );
            } else if ctx.options.strict_predecoded_media {
                ctx.record_diag(
                    FidelityDiagnosticKind::UnsupportedEmbeddedMedia,
                    "skipped_strict_predecoded",
                );
            }
            return Ok(None);
        };
        if ctx.media_cache.len() >= MAX_PAINT_MEDIA_CACHE_ENTRIES {
            ctx.media_cache.pop_first();
        }
        ctx.media_cache.insert(key.clone(), media);
    }
    Ok(ctx.media_cache.get(&key).cloned())
}

fn load_media_from_package(
    options: &PaintOptions,
    pkg: &OoxmlPackage,
    part_id: &PartId,
    rel_id: &str,
) -> Result<Option<CachedMedia>, PaintError> {
    let Some(rel) = pkg.relationships().find_by_id(Some(part_id), rel_id) else {
        return Ok(None);
    };
    if rel.target_mode != TargetMode::Internal {
        return Err(PaintError::ExternalRelationshipRejected {
            part: part_id.as_str().to_owned(),
            rel_id: rel_id.to_owned(),
            target: rel.raw_target.clone(),
        });
    }
    let target = rel
        .resolved_target
        .as_ref()
        .ok_or_else(|| PaintError::PackagePartRead {
            part: rel.raw_target.clone(),
            reason: "internal relationship has no resolved package target".to_owned(),
        })?;
    if let Some(predecoded) = options.predecoded_media.as_deref()
        && let Some(entry) = lookup_predecoded_media(predecoded, target)
    {
        let media = match entry {
            PredecodedMediaEntry::Raster { raster, .. } => CachedMedia::Raster(Arc::clone(raster)),
            PredecodedMediaEntry::Svg {
                width_px,
                height_px,
                commands,
            } => CachedMedia::PretranslatedSvg {
                width_px: *width_px,
                height_px: *height_px,
                commands: Arc::clone(commands),
            },
        };
        return Ok(Some(media));
    }
    if options.strict_predecoded_media {
        return Ok(None);
    }
    let bytes = pkg
        .raw_part(target)
        .ok_or_else(|| PaintError::PackagePartRead {
            part: target.as_str().to_owned(),
            reason: "embedded media part missing from OPC package".to_owned(),
        })?;
    let media = if looks_like_svg(target.as_str(), bytes) {
        CachedMedia::Svg(parse_svg_tree(bytes)?)
    } else {
        CachedMedia::Raster(Arc::new(decode_raster_image(bytes)?))
    };
    Ok(Some(media))
}

fn emit_brush_fill(
    rect: kurbo::Rect,
    vector_path: Option<&kurbo::BezPath>,
    brush: PaintBrush,
    list: &mut PageDisplayList,
) {
    let path = vector_path
        .cloned()
        .unwrap_or_else(|| rect_to_closed_path(rect));
    list.push(DisplayCommand::FillPathBrush(Box::new(BrushFillPath {
        path,
        fill_rule: PaintFillRule::NonZero,
        brush,
    })));
}

fn paint_shading_box(
    rect: kurbo::Rect,
    color: RgbColor,
    pattern: Option<ShadingPatternSpec>,
    dark_canvas: bool,
    _diagnostics: Option<&mut FidelityDiagnostics>,
    list: &mut PageDisplayList,
) {
    if rect.width() <= 0.0 || rect.height() <= 0.0 {
        return;
    }
    if let Some(pat) = pattern
        && !dark_canvas
    {
        let brush = crate::fills::build_wml_shading_pattern_brush(
            pat,
            rgb_to_rgba8(pat.fg_color),
            rgb_to_rgba8(color),
            kurbo::Point::new(rect.x0, rect.y0),
        );
        emit_brush_fill(rect, None, brush, list);
        return;
    }
    fill_positive_rect(
        rect,
        adapt_shading_for_dark_canvas(rgb_to_rgba8(color), dark_canvas),
        list,
    );
}

fn paint_page_background(
    ctx: &mut PaintCtx<'_>,
    page_rect: kurbo::Rect,
    bg: &PageBackground,
    list: &mut PageDisplayList,
) -> Result<(), PaintError> {
    fill_positive_rect(page_rect, rgb_to_rgba8(bg.base_color), list);
    let Some(fill) = &bg.fill else {
        return Ok(());
    };
    let origin = kurbo::Point::new(page_rect.x0, page_rect.y0);
    match fill {
        VmlBackgroundFill::PatternImage {
            part_id,
            rel_id,
            fg_color,
            bg_color,
        } => {
            if let Some(CachedMedia::Raster(tile)) =
                load_cached_media_part_rel(ctx, part_id, rel_id)?
                && let Some(brush) = crate::fills::build_vml_pattern_brush(
                    &tile,
                    rgb_to_rgba8(*fg_color),
                    rgb_to_rgba8(*bg_color),
                    origin,
                )
            {
                emit_brush_fill(page_rect, None, brush, list);
            }
        }
        VmlBackgroundFill::FrameImage { part_id, rel_id } => {
            if let Some(CachedMedia::Raster(image)) =
                load_cached_media_part_rel(ctx, part_id, rel_id)?
            {
                list.push(DisplayCommand::DrawImage {
                    rect: page_rect,
                    image,
                    opacity: 1.0,
                });
            }
        }
        VmlBackgroundFill::TileImage { part_id, rel_id } => {
            if let Some(CachedMedia::Raster(tile)) =
                load_cached_media_part_rel(ctx, part_id, rel_id)?
                && let Some(brush) = crate::fills::build_tile_image_brush(&tile, 1.0, origin)
            {
                emit_brush_fill(page_rect, None, brush, list);
            }
        }
        VmlBackgroundFill::LinearGradient {
            angle_deg, stops, ..
        } => {
            if let Some(brush) =
                crate::fills::build_linear_gradient_brush(page_rect, *angle_deg, true, stops)
            {
                emit_brush_fill(page_rect, None, brush, list);
            }
        }
        VmlBackgroundFill::RadialGradient {
            center_x,
            center_y,
            stops,
        } => {
            if let Some(brush) = crate::fills::build_radial_gradient_brush(
                page_rect, *center_x, *center_y, stops,
            ) {
                emit_brush_fill(page_rect, None, brush, list);
            }
        }
    }
    Ok(())
}

fn paint_procedural_shape_fill(
    rect: kurbo::Rect,
    vector_path: Option<&kurbo::BezPath>,
    fill: &ShapeFill,
    list: &mut PageDisplayList,
) {
    if rect.width() <= 0.0 || rect.height() <= 0.0 {
        return;
    }
    match fill {
        ShapeFill::LinearGradient { angle_deg, stops } => {
            if let Some(brush) =
                crate::fills::build_linear_gradient_brush(rect, *angle_deg, false, stops)
            {
                emit_brush_fill(rect, vector_path, brush, list);
            }
        }
        ShapeFill::RadialGradient {
            center_x,
            center_y,
            stops,
        } => {
            if let Some(brush) =
                crate::fills::build_radial_gradient_brush(rect, *center_x, *center_y, stops)
            {
                emit_brush_fill(rect, vector_path, brush, list);
            }
        }
        ShapeFill::Pattern {
            preset,
            fg_color,
            fg_alpha,
            bg_color,
            bg_alpha,
        } => {
            let fg = Rgba8::rgba(
                fg_color.r,
                fg_color.g,
                fg_color.b,
                (fg_alpha.clamp(0.0, 1.0) * 255.0).round() as u8,
            );
            let bg = Rgba8::rgba(
                bg_color.r,
                bg_color.g,
                bg_color.b,
                (bg_alpha.clamp(0.0, 1.0) * 255.0).round() as u8,
            );
            let brush = crate::fills::build_ooxml_pattern_brush(
                preset,
                fg,
                bg,
                kurbo::Point::new(rect.x0, rect.y0),
            );
            emit_brush_fill(rect, vector_path, brush, list);
        }
        ShapeFill::Blip { .. } | ShapeFill::VmlPatternImage { .. } => {}
    }
}

fn paint_shape_fill_with_extras(
    ctx: &mut PaintCtx<'_>,
    rect: kurbo::Rect,
    vector_path: Option<&kurbo::BezPath>,
    extras: &rocx_layout::DrawingStyleExtras,
    fill: &ShapeFill,
    list: &mut PageDisplayList,
) -> Result<(), PaintError> {
    if !extras.subpaths.is_empty() {
        for sub in &extras.subpaths {
            if sub.fill_mode != rocx_layout::ShapePathFillMode::None {
                paint_shape_fill(ctx, rect, Some(&sub.path), fill, list)?;
            }
        }
        Ok(())
    } else {
        paint_shape_fill(ctx, rect, vector_path, fill, list)
    }
}

fn paint_shape_fill(
    ctx: &mut PaintCtx<'_>,
    rect: kurbo::Rect,
    vector_path: Option<&kurbo::BezPath>,
    fill: &ShapeFill,
    list: &mut PageDisplayList,
) -> Result<(), PaintError> {
    if rect.width() <= 0.0 || rect.height() <= 0.0 {
        return Ok(());
    }
    match fill {
        ShapeFill::LinearGradient { .. }
        | ShapeFill::RadialGradient { .. } => {
            paint_procedural_shape_fill(rect, vector_path, fill, list);
        }
        ShapeFill::Pattern { preset, .. } => {
            if !crate::fills::is_supported_preset_pattern(preset) {
                ctx.record_diag(
                    FidelityDiagnosticKind::UnsupportedFillPattern,
                    "pattern_fallback_pct",
                );
            }
            paint_procedural_shape_fill(rect, vector_path, fill, list);
        }
        ShapeFill::Blip {
            part_id,
            rel_id,
            stretch_fill_rect,
            crop,
            opacity,
            tile,
        } => {
            let alpha = opacity.clamp(0.0, 1.0);
            if alpha <= 0.0 {
                return Ok(());
            }
            let Some(media) = load_cached_media_part_rel(ctx, part_id, rel_id)? else {
                return Ok(());
            };
            if *tile {
                if let CachedMedia::Raster(tile_img) = media
                    && let Some(brush) = crate::fills::build_tile_image_brush(
                        &tile_img,
                        alpha,
                        kurbo::Point::new(rect.x0, rect.y0),
                    )
                {
                    emit_brush_fill(rect, vector_path, brush, list);
                }
                return Ok(());
            }
            let target_rect = match stretch_fill_rect {
                Some([l, t, r, b]) => {
                    let x0 = rect.x0 + rect.width() * *l;
                    let y0 = rect.y0 + rect.height() * *t;
                    let x1 = rect.x1 - rect.width() * *r;
                    let y1 = rect.y1 - rect.height() * *b;
                    kurbo::Rect::new(x0.min(x1), y0.min(y1), x0.max(x1), y0.max(y1))
                }
                None => rect,
            };
            let has_crop = crop.left > 1e-6
                || crop.top > 1e-6
                || crop.right > 1e-6
                || crop.bottom > 1e-6;
            let paint_rect = if has_crop {
                expanded_cropped_rect(target_rect, *crop)
            } else {
                target_rect
            };
            let needs_clip = has_crop || stretch_fill_rect.is_some();
            if needs_clip {
                if let Some(vp) = vector_path {
                    list.push(DisplayCommand::PushClipPath(Box::new(ClipPathCommand {
                        path: vp.clone(),
                        fill_rule: PaintFillRule::NonZero,
                    })));
                } else {
                    list.push(DisplayCommand::PushClip(rect));
                }
            }
            if let CachedMedia::Raster(image) = media {
                list.push(DisplayCommand::DrawImage {
                    rect: paint_rect,
                    image,
                    opacity: alpha,
                });
            } else {
                ctx.record_diag(
                    FidelityDiagnosticKind::UnsupportedFillPattern,
                    "non_raster_blip_fill",
                );
            }
            if needs_clip {
                list.push(DisplayCommand::PopClip);
            }
        }
        ShapeFill::VmlPatternImage {
            part_id,
            rel_id,
            fg_color,
            fg_alpha,
            bg_color,
            bg_alpha,
        } => {
            if let Some(CachedMedia::Raster(tile)) = load_cached_media_part_rel(ctx, part_id, rel_id)?
            {
                let fg = Rgba8::rgba(
                    fg_color.r,
                    fg_color.g,
                    fg_color.b,
                    (fg_alpha.clamp(0.0, 1.0) * 255.0).round() as u8,
                );
                let bg = Rgba8::rgba(
                    bg_color.r,
                    bg_color.g,
                    bg_color.b,
                    (bg_alpha.clamp(0.0, 1.0) * 255.0).round() as u8,
                );
                if let Some(brush) = crate::fills::build_vml_pattern_brush(
                    &tile,
                    fg,
                    bg,
                    kurbo::Point::new(rect.x0, rect.y0),
                ) {
                    emit_brush_fill(rect, vector_path, brush, list);
                }
            }
        }
    }
    Ok(())
}

fn paint_list_bullet_image(
    ctx: &mut PaintCtx<'_>,
    bullet_img: &ListMarkerImage,
    list: &mut PageDisplayList,
) -> Result<(), PaintError> {
    if bullet_img.rect.width() <= 0.0 || bullet_img.rect.height() <= 0.0 {
        return Ok(());
    }
    let bullet_drawing = DrawingBox {
        node_id: NodeId(0),
        part_id: bullet_img.numbering_part_id.clone(),
        embed_rel_id: Some(Arc::clone(&bullet_img.rel_id)),
        rect: bullet_img.rect,
        rotation_deg: 0.0,
        flip_h: false,
        flip_v: false,
        opacity: 1.0,
        crop: CropRectFraction::default(),
        vector_path: None,
        fill_color: None,
        stroke_color: None,
        stroke_width_pt: 0.0,
        textbox_blocks: Arc::from([]),
        image_effects: None,
        stroke_dash: ShapeStrokeDash::Solid,
        linked_txbx_id: None,
        linked_txbx_seq: None,
        has_overflow: false,
        diagram_shapes: Arc::from([]),
        attachment_card: None,
        shape_fill: None,
        text_warp: None,
        style_extras: None,
    };
    paint_embedded_drawing_media(ctx, &bullet_drawing, &bullet_img.rel_id, list)
}

fn paint_embedded_drawing_media(
    ctx: &mut PaintCtx<'_>,
    drawing: &DrawingBox,
    rel_id: &str,
    list: &mut PageDisplayList,
) -> Result<(), PaintError> {
    let Some(cached) = load_cached_media_part_rel(ctx, &drawing.part_id, rel_id)? else {
        return Ok(());
    };
    let opacity = if drawing.opacity.is_finite() {
        drawing.opacity.clamp(0.0, 1.0)
    } else {
        1.0
    };
    if opacity <= 0.0 {
        return Ok(());
    }
    let has_crop = drawing.crop.left > 1e-6
        || drawing.crop.top > 1e-6
        || drawing.crop.right > 1e-6
        || drawing.crop.bottom > 1e-6;
    let paint_rect = if has_crop {
        expanded_cropped_rect(drawing.rect, drawing.crop)
    } else {
        drawing.rect
    };

    match &cached {
        CachedMedia::Svg(tree) => {
            emit_cached_svg_drawing(tree, drawing, paint_rect, has_crop, opacity, list);
        }
        CachedMedia::PretranslatedSvg {
            width_px,
            height_px,
            commands,
        } => {
            emit_pretranslated_svg_drawing(
                (*width_px, *height_px),
                commands,
                drawing,
                paint_rect,
                has_crop,
                opacity,
                list,
            );
        }
        CachedMedia::Raster(base_image) => {
            let effective_image = match drawing
                .image_effects
                .as_deref()
                .filter(|fx| !fx.is_identity())
            {
                None => Arc::clone(base_image),
                Some(effects) => {
                    let fx_key = (
                        drawing.part_id.as_str().to_owned(),
                        rel_id.to_owned(),
                        hash_image_effects(effects),
                    );
                    if let Some(cached_fx) = ctx.filtered_raster_cache.get(&fx_key) {
                        Arc::clone(cached_fx)
                    } else {
                        let processed = Arc::new(apply_image_effects(base_image, effects));
                        if ctx.filtered_raster_cache.len() >= MAX_PAINT_MEDIA_CACHE_ENTRIES {
                            ctx.filtered_raster_cache.pop_first();
                        }
                        ctx.filtered_raster_cache
                            .insert(fx_key, Arc::clone(&processed));
                        processed
                    }
                }
            };
            emit_cached_raster_drawing(
                &effective_image,
                drawing,
                paint_rect,
                has_crop,
                opacity,
                list,
            );
        }
    }
    Ok(())
}

fn expanded_cropped_rect(rect: kurbo::Rect, crop: CropRectFraction) -> kurbo::Rect {
    let vis_w = (1.0 - crop.left - crop.right).clamp(0.001, 1.0);
    let vis_h = (1.0 - crop.top - crop.bottom).clamp(0.001, 1.0);
    let full_w = rect.width() / vis_w;
    let full_h = rect.height() / vis_h;
    let x0 = rect.x0 - crop.left * full_w;
    let y0 = rect.y0 - crop.top * full_h;
    kurbo::Rect::new(x0, y0, x0 + full_w, y0 + full_h)
}

fn emit_cached_svg_drawing(
    tree: &usvg::Tree,
    drawing: &DrawingBox,
    paint_rect: kurbo::Rect,
    has_crop: bool,
    opacity: f32,
    list: &mut PageDisplayList,
) {
    let has_opacity = opacity < 1.0 - f32::EPSILON;
    if has_opacity {
        list.push(DisplayCommand::PushOpacity(opacity));
    }
    if has_crop {
        let has_xform = drawing.rotation_deg.abs() > 1e-6 || drawing.flip_h || drawing.flip_v;
        if has_xform {
            list.push(DisplayCommand::PushTransform(drawing_placement_transform(
                drawing.rect,
                drawing.rotation_deg,
                drawing.flip_h,
                drawing.flip_v,
            )));
        }
        list.push(DisplayCommand::PushClip(drawing.rect));
        for cmd in translate_svg_tree_to_commands(tree, paint_rect, 0.0, false, false) {
            list.push(cmd);
        }
        list.push(DisplayCommand::PopClip);
        if has_xform {
            list.push(DisplayCommand::PopTransform);
        }
    } else {
        let cmds = translate_svg_tree_to_commands(
            tree,
            drawing.rect,
            drawing.rotation_deg,
            drawing.flip_h,
            drawing.flip_v,
        );
        for cmd in cmds {
            list.push(cmd);
        }
    }
    if has_opacity {
        list.push(DisplayCommand::PopOpacity);
    }
}

fn emit_pretranslated_svg_drawing(
    intrinsic_px: (f64, f64),
    commands: &[DisplayCommand],
    drawing: &DrawingBox,
    paint_rect: kurbo::Rect,
    has_crop: bool,
    opacity: f32,
    list: &mut PageDisplayList,
) {
    let (svg_w, svg_h) = intrinsic_px;
    let target_rect = if has_crop { paint_rect } else { drawing.rect };
    let target_w = target_rect.width();
    let target_h = target_rect.height();
    if svg_w <= 0.0 || svg_h <= 0.0 || target_w <= 0.0 || target_h <= 0.0 {
        return;
    }

    let has_opacity = opacity < 1.0 - f32::EPSILON;
    if has_opacity {
        list.push(DisplayCommand::PushOpacity(opacity));
    }
    let svg_to_target = kurbo::Affine::translate((target_rect.x0, target_rect.y0))
        * kurbo::Affine::scale_non_uniform(target_w / svg_w, target_h / svg_h);

    if has_crop {
        let has_xform = drawing.rotation_deg.abs() > 1e-6 || drawing.flip_h || drawing.flip_v;
        if has_xform {
            list.push(DisplayCommand::PushTransform(drawing_placement_transform(
                drawing.rect,
                drawing.rotation_deg,
                drawing.flip_h,
                drawing.flip_v,
            )));
        }
        list.push(DisplayCommand::PushClip(drawing.rect));
        list.push(DisplayCommand::PushTransform(svg_to_target));
        list.push(DisplayCommand::PushClip(kurbo::Rect::new(
            0.0, 0.0, svg_w, svg_h,
        )));
        for cmd in commands {
            list.push(cmd.clone());
        }
        list.push(DisplayCommand::PopClip);
        list.push(DisplayCommand::PopTransform);
        list.push(DisplayCommand::PopClip);
        if has_xform {
            list.push(DisplayCommand::PopTransform);
        }
    } else {
        let placement = drawing_placement_transform(
            drawing.rect,
            drawing.rotation_deg,
            drawing.flip_h,
            drawing.flip_v,
        );
        list.push(DisplayCommand::PushTransform(placement * svg_to_target));
        list.push(DisplayCommand::PushClip(kurbo::Rect::new(
            0.0, 0.0, svg_w, svg_h,
        )));
        for cmd in commands {
            list.push(cmd.clone());
        }
        list.push(DisplayCommand::PopClip);
        list.push(DisplayCommand::PopTransform);
    }

    if has_opacity {
        list.push(DisplayCommand::PopOpacity);
    }
}

fn emit_cached_raster_drawing(
    image: &Arc<RasterImageData>,
    drawing: &DrawingBox,
    paint_rect: kurbo::Rect,
    has_crop: bool,
    opacity: f32,
    list: &mut PageDisplayList,
) {
    let has_xform = drawing.rotation_deg.abs() > 1e-6 || drawing.flip_h || drawing.flip_v;
    if has_xform {
        list.push(DisplayCommand::PushTransform(drawing_placement_transform(
            drawing.rect,
            drawing.rotation_deg,
            drawing.flip_h,
            drawing.flip_v,
        )));
    }
    if has_crop {
        list.push(DisplayCommand::PushClip(drawing.rect));
    }
    list.push(DisplayCommand::DrawImage {
        rect: paint_rect,
        image: Arc::clone(image),
        opacity,
    });
    if has_crop {
        list.push(DisplayCommand::PopClip);
    }
    if has_xform {
        list.push(DisplayCommand::PopTransform);
    }
}

fn looks_like_svg(target: &str, bytes: &[u8]) -> bool {
    if target.to_ascii_lowercase().ends_with(".svg") {
        return true;
    }
    let slice = &bytes[..bytes.len().min(4096)];
    let text = match std::str::from_utf8(slice) {
        Ok(s) => s,
        Err(err) if err.error_len().is_none() && bytes.len() > slice.len() => {
            std::str::from_utf8(&slice[..err.valid_up_to()]).unwrap_or("")
        }
        Err(_) => return false,
    };
    let mut rest = text.trim_start_matches(['\u{FEFF}', ' ', '\t', '\r', '\n']);
    for _ in 0..16 {
        if let Some(after_decl) = rest.strip_prefix("<?")
            && let Some(end) = after_decl.find("?>")
        {
            rest = after_decl[end + 2..].trim_start();
        } else if let Some(after_comment) = rest.strip_prefix("<!--")
            && let Some(end) = after_comment.find("-->")
        {
            rest = after_comment[end + 3..].trim_start();
        } else {
            break;
        }
    }
    if let Some(after_svg) = rest.strip_prefix("<svg") {
        return after_svg.is_empty()
            || matches!(
                after_svg.as_bytes()[0],
                b'>' | b' ' | b'\t' | b'\r' | b'\n' | b'/'
            );
    }
    rest.starts_with("<svg:svg")
}

fn paint_ruby_box(ctx: &mut PaintCtx<'_>, ruby: &RubyLayoutBox, list: &mut PageDisplayList) {
    let mut env = RunPaintEnv {
        options: ctx.options,
        fonts: Some(ctx.fonts),
        semantics: ctx.semantics.as_mut(),
        active_warp: None,
    };
    let ruby_link_floor = env
        .semantics
        .as_deref()
        .map_or(0, SemanticCollector::link_count);
    for run in ruby.base_runs.iter() {
        paint_run_inner(
            &mut env,
            run,
            ruby.vertical_mode,
            ruby_link_floor,
            false,
            list,
        );
    }
    for run in ruby.rt_runs.iter() {
        paint_run_inner(
            &mut env,
            run,
            ruby.vertical_mode,
            ruby_link_floor,
            false,
            list,
        );
    }
}

fn sesame_emphasis_path(cx: f64, cy: f64, r: f64) -> kurbo::BezPath {
    let mut p = kurbo::BezPath::new();
    p.move_to((cx + r * 0.45, cy - r * 1.1));
    p.curve_to(
        (cx + r * 0.95, cy - r * 0.35),
        (cx + r * 0.35, cy + r * 0.85),
        (cx - r * 0.45, cy + r * 1.15),
    );
    p.curve_to(
        (cx - r * 0.85, cy + r * 0.45),
        (cx - r * 0.25, cy - r * 0.55),
        (cx + r * 0.45, cy - r * 1.1),
    );
    p.close_path();
    p
}

fn emit_single_emphasis_mark(
    mark: EmphasisMark,
    cx: f64,
    cy: f64,
    size: f64,
    color: Rgba8,
    list: &mut PageDisplayList,
) {
    if !(cx.is_finite() && cy.is_finite()) {
        return;
    }
    match mark {
        EmphasisMark::None => {}
        EmphasisMark::Dot | EmphasisMark::UnderDot => {
            let r = (size * 0.085).clamp(0.75, 2.5);
            list.push(DisplayCommand::FillPath {
                path: circle_bez_path(cx, cy, r),
                color,
            });
        }
        EmphasisMark::Circle => {
            let r = (size * 0.11).clamp(0.95, 3.0);
            list.push(DisplayCommand::StrokePath {
                path: circle_bez_path(cx, cy, r),
                color,
                width_pt: (size * 0.055).clamp(0.5, 1.4),
            });
        }
        EmphasisMark::Comma => {
            let r = (size * 0.105).clamp(0.85, 2.8);
            list.push(DisplayCommand::FillPath {
                path: sesame_emphasis_path(cx, cy, r),
                color,
            });
        }
    }
}

fn collect_cluster_spans_for_emphasis(run: &PositionedRun) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    let mut i = 0usize;
    while i < run.glyphs.len() {
        let cid = run.glyphs[i].cluster_utf16;
        let mut end = i + 1;
        while end < run.glyphs.len() && run.glyphs[end].cluster_utf16 == cid {
            end += 1;
        }
        out.push((i, end));
        i = end;
    }
    out
}

fn paint_emphasis_marks_horizontal(
    run: &PositionedRun,
    color: Rgba8,
    shift: f32,
    list: &mut PageDisplayList,
) {
    if run.emphasis_mark == EmphasisMark::None || run.glyphs.is_empty() {
        return;
    }
    let size = f64::from(run.font_size_pt.max(1.0));
    let eff_y = run.baseline_y_pt - f64::from(shift);
    let cy = match run.emphasis_mark {
        EmphasisMark::UnderDot => eff_y + run.descent_pt.max(size * 0.18) + size * 0.12,
        EmphasisMark::Dot | EmphasisMark::Comma | EmphasisMark::Circle => {
            eff_y - run.ascent_pt.max(size * 0.72) - size * 0.12
        }
        EmphasisMark::None => return,
    };
    for (s, e) in collect_cluster_spans_for_emphasis(run) {
        let x0 = f64::from(run.glyphs[s].x_pt);
        let last = &run.glyphs[e - 1];
        let adv = f64::from(last.advance_pt).max(size * 0.25);
        let x1 = f64::from(last.x_pt) + adv;
        emit_single_emphasis_mark(run.emphasis_mark, 0.5 * (x0 + x1), cy, size, color, list);
    }
}

fn paint_emphasis_marks_rotated(
    run: &PositionedRun,
    (bx, by, is_cw): (f64, f64, bool),
    color: Rgba8,
    shift: f32,
    list: &mut PageDisplayList,
) {
    if run.emphasis_mark == EmphasisMark::None || run.glyphs.is_empty() {
        return;
    }
    let size = f64::from(run.font_size_pt.max(1.0));
    let eff_y = -f64::from(shift);
    let cy = match run.emphasis_mark {
        EmphasisMark::UnderDot => eff_y + run.descent_pt.max(size * 0.18) + size * 0.12,
        EmphasisMark::Dot | EmphasisMark::Comma | EmphasisMark::Circle => {
            eff_y - run.ascent_pt.max(size * 0.72) - size * 0.12
        }
        EmphasisMark::None => return,
    };
    for (s, e) in collect_cluster_spans_for_emphasis(run) {
        let g0 = &run.glyphs[s];
        let gl = &run.glyphs[e - 1];
        let lx0 = if is_cw {
            f64::from(g0.y_pt) - by
        } else {
            by - f64::from(g0.y_pt)
        };
        let lx1 = if is_cw {
            f64::from(gl.y_pt) - by
        } else {
            by - f64::from(gl.y_pt)
        } + f64::from(gl.advance_pt).max(size * 0.25);
        let _ = bx;
        emit_single_emphasis_mark(run.emphasis_mark, 0.5 * (lx0 + lx1), cy, size, color, list);
    }
}

fn paint_emphasis_marks_upright_vertical(
    run: &PositionedRun,
    color: Rgba8,
    shift: f32,
    list: &mut PageDisplayList,
) {
    if run.emphasis_mark == EmphasisMark::None || run.glyphs.is_empty() {
        return;
    }
    let size = f64::from(run.font_size_pt.max(1.0));
    let side_offset = match run.emphasis_mark {
        EmphasisMark::UnderDot => -size * 0.58,
        EmphasisMark::Dot | EmphasisMark::Comma | EmphasisMark::Circle => size * 0.58,
        EmphasisMark::None => return,
    };
    for (s, e) in collect_cluster_spans_for_emphasis(run) {
        let g0 = &run.glyphs[s];
        let gl = &run.glyphs[e - 1];
        let cx = f64::from(g0.x_pt) + f64::from(shift) + side_offset;
        let y0 = f64::from(g0.y_pt);
        let adv = f64::from(gl.advance_pt).max(size * 0.25);
        let y1 = f64::from(gl.y_pt) + adv;
        emit_single_emphasis_mark(run.emphasis_mark, cx, 0.5 * (y0 + y1), size, color, list);
    }
}

fn paint_math_box(ctx: &mut PaintCtx<'_>, math: &MathLayoutBox, list: &mut PageDisplayList) {
    paint_math_box_inner(ctx.options, Some(ctx.fonts), ctx.semantics.as_mut(), math, list);
}

fn paint_math_box_inner(
    options: &PaintOptions,
    fonts: Option<&FontRegistry>,
    semantics: Option<&mut SemanticCollector<'_>>,
    math: &MathLayoutBox,
    list: &mut PageDisplayList,
) {
    for sh in math.shadings.iter() {
        paint_shading_box(
            sh.rect,
            sh.color,
            sh.pattern,
            options.dark_canvas,
            None,
            list,
        );
    }
    let default_color = adapt_color_for_dark_canvas(rgb_to_rgba8(math.default_color), options.dark_canvas);
    for rule in math.rules.iter() {
        fill_positive_rect(*rule, default_color, list);
    }
    for path in math.paths.iter() {
        list.push(DisplayCommand::StrokePath {
            path: path.clone(),
            color: default_color,
            width_pt: 0.75,
        });
    }
    let mut env = RunPaintEnv {
        options,
        fonts,
        semantics,
        active_warp: None,
    };
    let math_link_floor = env
        .semantics
        .as_deref()
        .map_or(0, SemanticCollector::link_count);
    for run in math.runs.iter() {
        paint_run_inner(
            &mut env,
            run,
            VerticalLayoutMode::Horizontal,
            math_link_floor,
            false,
            list,
        );
    }
}

/// Paints an isolated [`MathLayoutBox`] centered and fitted inside `(width_pt, height_pt)`
/// for live UI rasterization via `rocx-render` (`vello_cpu`).
pub fn paint_math_box_preview(
    math: &MathLayoutBox,
    width_pt: f64,
    height_pt: f64,
    dark_canvas: bool,
) -> Result<PageDisplayList, PaintError> {
    let w = width_pt.max(1.0);
    let h = height_pt.max(1.0);
    let mut list = PageDisplayList::new(0, w, h)?;
    let paper = if dark_canvas {
        DARK_CANVAS_PAPER_RGBA
    } else {
        Rgba8::WHITE
    };
    fill_positive_rect(kurbo::Rect::new(0.0, 0.0, w, h), paper, &mut list);
    let mw = math.rect.width().max(1.0);
    let mh = math.rect.height().max(1.0);
    let pad = 10.0_f64;
    let avail_w = (w - 2.0 * pad).max(8.0);
    let avail_h = (h - 2.0 * pad).max(8.0);
    let scale = (avail_w / mw).min(avail_h / mh).clamp(0.25, 1.5);
    let scaled_w = mw * scale;
    let scaled_h = mh * scale;
    let tx = (w - scaled_w) * 0.5 - math.rect.x0 * scale;
    let ty = (h - scaled_h) * 0.5 - math.rect.y0 * scale;
    list.push(DisplayCommand::PushTransform(
        kurbo::Affine::translate((tx, ty)) * kurbo::Affine::scale(scale),
    ));
    let options = PaintOptions {
        dark_canvas,
        ..PaintOptions::default()
    };
    paint_math_box_inner(&options, None, None, math, &mut list);
    list.push(DisplayCommand::PopTransform);
    Ok(list)
}

const fn shows_markup_overlays(mode: MarkupViewMode) -> bool {
    matches!(
        mode,
        MarkupViewMode::AllMarkup | MarkupViewMode::SimpleMarkup
    )
}

fn paint_comment_highlights(options: &PaintOptions, page: &PageLayout, list: &mut PageDisplayList) {
    for hl in &page.comment_highlights {
        if !hl.x_pt.is_finite()
            || !hl.y_pt.is_finite()
            || !hl.width_pt.is_finite()
            || !hl.height_pt.is_finite()
            || hl.width_pt <= 0.0
            || hl.height_pt <= 0.0
        {
            continue;
        }
        let selected = options
            .active_comment_id
            .as_deref()
            .is_some_and(|id| id == hl.comment_id);
        let color = comment_highlight_fill(hl.author_color, selected);
        fill_positive_rect(
            kurbo::Rect::new(
                hl.x_pt,
                hl.y_pt,
                hl.x_pt + hl.width_pt,
                hl.y_pt + hl.height_pt,
            ),
            color,
            list,
        );
    }
}

fn page_change_bar_x0(page: &PageLayout) -> Option<f64> {
    if !page.width_pt.is_finite() || !page.content_rect.x0.is_finite() {
        return None;
    }
    let max_x = (page.width_pt - CHANGE_BAR_WIDTH_PT).max(0.0);
    Some(
        (page.content_rect.x0 - CHANGE_BAR_OFFSET_PT)
            .max(2.0)
            .min(max_x),
    )
}

fn paint_page_change_bars(ctx: &mut PaintCtx<'_>, page: &PageLayout, list: &mut PageDisplayList) {
    let Some(bar_x0) = page_change_bar_x0(page) else {
        return;
    };
    if !suppresses_page_chrome(ctx.view_mode) {
        for hf in page.headers.iter().chain(page.footers.iter()) {
            collect_change_bars_in_blocks(ctx, &hf.blocks, bar_x0, 0, list);
        }
    }
    for col in page.columns.iter() {
        collect_change_bars_in_blocks(ctx, &col.blocks, bar_x0, 0, list);
    }
    collect_change_bars_in_blocks(ctx, &page.note_separator_blocks, bar_x0, 0, list);
    collect_change_bars_in_blocks(ctx, &page.footnotes, bar_x0, 0, list);
    collect_change_bars_in_blocks(ctx, &page.endnotes, bar_x0, 0, list);
    for anchor in page.floating_anchors.iter() {
        if let Some(drawing) = &anchor.drawing {
            collect_change_bars_in_blocks(ctx, &drawing.textbox_blocks, bar_x0, 0, list);
        }
    }
}

fn collect_change_bars_in_blocks(
    ctx: &mut PaintCtx<'_>,
    blocks: &[BlockBox],
    bar_x0: f64,
    depth: usize,
    list: &mut PageDisplayList,
) {
    if depth >= MAX_BLOCK_DEPTH {
        return;
    }
    for block in blocks {
        match block {
            BlockBox::Paragraph(para) => {
                emit_paragraph_change_bars(ctx, para, bar_x0, depth, list);
            }
            BlockBox::Table(table) => {
                for row in table.rows.iter() {
                    for cell in row.cells.iter() {
                        collect_change_bars_in_blocks(ctx, &cell.blocks, bar_x0, depth + 1, list);
                    }
                }
            }
            BlockBox::SubDocument(_) => {}
        }
    }
}

fn emit_paragraph_change_bars(
    ctx: &mut PaintCtx<'_>,
    para: &ParagraphBox,
    bar_x0: f64,
    depth: usize,
    list: &mut PageDisplayList,
) {
    for line in para.lines.iter() {
        if line.has_change_bar && line.rect.y0.is_finite() && line.rect.y1.is_finite() {
            let y0 = line.rect.y0.min(line.rect.y1);
            let y1 = line.rect.y0.max(line.rect.y1);
            let rect = kurbo::Rect::new(bar_x0, y0, bar_x0 + CHANGE_BAR_WIDTH_PT, y1);
            if rect.width() > 0.0 && rect.height() > 0.0 {
                let color = adapt_color_for_dark_canvas(
                    author_markup_color(
                        line.change_bar_author_color.unwrap_or(AuthorColorIndex(0)),
                    ),
                    ctx.options.dark_canvas,
                );
                fill_positive_rect(rect, color, list);
                if let Some(sem) = ctx.semantics.as_mut() {
                    sem.record_change_bar_rect(rect);
                }
            }
        }
        for sp in line.spacers.iter() {
            if let rocx_layout::InlineSpacerKind::InlineDrawing(Some(db)) = &sp.kind {
                collect_change_bars_in_blocks(ctx, &db.textbox_blocks, bar_x0, depth + 1, list);
            }
        }
    }
}

fn paint_selection_highlights(
    options: &PaintOptions,
    page_index: usize,
    list: &mut PageDisplayList,
) {
    for sel in &options.include_selection_highlights {
        if sel.page_index == page_index {
            fill_positive_rect(sel.rect, SELECTION_HIGHLIGHT_RGBA, list);
        }
    }
}

fn paint_page_redaction_overlays(
    options: &PaintOptions,
    page_index: usize,
    list: &mut PageDisplayList,
) {
    for &(target_page, rect, style) in &options.redaction_rects {
        if target_page != page_index || !is_positive_finite_rect(rect) {
            continue;
        }
        if options.redaction_preview_mode {
            paint_redaction_preview_rect(rect, style, list);
        } else {
            paint_redaction_opaque_rect(rect, style, list);
        }
    }
}

fn is_positive_finite_rect(rect: kurbo::Rect) -> bool {
    rect.x0.is_finite()
        && rect.y0.is_finite()
        && rect.x1.is_finite()
        && rect.y1.is_finite()
        && rect.width() > 0.0
        && rect.height() > 0.0
}

fn paint_redaction_opaque_rect(
    rect: kurbo::Rect,
    style: RedactionStyle,
    list: &mut PageDisplayList,
) {
    match style {
        RedactionStyle::Black => {
            list.push(DisplayCommand::FillRect {
                rect,
                color: Rgba8::BLACK,
            });
        }
        RedactionStyle::White => {
            list.push(DisplayCommand::FillRect {
                rect,
                color: Rgba8::WHITE,
            });
            list.push(DisplayCommand::StrokeRect {
                rect,
                color: REDACTION_WHITE_BORDER_RGBA,
                width_pt: REDACTION_BORDER_WIDTH_PT,
            });
        }
    }
}

fn paint_redaction_preview_rect(
    rect: kurbo::Rect,
    style: RedactionStyle,
    list: &mut PageDisplayList,
) {
    let fill_color = match style {
        RedactionStyle::Black => REDACTION_PREVIEW_BLACK_FILL_RGBA,
        RedactionStyle::White => REDACTION_PREVIEW_WHITE_FILL_RGBA,
    };
    list.push(DisplayCommand::FillRect {
        rect,
        color: fill_color,
    });
    let hatch = build_redaction_hatch_path(rect);
    if !hatch.elements().is_empty() {
        list.push(DisplayCommand::StrokePath {
            path: hatch,
            color: REDACTION_PREVIEW_HATCH_RGBA,
            width_pt: REDACTION_BORDER_WIDTH_PT,
        });
    }
    list.push(DisplayCommand::StrokeRect {
        rect,
        color: REDACTION_PREVIEW_BORDER_RGBA,
        width_pt: REDACTION_BORDER_WIDTH_PT,
    });
}

fn build_redaction_hatch_path(rect: kurbo::Rect) -> kurbo::BezPath {
    let mut path = kurbo::BezPath::new();
    let span = (rect.x1 - rect.x0) + (rect.y1 - rect.y0);
    if !span.is_finite() || span <= 0.0 {
        return path;
    }
    let step = REDACTION_HATCH_STEP_PT.max(span / MAX_REDACTION_HATCH_LINES as f64);
    let min_k = rect.x0 + rect.y0;
    let max_k = rect.x1 + rect.y1;
    let mut count = 0_usize;
    let mut k = min_k + step;
    while k < max_k && count < MAX_REDACTION_HATCH_LINES {
        let xa = rect.x0.max(k - rect.y1);
        let xb = rect.x1.min(k - rect.y0);
        if xb - xa > 1e-3 {
            path.move_to((xa, k - xa));
            path.line_to((xb, k - xb));
        }
        k += step;
        count += 1;
    }
    path
}

fn paint_page_formatting_marks(
    page: &PageLayout,
    suppress_chrome: bool,
    dark_canvas: bool,
    list: &mut PageDisplayList,
) {
    let mark_color = adapt_color_for_dark_canvas(FORMATTING_MARK_RGBA, dark_canvas);
    if !suppress_chrome {
        for hf in page.headers.iter().chain(page.footers.iter()) {
            collect_formatting_marks_in_blocks(&hf.blocks, 0, mark_color, list);
        }
    }
    for col in page.columns.iter() {
        collect_formatting_marks_in_blocks(&col.blocks, 0, mark_color, list);
    }
    collect_formatting_marks_in_blocks(&page.note_separator_blocks, 0, mark_color, list);
    collect_formatting_marks_in_blocks(&page.footnotes, 0, mark_color, list);
    collect_formatting_marks_in_blocks(&page.endnotes, 0, mark_color, list);
    for anchor in page.floating_anchors.iter() {
        if let Some(drawing) = &anchor.drawing {
            collect_formatting_marks_in_blocks(&drawing.textbox_blocks, 0, mark_color, list);
        }
    }
}

fn paint_draft_break_rules(
    page: &PageLayout,
    already_painted_line_breaks: bool,
    dark_canvas: bool,
    list: &mut PageDisplayList,
) {
    let mark_color = adapt_color_for_dark_canvas(FORMATTING_MARK_RGBA, dark_canvas);
    for col in page.columns.iter() {
        collect_draft_breaks_in_blocks(
            &col.blocks,
            already_painted_line_breaks,
            0,
            mark_color,
            list,
        );
    }
    for pair in page.columns.windows(2) {
        if !column_ends_with_section_break(&pair[0])
            && let Some(span) = finite_rect_x_span(pair[0].rect)
        {
            let mark = FormattingMarkBox {
                kind: FormattingMarkKind::SectionBreak,
                x_pt: span.0,
                baseline_y_pt: pair[0].rect.y1,
                font_size_pt: 11.0,
                advance_pt: span.1 - span.0,
            };
            emit_break_rule(Some(span), &mark, 11.0, true, 0.85, mark_color, list);
        }
    }
}

fn column_ends_with_section_break(col: &rocx_layout::SectionColumnBox) -> bool {
    let Some(BlockBox::Paragraph(para)) = col.blocks.last() else {
        return false;
    };
    para.lines.last().is_some_and(|line| {
        line.formatting_marks
            .iter()
            .any(|m| m.kind == FormattingMarkKind::SectionBreak)
    })
}

fn collect_draft_breaks_in_blocks(
    blocks: &[BlockBox],
    already_painted_line_breaks: bool,
    depth: usize,
    mark_color: Rgba8,
    list: &mut PageDisplayList,
) {
    if depth >= MAX_BLOCK_DEPTH {
        return;
    }
    for block in blocks {
        match block {
            BlockBox::Paragraph(para) => {
                paint_paragraph_draft_breaks(
                    para,
                    already_painted_line_breaks,
                    depth,
                    mark_color,
                    list,
                );
            }
            BlockBox::Table(table) => {
                for row in table.rows.iter() {
                    for cell in row.cells.iter() {
                        collect_draft_breaks_in_blocks(
                            &cell.blocks,
                            already_painted_line_breaks,
                            depth + 1,
                            mark_color,
                            list,
                        );
                    }
                }
            }
            BlockBox::SubDocument(_) => {}
        }
    }
}

fn paint_paragraph_draft_breaks(
    para: &ParagraphBox,
    already_painted_line_breaks: bool,
    depth: usize,
    mark_color: Rgba8,
    list: &mut PageDisplayList,
) {
    let span = finite_rect_x_span(para.content_rect);
    if para.lines.is_empty() {
        let needs_empty_pb =
            (!already_painted_line_breaks && para.utf16_len > 0) || para.page_break_before;
        if needs_empty_pb {
            let mark = FormattingMarkBox {
                kind: FormattingMarkKind::PageBreak,
                x_pt: para.empty_caret_x_pt,
                baseline_y_pt: para.empty_baseline_y_pt,
                font_size_pt: 11.0,
                advance_pt: 72.0,
            };
            emit_formatting_mark_with_color(&mark, span, mark_color, list);
        }
        return;
    }

    if para.page_break_before
        && !para.lines[0]
            .formatting_marks
            .iter()
            .any(|m| m.kind == FormattingMarkKind::PageBreak)
    {
        let mark = FormattingMarkBox {
            kind: FormattingMarkKind::PageBreak,
            x_pt: para.content_rect.x0,
            baseline_y_pt: para.content_rect.y0 + 3.0,
            font_size_pt: 11.0,
            advance_pt: 72.0,
        };
        emit_formatting_mark_with_color(&mark, span, mark_color, list);
    }

    for line in para.lines.iter() {
        if !already_painted_line_breaks {
            let line_span = span.or_else(|| finite_rect_x_span(line.rect));
            for mark in line.formatting_marks.iter() {
                if matches!(
                    mark.kind,
                    FormattingMarkKind::PageBreak | FormattingMarkKind::SectionBreak
                ) {
                    emit_formatting_mark_with_color(mark, line_span, mark_color, list);
                }
            }
        }
        for sp in line.spacers.iter() {
            if let rocx_layout::InlineSpacerKind::InlineDrawing(Some(db)) = &sp.kind {
                collect_draft_breaks_in_blocks(
                    &db.textbox_blocks,
                    already_painted_line_breaks,
                    depth + 1,
                    mark_color,
                    list,
                );
            }
        }
    }
}

fn collect_formatting_marks_in_blocks(
    blocks: &[BlockBox],
    depth: usize,
    mark_color: Rgba8,
    list: &mut PageDisplayList,
) {
    if depth >= MAX_BLOCK_DEPTH {
        return;
    }
    for block in blocks {
        match block {
            BlockBox::Paragraph(para) => {
                paint_paragraph_formatting_marks(para, depth, mark_color, list);
            }
            BlockBox::Table(table) => {
                for row in table.rows.iter() {
                    for cell in row.cells.iter() {
                        collect_formatting_marks_in_blocks(
                            &cell.blocks,
                            depth + 1,
                            mark_color,
                            list,
                        );
                    }
                }
            }
            BlockBox::SubDocument(_) => {}
        }
    }
}

fn paint_paragraph_formatting_marks(
    para: &ParagraphBox,
    depth: usize,
    mark_color: Rgba8,
    list: &mut PageDisplayList,
) {
    if para.lines.is_empty() {
        let fs = if para.empty_line_height_pt.is_finite() && para.empty_line_height_pt > 0.0 {
            (para.empty_line_height_pt * 0.78).clamp(8.0, 36.0)
        } else {
            11.0
        };
        let para_span = finite_rect_x_span(para.content_rect);
        if para.utf16_len > 0 {
            let pb = FormattingMarkBox {
                kind: FormattingMarkKind::PageBreak,
                x_pt: para.empty_caret_x_pt,
                baseline_y_pt: para.empty_baseline_y_pt,
                font_size_pt: fs,
                advance_pt: 0.0,
            };
            emit_formatting_mark_with_color(&pb, para_span, mark_color, list);
        }
        let pilcrow = FormattingMarkBox {
            kind: FormattingMarkKind::ParagraphMark,
            x_pt: para.empty_caret_x_pt,
            baseline_y_pt: para.empty_baseline_y_pt,
            font_size_pt: fs,
            advance_pt: 0.0,
        };
        emit_formatting_mark_with_color(&pilcrow, para_span, mark_color, list);
        return;
    }

    for line in para.lines.iter() {
        let rule_span = resolve_line_rule_span(line, para);
        for mark in line.formatting_marks.iter() {
            emit_formatting_mark_with_color(mark, rule_span, mark_color, list);
        }
        for sp in line.spacers.iter() {
            if let rocx_layout::InlineSpacerKind::InlineDrawing(Some(db)) = &sp.kind {
                collect_formatting_marks_in_blocks(&db.textbox_blocks, depth + 1, mark_color, list);
            }
        }
    }
}

fn finite_rect_x_span(rect: kurbo::Rect) -> Option<(f64, f64)> {
    if rect.x0.is_finite() && rect.x1.is_finite() && rect.x1 > rect.x0 + 1.0 {
        Some((rect.x0, rect.x1))
    } else {
        None
    }
}

fn resolve_line_rule_span(line: &LineBox, para: &ParagraphBox) -> Option<(f64, f64)> {
    finite_rect_x_span(line.rect).or_else(|| finite_rect_x_span(para.content_rect))
}

#[cfg(test)]
fn emit_formatting_mark(
    mark: &FormattingMarkBox,
    rule_span: Option<(f64, f64)>,
    list: &mut PageDisplayList,
) {
    emit_formatting_mark_with_color(mark, rule_span, FORMATTING_MARK_RGBA, list);
}

fn emit_formatting_mark_with_color(
    mark: &FormattingMarkBox,
    rule_span: Option<(f64, f64)>,
    mark_color: Rgba8,
    list: &mut PageDisplayList,
) {
    if !mark.x_pt.is_finite() || !mark.baseline_y_pt.is_finite() || !mark.font_size_pt.is_finite() {
        return;
    }
    let fs = mark.font_size_pt.clamp(6.0, 96.0);
    let stroke_w = (fs * 0.075).clamp(0.65, 2.2);
    match mark.kind {
        FormattingMarkKind::Space => emit_space_dot(mark, fs, mark_color, list),
        FormattingMarkKind::NonBreakingSpace => {
            emit_nbsp_circle(mark, fs, stroke_w, mark_color, list);
        }
        FormattingMarkKind::Tab => emit_tab_arrow(mark, fs, stroke_w, mark_color, list),
        FormattingMarkKind::LineBreak => {
            emit_line_break_arrow(
                mark.x_pt,
                mark.baseline_y_pt,
                fs,
                stroke_w,
                mark_color,
                list,
            );
        }
        FormattingMarkKind::ParagraphMark => {
            emit_pilcrow_mark(
                mark.x_pt,
                mark.baseline_y_pt,
                fs,
                stroke_w,
                mark_color,
                list,
            );
        }
        FormattingMarkKind::PageBreak => {
            emit_break_rule(rule_span, mark, fs, false, stroke_w, mark_color, list);
        }
        FormattingMarkKind::SectionBreak => {
            emit_break_rule(rule_span, mark, fs, true, stroke_w, mark_color, list);
        }
        FormattingMarkKind::BidiControl => {
            emit_bidi_control_tick(
                mark.x_pt,
                mark.baseline_y_pt,
                fs,
                stroke_w,
                mark_color,
                list,
            );
        }
    }
}

fn circle_bez_path(cx: f64, cy: f64, r: f64) -> kurbo::BezPath {
    let k = 0.552_284_749_8 * r;
    let mut path = kurbo::BezPath::new();
    path.move_to((cx + r, cy));
    path.curve_to((cx + r, cy + k), (cx + k, cy + r), (cx, cy + r));
    path.curve_to((cx - k, cy + r), (cx - r, cy + k), (cx - r, cy));
    path.curve_to((cx - r, cy - k), (cx - k, cy - r), (cx, cy - r));
    path.curve_to((cx + k, cy - r), (cx + r, cy - k), (cx + r, cy));
    path.close_path();
    path
}

fn emit_space_dot(
    mark: &FormattingMarkBox,
    fs: f64,
    mark_color: Rgba8,
    list: &mut PageDisplayList,
) {
    let half_adv = if mark.advance_pt.is_finite() && mark.advance_pt > 0.0 {
        mark.advance_pt * 0.5
    } else {
        fs * 0.14
    };
    let cx = mark.x_pt + half_adv;
    let cy = mark.baseline_y_pt - fs * 0.30;
    let r = (fs * 0.068).clamp(0.65, 2.4);
    list.push(DisplayCommand::FillPath {
        path: circle_bez_path(cx, cy, r),
        color: mark_color,
    });
}

fn emit_nbsp_circle(
    mark: &FormattingMarkBox,
    fs: f64,
    stroke_w: f64,
    mark_color: Rgba8,
    list: &mut PageDisplayList,
) {
    let half_adv = if mark.advance_pt.is_finite() && mark.advance_pt > 0.0 {
        mark.advance_pt * 0.5
    } else {
        fs * 0.16
    };
    let cx = mark.x_pt + half_adv;
    let cy = mark.baseline_y_pt - fs * 0.56;
    let r = (fs * 0.125).clamp(1.1, 3.6);
    list.push(DisplayCommand::StrokePath {
        path: circle_bez_path(cx, cy, r),
        color: mark_color,
        width_pt: (stroke_w * 0.9).max(0.6),
    });
}

fn emit_tab_arrow(
    mark: &FormattingMarkBox,
    fs: f64,
    stroke_w: f64,
    mark_color: Rgba8,
    list: &mut PageDisplayList,
) {
    let span = if mark.advance_pt.is_finite() && mark.advance_pt > 2.0 {
        mark.advance_pt
    } else {
        fs * 0.85
    };
    let arrow_len = (fs * 0.85).min((span * 0.78).max(2.5));
    let ax0 = mark.x_pt + ((span - arrow_len) * 0.5).max(0.5);
    let ax1 = ax0 + arrow_len;
    let cy = mark.baseline_y_pt - fs * 0.32;
    let head = (fs * 0.18).min(arrow_len * 0.42).max(1.0);
    let mut path = kurbo::BezPath::new();
    path.move_to((ax0, cy));
    path.line_to((ax1, cy));
    path.move_to((ax1 - head, cy - head));
    path.line_to((ax1, cy));
    path.line_to((ax1 - head, cy + head));
    list.push(DisplayCommand::StrokePath {
        path,
        color: mark_color,
        width_pt: stroke_w,
    });
}

fn emit_line_break_arrow(
    x_pt: f64,
    baseline_y_pt: f64,
    fs: f64,
    stroke_w: f64,
    mark_color: Rgba8,
    list: &mut PageDisplayList,
) {
    let cy = baseline_y_pt - fs * 0.26;
    let top_y = baseline_y_pt - fs * 0.58;
    let left_x = x_pt + fs * 0.12;
    let right_x = x_pt + fs * 0.62;
    let head = fs * 0.15;
    let mut path = kurbo::BezPath::new();
    path.move_to((right_x, top_y));
    path.line_to((right_x, cy));
    path.line_to((left_x, cy));
    path.move_to((left_x + head, cy - head));
    path.line_to((left_x, cy));
    path.line_to((left_x + head, cy + head));
    list.push(DisplayCommand::StrokePath {
        path,
        color: mark_color,
        width_pt: stroke_w,
    });
}

fn emit_pilcrow_mark(
    x_pt: f64,
    baseline_y_pt: f64,
    fs: f64,
    stroke_w: f64,
    mark_color: Rgba8,
    list: &mut PageDisplayList,
) {
    let left_x = x_pt + fs * 0.12;
    let stem1_x = left_x + fs * 0.28;
    let stem2_x = stem1_x + fs * 0.16;
    let top_y = baseline_y_pt - fs * 0.74;
    let bowl_bot_y = baseline_y_pt - fs * 0.34;
    let bot_y = baseline_y_pt + fs * 0.04;
    let mid_y = (top_y + bowl_bot_y) * 0.5;

    let mut bowl = kurbo::BezPath::new();
    bowl.move_to((stem1_x, top_y));
    bowl.curve_to(
        (left_x - fs * 0.04, top_y),
        (left_x - fs * 0.04, mid_y),
        (left_x, mid_y),
    );
    bowl.curve_to(
        (left_x - fs * 0.04, bowl_bot_y),
        (left_x - fs * 0.04, bowl_bot_y),
        (stem1_x, bowl_bot_y),
    );
    bowl.close_path();
    list.push(DisplayCommand::FillPath {
        path: bowl,
        color: mark_color,
    });

    let mut stems = kurbo::BezPath::new();
    stems.move_to((stem1_x, top_y));
    stems.line_to((stem1_x, bot_y));
    stems.move_to((stem2_x, top_y));
    stems.line_to((stem2_x, bot_y));
    stems.move_to((left_x + fs * 0.14, top_y));
    stems.line_to((stem2_x + stroke_w * 0.35, top_y));
    list.push(DisplayCommand::StrokePath {
        path: stems,
        color: mark_color,
        width_pt: stroke_w,
    });
}

fn emit_bidi_control_tick(
    x_pt: f64,
    baseline_y_pt: f64,
    fs: f64,
    stroke_w: f64,
    mark_color: Rgba8,
    list: &mut PageDisplayList,
) {
    let bot_y = baseline_y_pt - fs * 0.14;
    let top_y = baseline_y_pt - fs * 0.72;
    let flag_w = fs * 0.18;
    let mut path = kurbo::BezPath::new();
    path.move_to((x_pt, bot_y));
    path.line_to((x_pt, top_y));
    path.line_to((x_pt + flag_w, top_y + fs * 0.09));
    path.line_to((x_pt, top_y + fs * 0.18));
    list.push(DisplayCommand::StrokePath {
        path,
        color: mark_color,
        width_pt: (stroke_w * 0.9).max(0.6),
    });
}

fn emit_break_rule(
    rule_span: Option<(f64, f64)>,
    mark: &FormattingMarkBox,
    fs: f64,
    double_line: bool,
    stroke_w: f64,
    mark_color: Rgba8,
    list: &mut PageDisplayList,
) {
    let (x0, x1) = rule_span.unwrap_or_else(|| {
        let adv = if mark.advance_pt.is_finite() && mark.advance_pt > 8.0 {
            mark.advance_pt
        } else {
            72.0
        };
        (mark.x_pt, mark.x_pt + adv)
    });
    let base_y = mark.baseline_y_pt - fs * 0.25;
    let rule_stroke = (stroke_w * 0.85).clamp(0.65, 1.4);
    let dot_len = 2.0;
    let gap_len = 2.5;
    if double_line {
        let half_sep = (fs * 0.11).clamp(1.1, 2.0);
        for y in [base_y - half_sep, base_y + half_sep] {
            let path = build_dotted_rule_path(x0, x1, y, dot_len, gap_len);
            if !path.is_empty() {
                list.push(DisplayCommand::StrokePath {
                    path,
                    color: mark_color,
                    width_pt: rule_stroke,
                });
            }
        }
    } else {
        let path = build_dotted_rule_path(x0, x1, base_y, dot_len, gap_len);
        if !path.is_empty() {
            list.push(DisplayCommand::StrokePath {
                path,
                color: mark_color,
                width_pt: rule_stroke,
            });
        }
    }
}

fn build_dotted_rule_path(
    x0: f64,
    x1: f64,
    y_pt: f64,
    dot_len: f64,
    gap_len: f64,
) -> kurbo::BezPath {
    let mut path = kurbo::BezPath::new();
    if !x0.is_finite() || !x1.is_finite() || !y_pt.is_finite() || x1 <= x0 + 1.0 {
        return path;
    }
    let step = (dot_len + gap_len).max(1.0);
    let mut x = x0;
    for _ in 0..MAX_BREAK_DASH_SEGMENTS {
        if x >= x1 {
            break;
        }
        let seg_end = (x + dot_len).min(x1);
        path.move_to((x, y_pt));
        path.line_to((seg_end, y_pt));
        x += step;
    }
    path
}

fn paint_page_squiggles(
    page: &PageLayout,
    suppress_chrome: bool,
    dark_canvas: bool,
    list: &mut PageDisplayList,
) {
    if !suppress_chrome {
        for hf in page.headers.iter().chain(page.footers.iter()) {
            collect_squiggles_in_blocks(&hf.blocks, 0, dark_canvas, list);
        }
    }
    for col in page.columns.iter() {
        collect_squiggles_in_blocks(&col.blocks, 0, dark_canvas, list);
    }
    collect_squiggles_in_blocks(&page.note_separator_blocks, 0, dark_canvas, list);
    collect_squiggles_in_blocks(&page.footnotes, 0, dark_canvas, list);
    collect_squiggles_in_blocks(&page.endnotes, 0, dark_canvas, list);
    for anchor in page.floating_anchors.iter() {
        if let Some(drawing) = &anchor.drawing {
            collect_squiggles_in_blocks(&drawing.textbox_blocks, 0, dark_canvas, list);
        }
    }
}

fn collect_squiggles_in_blocks(
    blocks: &[BlockBox],
    depth: usize,
    dark_canvas: bool,
    list: &mut PageDisplayList,
) {
    if depth >= MAX_BLOCK_DEPTH {
        return;
    }
    for block in blocks {
        match block {
            BlockBox::Paragraph(para) => {
                for sq in para.proof_squiggles.iter() {
                    emit_squiggle(sq, dark_canvas, list);
                }
                for line in para.lines.iter() {
                    for sp in line.spacers.iter() {
                        if let rocx_layout::InlineSpacerKind::InlineDrawing(Some(db)) = &sp.kind {
                            collect_squiggles_in_blocks(
                                &db.textbox_blocks,
                                depth + 1,
                                dark_canvas,
                                list,
                            );
                        }
                    }
                }
            }
            BlockBox::Table(table) => {
                for row in table.rows.iter() {
                    for cell in row.cells.iter() {
                        collect_squiggles_in_blocks(&cell.blocks, depth + 1, dark_canvas, list);
                    }
                }
            }
            BlockBox::SubDocument(_) => {}
        }
    }
}

fn emit_squiggle(sq: &PositionedProofSpan, dark_canvas: bool, list: &mut PageDisplayList) {
    if sq.width_pt <= 0.0 || !sq.width_pt.is_finite() {
        return;
    }
    let base_color = match sq.span.severity {
        ProofSeverity::Error => SPELL_ERROR_RGBA,
        ProofSeverity::Warning => GRAMMAR_WARNING_RGBA,
        ProofSeverity::Suggestion => STYLE_SUGGESTION_RGBA,
    };
    let color = adapt_color_for_dark_canvas(base_color, dark_canvas);
    list.push(DisplayCommand::SpellSquiggle {
        start_x: sq.x_pt,
        end_x: sq.x_pt + sq.width_pt,
        baseline_y: sq.baseline_y_pt,
        color,
    });
}

pub(crate) fn fill_positive_rect(rect: kurbo::Rect, color: Rgba8, list: &mut PageDisplayList) {
    if rect.width() > 0.0 && rect.height() > 0.0 && color.a > 0 {
        list.push(DisplayCommand::FillRect { rect, color });
    }
}

pub(crate) const fn rgb_to_rgba8(c: RgbColor) -> Rgba8 {
    Rgba8::rgb(c.r, c.g, c.b)
}

fn relative_luma(c: Rgba8) -> f64 {
    let r = f64::from(c.r) / 255.0;
    let g = f64::from(c.g) / 255.0;
    let b = f64::from(c.b) / 255.0;
    0.2126 * r + 0.7152 * g + 0.0722 * b
}

fn rgb_to_hsl(c: Rgba8) -> (f64, f64, f64) {
    let r = f64::from(c.r) / 255.0;
    let g = f64::from(c.g) / 255.0;
    let b = f64::from(c.b) / 255.0;
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let l = (max + min) * 0.5;
    let d = max - min;
    if d <= 1e-6 {
        return (0.0, 0.0, l);
    }
    let s = if l > 0.5 {
        d / (2.0 - max - min)
    } else {
        d / (max + min)
    };
    let mut h = if (max - r).abs() <= 1e-6 {
        (g - b) / d + if g < b { 6.0 } else { 0.0 }
    } else if (max - g).abs() <= 1e-6 {
        (b - r) / d + 2.0
    } else {
        (r - g) / d + 4.0
    };
    h /= 6.0;
    (h, s, l)
}

fn hue_to_channel(p: f64, q: f64, t: f64) -> f64 {
    let wrapped = t.rem_euclid(1.0);
    if wrapped < 1.0 / 6.0 {
        p + (q - p) * 6.0 * wrapped
    } else if wrapped < 0.5 {
        q
    } else if wrapped < 2.0 / 3.0 {
        p + (q - p) * (2.0 / 3.0 - wrapped) * 6.0
    } else {
        p
    }
}

fn hsl_to_rgb(h: f64, s: f64, l: f64) -> (u8, u8, u8) {
    let clamped_s = s.clamp(0.0, 1.0);
    let clamped_l = l.clamp(0.0, 1.0);
    if clamped_s <= 1e-6 {
        let ch = (clamped_l * 255.0).round().clamp(0.0, 255.0) as u8;
        return (ch, ch, ch);
    }
    let q = if clamped_l < 0.5 {
        clamped_l * (1.0 + clamped_s)
    } else {
        clamped_l + clamped_s - clamped_l * clamped_s
    };
    let p = 2.0 * clamped_l - q;
    let r = (hue_to_channel(p, q, h + 1.0 / 3.0) * 255.0)
        .round()
        .clamp(0.0, 255.0) as u8;
    let g = (hue_to_channel(p, q, h) * 255.0).round().clamp(0.0, 255.0) as u8;
    let b = (hue_to_channel(p, q, h - 1.0 / 3.0) * 255.0)
        .round()
        .clamp(0.0, 255.0) as u8;
    (r, g, b)
}

/// Adapts a foreground ink, border, separator, or hairline color for display on the dark `#1E1E1E`
/// document canvas while preserving bright highlight/accent chroma and passing colors through
/// untouched when `dark_canvas` is `false`.
#[must_use]
pub fn adapt_color_for_dark_canvas(color: Rgba8, dark_canvas: bool) -> Rgba8 {
    if !dark_canvas || color.a == 0 {
        return color;
    }
    let lum = relative_luma(color);
    if lum >= 0.45 {
        return color;
    }
    let (h, s, l) = rgb_to_hsl(color);
    let target_l = if s < 0.15 {
        (0.90 - l * 0.62).clamp(0.62, 0.90)
    } else {
        (0.88 - l * 0.58).clamp(0.58, 0.88)
    };
    let (r, g, b) = hsl_to_rgb(h, s, target_l);
    Rgba8::rgba(r, g, b, color.a)
}

/// Resolves the page paper sheet color for dark canvas rendering, mapping default `#FFFFFF` paper
/// and light neutral backgrounds to `#1E1E1E` while leaving dark backgrounds dark.
#[must_use]
pub fn adapt_paper_color_for_dark_canvas(paper_color: Rgba8, dark_canvas: bool) -> Rgba8 {
    if !dark_canvas || paper_color.a == 0 {
        return paper_color;
    }
    if paper_color == Rgba8::WHITE {
        return DARK_CANVAS_PAPER_RGBA;
    }
    let lum = relative_luma(paper_color);
    if lum < 0.45 {
        return paper_color;
    }
    let (h, s, l) = rgb_to_hsl(paper_color);
    if lum >= 0.85 && s < 0.10 {
        return DARK_CANVAS_PAPER_RGBA;
    }
    let target_l = if lum >= 0.85 {
        0.14
    } else {
        (0.34 - (l - 0.45) * 0.40).clamp(0.14, 0.34)
    };
    let (r, g, b) = hsl_to_rgb(h, s.min(0.45), target_l);
    Rgba8::rgba(r, g, b, paper_color.a)
}

pub(crate) fn adapt_shading_for_dark_canvas(color: Rgba8, dark_canvas: bool) -> Rgba8 {
    if !dark_canvas || color.a == 0 {
        return color;
    }
    let lum = relative_luma(color);
    let (h, s, l) = rgb_to_hsl(color);
    if s < 0.15 {
        if lum >= 0.78 {
            return Rgba8::rgba(0x2A, 0x2A, 0x2A, color.a);
        }
        if lum <= 0.15 {
            return Rgba8::rgba(0x32, 0x32, 0x32, color.a);
        }
        return color;
    }
    if lum >= 0.55 {
        let target_l = (0.34 - (l - 0.55) * 0.25).clamp(0.22, 0.36);
        let (r, g, b) = hsl_to_rgb(h, s, target_l);
        return Rgba8::rgba(r, g, b, color.a);
    }
    color
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use rocx_layout::{BorderBox, BorderEdgeKind, RgbColor};

    use super::{border_rect_to_path, looks_like_svg};

    #[test]
    fn border_rect_to_path_honors_edge_kind_even_when_narrow_or_short() {
        let narrow_top = BorderBox {
            edge: BorderEdgeKind::Top,
            rect: kurbo::Rect::new(10.0, 20.0, 11.0, 26.0),
            style_val: Arc::from("single"),
            width_pt: 6.0,
            color: RgbColor::new(0, 0, 0),
            shadow: false,
        };
        let top_path = border_rect_to_path(&narrow_top);
        assert_eq!(
            top_path.elements(),
            &[
                kurbo::PathEl::MoveTo(kurbo::Point::new(10.0, 23.0)),
                kurbo::PathEl::LineTo(kurbo::Point::new(11.0, 23.0)),
            ]
        );

        let short_left = BorderBox {
            edge: BorderEdgeKind::Left,
            rect: kurbo::Rect::new(10.0, 20.0, 16.0, 21.0),
            style_val: Arc::from("single"),
            width_pt: 6.0,
            color: RgbColor::new(0, 0, 0),
            shadow: false,
        };
        let left_path = border_rect_to_path(&short_left);
        assert_eq!(
            left_path.elements(),
            &[
                kurbo::PathEl::MoveTo(kurbo::Point::new(13.0, 20.0)),
                kurbo::PathEl::LineTo(kurbo::Point::new(13.0, 21.0)),
            ]
        );
    }

    #[test]
    fn looks_like_svg_handles_multibyte_utf8_comment_across_byte_256() {
        let mut payload = String::from("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<!-- ");
        // Pad with 3-byte UTF-8 glyphs so byte 256 splits a multi-byte character.
        while payload.len() < 320 {
            payload.push('\u{2014}');
        }
        payload.push_str(
            " -->\n<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"10\" height=\"10\"/>",
        );
        assert!(looks_like_svg("word/media/image1.bin", payload.as_bytes()));
    }

    #[test]
    fn repeated_svg_placements_reuse_cached_usvg_tree_and_keep_invalid_svg_uncached() {
        use std::collections::BTreeMap;

        use rocx_contracts::{NodeId, PartId, ResourceLimits};
        use rocx_fonts::{DiscoveryMode, FontRegistry};
        use rocx_layout::DrawingBox;
        use rocx_store::{
            CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_RELS, CONTENT_TYPE_SETTINGS,
            CONTENT_TYPE_STYLES, OPC_CONTENT_TYPES_NS, OPC_RELS_NS, OoxmlPackage, REL_TYPE_IMAGE,
            REL_TYPE_OFFICE_DOCUMENT, REL_TYPE_SETTINGS, REL_TYPE_STYLES, WML_NS,
            write_zip_deterministic,
        };

        use super::{CachedMedia, PaintCtx, PaintOptions, paint_embedded_drawing_media};
        use crate::PageDisplayList;
        use crate::images::translate_svg_to_commands;

        let svg_bytes = br##"<svg xmlns="http://www.w3.org/2000/svg" width="40" height="20">
            <rect x="2" y="2" width="36" height="16" fill="#224488"/>
        </svg>"##;
        let bad_svg =
            br#"<!DOCTYPE svg [<!ENTITY lol "lol">]><svg xmlns="http://www.w3.org/2000/svg"/>"#;

        let doc_xml =
            format!(r#"<w:document xmlns:w="{WML_NS}"><w:body><w:p/></w:body></w:document>"#);
        let styles_xml = format!(r#"<w:styles xmlns:w="{WML_NS}"/>"#);
        let settings_xml = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
        let ct = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Default Extension="svg" ContentType="image/svg+xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/></Types>"#
        );
        let root_rels = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
        );
        let doc_rels = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rIdStyles" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="rIdSettings" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/><Relationship Id="rIdSvg" Type="{REL_TYPE_IMAGE}" Target="media/logo.svg"/><Relationship Id="rIdBadSvg" Type="{REL_TYPE_IMAGE}" Target="media/bad.svg"/></Relationships>"#
        );
        let parts = [
            ("[Content_Types].xml".to_owned(), ct.as_bytes()),
            ("_rels/.rels".to_owned(), root_rels.as_bytes()),
            (
                "word/_rels/document.xml.rels".to_owned(),
                doc_rels.as_bytes(),
            ),
            ("word/document.xml".to_owned(), doc_xml.as_bytes()),
            ("word/styles.xml".to_owned(), styles_xml.as_bytes()),
            ("word/settings.xml".to_owned(), settings_xml.as_bytes()),
            ("word/media/logo.svg".to_owned(), svg_bytes.as_slice()),
            ("word/media/bad.svg".to_owned(), bad_svg.as_slice()),
        ];
        let zip = write_zip_deterministic(&parts).expect("zip");
        let pkg = OoxmlPackage::from_bytes(&zip, &ResourceLimits::DEFAULT)
            .expect("open pkg")
            .0;

        let fonts = FontRegistry::new(DiscoveryMode::BundledOnly);
        let options = PaintOptions::default();
        let mut ctx = PaintCtx {
            pkg: &pkg,
            fonts: &fonts,
            options: &options,
            view_mode: rocx_contracts::DocumentViewMode::PrintLayout,
            page_background: None,
            media_cache: BTreeMap::new(),
            filtered_raster_cache: BTreeMap::new(),
            semantics: None,
            diagnostics: None,
            style_spotlight_indices: BTreeMap::new(),
            language_tag: super::LanguageTagPaintState::default(),
            line_number_color: crate::Rgba8::rgb(0x66, 0x66, 0x66),
            active_text_warp: None,
        };
        let part_id = PartId::new("word/document.xml").unwrap();

        let make_drawing = |rect: kurbo::Rect, rot: f64, flip_h: bool| DrawingBox {
            part_id: part_id.clone(),
            node_id: NodeId(1),
            rect,
            rotation_deg: rot,
            flip_h,
            flip_v: false,
            opacity: 1.0,
            crop: rocx_layout::CropRectFraction::default(),
            embed_rel_id: Some(Arc::from("rIdSvg")),
            vector_path: None,
            fill_color: None,
            stroke_color: None,
            stroke_width_pt: 0.0,
            textbox_blocks: Arc::from([]),
            image_effects: None,
            stroke_dash: rocx_contracts::ShapeStrokeDash::Solid,
            linked_txbx_id: None,
            linked_txbx_seq: None,
            has_overflow: false,
            diagram_shapes: Arc::from([]),
            attachment_card: None,
            shape_fill: None,
            text_warp: None,
            style_extras: None,
        };

        let d1 = make_drawing(kurbo::Rect::new(72.0, 72.0, 152.0, 112.0), 0.0, false);
        let d2 = make_drawing(kurbo::Rect::new(200.0, 140.0, 280.0, 180.0), 15.0, true);

        let mut page1 = PageDisplayList::new(0, 612.0, 792.0).unwrap();
        paint_embedded_drawing_media(&mut ctx, &d1, "rIdSvg", &mut page1).expect("first svg");
        assert_eq!(ctx.media_cache.len(), 1);
        let first_ptr = match ctx.media_cache.values().next().unwrap() {
            CachedMedia::Svg(tree) => Arc::as_ptr(tree),
            _ => panic!("expected CachedMedia::Svg"),
        };

        let mut page2 = PageDisplayList::new(1, 612.0, 792.0).unwrap();
        paint_embedded_drawing_media(&mut ctx, &d2, "rIdSvg", &mut page2).expect("second svg");
        assert_eq!(ctx.media_cache.len(), 1);
        let second_ptr = match ctx.media_cache.values().next().unwrap() {
            CachedMedia::Svg(tree) => Arc::as_ptr(tree),
            _ => panic!("expected CachedMedia::Svg"),
        };
        assert_eq!(
            first_ptr, second_ptr,
            "repeated SVG placements must share the same parsed Arc<usvg::Tree>"
        );

        let expected1 =
            translate_svg_to_commands(svg_bytes, d1.rect, d1.rotation_deg, d1.flip_h, d1.flip_v)
                .expect("direct translate 1");
        let expected2 =
            translate_svg_to_commands(svg_bytes, d2.rect, d2.rotation_deg, d2.flip_h, d2.flip_v)
                .expect("direct translate 2");
        assert_eq!(page1.commands, expected1);
        assert_eq!(page2.commands, expected2);

        // Invalid SVG must return PaintError::InvalidSvg and stay out of media_cache.
        let mut bad_drawing = d1;
        bad_drawing.embed_rel_id = Some(Arc::from("rIdBadSvg"));
        let err = paint_embedded_drawing_media(&mut ctx, &bad_drawing, "rIdBadSvg", &mut page1)
            .expect_err("DTD SVG must fail");
        assert!(matches!(err, crate::PaintError::InvalidSvg(_)));
        assert_eq!(ctx.media_cache.len(), 1, "invalid SVG must not be cached");
    }

    fn build_markup_test_pkg() -> rocx_store::OoxmlPackage {
        use rocx_contracts::ResourceLimits;
        use rocx_store::{
            CONTENT_TYPE_COMMENTS, CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_RELS,
            CONTENT_TYPE_SETTINGS, CONTENT_TYPE_STYLES, OPC_CONTENT_TYPES_NS, OPC_RELS_NS,
            OoxmlPackage, REL_TYPE_COMMENTS, REL_TYPE_OFFICE_DOCUMENT, REL_TYPE_SETTINGS,
            REL_TYPE_STYLES, WML_NS, write_zip_deterministic,
        };

        let doc_xml = format!(
            r#"<w:document xmlns:w="{WML_NS}">
              <w:body>
                <w:p>
                  <w:commentRangeStart w:id="1"/>
                  <w:r><w:t xml:space="preserve">Keep </w:t></w:r>
                  <w:ins w:id="10" w:author="Alice"><w:r><w:t xml:space="preserve">added </w:t></w:r></w:ins>
                  <w:del w:id="11" w:author="Bob"><w:r><w:delText xml:space="preserve">removed </w:delText></w:r></w:del>
                  <w:moveFrom w:id="12" w:author="Alice"><w:r><w:delText xml:space="preserve">mvout </w:delText></w:r></w:moveFrom>
                  <w:moveTo w:id="13" w:author="Alice"><w:r><w:t xml:space="preserve">mvin </w:t></w:r></w:moveTo>
                  <w:r><w:rPr><w:b/><w:rPrChange w:id="14" w:author="Bob"><w:rPr/></w:rPrChange></w:rPr><w:t>styled</w:t></w:r>
                  <w:commentRangeEnd w:id="1"/>
                  <w:r><w:commentReference w:id="1"/></w:r>
                </w:p>
                <w:p>
                  <w:commentRangeStart w:id="2"/>
                  <w:r><w:t>Clean second paragraph</w:t></w:r>
                  <w:commentRangeEnd w:id="2"/>
                  <w:r><w:commentReference w:id="2"/></w:r>
                </w:p>
              </w:body>
            </w:document>"#
        );
        let comments_xml = format!(
            r#"<w:comments xmlns:w="{WML_NS}">
              <w:comment w:id="1" w:author="Alice"><w:p><w:r><w:t>First note</w:t></w:r></w:p></w:comment>
              <w:comment w:id="2" w:author="Bob"><w:p><w:r><w:t>Second note</w:t></w:r></w:p></w:comment>
            </w:comments>"#
        );
        let styles_xml = format!(
            r#"<w:styles xmlns:w="{WML_NS}">
              <w:style w:type="paragraph" w:default="1" w:styleId="Normal">
                <w:rPr><w:rFonts w:ascii="Calibri" w:hAnsi="Calibri"/><w:sz w:val="22"/></w:rPr>
              </w:style>
            </w:styles>"#
        );
        let settings_xml = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
        let ct = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/><Override PartName="/word/comments.xml" ContentType="{CONTENT_TYPE_COMMENTS}"/></Types>"#
        );
        let root_rels = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
        );
        let doc_rels = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rIdStyles" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="rIdSettings" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/><Relationship Id="rIdComments" Type="{REL_TYPE_COMMENTS}" Target="comments.xml"/></Relationships>"#
        );
        let entries = [
            ("[Content_Types].xml".to_owned(), ct.as_bytes()),
            ("_rels/.rels".to_owned(), root_rels.as_bytes()),
            (
                "word/_rels/document.xml.rels".to_owned(),
                doc_rels.as_bytes(),
            ),
            ("word/document.xml".to_owned(), doc_xml.as_bytes()),
            ("word/styles.xml".to_owned(), styles_xml.as_bytes()),
            ("word/settings.xml".to_owned(), settings_xml.as_bytes()),
            ("word/comments.xml".to_owned(), comments_xml.as_bytes()),
        ];
        let zip = write_zip_deterministic(&entries).expect("zip");
        OoxmlPackage::from_bytes(&zip, &ResourceLimits::DEFAULT)
            .expect("open pkg")
            .0
    }

    fn assert_all_markup_page(
        page: &crate::PageDisplayList,
        sem: &crate::PagePdfSemantics,
        margin_x_limit: f64,
        alice_idx: rocx_contracts::AuthorColorIndex,
        bob_idx: rocx_contracts::AuthorColorIndex,
    ) {
        use crate::{
            DisplayCommand, PagePdfSemantics, StrokeDash, author_markup_color,
            comment_highlight_fill,
        };

        let alice_color = author_markup_color(alice_idx);
        let bob_color = author_markup_color(bob_idx);
        let cmds = &page.commands;

        assert!(cmds.iter().any(|c| matches!(
            c,
            DisplayCommand::DrawGlyphRun { color, .. }
                | DisplayCommand::DrawGlyphRunStyled { color, .. }
                if *color == alice_color
        )));
        assert!(cmds.iter().any(|c| matches!(
            c,
            DisplayCommand::DrawGlyphRun { color, .. }
                | DisplayCommand::DrawGlyphRunStyled { color, .. }
                if *color == bob_color
        )));
        assert!(cmds.iter().any(|c| matches!(
            c,
            DisplayCommand::StrokePathStyled { color, dash: StrokeDash::Solid, .. }
                if *color == alice_color || *color == bob_color
        )));
        assert!(cmds.iter().any(|c| matches!(
            c,
            DisplayCommand::StrokePathStyled { color, dash: StrokeDash::Double, .. }
                if *color == alice_color
        )));
        assert!(cmds.iter().any(|c| matches!(
            c,
            DisplayCommand::StrokePathStyled { color, dash: StrokeDash::Dotted, .. }
                if *color == bob_color
        )));

        assert!(!sem.change_bar_rects.is_empty());
        assert!(sem.change_bar_rects.iter().all(|r| {
            (r.width() - 2.0).abs() < 1e-6 && r.x1 <= margin_x_limit && r.height() > 0.0
        }));
        assert!(cmds.iter().any(|c| matches!(
            c,
            DisplayCommand::FillRect { rect, .. } if sem.change_bar_rects.contains(rect)
        )));

        let active_hl = comment_highlight_fill(alice_idx, true);
        let inactive_hl = comment_highlight_fill(bob_idx, false);
        assert!(active_hl.a > inactive_hl.a);
        let first_glyph_idx = cmds
            .iter()
            .position(|c| {
                matches!(
                    c,
                    DisplayCommand::DrawGlyphRun { .. } | DisplayCommand::DrawGlyphRunStyled { .. }
                )
            })
            .expect("glyph command");
        let active_hl_idx = cmds
            .iter()
            .position(
                |c| matches!(c, DisplayCommand::FillRect { color, .. } if *color == active_hl),
            )
            .expect("active comment highlight FillRect");
        let inactive_hl_idx = cmds
            .iter()
            .position(
                |c| matches!(c, DisplayCommand::FillRect { color, .. } if *color == inactive_hl),
            )
            .expect("inactive comment highlight FillRect");
        assert!(active_hl_idx < first_glyph_idx);
        assert!(inactive_hl_idx < first_glyph_idx);
        assert!(sem.comment_anchors.iter().any(|a| a.comment_id == "1"));
        assert!(sem.comment_anchors.iter().any(|a| a.comment_id == "2"));

        let sem_json = serde_json::to_string(sem).expect("serialize PagePdfSemantics");
        let decoded_sem: PagePdfSemantics =
            serde_json::from_str(&sem_json).expect("deserialize PagePdfSemantics");
        assert_eq!(decoded_sem.comment_anchors, sem.comment_anchors);
        assert_eq!(decoded_sem.change_bar_rects, sem.change_bar_rects);
    }

    fn assert_simple_and_suppressed_modes(
        pkg: &rocx_store::OoxmlPackage,
        fonts: &rocx_fonts::FontRegistry,
        all_layout: &rocx_layout::DocumentLayout,
        simple_layout: &rocx_layout::DocumentLayout,
        no_layout: &rocx_layout::DocumentLayout,
        orig_layout: &rocx_layout::DocumentLayout,
    ) {
        use rocx_contracts::{AuthorColorIndex, MarkupViewMode};

        use crate::{
            DisplayCommand, Rgba8, author_markup_color, comment_highlight_fill,
            paint_document_layout_with_semantics,
        };

        let alice_idx = all_layout.pages[0].author_colors["Alice"];
        let bob_idx = all_layout.pages[0].author_colors["Bob"];
        let alice_color = author_markup_color(alice_idx);
        let bob_color = author_markup_color(bob_idx);
        let active_hl = comment_highlight_fill(alice_idx, true);
        let inactive_hl = comment_highlight_fill(bob_idx, false);

        let simple_opts = super::PaintOptions {
            markup_mode: MarkupViewMode::SimpleMarkup,
            show_comment_highlights: false,
            active_comment_id: None,
            ..super::PaintOptions::default()
        };
        let (simple_pages, simple_sems) =
            paint_document_layout_with_semantics(simple_layout, pkg, fonts, &simple_opts)
                .expect("paint simple markup");
        let simple_cmds = &simple_pages[0].commands;
        assert!(!simple_sems[0].change_bar_rects.is_empty());
        assert!(!simple_sems[0].comment_anchors.is_empty());
        assert!(!simple_cmds.iter().any(|c| matches!(
            c,
            DisplayCommand::StrokePathStyled { color, .. }
                if *color == alice_color || *color == bob_color
        )));
        assert!(!simple_cmds.iter().any(|c| matches!(
            c,
            DisplayCommand::DrawGlyphRun { color, .. }
                | DisplayCommand::DrawGlyphRunStyled { color, .. }
                if *color != Rgba8::BLACK
        )));
        assert!(!simple_cmds.iter().any(|c| matches!(
            c,
            DisplayCommand::FillRect { color, .. } if *color == active_hl || *color == inactive_hl
        )));

        for (layout, mode) in [
            (no_layout, MarkupViewMode::NoMarkup),
            (orig_layout, MarkupViewMode::Original),
            (all_layout, MarkupViewMode::NoMarkup),
            (all_layout, MarkupViewMode::Original),
        ] {
            let opts = super::PaintOptions {
                markup_mode: mode,
                show_comment_highlights: true,
                active_comment_id: Some("1".to_owned()),
                ..super::PaintOptions::default()
            };
            let (pages, sems) = paint_document_layout_with_semantics(layout, pkg, fonts, &opts)
                .expect("paint suppressed markup mode");
            assert!(sems[0].change_bar_rects.is_empty());
            assert!(sems[0].comment_anchors.is_empty());
            assert!(!pages[0].commands.iter().any(|c| matches!(
                c,
                DisplayCommand::FillRect { color, .. }
                    if *color == alice_color
                        || *color == bob_color
                        || *color == active_hl
                        || *color == inactive_hl
            )));
            assert!(!pages[0].commands.iter().any(|c| matches!(
                c,
                DisplayCommand::DrawGlyphRun { color, .. }
                    | DisplayCommand::DrawGlyphRunStyled { color, .. }
                    if *color != Rgba8::BLACK
            )));
        }

        assert_eq!(
            author_markup_color(AuthorColorIndex(8)),
            author_markup_color(AuthorColorIndex(0))
        );
    }

    #[test]
    fn paint_all_markup_emits_author_colored_runs_decorations_change_bars_and_comment_highlights() {
        use std::collections::BTreeSet;

        use rocx_contracts::{AuthorColorIndex, MarkupFilter, MarkupViewMode};
        use rocx_fonts::{DiscoveryMode, FontRegistry, ShapedTextMeasurer};
        use rocx_layout::{LayoutOptions, layout_document_full};

        use crate::{
            AUTHOR_MARKUP_PALETTE, author_markup_color, paint_document_layout_with_semantics,
        };

        let unique: BTreeSet<(u8, u8, u8, u8)> = AUTHOR_MARKUP_PALETTE
            .iter()
            .map(|c| (c.r, c.g, c.b, c.a))
            .collect();
        assert_eq!(unique.len(), 8);
        assert_eq!(
            author_markup_color(AuthorColorIndex(15)),
            AUTHOR_MARKUP_PALETTE[7]
        );

        let pkg = build_markup_test_pkg();
        let fonts = Arc::new(FontRegistry::new(DiscoveryMode::BundledOnly));
        let measurer = ShapedTextMeasurer::new(Arc::clone(&fonts));
        let layout_mode = |mode: MarkupViewMode| {
            layout_document_full(
                &pkg,
                &measurer,
                None,
                &LayoutOptions {
                    markup_mode: mode,
                    markup_filter: MarkupFilter::default(),
                    ..LayoutOptions::default()
                },
            )
            .expect("layout")
        };

        let all_layout = layout_mode(MarkupViewMode::AllMarkup);
        let simple_layout = layout_mode(MarkupViewMode::SimpleMarkup);
        let no_layout = layout_mode(MarkupViewMode::NoMarkup);
        let orig_layout = layout_mode(MarkupViewMode::Original);

        let alice_idx = all_layout.pages[0].author_colors["Alice"];
        let bob_idx = all_layout.pages[0].author_colors["Bob"];
        assert_ne!(author_markup_color(alice_idx), author_markup_color(bob_idx));

        let all_opts = super::PaintOptions {
            markup_mode: MarkupViewMode::AllMarkup,
            show_comment_highlights: true,
            active_comment_id: Some("1".to_owned()),
            ..super::PaintOptions::default()
        };
        let (all_pages, all_sems) =
            paint_document_layout_with_semantics(&all_layout, &pkg, &fonts, &all_opts)
                .expect("paint all markup");
        assert_all_markup_page(
            &all_pages[0],
            &all_sems[0],
            all_layout.pages[0].content_rect.x0,
            alice_idx,
            bob_idx,
        );

        let all_no_active = super::PaintOptions {
            active_comment_id: None,
            ..all_opts.clone()
        };
        let (all_no_active_pages, _) =
            paint_document_layout_with_semantics(&all_layout, &pkg, &fonts, &all_no_active)
                .expect("paint without active comment");
        assert_ne!(
            all_pages[0].content_hash(),
            all_no_active_pages[0].content_hash()
        );

        let all_no_hl = super::PaintOptions {
            show_comment_highlights: false,
            ..all_opts
        };
        let (all_no_hl_pages, _) =
            paint_document_layout_with_semantics(&all_layout, &pkg, &fonts, &all_no_hl)
                .expect("paint without comment highlights");
        assert_ne!(
            all_pages[0].content_hash(),
            all_no_hl_pages[0].content_hash()
        );

        let (no_pages, _) = paint_document_layout_with_semantics(
            &no_layout,
            &pkg,
            &fonts,
            &super::PaintOptions::default(),
        )
        .expect("paint no markup");
        assert_ne!(all_pages[0].content_hash(), no_pages[0].content_hash());

        assert_simple_and_suppressed_modes(
            &pkg,
            &fonts,
            &all_layout,
            &simple_layout,
            &no_layout,
            &orig_layout,
        );
    }

    #[test]
    fn semantic_collector_aligns_utf16_run_texts_under_filtered_layout_and_mismatched_paint_mode() {
        use std::collections::BTreeSet;

        use rocx_contracts::{MarkupFilter, MarkupViewMode, ResourceLimits};
        use rocx_fonts::{DiscoveryMode, FontRegistry, ShapedTextMeasurer};
        use rocx_layout::{LayoutOptions, layout_document_full};
        use rocx_store::{
            CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_RELS, CONTENT_TYPE_SETTINGS,
            CONTENT_TYPE_STYLES, OPC_CONTENT_TYPES_NS, OPC_RELS_NS, OoxmlPackage,
            REL_TYPE_OFFICE_DOCUMENT, REL_TYPE_SETTINGS, REL_TYPE_STYLES, WML_NS,
            write_zip_deterministic,
        };

        use crate::paint_document_layout_with_semantics;

        let doc_xml = format!(
            r#"<w:document xmlns:w="{WML_NS}">
              <w:body>
                <w:p>
                  <w:r><w:t xml:space="preserve">Keep </w:t></w:r>
                  <w:ins w:id="10" w:author="Alice"><w:r><w:t xml:space="preserve">added </w:t></w:r></w:ins>
                  <w:del w:id="11" w:author="Bob"><w:r><w:delText xml:space="preserve">bobdel </w:delText></w:r></w:del>
                  <w:ins w:id="12" w:author="Alice"><w:r><w:t>tail</w:t></w:r></w:ins>
                </w:p>
              </w:body>
            </w:document>"#
        );
        let styles_xml = format!(
            r#"<w:styles xmlns:w="{WML_NS}">
              <w:style w:type="paragraph" w:default="1" w:styleId="Normal">
                <w:rPr><w:rFonts w:ascii="Calibri" w:hAnsi="Calibri"/><w:sz w:val="22"/></w:rPr>
              </w:style>
            </w:styles>"#
        );
        let settings_xml = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
        let ct = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/></Types>"#
        );
        let root_rels = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
        );
        let doc_rels = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rIdStyles" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="rIdSettings" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/></Relationships>"#
        );
        let entries = [
            ("[Content_Types].xml".to_owned(), ct.as_bytes()),
            ("_rels/.rels".to_owned(), root_rels.as_bytes()),
            (
                "word/_rels/document.xml.rels".to_owned(),
                doc_rels.as_bytes(),
            ),
            ("word/document.xml".to_owned(), doc_xml.as_bytes()),
            ("word/styles.xml".to_owned(), styles_xml.as_bytes()),
            ("word/settings.xml".to_owned(), settings_xml.as_bytes()),
        ];
        let zip = write_zip_deterministic(&entries).expect("zip");
        let pkg = OoxmlPackage::from_bytes(&zip, &ResourceLimits::DEFAULT)
            .expect("open pkg")
            .0;

        let fonts = Arc::new(FontRegistry::new(DiscoveryMode::BundledOnly));
        let measurer = ShapedTextMeasurer::new(Arc::clone(&fonts));
        let mut hidden_authors = BTreeSet::new();
        hidden_authors.insert("Bob".to_owned());
        let filter = MarkupFilter {
            hidden_authors,
            ..MarkupFilter::default()
        };
        let filtered_layout = layout_document_full(
            &pkg,
            &measurer,
            None,
            &LayoutOptions {
                markup_mode: MarkupViewMode::AllMarkup,
                markup_filter: filter.clone(),
                ..LayoutOptions::default()
            },
        )
        .expect("filtered layout");
        assert_eq!(filtered_layout.markup_mode, MarkupViewMode::AllMarkup);
        assert_eq!(filtered_layout.markup_filter, filter);

        for paint_opts in [
            super::PaintOptions {
                markup_mode: MarkupViewMode::AllMarkup,
                ..super::PaintOptions::default()
            },
            super::PaintOptions::default(),
        ] {
            let (_pages, sems) =
                paint_document_layout_with_semantics(&filtered_layout, &pkg, &fonts, &paint_opts)
                    .expect("paint filtered layout");
            let joined: String = sems[0]
                .run_texts
                .values()
                .map(|r| r.text.as_ref())
                .collect();
            assert_eq!(joined, "Keep added tail");
            assert!(sems[0].run_texts.values().all(|r| !r.text.is_empty()));
        }
    }

    #[test]
    fn painter_covers_decorations_tables_headings_lists_links_overlays_and_external_rel_rejection()
    {
        use std::io::Cursor;

        use image::{ImageBuffer, ImageFormat, Rgba};
        use rocx_contracts::{MarkupViewMode, ResourceLimits};
        use rocx_fonts::{DiscoveryMode, FontRegistry, ShapedTextMeasurer};
        use rocx_layout::{LayoutOptions, SelectionRect, layout_document_full};
        use rocx_proof::ProofEngine;
        use rocx_store::{
            CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_NUMBERING, CONTENT_TYPE_RELS,
            CONTENT_TYPE_SETTINGS, CONTENT_TYPE_STYLES, OPC_CONTENT_TYPES_NS, OPC_RELS_NS,
            OoxmlPackage, REL_TYPE_IMAGE, REL_TYPE_NUMBERING, REL_TYPE_OFFICE_DOCUMENT,
            REL_TYPE_SETTINGS, REL_TYPE_STYLES, WML_NS, write_zip_deterministic,
        };

        use crate::{
            DisplayCommand, PaintError, PaintOptions, PdfBlockRole, paint_document_layout,
            paint_document_layout_with_semantics,
        };

        let r_ns = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
        let wp_ns = "http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing";
        let a_ns = "http://schemas.openxmlformats.org/drawingml/2006/main";
        let pic_ns = "http://schemas.openxmlformats.org/drawingml/2006/picture";
        let doc_xml = format!(
            r#"<w:document xmlns:w="{WML_NS}" xmlns:r="{r_ns}" xmlns:wp="{wp_ns}" xmlns:a="{a_ns}" xmlns:pic="{pic_ns}">
              <w:body>
                <w:bookmarkStart w:id="0" w:name="top"/><w:bookmarkEnd w:id="0"/>
                <w:p><w:pPr><w:pStyle w:val="Heading1"/><w:pBdr><w:bottom w:val="single" w:sz="12" w:color="112233"/></w:pBdr><w:shd w:val="clear" w:fill="EFEFEF"/></w:pPr><w:r><w:t>Heading One</w:t></w:r></w:p>
                <w:p><w:pPr><w:numPr><w:ilvl w:val="0"/><w:numId w:val="1"/></w:numPr></w:pPr><w:hyperlink r:id="rIdExt"><w:r><w:rPr><w:u w:val="single"/><w:strike/><w:dstrike/><w:highlight w:val="yellow"/><w:vertAlign w:val="superscript"/></w:rPr><w:t>Link teh </w:t></w:r></w:hyperlink><w:hyperlink w:anchor="top"><w:r><w:t>Bm</w:t></w:r></w:hyperlink></w:p>
                <w:p><w:r><w:drawing><wp:inline><wp:extent cx="457200" cy="457200"/><wp:docPr id="1" name="Pic" descr="Sample Alt"/><a:graphic><a:graphicData><pic:pic><pic:blipFill><a:blip r:embed="rIdImg"/></pic:blipFill><pic:spPr/></pic:pic></a:graphicData></a:graphic></wp:inline></w:drawing></w:r></w:p>
                <w:tbl><w:tblGrid><w:gridCol w:w="3000"/><w:gridCol w:w="3000"/></w:tblGrid><w:tr><w:tc><w:tcPr><w:shd w:val="clear" w:fill="DDEEFF"/></w:tcPr><w:p><w:r><w:t>C1</w:t></w:r></w:p></w:tc><w:tc><w:p><w:r><w:t>C2</w:t></w:r></w:p></w:tc></w:tr></w:tbl>
              </w:body>
            </w:document>"#
        );
        let styles_xml = format!(
            r#"<w:styles xmlns:w="{WML_NS}">
              <w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:rPr><w:rFonts w:ascii="Calibri" w:hAnsi="Calibri"/><w:sz w:val="22"/></w:rPr></w:style>
              <w:style w:type="paragraph" w:styleId="Heading1"><w:name w:val="heading 1"/><w:basedOn w:val="Normal"/><w:pPr><w:outlineLvl w:val="0"/></w:pPr></w:style>
            </w:styles>"#
        );
        let num_xml = format!(
            r#"<w:numbering xmlns:w="{WML_NS}"><w:abstractNum w:abstractNumId="1"><w:lvl w:ilvl="0"><w:numFmt w:val="bullet"/><w:lvlText w:val="•"/></w:lvl></w:abstractNum><w:num w:numId="1"><w:abstractNumId w:val="1"/></w:num></w:numbering>"#
        );
        let settings_xml = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
        let ct = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Default Extension="png" ContentType="image/png"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/><Override PartName="/word/numbering.xml" ContentType="{CONTENT_TYPE_NUMBERING}"/></Types>"#
        );
        let root_rels = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
        );
        let doc_rels = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rIdStyles" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="rIdSettings" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/><Relationship Id="rIdNum" Type="{REL_TYPE_NUMBERING}" Target="numbering.xml"/><Relationship Id="rIdImg" Type="{REL_TYPE_IMAGE}" Target="media/p.png"/><Relationship Id="rIdExt" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/hyperlink" Target="https://example.org" TargetMode="External"/></Relationships>"#
        );
        let mut png_buf = Cursor::new(Vec::new());
        ImageBuffer::<Rgba<u8>, Vec<u8>>::new(4, 4)
            .write_to(&mut png_buf, ImageFormat::Png)
            .expect("png");
        let png_bytes = png_buf.into_inner();
        let entries = [
            ("[Content_Types].xml".to_owned(), ct.as_bytes()),
            ("_rels/.rels".to_owned(), root_rels.as_bytes()),
            (
                "word/_rels/document.xml.rels".to_owned(),
                doc_rels.as_bytes(),
            ),
            ("word/document.xml".to_owned(), doc_xml.as_bytes()),
            ("word/styles.xml".to_owned(), styles_xml.as_bytes()),
            ("word/settings.xml".to_owned(), settings_xml.as_bytes()),
            ("word/numbering.xml".to_owned(), num_xml.as_bytes()),
            ("word/media/p.png".to_owned(), png_bytes.as_slice()),
        ];
        let zip = write_zip_deterministic(&entries).expect("zip");
        let pkg = OoxmlPackage::from_bytes(&zip, &ResourceLimits::DEFAULT)
            .expect("open pkg")
            .0;

        let fonts = Arc::new(FontRegistry::new(DiscoveryMode::BundledOnly));
        let measurer = ShapedTextMeasurer::new(Arc::clone(&fonts));
        let mut proof = ProofEngine::new();
        let layout =
            layout_document_full(&pkg, &measurer, Some(&mut proof), &LayoutOptions::default())
                .expect("layout");

        let opts = PaintOptions {
            include_proofing_squiggles: true,
            include_selection_highlights: vec![SelectionRect {
                page_index: 0,
                rect: kurbo::Rect::new(72.0, 72.0, 140.0, 86.0),
            }],
            markup_mode: MarkupViewMode::AllMarkup,
            show_comment_highlights: true,
            ..PaintOptions::default()
        };
        let (pages, sems) =
            paint_document_layout_with_semantics(&layout, &pkg, &fonts, &opts).expect("paint");
        assert!(
            pages[0]
                .commands
                .iter()
                .any(|c| matches!(c, DisplayCommand::DrawImage { .. }))
        );
        assert!(
            sems[0]
                .blocks
                .iter()
                .any(|b| b.role == PdfBlockRole::Heading(1))
        );
        assert!(sems[0].links.iter().any(|l| l.is_internal_bookmark));

        let doc_ext_img = doc_xml.replace(r#"r:embed="rIdImg""#, r#"r:embed="rIdExt""#);
        let entries_bad = [
            ("[Content_Types].xml".to_owned(), ct.as_bytes()),
            ("_rels/.rels".to_owned(), root_rels.as_bytes()),
            (
                "word/_rels/document.xml.rels".to_owned(),
                doc_rels.as_bytes(),
            ),
            ("word/document.xml".to_owned(), doc_ext_img.as_bytes()),
            ("word/styles.xml".to_owned(), styles_xml.as_bytes()),
            ("word/settings.xml".to_owned(), settings_xml.as_bytes()),
            ("word/numbering.xml".to_owned(), num_xml.as_bytes()),
            ("word/media/p.png".to_owned(), png_bytes.as_slice()),
        ];
        let pkg_bad = OoxmlPackage::from_bytes(
            &write_zip_deterministic(&entries_bad).expect("bad zip"),
            &ResourceLimits::DEFAULT,
        )
        .expect("bad pkg")
        .0;
        let bad_layout = layout_document_full(&pkg_bad, &measurer, None, &LayoutOptions::default())
            .expect("bad layout");
        assert!(matches!(
            paint_document_layout(&bad_layout, &pkg_bad, &fonts, &PaintOptions::default()),
            Err(PaintError::ExternalRelationshipRejected { .. })
        ));
    }

    #[test]
    fn picture_bullet_resolves_numbering_rels_and_emits_draw_image() {
        use std::io::Cursor;

        use image::{ImageBuffer, ImageFormat, Rgba};
        use rocx_contracts::ResourceLimits;
        use rocx_fonts::{DiscoveryMode, FontRegistry, ShapedTextMeasurer};
        use rocx_layout::{LayoutOptions, PositionedRunKind, layout_document_full};
        use rocx_store::{
            CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_NUMBERING, CONTENT_TYPE_RELS,
            CONTENT_TYPE_SETTINGS, CONTENT_TYPE_STYLES, OPC_CONTENT_TYPES_NS, OPC_RELS_NS,
            OoxmlPackage, REL_TYPE_IMAGE, REL_TYPE_NUMBERING, REL_TYPE_OFFICE_DOCUMENT,
            REL_TYPE_SETTINGS, REL_TYPE_STYLES, WML_NS, write_zip_deterministic,
        };

        use crate::{DisplayCommand, PaintOptions, paint_document_layout};

        let r_ns = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
        let v_ns = "urn:schemas-microsoft-com:vml";
        let wp_ns = "http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing";
        let a_ns = "http://schemas.openxmlformats.org/drawingml/2006/main";
        let pic_ns = "http://schemas.openxmlformats.org/drawingml/2006/picture";

        let doc_xml = format!(
            r#"<w:document xmlns:w="{WML_NS}">
              <w:body>
                <w:p><w:pPr><w:numPr><w:ilvl w:val="0"/><w:numId w:val="1"/></w:numPr></w:pPr><w:r><w:t>VML Picture Bullet</w:t></w:r></w:p>
                <w:p><w:pPr><w:numPr><w:ilvl w:val="1"/><w:numId w:val="1"/></w:numPr></w:pPr><w:r><w:t>DML Picture Bullet</w:t></w:r></w:p>
              </w:body>
            </w:document>"#
        );
        let styles_xml = format!(
            r#"<w:styles xmlns:w="{WML_NS}">
              <w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:rPr><w:sz w:val="22"/></w:rPr></w:style>
            </w:styles>"#
        );
        let num_xml = format!(
            r#"<w:numbering xmlns:w="{WML_NS}" xmlns:r="{r_ns}" xmlns:v="{v_ns}" xmlns:wp="{wp_ns}" xmlns:a="{a_ns}" xmlns:pic="{pic_ns}">
              <w:numPicBullet w:numPicBulletId="0">
                <w:pict><v:shape style="width:11pt;height:11pt"><v:imagedata r:id="rIdPbVml"/></v:shape></w:pict>
              </w:numPicBullet>
              <w:numPicBullet w:numPicBulletId="1">
                <w:drawing><wp:inline><wp:extent cx="152400" cy="152400"/><a:graphic><a:graphicData><pic:pic><pic:blipFill><a:blip r:embed="rIdPbDml"/></pic:blipFill></pic:pic></a:graphicData></a:graphic></wp:inline></w:drawing>
              </w:numPicBullet>
              <w:abstractNum w:abstractNumId="0">
                <w:lvl w:ilvl="0">
                  <w:numFmt w:val="bullet"/>
                  <w:lvlPicBulletId w:val="0"/>
                  <w:lvlText w:val="•"/>
                  <w:pPr><w:ind w:left="720" w:hanging="360"/></w:pPr>
                </w:lvl>
                <w:lvl w:ilvl="1">
                  <w:numFmt w:val="bullet"/>
                  <w:lvlPicBulletId w:val="1"/>
                  <w:lvlText w:val="◦"/>
                  <w:pPr><w:ind w:left="1440" w:hanging="360"/></w:pPr>
                </w:lvl>
              </w:abstractNum>
              <w:num w:numId="1"><w:abstractNumId w:val="0"/></w:num>
            </w:numbering>"#
        );
        let settings_xml = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
        let ct = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Default Extension="png" ContentType="image/png"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/><Override PartName="/word/numbering.xml" ContentType="{CONTENT_TYPE_NUMBERING}"/></Types>"#
        );
        let root_rels = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
        );
        let doc_rels = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rIdStyles" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="rIdSettings" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/><Relationship Id="rIdNum" Type="{REL_TYPE_NUMBERING}" Target="numbering.xml"/></Relationships>"#
        );
        let num_rels = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rIdPbVml" Type="{REL_TYPE_IMAGE}" Target="media/pb_vml.png"/><Relationship Id="rIdPbDml" Type="{REL_TYPE_IMAGE}" Target="media/pb_dml.png"/></Relationships>"#
        );
        let mut png_buf = Cursor::new(Vec::new());
        ImageBuffer::<Rgba<u8>, Vec<u8>>::from_pixel(4, 4, Rgba([220, 40, 40, 255]))
            .write_to(&mut png_buf, ImageFormat::Png)
            .expect("png");
        let png_bytes = png_buf.into_inner();
        let entries = [
            ("[Content_Types].xml".to_owned(), ct.as_bytes()),
            ("_rels/.rels".to_owned(), root_rels.as_bytes()),
            ("word/_rels/document.xml.rels".to_owned(), doc_rels.as_bytes()),
            ("word/_rels/numbering.xml.rels".to_owned(), num_rels.as_bytes()),
            ("word/document.xml".to_owned(), doc_xml.as_bytes()),
            ("word/styles.xml".to_owned(), styles_xml.as_bytes()),
            ("word/settings.xml".to_owned(), settings_xml.as_bytes()),
            ("word/numbering.xml".to_owned(), num_xml.as_bytes()),
            ("word/media/pb_vml.png".to_owned(), png_bytes.as_slice()),
            ("word/media/pb_dml.png".to_owned(), png_bytes.as_slice()),
        ];
        let zip = write_zip_deterministic(&entries).expect("zip");
        let pkg = OoxmlPackage::from_bytes(&zip, &ResourceLimits::DEFAULT)
            .expect("open pkg")
            .0;

        let fonts = Arc::new(FontRegistry::new(DiscoveryMode::BundledOnly));
        let measurer = ShapedTextMeasurer::new(Arc::clone(&fonts));
        let layout =
            layout_document_full(&pkg, &measurer, None, &LayoutOptions::default()).expect("layout");

        let p0 = match &layout.pages[0].columns[0].blocks[0] {
            rocx_layout::BlockBox::Paragraph(p) => p,
            _ => panic!("expected paragraph"),
        };
        let p1 = match &layout.pages[0].columns[0].blocks[1] {
            rocx_layout::BlockBox::Paragraph(p) => p,
            _ => panic!("expected paragraph"),
        };
        assert!(p0.lines[0].list_bullet_image.is_some());
        assert!(p1.lines[0].list_bullet_image.is_some());
        assert!(
            !p0.lines[0]
                .runs
                .iter()
                .any(|r| r.kind == PositionedRunKind::ListMarker),
            "picture bullet must override text ListMarker run"
        );

        let pages =
            paint_document_layout(&layout, &pkg, &fonts, &PaintOptions::default()).expect("paint");
        let draw_images: Vec<kurbo::Rect> = pages[0]
            .commands
            .iter()
            .filter_map(|cmd| match cmd {
                DisplayCommand::DrawImage { rect, .. } => Some(*rect),
                _ => None,
            })
            .collect();
        assert_eq!(draw_images.len(), 2, "expected 2 DrawImage commands for 2 picture bullets");
        assert!((draw_images[0].width() - 11.0).abs() < 0.01);
        assert!((draw_images[0].height() - 11.0).abs() < 0.01);
        assert!((draw_images[1].width() - 12.0).abs() < 0.01);
        assert!((draw_images[1].height() - 12.0).abs() < 0.01);
    }

    #[test]
    fn painter_covers_omml_wave_underline_tabs_watermark_and_svg() {
        use std::io::Cursor;

        use image::{ImageBuffer, ImageFormat, Rgba};
        use rocx_contracts::ResourceLimits;
        use rocx_fonts::{DiscoveryMode, FontRegistry, ShapedTextMeasurer};
        use rocx_layout::{LayoutOptions, layout_document_full};
        use rocx_store::{
            CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_HEADER, CONTENT_TYPE_RELS,
            CONTENT_TYPE_SETTINGS, CONTENT_TYPE_STYLES, OMML_NS, OPC_CONTENT_TYPES_NS, OPC_RELS_NS,
            OoxmlPackage, REL_TYPE_HEADER, REL_TYPE_IMAGE, REL_TYPE_OFFICE_DOCUMENT,
            REL_TYPE_SETTINGS, REL_TYPE_STYLES, VML_NS, WML_NS, write_zip_deterministic,
        };

        use crate::{DisplayCommand, PaintOptions, paint_document_layout_with_semantics};

        let r_ns = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
        let wp_ns = "http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing";
        let a_ns = "http://schemas.openxmlformats.org/drawingml/2006/main";
        let pic_ns = "http://schemas.openxmlformats.org/drawingml/2006/picture";
        let doc_xml = format!(
            r#"<w:document xmlns:w="{WML_NS}" xmlns:r="{r_ns}" xmlns:m="{OMML_NS}" xmlns:wp="{wp_ns}" xmlns:a="{a_ns}" xmlns:pic="{pic_ns}">
              <w:body>
                <w:p>
                  <w:pPr><w:tabs><w:tab w:val="right" w:leader="dot" w:pos="5760"/></w:tabs></w:pPr>
                  <w:r><w:rPr><w:u w:val="wave" w:color="FF0000"/></w:rPr><w:t>Wave</w:t></w:r>
                  <w:r><w:rPr><w:u w:val="double"/><w:sz w:val="28"/></w:rPr><w:t>Double</w:t></w:r>
                  <w:r><w:rPr><w:u w:val="dotted"/></w:rPr><w:t>Dot</w:t></w:r>
                  <w:r><w:rPr><w:u w:val="thick"/></w:rPr><w:t>Thick</w:t></w:r>
                  <w:r><w:tab/></w:r>
                  <w:r><w:t>Right</w:t></w:r>
                </w:p>
                <w:p>
                  <m:oMath><m:f><m:num><m:r><m:t>1</m:t></m:r></m:num><m:den><m:r><m:t>2</m:t></m:r></m:den></m:f></m:oMath>
                  <w:r><w:drawing><wp:inline><wp:extent cx="457200" cy="457200"/><wp:docPr id="2" name="SvgPic"/><a:graphic><a:graphicData><pic:pic><pic:blipFill><a:blip r:embed="rIdSvg"/></pic:blipFill><pic:spPr><a:xfrm rot="5400000" flipH="1"/></pic:spPr></pic:pic></a:graphicData></a:graphic></wp:inline></w:drawing></w:r>
                  <w:r><w:drawing><wp:inline><wp:extent cx="457200" cy="457200"/><wp:docPr id="3" name="RotPng"/><a:graphic><a:graphicData><pic:pic><pic:blipFill><a:blip r:embed="rIdPng"/></pic:blipFill><pic:spPr><a:xfrm rot="5400000" flipV="1"/></pic:spPr></pic:pic></a:graphicData></a:graphic></wp:inline></w:drawing></w:r>
                </w:p>
                <w:sectPr><w:headerReference w:type="default" r:id="rIdHdr"/><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
              </w:body>
            </w:document>"#
        );
        let hdr_xml = format!(
            r#"<w:hdr xmlns:w="{WML_NS}" xmlns:v="{VML_NS}"><w:p><w:r><w:pict><v:shape id="PowerPlusWaterMarkObject1" style="width:200pt;height:60pt;rotation:315" fillcolor="silver"><v:textpath string="DRAFT"/></v:shape></w:pict></w:r></w:p></w:hdr>"#
        );
        let styles_xml = format!(
            r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:rPr><w:rFonts w:ascii="Calibri" w:hAnsi="Calibri"/><w:sz w:val="22"/></w:rPr></w:style></w:styles>"#
        );
        let settings_xml = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
        let ct = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Default Extension="png" ContentType="image/png"/><Default Extension="svg" ContentType="image/svg+xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/><Override PartName="/word/header1.xml" ContentType="{CONTENT_TYPE_HEADER}"/></Types>"#
        );
        let root_rels = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
        );
        let doc_rels = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="r1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="r2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/><Relationship Id="rIdHdr" Type="{REL_TYPE_HEADER}" Target="header1.xml"/><Relationship Id="rIdSvg" Type="{REL_TYPE_IMAGE}" Target="media/v.svg"/><Relationship Id="rIdPng" Type="{REL_TYPE_IMAGE}" Target="media/r.png"/></Relationships>"#
        );
        let svg_bytes = br##"<svg xmlns="http://www.w3.org/2000/svg" width="20" height="20"><rect width="20" height="20" fill="#112233"/></svg>"##;
        let mut png_buf = Cursor::new(Vec::new());
        ImageBuffer::<Rgba<u8>, Vec<u8>>::new(2, 2)
            .write_to(&mut png_buf, ImageFormat::Png)
            .unwrap();
        let png_bytes = png_buf.into_inner();
        let zip = write_zip_deterministic(&[
            ("[Content_Types].xml".to_owned(), ct.as_bytes()),
            ("_rels/.rels".to_owned(), root_rels.as_bytes()),
            (
                "word/_rels/document.xml.rels".to_owned(),
                doc_rels.as_bytes(),
            ),
            ("word/document.xml".to_owned(), doc_xml.as_bytes()),
            ("word/header1.xml".to_owned(), hdr_xml.as_bytes()),
            ("word/styles.xml".to_owned(), styles_xml.as_bytes()),
            ("word/settings.xml".to_owned(), settings_xml.as_bytes()),
            ("word/media/v.svg".to_owned(), svg_bytes.as_slice()),
            ("word/media/r.png".to_owned(), png_bytes.as_slice()),
        ])
        .unwrap();
        let pkg = OoxmlPackage::from_bytes(&zip, &ResourceLimits::DEFAULT)
            .unwrap()
            .0;
        let fonts = Arc::new(FontRegistry::new(DiscoveryMode::BundledOnly));
        let measurer = ShapedTextMeasurer::new(Arc::clone(&fonts));
        let layout =
            layout_document_full(&pkg, &measurer, None, &LayoutOptions::default()).unwrap();
        let (pages, _sems) =
            paint_document_layout_with_semantics(&layout, &pkg, &fonts, &PaintOptions::default())
                .unwrap();
        assert!(pages[0].commands.iter().any(|c| matches!(
            c,
            DisplayCommand::StrokePath { .. } | DisplayCommand::StrokePathStyled { .. }
        )));
        assert!(
            pages[0]
                .commands
                .iter()
                .any(|c| matches!(c, DisplayCommand::PushTransform(_)))
        );
    }

    #[test]
    fn drawing_opacity_and_crop_emit_balanced_paint_commands() {
        use std::io::Cursor;

        use image::{ImageBuffer, ImageFormat, Rgba};
        use rocx_contracts::ResourceLimits;
        use rocx_fonts::{DiscoveryMode, FontRegistry, ShapedTextMeasurer};
        use rocx_layout::{LayoutOptions, layout_document_full};
        use rocx_store::{
            CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_RELS, CONTENT_TYPE_SETTINGS,
            CONTENT_TYPE_STYLES, OPC_CONTENT_TYPES_NS, OPC_RELS_NS, OoxmlPackage, REL_TYPE_IMAGE,
            REL_TYPE_OFFICE_DOCUMENT, REL_TYPE_SETTINGS, REL_TYPE_STYLES, WML_NS,
            write_zip_deterministic,
        };

        use crate::{DisplayCommand, PaintOptions, paint_document_layout_with_semantics};

        let r_ns = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
        let wp_ns = "http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing";
        let a_ns = "http://schemas.openxmlformats.org/drawingml/2006/main";
        let pic_ns = "http://schemas.openxmlformats.org/drawingml/2006/picture";
        let doc_xml = format!(
            r#"<w:document xmlns:w="{WML_NS}" xmlns:r="{r_ns}" xmlns:wp="{wp_ns}" xmlns:a="{a_ns}" xmlns:pic="{pic_ns}">
              <w:body>
                <w:p>
                  <w:r><w:drawing><wp:inline><wp:extent cx="914400" cy="457200"/><wp:docPr id="1" name="CropHalfPng"/><a:graphic><a:graphicData><pic:pic><pic:blipFill><a:blip r:embed="rIdPng"><a:alphaModFix amt="50000"/></a:blip><a:srcRect l="25000" t="0" r="25000" b="0"/></pic:blipFill><pic:spPr/></pic:pic></a:graphicData></a:graphic></wp:inline></w:drawing></w:r>
                  <w:r><w:drawing><wp:inline><wp:extent cx="457200" cy="457200"/><wp:docPr id="2" name="HalfSvg"/><a:graphic><a:graphicData><pic:pic><pic:blipFill><a:blip r:embed="rIdSvg"><a:alphaModFix amt="50000"/></a:blip></pic:blipFill><pic:spPr/></pic:pic></a:graphicData></a:graphic></wp:inline></w:drawing></w:r>
                  <w:r><w:drawing><wp:inline><wp:extent cx="457200" cy="457200"/><wp:docPr id="3" name="OpaquePng"/><a:graphic><a:graphicData><pic:pic><pic:blipFill><a:blip r:embed="rIdPng"/></pic:blipFill><pic:spPr/></pic:pic></a:graphicData></a:graphic></wp:inline></w:drawing></w:r>
                </w:p>
                <w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
              </w:body>
            </w:document>"#
        );
        let styles_xml = format!(r#"<w:styles xmlns:w="{WML_NS}"/>"#);
        let settings_xml = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
        let ct = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Default Extension="png" ContentType="image/png"/><Default Extension="svg" ContentType="image/svg+xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/></Types>"#
        );
        let root_rels = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
        );
        let doc_rels = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="r1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="r2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/><Relationship Id="rIdSvg" Type="{REL_TYPE_IMAGE}" Target="media/v.svg"/><Relationship Id="rIdPng" Type="{REL_TYPE_IMAGE}" Target="media/r.png"/></Relationships>"#
        );
        let svg_bytes = br##"<svg xmlns="http://www.w3.org/2000/svg" width="20" height="20"><rect width="20" height="20" fill="#112233"/></svg>"##;
        let mut png_buf = Cursor::new(Vec::new());
        ImageBuffer::<Rgba<u8>, Vec<u8>>::new(4, 4)
            .write_to(&mut png_buf, ImageFormat::Png)
            .unwrap();
        let png_bytes = png_buf.into_inner();
        let zip = write_zip_deterministic(&[
            ("[Content_Types].xml".to_owned(), ct.as_bytes()),
            ("_rels/.rels".to_owned(), root_rels.as_bytes()),
            (
                "word/_rels/document.xml.rels".to_owned(),
                doc_rels.as_bytes(),
            ),
            ("word/document.xml".to_owned(), doc_xml.as_bytes()),
            ("word/styles.xml".to_owned(), styles_xml.as_bytes()),
            ("word/settings.xml".to_owned(), settings_xml.as_bytes()),
            ("word/media/v.svg".to_owned(), svg_bytes.as_slice()),
            ("word/media/r.png".to_owned(), png_bytes.as_slice()),
        ])
        .unwrap();
        let pkg = OoxmlPackage::from_bytes(&zip, &ResourceLimits::DEFAULT)
            .unwrap()
            .0;
        let fonts = Arc::new(FontRegistry::new(DiscoveryMode::BundledOnly));
        let measurer = ShapedTextMeasurer::new(Arc::clone(&fonts));
        let layout =
            layout_document_full(&pkg, &measurer, None, &LayoutOptions::default()).unwrap();
        let (pages, _sems) =
            paint_document_layout_with_semantics(&layout, &pkg, &fonts, &PaintOptions::default())
                .unwrap();

        let cmds = &pages[0].commands;
        let draw_imgs: Vec<_> = cmds
            .iter()
            .filter_map(|c| match c {
                DisplayCommand::DrawImage { rect, opacity, .. } => Some((*rect, *opacity)),
                _ => None,
            })
            .collect();
        assert_eq!(draw_imgs.len(), 2);
        // First DrawImage is cropped 25% L + 25% R (vis_w = 0.5 -> full_w = 2 * 72 = 144 pt) and opacity 0.5.
        assert!((draw_imgs[0].0.width() - 144.0).abs() < 0.5);
        assert!((draw_imgs[0].1 - 0.5).abs() < 1e-4);
        // Second DrawImage is uncropped opaque PNG -> 36 pt wide, opacity 1.0.
        assert!((draw_imgs[1].0.width() - 36.0).abs() < 0.5);
        assert!((draw_imgs[1].1 - 1.0).abs() < 1e-4);

        // SVG PushOpacity(0.5) + PopOpacity balanced; crop PushClip/PopClip balanced.
        let push_op = cmds
            .iter()
            .filter(|c| matches!(c, DisplayCommand::PushOpacity(o) if (*o - 0.5).abs() < 1e-4))
            .count();
        let pop_op = cmds
            .iter()
            .filter(|c| matches!(c, DisplayCommand::PopOpacity))
            .count();
        assert_eq!(push_op, 1);
        assert_eq!(pop_op, 1);

        let push_clips = cmds
            .iter()
            .filter(|c| matches!(c, DisplayCommand::PushClip(_)))
            .count();
        let pop_clips = cmds
            .iter()
            .filter(|c| matches!(c, DisplayCommand::PopClip))
            .count();
        assert_eq!(push_clips, pop_clips);
        assert!(push_clips >= 1);
    }

    #[test]
    fn paint_options_formatting_marks_off_by_default_and_emits_commands_when_enabled() {
        use std::sync::Arc;

        use rocx_contracts::ResourceLimits;
        use rocx_fonts::{DiscoveryMode, FontRegistry, ShapedTextMeasurer};
        use rocx_layout::{LayoutOptions, layout_document_full};
        use rocx_store::{
            CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_RELS, CONTENT_TYPE_SETTINGS,
            CONTENT_TYPE_STYLES, OPC_CONTENT_TYPES_NS, OPC_RELS_NS, OoxmlPackage,
            REL_TYPE_OFFICE_DOCUMENT, REL_TYPE_SETTINGS, REL_TYPE_STYLES, WML_NS,
            write_zip_deterministic,
        };

        use crate::{PaintOptions, paint_document_layout};

        let defaults = PaintOptions::default();
        assert!(!defaults.show_formatting_marks);

        let doc_xml = format!(
            r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p><w:r><w:t xml:space="preserve">a b</w:t><w:tab/><w:t>c&#x00A0;d</w:t><w:br/></w:r></w:p>
                <w:p><w:r><w:t>Next&#x200F;</w:t></w:r></w:p>
                <w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
            </w:body></w:document>"#
        );
        let styles_xml = format!(r#"<w:styles xmlns:w="{WML_NS}"/>"#);
        let settings_xml = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
        let ct = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/></Types>"#
        );
        let root_rels = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
        );
        let doc_rels = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="r1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="r2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/></Relationships>"#
        );
        let zip = write_zip_deterministic(&[
            ("[Content_Types].xml".to_owned(), ct.as_bytes()),
            ("_rels/.rels".to_owned(), root_rels.as_bytes()),
            (
                "word/_rels/document.xml.rels".to_owned(),
                doc_rels.as_bytes(),
            ),
            ("word/document.xml".to_owned(), doc_xml.as_bytes()),
            ("word/styles.xml".to_owned(), styles_xml.as_bytes()),
            ("word/settings.xml".to_owned(), settings_xml.as_bytes()),
        ])
        .expect("zip");
        let pkg = OoxmlPackage::from_bytes(&zip, &ResourceLimits::DEFAULT)
            .expect("pkg")
            .0;
        let fonts = Arc::new(FontRegistry::new(DiscoveryMode::BundledOnly));
        let measurer = ShapedTextMeasurer::new(Arc::clone(&fonts));
        let layout =
            layout_document_full(&pkg, &measurer, None, &LayoutOptions::default()).expect("layout");

        let pages_baseline =
            paint_document_layout(&layout, &pkg, &fonts, &defaults).expect("paint default");
        let opts_off = PaintOptions {
            show_formatting_marks: false,
            ..PaintOptions::default()
        };
        let pages_off = paint_document_layout(&layout, &pkg, &fonts, &opts_off).expect("paint off");
        assert_eq!(
            pages_off[0].commands.len(),
            pages_baseline[0].commands.len()
        );
        assert_eq!(
            pages_off[0].content_hash(),
            pages_baseline[0].content_hash()
        );

        let opts_on = PaintOptions {
            show_formatting_marks: true,
            ..PaintOptions::default()
        };
        let pages_on = paint_document_layout(&layout, &pkg, &fonts, &opts_on).expect("paint on");
        assert!(pages_on[0].commands.len() > pages_off[0].commands.len());
        assert_ne!(pages_on[0].content_hash(), pages_off[0].content_hash());
    }

    #[test]
    fn paint_formatting_marks_handles_all_kinds_empty_paras_tables_headers_and_nan() {
        use std::sync::Arc;

        use rocx_contracts::ResourceLimits;
        use rocx_fonts::{DiscoveryMode, FontRegistry, ShapedTextMeasurer};
        use rocx_layout::{
            FormattingMarkBox, FormattingMarkKind, LayoutOptions, layout_document_full,
        };
        use rocx_store::{
            CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_HEADER, CONTENT_TYPE_RELS,
            CONTENT_TYPE_SETTINGS, CONTENT_TYPE_STYLES, OPC_CONTENT_TYPES_NS, OPC_RELS_NS,
            OoxmlPackage, REL_TYPE_HEADER, REL_TYPE_OFFICE_DOCUMENT, REL_TYPE_SETTINGS,
            REL_TYPE_STYLES, WML_NS, write_zip_deterministic,
        };

        use crate::{
            DisplayCommand, PaintOptions, paint_document_layout,
            paint_document_layout_with_semantics,
        };

        let header_xml = format!(
            r#"<w:hdr xmlns:w="{WML_NS}"><w:p><w:r><w:t xml:space="preserve">hdr text</w:t></w:r></w:p></w:hdr>"#
        );
        let doc_xml = format!(
            r#"<w:document xmlns:w="{WML_NS}" xmlns:r="{OPC_RELS_NS}"><w:body>
                <w:p>
                    <w:r><w:t xml:space="preserve">a b</w:t><w:tab/><w:t>c&#x00A0;d</w:t><w:br/></w:r><w:dir w:val="rtl"><w:r><w:t>ef</w:t></w:r></w:dir>
                </w:p>
                <w:p/>
                <w:p><w:r><w:br w:type="page"/></w:r></w:p>
                <w:p>
                    <w:pPr><w:sectPr><w:pgSz w:w="12240" w:h="15840"/></w:sectPr></w:pPr>
                    <w:r><w:t>before sec</w:t></w:r>
                </w:p>
                <w:tbl>
                    <w:tblPr><w:tblW w:w="4320" w:type="dxa"/></w:tblPr>
                    <w:tblGrid><w:gridCol w:w="4320"/></w:tblGrid>
                    <w:tr><w:tc>
                        <w:tcPr><w:tcW w:w="4320" w:type="dxa"/></w:tcPr>
                        <w:p><w:r><w:t>cell</w:t><w:tab/><w:t>end</w:t></w:r></w:p>
                    </w:tc></w:tr>
                </w:tbl>
                <w:p><w:r><w:t>after sec</w:t></w:r></w:p>
                <w:sectPr>
                    <w:headerReference w:type="default" r:id="rHdr"/>
                    <w:pgSz w:w="12240" w:h="15840"/>
                    <w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/>
                </w:sectPr>
            </w:body></w:document>"#
        );
        let styles_xml = format!(r#"<w:styles xmlns:w="{WML_NS}"/>"#);
        let settings_xml = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
        let ct = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/><Override PartName="/word/header1.xml" ContentType="{CONTENT_TYPE_HEADER}"/></Types>"#
        );
        let root_rels = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
        );
        let doc_rels = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="r1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="r2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/><Relationship Id="rHdr" Type="{REL_TYPE_HEADER}" Target="header1.xml"/></Relationships>"#
        );
        let zip = write_zip_deterministic(&[
            ("[Content_Types].xml".to_owned(), ct.as_bytes()),
            ("_rels/.rels".to_owned(), root_rels.as_bytes()),
            (
                "word/_rels/document.xml.rels".to_owned(),
                doc_rels.as_bytes(),
            ),
            ("word/document.xml".to_owned(), doc_xml.as_bytes()),
            ("word/header1.xml".to_owned(), header_xml.as_bytes()),
            ("word/styles.xml".to_owned(), styles_xml.as_bytes()),
            ("word/settings.xml".to_owned(), settings_xml.as_bytes()),
        ])
        .expect("zip");
        let pkg = OoxmlPackage::from_bytes(&zip, &ResourceLimits::DEFAULT)
            .expect("pkg")
            .0;
        let fonts = Arc::new(FontRegistry::new(DiscoveryMode::BundledOnly));
        let measurer = ShapedTextMeasurer::new(Arc::clone(&fonts));
        let layout =
            layout_document_full(&pkg, &measurer, None, &LayoutOptions::default()).expect("layout");

        let opts_on = PaintOptions {
            show_formatting_marks: true,
            ..PaintOptions::default()
        };
        let (pages_off, _) =
            paint_document_layout_with_semantics(&layout, &pkg, &fonts, &PaintOptions::default())
                .expect("off");
        let (pages_on, sems_on) =
            paint_document_layout_with_semantics(&layout, &pkg, &fonts, &opts_on).expect("on");

        let count_mark_cmds = |cmds: &[DisplayCommand]| {
            cmds.iter()
                .filter(|c| {
                    matches!(
                        c,
                        DisplayCommand::FillPath { color, .. }
                            | DisplayCommand::StrokePath { color, .. }
                            if *color == super::FORMATTING_MARK_RGBA
                    )
                })
                .count()
        };
        assert_eq!(count_mark_cmds(&pages_off[0].commands), 0);
        assert!(count_mark_cmds(&pages_on[0].commands) >= 6);
        assert!(pages_on.len() >= 2);
        assert!(count_mark_cmds(&pages_on[1].commands) >= 2);
        assert!(sems_on[0].blocks.iter().any(|b| {
            b.role == crate::PdfBlockRole::Artifact && b.end_cmd > pages_off[0].commands.len()
        }));

        // Also test synthetic non-finite mark resilience on `emit_formatting_mark`.
        let mut synthetic = crate::PageDisplayList::new(0, 612.0, 792.0).expect("list");
        let nan_mark = FormattingMarkBox {
            kind: FormattingMarkKind::Space,
            x_pt: f64::NAN,
            baseline_y_pt: 100.0,
            font_size_pt: 11.0,
            advance_pt: 4.0,
        };
        super::emit_formatting_mark(&nan_mark, Some((72.0, 540.0)), &mut synthetic);
        assert!(synthetic.commands.is_empty());

        let page_mark = FormattingMarkBox {
            kind: FormattingMarkKind::PageBreak,
            x_pt: 72.0,
            baseline_y_pt: 120.0,
            font_size_pt: 11.0,
            advance_pt: 0.0,
        };
        super::emit_formatting_mark(&page_mark, None, &mut synthetic);
        assert_eq!(count_mark_cmds(&synthetic.commands), 1);

        let sec_mark = FormattingMarkBox {
            kind: FormattingMarkKind::SectionBreak,
            ..page_mark
        };
        super::emit_formatting_mark(&sec_mark, Some((72.0, 540.0)), &mut synthetic);
        assert_eq!(count_mark_cmds(&synthetic.commands), 3);

        let clean_pages = paint_document_layout(&layout, &pkg, &fonts, &PaintOptions::default())
            .expect("default");
        assert_eq!(clean_pages[0].content_hash(), pages_off[0].content_hash());
    }

    #[test]
    fn dark_canvas_inverts_dark_ink_preserves_images_and_isolates_pdf_and_print_preview() {
        use std::io::Cursor;

        use image::{ImageBuffer, ImageFormat, Rgba};
        use rocx_contracts::ResourceLimits;
        use rocx_fonts::{DiscoveryMode, FontRegistry, ShapedTextMeasurer};
        use rocx_layout::{LayoutOptions, layout_document_full};
        use rocx_store::{
            CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_RELS, CONTENT_TYPE_SETTINGS,
            CONTENT_TYPE_STYLES, OPC_CONTENT_TYPES_NS, OPC_RELS_NS, OoxmlPackage, REL_TYPE_IMAGE,
            REL_TYPE_OFFICE_DOCUMENT, REL_TYPE_SETTINGS, REL_TYPE_STYLES, WML_NS,
            write_zip_deterministic,
        };

        use super::adapt_color_for_dark_canvas;
        use crate::{DisplayCommand, PaintOptions, Rgba8, paint_document_layout};

        assert!(!PaintOptions::default().dark_canvas);
        assert_eq!(
            adapt_color_for_dark_canvas(Rgba8::BLACK, false),
            Rgba8::BLACK
        );
        let adapted_black = adapt_color_for_dark_canvas(Rgba8::BLACK, true);
        assert!(adapted_black.r >= 200 && adapted_black.g >= 200 && adapted_black.b >= 200);
        let yellow = Rgba8::rgb(255, 220, 0);
        let adapted_yellow = adapt_color_for_dark_canvas(yellow, true);
        assert!(adapted_yellow.r >= 200 && adapted_yellow.g >= 180 && adapted_yellow.b < 80);

        let r_ns = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
        let wp_ns = "http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing";
        let a_ns = "http://schemas.openxmlformats.org/drawingml/2006/main";
        let pic_ns = "http://schemas.openxmlformats.org/drawingml/2006/picture";
        let doc_xml = format!(
            r#"<w:document xmlns:w="{WML_NS}" xmlns:r="{r_ns}" xmlns:wp="{wp_ns}" xmlns:a="{a_ns}" xmlns:pic="{pic_ns}">
              <w:body>
                <w:p>
                  <w:pPr><w:pBdr><w:bottom w:val="single" w:sz="8" w:color="000000"/></w:pBdr></w:pPr>
                  <w:r><w:rPr><w:color w:val="000000"/></w:rPr><w:t>Hello Dark Canvas</w:t></w:r>
                  <w:r><w:drawing><wp:inline><wp:extent cx="457200" cy="457200"/><wp:docPr id="1" name="Photo"/><a:graphic><a:graphicData><pic:pic><pic:blipFill><a:blip r:embed="rIdPng"/></pic:blipFill><pic:spPr/></pic:pic></a:graphicData></a:graphic></wp:inline></w:drawing></w:r>
                </w:p>
                <w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
              </w:body>
            </w:document>"#
        );
        let styles_xml = format!(r#"<w:styles xmlns:w="{WML_NS}"/>"#);
        let settings_xml = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
        let ct = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Default Extension="png" ContentType="image/png"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/></Types>"#
        );
        let root_rels = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
        );
        let doc_rels = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="r1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="r2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/><Relationship Id="rIdPng" Type="{REL_TYPE_IMAGE}" Target="media/r.png"/></Relationships>"#
        );
        let img = ImageBuffer::from_pixel(2, 2, Rgba([40_u8, 80_u8, 160_u8, 255_u8]));
        let mut png_buf = Cursor::new(Vec::new());
        img.write_to(&mut png_buf, ImageFormat::Png).unwrap();
        let png_bytes = png_buf.into_inner();

        let zip = write_zip_deterministic(&[
            ("[Content_Types].xml".to_owned(), ct.as_bytes()),
            ("_rels/.rels".to_owned(), root_rels.as_bytes()),
            (
                "word/_rels/document.xml.rels".to_owned(),
                doc_rels.as_bytes(),
            ),
            ("word/document.xml".to_owned(), doc_xml.as_bytes()),
            ("word/styles.xml".to_owned(), styles_xml.as_bytes()),
            ("word/settings.xml".to_owned(), settings_xml.as_bytes()),
            ("word/media/r.png".to_owned(), png_bytes.as_slice()),
        ])
        .unwrap();
        let pkg = OoxmlPackage::from_bytes(&zip, &ResourceLimits::DEFAULT)
            .unwrap()
            .0;
        let fonts = Arc::new(FontRegistry::new(DiscoveryMode::BundledOnly));
        let measurer = ShapedTextMeasurer::new(Arc::clone(&fonts));
        let layout =
            layout_document_full(&pkg, &measurer, None, &LayoutOptions::default()).unwrap();

        let light_pages =
            paint_document_layout(&layout, &pkg, &fonts, &PaintOptions::default()).unwrap();
        let dark_opts = PaintOptions {
            dark_canvas: true,
            ..PaintOptions::default()
        };
        let dark_pages = paint_document_layout(&layout, &pkg, &fonts, &dark_opts).unwrap();

        assert_eq!(
            light_pages[0].commands.first(),
            Some(&DisplayCommand::FillRect {
                rect: kurbo::Rect::new(
                    0.0,
                    0.0,
                    layout.pages[0].width_pt,
                    layout.pages[0].height_pt
                ),
                color: Rgba8::WHITE,
            })
        );
        assert_eq!(
            dark_pages[0].commands.first(),
            Some(&DisplayCommand::FillRect {
                rect: kurbo::Rect::new(
                    0.0,
                    0.0,
                    layout.pages[0].width_pt,
                    layout.pages[0].height_pt
                ),
                color: Rgba8::rgb(0x1E, 0x1E, 0x1E),
            })
        );

        let light_glyph_color = light_pages[0]
            .commands
            .iter()
            .find_map(|c| match c {
                DisplayCommand::DrawGlyphRun { color, .. }
                | DisplayCommand::DrawGlyphRunStyled { color, .. } => Some(*color),
                _ => None,
            })
            .expect("light glyph");
        let dark_glyph_color = dark_pages[0]
            .commands
            .iter()
            .find_map(|c| match c {
                DisplayCommand::DrawGlyphRun { color, .. }
                | DisplayCommand::DrawGlyphRunStyled { color, .. } => Some(*color),
                _ => None,
            })
            .expect("dark glyph");
        assert_eq!(light_glyph_color, Rgba8::BLACK);
        assert!(
            dark_glyph_color.r >= 200 && dark_glyph_color.g >= 200 && dark_glyph_color.b >= 200
        );

        let dark_border_color = dark_pages[0]
            .commands
            .iter()
            .find_map(|c| match c {
                DisplayCommand::StrokePath { color, .. }
                | DisplayCommand::StrokePathStyled { color, .. } => Some(*color),
                _ => None,
            })
            .expect("dark border");
        assert!(
            dark_border_color.r >= 200 && dark_border_color.g >= 200 && dark_border_color.b >= 200
        );

        let light_img = light_pages[0]
            .commands
            .iter()
            .find_map(|c| match c {
                DisplayCommand::DrawImage { image, .. } => Some(Arc::clone(image)),
                _ => None,
            })
            .expect("light image");
        let dark_img = dark_pages[0]
            .commands
            .iter()
            .find_map(|c| match c {
                DisplayCommand::DrawImage { image, .. } => Some(Arc::clone(image)),
                _ => None,
            })
            .expect("dark image");
        assert_eq!(light_img.rgba8, dark_img.rgba8);
    }

    #[test]
    fn dark_canvas_adapts_shading_paper_watermarks_and_formatting_marks() {
        use super::{
            DARK_CANVAS_PAPER_RGBA, FORMATTING_MARK_RGBA, adapt_color_for_dark_canvas,
            adapt_paper_color_for_dark_canvas, adapt_shading_for_dark_canvas,
        };
        use crate::Rgba8;

        // Transparent colors remain transparent.
        assert_eq!(
            adapt_color_for_dark_canvas(Rgba8::rgba(0, 0, 0, 0), true),
            Rgba8::rgba(0, 0, 0, 0)
        );
        // Dark chromatic ink lifts in lightness while preserving hue dominance.
        let navy = Rgba8::rgb(18, 45, 130);
        let adapted_navy = adapt_color_for_dark_canvas(navy, true);
        assert!(adapted_navy.b > adapted_navy.r && adapted_navy.b > 150);

        // Paper adaptation maps white and near-white neutral to #1E1E1E, preserves dark paper.
        assert_eq!(
            adapt_paper_color_for_dark_canvas(Rgba8::WHITE, true),
            DARK_CANVAS_PAPER_RGBA
        );
        assert_eq!(
            adapt_paper_color_for_dark_canvas(Rgba8::rgb(245, 245, 245), true),
            DARK_CANVAS_PAPER_RGBA
        );
        let dark_paper = Rgba8::rgb(20, 28, 40);
        assert_eq!(
            adapt_paper_color_for_dark_canvas(dark_paper, true),
            dark_paper
        );
        let cream_paper = Rgba8::rgb(252, 246, 224);
        let adapted_cream = adapt_paper_color_for_dark_canvas(cream_paper, true);
        assert!(adapted_cream.r < 90 && adapted_cream.g < 90 && adapted_cream.b < 90);

        // White and near-black shading adapt onto dark surface without blinding #FFFFFF fills.
        let white_shd = adapt_shading_for_dark_canvas(Rgba8::WHITE, true);
        assert!(white_shd.r < 70 && white_shd.g < 70 && white_shd.b < 70);
        let black_shd = adapt_shading_for_dark_canvas(Rgba8::BLACK, true);
        assert!(black_shd.r >= 30 && black_shd.r < 80);

        // Bright yellow highlight shading dims cleanly while staying yellow-dominant.
        let yellow_shd = adapt_shading_for_dark_canvas(Rgba8::rgb(255, 255, 0), true);
        assert!(yellow_shd.r > 80 && yellow_shd.g > 80 && yellow_shd.b < 20);
        assert_eq!(
            adapt_shading_for_dark_canvas(Rgba8::rgb(255, 255, 0), false),
            Rgba8::rgb(255, 255, 0)
        );

        // Formatting marks remain visible with preserved alpha.
        let adapted_mark = adapt_color_for_dark_canvas(FORMATTING_MARK_RGBA, true);
        assert_eq!(adapted_mark.a, FORMATTING_MARK_RGBA.a);
        assert!(adapted_mark.b > adapted_mark.r);
    }

    #[test]
    fn visual_aids_emit_gridlines_baseline_boundaries_and_strip_in_print_preview() {
        use rocx_contracts::ResourceLimits;
        use rocx_fonts::{DiscoveryMode, FontRegistry, ShapedTextMeasurer};
        use rocx_layout::{LayoutOptions, layout_document_full};
        use rocx_store::{
            CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_RELS, CONTENT_TYPE_SETTINGS,
            CONTENT_TYPE_STYLES, OPC_CONTENT_TYPES_NS, OPC_RELS_NS, OoxmlPackage,
            REL_TYPE_OFFICE_DOCUMENT, REL_TYPE_SETTINGS, REL_TYPE_STYLES, WML_NS,
            write_zip_deterministic,
        };

        use crate::{
            DisplayCommand, PaintOptions, StrokeDash, VisualAidPaintConfig, paint_document_layout,
        };

        assert_eq!(
            PaintOptions::default().visual_aids,
            VisualAidPaintConfig::default()
        );
        assert!(!VisualAidPaintConfig::default().show_gridlines);
        assert!(!VisualAidPaintConfig::default().show_baseline_grid);
        assert!(!VisualAidPaintConfig::default().show_text_boundaries);
        assert!(!VisualAidPaintConfig::default().show_table_boundaries);
        assert!(!VisualAidPaintConfig::default().show_break_labels);

        let doc_xml = format!(
            r#"<w:document xmlns:w="{WML_NS}">
              <w:body>
                <w:p><w:r><w:t>First page text</w:t></w:r></w:p>
                <w:tbl>
                  <w:tblGrid><w:gridCol w:w="2880"/><w:gridCol w:w="2880"/></w:tblGrid>
                  <w:tr>
                    <w:tc><w:p><w:r><w:t>Cell A</w:t></w:r></w:p></w:tc>
                    <w:tc><w:p><w:r><w:t>Cell B</w:t></w:r></w:p></w:tc>
                  </w:tr>
                </w:tbl>
                <w:p><w:r><w:br w:type="page"/></w:r></w:p>
                <w:p><w:r><w:t>Second page text</w:t></w:r></w:p>
                <w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
              </w:body>
            </w:document>"#
        );
        let styles_xml = format!(r#"<w:styles xmlns:w="{WML_NS}"/>"#);
        let settings_xml = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
        let ct = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/></Types>"#
        );
        let root_rels = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
        );
        let doc_rels = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="r1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="r2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/></Relationships>"#
        );
        let zip = write_zip_deterministic(&[
            ("[Content_Types].xml".to_owned(), ct.as_bytes()),
            ("_rels/.rels".to_owned(), root_rels.as_bytes()),
            (
                "word/_rels/document.xml.rels".to_owned(),
                doc_rels.as_bytes(),
            ),
            ("word/document.xml".to_owned(), doc_xml.as_bytes()),
            ("word/styles.xml".to_owned(), styles_xml.as_bytes()),
            ("word/settings.xml".to_owned(), settings_xml.as_bytes()),
        ])
        .unwrap();
        let pkg = OoxmlPackage::from_bytes(&zip, &ResourceLimits::DEFAULT)
            .unwrap()
            .0;
        let fonts = Arc::new(FontRegistry::new(DiscoveryMode::BundledOnly));
        let measurer = ShapedTextMeasurer::new(Arc::clone(&fonts));
        let layout =
            layout_document_full(&pkg, &measurer, None, &LayoutOptions::default()).unwrap();

        let default_pages =
            paint_document_layout(&layout, &pkg, &fonts, &PaintOptions::default()).unwrap();
        assert!(!default_pages[0].commands.iter().any(|c| matches!(
            c,
            DisplayCommand::StrokePath { .. } | DisplayCommand::StrokePathStyled { .. }
        )));

        let aid_opts = PaintOptions {
            visual_aids: VisualAidPaintConfig {
                show_gridlines: true,
                grid_spacing_pt: 36.0,
                show_baseline_grid: true,
                baseline_step_pt: 18.0,
                show_text_boundaries: true,
                show_table_boundaries: true,
                show_break_labels: true,
                show_style_spotlight: false,
                show_language_tags: false,
            },
            ..PaintOptions::default()
        };
        let aid_pages = paint_document_layout(&layout, &pkg, &fonts, &aid_opts).unwrap();
        let p0 = &aid_pages[0].commands;
        let first_glyph_ix = p0
            .iter()
            .position(|c| {
                matches!(
                    c,
                    DisplayCommand::DrawGlyphRun { .. } | DisplayCommand::DrawGlyphRunStyled { .. }
                )
            })
            .expect("body text glyphs");
        assert!(
            p0[..first_glyph_ix]
                .iter()
                .any(|c| matches!(c, DisplayCommand::StrokePath { .. })),
            "gridlines / baseline grid / crop ticks must be painted behind body text"
        );
        assert!(
            p0[..first_glyph_ix].iter().any(|c| matches!(
                c,
                DisplayCommand::StrokePathStyled {
                    dash: StrokeDash::Dashed,
                    ..
                }
            )),
            "text boundaries must emit dashed column/margin rules behind body text"
        );
        assert!(
            p0[..first_glyph_ix].iter().any(|c| matches!(
                c,
                DisplayCommand::StrokePathStyled {
                    dash: StrokeDash::Dotted,
                    ..
                }
            )),
            "borderless table cells must emit dotted gridlines behind body text"
        );
        assert!(p0.len() > default_pages[0].commands.len());
        assert!(
            p0[first_glyph_ix..].iter().any(|c| matches!(
                c,
                DisplayCommand::StrokeRect { .. } | DisplayCommand::StrokePathStyled { .. }
            )),
            "break labels must emit compact label pill / rule at page break"
        );
    }

    #[test]
    fn visual_aids_adapt_dark_canvas_skip_outline_bound_spacing_and_respect_bordered_tables() {
        use rocx_contracts::{DocumentViewMode, ResourceLimits};
        use rocx_fonts::{DiscoveryMode, FontRegistry, ShapedTextMeasurer};
        use rocx_layout::{LayoutOptions, layout_document_full};
        use rocx_store::{
            CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_RELS, CONTENT_TYPE_SETTINGS,
            CONTENT_TYPE_STYLES, OPC_CONTENT_TYPES_NS, OPC_RELS_NS, OoxmlPackage,
            REL_TYPE_OFFICE_DOCUMENT, REL_TYPE_SETTINGS, REL_TYPE_STYLES, WML_NS,
            write_zip_deterministic,
        };

        use crate::{
            DisplayCommand, PaintOptions, StrokeDash, VisualAidPaintConfig, paint_document_layout,
        };

        let doc_xml = format!(
            r#"<w:document xmlns:w="{WML_NS}">
              <w:body>
                <w:tbl>
                  <w:tblPr>
                    <w:tblBorders>
                      <w:top w:val="single" w:sz="4" w:color="000000"/>
                      <w:left w:val="single" w:sz="4" w:color="000000"/>
                      <w:bottom w:val="single" w:sz="4" w:color="000000"/>
                      <w:right w:val="single" w:sz="4" w:color="000000"/>
                    </w:tblBorders>
                  </w:tblPr>
                  <w:tblGrid><w:gridCol w:w="2880"/></w:tblGrid>
                  <w:tr><w:tc><w:p><w:r><w:t>Bordered</w:t></w:r></w:p></w:tc></w:tr>
                </w:tbl>
                <w:p><w:r><w:br w:type="column"/></w:r></w:p>
                <w:p><w:pPr><w:sectPr><w:type w:val="continuous"/></w:sectPr></w:pPr><w:r><w:t>Sec</w:t></w:r></w:p>
                <w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
              </w:body>
            </w:document>"#
        );
        let styles_xml = format!(r#"<w:styles xmlns:w="{WML_NS}"/>"#);
        let settings_xml = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
        let ct = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/></Types>"#
        );
        let root_rels = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
        );
        let doc_rels = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="r1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="r2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/></Relationships>"#
        );
        let zip = write_zip_deterministic(&[
            ("[Content_Types].xml".to_owned(), ct.as_bytes()),
            ("_rels/.rels".to_owned(), root_rels.as_bytes()),
            (
                "word/_rels/document.xml.rels".to_owned(),
                doc_rels.as_bytes(),
            ),
            ("word/document.xml".to_owned(), doc_xml.as_bytes()),
            ("word/styles.xml".to_owned(), styles_xml.as_bytes()),
            ("word/settings.xml".to_owned(), settings_xml.as_bytes()),
        ])
        .unwrap();
        let pkg = OoxmlPackage::from_bytes(&zip, &ResourceLimits::DEFAULT)
            .unwrap()
            .0;
        let fonts = Arc::new(FontRegistry::new(DiscoveryMode::BundledOnly));
        let measurer = ShapedTextMeasurer::new(Arc::clone(&fonts));

        let print_layout =
            layout_document_full(&pkg, &measurer, None, &LayoutOptions::default()).unwrap();
        let mut outline_layout = print_layout.clone();
        outline_layout.view_mode = DocumentViewMode::Outline;

        let adversarial_aids = VisualAidPaintConfig {
            show_gridlines: true,
            grid_spacing_pt: f32::NAN,
            show_baseline_grid: true,
            baseline_step_pt: 0.1,
            show_text_boundaries: true,
            show_table_boundaries: true,
            show_break_labels: true,
            show_style_spotlight: false,
            show_language_tags: false,
        };
        let light_opts = PaintOptions {
            visual_aids: adversarial_aids,
            ..PaintOptions::default()
        };
        let dark_opts = PaintOptions {
            dark_canvas: true,
            visual_aids: adversarial_aids,
            ..PaintOptions::default()
        };

        // Outline skips all visual aids (identical to default options in Outline).
        let outline_aids =
            paint_document_layout(&outline_layout, &pkg, &fonts, &light_opts).unwrap();
        let outline_plain =
            paint_document_layout(&outline_layout, &pkg, &fonts, &PaintOptions::default()).unwrap();
        assert_eq!(
            outline_aids[0].content_hash(),
            outline_plain[0].content_hash()
        );

        // Bordered table emits zero dotted table boundary lines.
        let light_pages = paint_document_layout(&print_layout, &pkg, &fonts, &light_opts).unwrap();
        assert!(!light_pages[0].commands.iter().any(|c| matches!(
            c,
            DisplayCommand::StrokePathStyled {
                dash: StrokeDash::Dotted,
                ..
            }
        )));

        // Dark canvas adapts visual-aid stroke/pill colors compared to light canvas.
        let dark_pages = paint_document_layout(&print_layout, &pkg, &fonts, &dark_opts).unwrap();
        assert_ne!(light_pages[0].content_hash(), dark_pages[0].content_hash());

        // WebLayout / Draft continuous sheets paint visual aids safely without stalling.
        let web_layout = layout_document_full(
            &pkg,
            &measurer,
            None,
            &LayoutOptions {
                view_mode: DocumentViewMode::WebLayout,
                ..LayoutOptions::default()
            },
        )
        .unwrap();
        let web_pages = paint_document_layout(&web_layout, &pkg, &fonts, &light_opts).unwrap();
        assert!(!web_pages[0].commands.is_empty());
    }

    #[test]
    fn multi_column_print_layout_without_section_break_emits_zero_section_break_labels() {
        use rocx_contracts::ResourceLimits;
        use rocx_fonts::{DiscoveryMode, FontRegistry, ShapedTextMeasurer};
        use rocx_layout::{LayoutOptions, layout_document_full};
        use rocx_store::{
            CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_RELS, CONTENT_TYPE_SETTINGS,
            CONTENT_TYPE_STYLES, OPC_CONTENT_TYPES_NS, OPC_RELS_NS, OoxmlPackage,
            REL_TYPE_OFFICE_DOCUMENT, REL_TYPE_SETTINGS, REL_TYPE_STYLES, WML_NS,
            write_zip_deterministic,
        };

        use crate::{DisplayCommand, PaintOptions, VisualAidPaintConfig, paint_document_layout};

        let make_pkg = |doc_xml: String| {
            let styles_xml = format!(r#"<w:styles xmlns:w="{WML_NS}"/>"#);
            let settings_xml = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
            let ct = format!(
                r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/></Types>"#
            );
            let root_rels = format!(
                r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
            );
            let doc_rels = format!(
                r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="r1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="r2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/></Relationships>"#
            );
            let zip = write_zip_deterministic(&[
                ("[Content_Types].xml".to_owned(), ct.as_bytes()),
                ("_rels/.rels".to_owned(), root_rels.as_bytes()),
                (
                    "word/_rels/document.xml.rels".to_owned(),
                    doc_rels.as_bytes(),
                ),
                ("word/document.xml".to_owned(), doc_xml.as_bytes()),
                ("word/styles.xml".to_owned(), styles_xml.as_bytes()),
                ("word/settings.xml".to_owned(), settings_xml.as_bytes()),
            ])
            .unwrap();
            OoxmlPackage::from_bytes(&zip, &ResourceLimits::DEFAULT)
                .unwrap()
                .0
        };

        let fonts = Arc::new(FontRegistry::new(DiscoveryMode::BundledOnly));
        let measurer = ShapedTextMeasurer::new(Arc::clone(&fonts));

        // 1) Normal 2-column PrintLayout page without any section break.
        let mut body_paras = String::new();
        for i in 0..70 {
            body_paras.push_str(&format!("<w:p><w:r><w:t>Line {i}</w:t></w:r></w:p>"));
        }
        let two_col_doc = format!(
            r#"<w:document xmlns:w="{WML_NS}"><w:body>{body_paras}<w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/><w:cols w:num="2" w:space="720"/></w:sectPr></w:body></w:document>"#
        );
        let two_col_pkg = make_pkg(two_col_doc);
        let two_col_layout =
            layout_document_full(&two_col_pkg, &measurer, None, &LayoutOptions::default()).unwrap();
        assert!(
            two_col_layout.pages[0].columns.len() >= 2,
            "expected side-by-side columns on page 0"
        );
        assert_eq!(two_col_layout.pages[0].columns[1].column_index, 1);

        let break_only_opts = PaintOptions {
            visual_aids: VisualAidPaintConfig {
                show_break_labels: true,
                ..VisualAidPaintConfig::default()
            },
            ..PaintOptions::default()
        };
        let two_col_pages =
            paint_document_layout(&two_col_layout, &two_col_pkg, &fonts, &break_only_opts).unwrap();
        let pill_count_no_break = two_col_pages[0]
            .commands
            .iter()
            .filter(|c| matches!(c, DisplayCommand::StrokeRect { .. }))
            .count();
        assert_eq!(
            pill_count_no_break, 0,
            "side-by-side columns without a section break must emit zero break label pills"
        );

        // 2) 2-column band followed by a continuous section break into a single-column band below.
        let sec_doc = format!(
            r#"<w:document xmlns:w="{WML_NS}">
              <w:body>
                <w:p><w:r><w:t>Col 1</w:t></w:r></w:p>
                <w:p><w:r><w:t>Col 2</w:t></w:r></w:p>
                <w:p>
                  <w:pPr><w:sectPr><w:cols w:num="2" w:space="720"/></w:sectPr></w:pPr>
                  <w:r><w:t>End band 1</w:t></w:r>
                </w:p>
                <w:p><w:r><w:t>Band 2</w:t></w:r></w:p>
                <w:sectPr><w:type w:val="continuous"/><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
              </w:body>
            </w:document>"#
        );
        let sec_pkg = make_pkg(sec_doc);
        let sec_layout =
            layout_document_full(&sec_pkg, &measurer, None, &LayoutOptions::default()).unwrap();
        let sec_pages =
            paint_document_layout(&sec_layout, &sec_pkg, &fonts, &break_only_opts).unwrap();
        let pill_count_with_sec = sec_pages[0]
            .commands
            .iter()
            .filter(|c| matches!(c, DisplayCommand::StrokeRect { .. }))
            .count();
        assert_eq!(
            pill_count_with_sec, 1,
            "continuous section transition between bands must emit exactly one Section Break label pill"
        );
    }

    #[test]
    fn style_spotlight_emits_deterministic_margin_tags_and_strips_in_pdf_and_print_preview() {
        use std::sync::Arc;

        use rocx_contracts::ResourceLimits;
        use rocx_fonts::{DiscoveryMode, FontRegistry, ShapedTextMeasurer};
        use rocx_layout::{LayoutOptions, layout_document_full};
        use rocx_store::{
            CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_RELS, CONTENT_TYPE_SETTINGS,
            CONTENT_TYPE_STYLES, OPC_CONTENT_TYPES_NS, OPC_RELS_NS, OoxmlPackage,
            REL_TYPE_OFFICE_DOCUMENT, REL_TYPE_SETTINGS, REL_TYPE_STYLES, WML_NS,
            write_zip_deterministic,
        };

        use crate::{
            DisplayCommand, PaintOptions, VisualAidPaintConfig, paint_document_layout,
            style_spotlight_color,
        };

        assert!(!VisualAidPaintConfig::default().show_style_spotlight);
        assert!(!PaintOptions::default().visual_aids.show_style_spotlight);

        let c_normal_a = style_spotlight_color("Normal");
        let c_normal_b = style_spotlight_color("Normal");
        let c_h1 = style_spotlight_color("Heading1");
        let c_custom = style_spotlight_color("CalloutBox");
        assert_eq!(c_normal_a, c_normal_b);
        assert_ne!(c_normal_a, c_h1);
        assert_ne!(c_h1, c_custom);

        let styles_xml = format!(
            r#"<w:styles xmlns:w="{WML_NS}">
              <w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style>
              <w:style w:type="paragraph" w:styleId="Heading1"><w:name w:val="heading 1"/><w:pPr><w:outlineLvl w:val="0"/></w:pPr></w:style>
              <w:style w:type="paragraph" w:styleId="CalloutBox"><w:name w:val="Callout Box"/></w:style>
            </w:styles>"#
        );
        let doc_xml = format!(
            r#"<w:document xmlns:w="{WML_NS}">
              <w:body>
                <w:p><w:pPr><w:pStyle w:val="Heading1"/></w:pPr><w:r><w:t>Title Heading</w:t></w:r></w:p>
                <w:p><w:pPr><w:pStyle w:val="Normal"/></w:pPr><w:r><w:t>Clean normal paragraph.</w:t></w:r></w:p>
                <w:p><w:pPr><w:pStyle w:val="CalloutBox"/><w:jc w:val="center"/></w:pPr><w:r><w:rPr><w:b/></w:rPr><w:t>Overridden callout paragraph.</w:t></w:r></w:p>
                <w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
              </w:body>
            </w:document>"#
        );
        let settings_xml = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
        let ct = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/></Types>"#
        );
        let root_rels = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
        );
        let doc_rels = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="r1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="r2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/></Relationships>"#
        );
        let zip = write_zip_deterministic(&[
            ("[Content_Types].xml".to_owned(), ct.as_bytes()),
            ("_rels/.rels".to_owned(), root_rels.as_bytes()),
            (
                "word/_rels/document.xml.rels".to_owned(),
                doc_rels.as_bytes(),
            ),
            ("word/document.xml".to_owned(), doc_xml.as_bytes()),
            ("word/styles.xml".to_owned(), styles_xml.as_bytes()),
            ("word/settings.xml".to_owned(), settings_xml.as_bytes()),
        ])
        .unwrap();
        let (pkg, _) = OoxmlPackage::from_bytes(&zip, &ResourceLimits::DEFAULT).unwrap();
        let fonts = Arc::new(FontRegistry::new(DiscoveryMode::BundledOnly));
        let measurer = ShapedTextMeasurer::new(Arc::clone(&fonts));
        let layout =
            layout_document_full(&pkg, &measurer, None, &LayoutOptions::default()).unwrap();

        let default_pages =
            paint_document_layout(&layout, &pkg, &fonts, &PaintOptions::default()).unwrap();
        let spot_opts = PaintOptions {
            visual_aids: VisualAidPaintConfig {
                show_style_spotlight: true,
                ..VisualAidPaintConfig::default()
            },
            ..PaintOptions::default()
        };
        let spot_pages = paint_document_layout(&layout, &pkg, &fonts, &spot_opts).unwrap();
        let spot_pages_2 = paint_document_layout(&layout, &pkg, &fonts, &spot_opts).unwrap();

        assert_eq!(
            spot_pages[0].content_hash(),
            spot_pages_2[0].content_hash(),
            "Style Spotlight display list must be deterministic"
        );
        assert_ne!(
            default_pages[0].content_hash(),
            spot_pages[0].content_hash(),
            "Style Spotlight must add overlay primitives relative to PaintOptions::default()"
        );

        let extra_fills = spot_pages[0]
            .commands
            .iter()
            .filter(|c| matches!(c, DisplayCommand::FillRect { .. }))
            .count()
            .saturating_sub(
                default_pages[0]
                    .commands
                    .iter()
                    .filter(|c| matches!(c, DisplayCommand::FillRect { .. }))
                    .count(),
            );
        assert!(
            extra_fills >= 6,
            "expected left-margin accent bars and tag pills for 3 paragraphs, got {extra_fills}"
        );

        let dotted_override_strokes = spot_pages[0]
            .commands
            .iter()
            .filter(|c| {
                matches!(
                    c,
                    DisplayCommand::StrokePathStyled {
                        dash: crate::StrokeDash::Dotted,
                        ..
                    }
                )
            })
            .count();
        assert!(
            dotted_override_strokes >= 1,
            "expected dotted direct-formatting indicator for overridden paragraph"
        );
    }

    #[test]
    fn style_spotlight_handles_dark_canvas_tables_empty_paras_and_outline_suppression() {
        use std::sync::Arc;

        use rocx_contracts::{DocumentViewMode, ResourceLimits};
        use rocx_fonts::{DiscoveryMode, FontRegistry, ShapedTextMeasurer};
        use rocx_layout::{LayoutOptions, layout_document_full};
        use rocx_store::{
            CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_RELS, CONTENT_TYPE_SETTINGS,
            CONTENT_TYPE_STYLES, OPC_CONTENT_TYPES_NS, OPC_RELS_NS, OoxmlPackage,
            REL_TYPE_OFFICE_DOCUMENT, REL_TYPE_SETTINGS, REL_TYPE_STYLES, WML_NS,
            write_zip_deterministic,
        };

        use crate::{
            DisplayCommand, PaintOptions, StrokeDash, VisualAidPaintConfig, paint_document_layout,
        };

        let styles_xml = format!(
            r#"<w:styles xmlns:w="{WML_NS}">
              <w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style>
            </w:styles>"#
        );
        let doc_xml = format!(
            r#"<w:document xmlns:w="{WML_NS}">
              <w:body>
                <w:p><w:pPr><w:pStyle w:val="Normal"/></w:pPr><w:r><w:rPr><w:lang w:val="en-US"/></w:rPr><w:t>Language only</w:t></w:r></w:p>
                <w:p><w:pPr><w:rPr><w:b/></w:rPr></w:pPr></w:p>
                <w:tbl><w:tr><w:tc><w:p><w:r><w:t>Cell text</w:t></w:r></w:p></w:tc></w:tr></w:tbl>
                <w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
              </w:body>
            </w:document>"#
        );
        let settings_xml = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
        let ct = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/></Types>"#
        );
        let root_rels = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
        );
        let doc_rels = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="r1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="r2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/></Relationships>"#
        );
        let zip = write_zip_deterministic(&[
            ("[Content_Types].xml".to_owned(), ct.as_bytes()),
            ("_rels/.rels".to_owned(), root_rels.as_bytes()),
            (
                "word/_rels/document.xml.rels".to_owned(),
                doc_rels.as_bytes(),
            ),
            ("word/document.xml".to_owned(), doc_xml.as_bytes()),
            ("word/styles.xml".to_owned(), styles_xml.as_bytes()),
            ("word/settings.xml".to_owned(), settings_xml.as_bytes()),
        ])
        .unwrap();
        let (pkg, _) = OoxmlPackage::from_bytes(&zip, &ResourceLimits::DEFAULT).unwrap();
        let fonts = Arc::new(FontRegistry::new(DiscoveryMode::BundledOnly));
        let measurer = ShapedTextMeasurer::new(Arc::clone(&fonts));
        let layout =
            layout_document_full(&pkg, &measurer, None, &LayoutOptions::default()).unwrap();

        let dark_spot_opts = PaintOptions {
            dark_canvas: true,
            visual_aids: VisualAidPaintConfig {
                show_style_spotlight: true,
                ..VisualAidPaintConfig::default()
            },
            ..PaintOptions::default()
        };
        let dark_base_opts = PaintOptions {
            dark_canvas: true,
            ..PaintOptions::default()
        };
        let dark_spot = paint_document_layout(&layout, &pkg, &fonts, &dark_spot_opts).unwrap();
        let dark_base = paint_document_layout(&layout, &pkg, &fonts, &dark_base_opts).unwrap();
        assert_ne!(dark_spot[0].content_hash(), dark_base[0].content_hash());
        // Only the empty paragraph with <w:pPr><w:rPr><w:b/></w:rPr></w:pPr> should emit a dotted stroke;
        // the <w:lang w:val="en-US"/> run must NOT be flagged as direct formatting.
        let dotted_count = dark_spot[0]
            .commands
            .iter()
            .filter(|c| {
                matches!(
                    c,
                    DisplayCommand::StrokePathStyled {
                        dash: StrokeDash::Dotted,
                        ..
                    }
                )
            })
            .count();
        assert_eq!(dotted_count, 1);

        let mut outline_layout = layout;
        outline_layout.view_mode = DocumentViewMode::Outline;
        let outline_spot =
            paint_document_layout(&outline_layout, &pkg, &fonts, &dark_spot_opts).unwrap();
        let outline_base =
            paint_document_layout(&outline_layout, &pkg, &fonts, &dark_base_opts).unwrap();
        assert_eq!(
            outline_spot[0].content_hash(),
            outline_base[0].content_hash(),
            "Style Spotlight must be suppressed in Outline view"
        );
    }

    #[test]
    fn variable_glyph_run_painter_helper_emits_and_adapts_dark_ink() {
        use crate::{DisplayCommand, PageDisplayList, PositionedGlyph, Rgba8};

        let mut page = PageDisplayList::new(0, 612.0, 792.0).expect("page");
        let wght = rocx_contracts::FontVariationCoord::new(*b"wght", 700.0).unwrap();
        let dark_adapted = super::adapt_color_for_dark_canvas(Rgba8::BLACK, true);
        let glyphs = vec![PositionedGlyph {
            glyph_id: 1,
            x: 72.0,
            y: 100.0,
        }];
        super::push_glyph_run(
            123,
            12.0,
            dark_adapted,
            0,
            &[wght],
            glyphs.clone(),
            &mut page,
        );
        match &page.commands[0] {
            DisplayCommand::DrawGlyphRunVariable(run) => {
                assert_eq!(run.font_key, 123);
                assert_eq!(run.variations, vec![(u32::from_be_bytes(*b"wght"), 700.0)]);
                assert!(run.color.r >= 200 && run.color.g >= 200 && run.color.b >= 200);
                assert_eq!(run.glyphs, glyphs);
            }
            other => panic!("expected DrawGlyphRunVariable, got {other:?}"),
        }
    }

    #[test]
    fn paint_run_emits_variable_glyph_run_for_variation_coords() {
        use crate::{DisplayCommand, PageDisplayList, PaintOptions};
        use rocx_contracts::{DocumentViewMode, FontVariationCoord, NodeId};
        use rocx_fonts::{FontKey, GlyphSynthesis};
        use rocx_layout::{
            GlyphPositionSlot, PositionedRun, PositionedRunKind, RgbColor, UnderlineStyle,
            VerticalAlign,
        };
        use std::sync::Arc;

        let pkg = rocx_store::OoxmlPackage::new_blank();
        let fonts = rocx_fonts::FontRegistry::new(rocx_fonts::DiscoveryMode::BundledOnly);
        let opts = PaintOptions::default();
        let mut ctx = super::PaintCtx {
            pkg: &pkg,
            fonts: &fonts,
            options: &opts,
            view_mode: DocumentViewMode::PrintLayout,
            page_background: None,
            media_cache: std::collections::BTreeMap::new(),
            filtered_raster_cache: std::collections::BTreeMap::new(),
            semantics: None,
            diagnostics: None,
            style_spotlight_indices: std::collections::BTreeMap::new(),
            language_tag: super::LanguageTagPaintState::default(),
            line_number_color: crate::Rgba8::rgb(0x66, 0x66, 0x66),
            active_text_warp: None,
        };
        let mut page = PageDisplayList::new(0, 612.0, 792.0).expect("page");
        let run = PositionedRun {
            part_id: pkg.main_part_id().clone(),
            paragraph_id: NodeId(1),
            utf16_start: 0,
            utf16_len: 1,
            is_rtl: false,
            x_pt: 72.0,
            baseline_y_pt: 100.0,
            width_pt: 10.0,
            ascent_pt: 8.0,
            descent_pt: 2.0,
            font_key: FontKey(7),
            font_size_pt: 14.0,
            synthesis: GlyphSynthesis::default(),
            color: RgbColor::new(0, 0, 0),
            underline: UnderlineStyle::None,
            underline_color: None,
            strike: false,
            double_strike: false,
            baseline_shift_pt: 0.0,
            vertical_align: VerticalAlign::Baseline,
            kind: PositionedRunKind::Text,
            revision_decoration: None,
            hyperlink_target: None,
            glyphs: Arc::from([GlyphPositionSlot {
                glyph_id: 42,
                cluster_utf16: 0,
                x_pt: 72.0,
                y_pt: 100.0,
                advance_pt: 8.0,
                utf16_len: 1,
            }]),
            extras: rocx_layout::PositionedRunExtras::pack(
                Some(Arc::new(vec![
                    FontVariationCoord::new(*b"wght", 625.0).unwrap(),
                ])),
                None,
                None,
            ),
            vertical_orientation: rocx_fonts::VerticalRunOrientation::Horizontal,
            emphasis_mark: rocx_contracts::EmphasisMark::None,
            legacy_effects: rocx_layout::LegacyTextEffects::default(),
        };
        super::paint_run(&mut ctx, &run, 0, &mut page);
        assert!(matches!(
            page.commands.as_slice(),
            [DisplayCommand::DrawGlyphRunVariable(var_run)]
                if var_run.variations == vec![(u32::from_be_bytes(*b"wght"), 625.0)]
        ));
    }

    #[test]
    fn line_numbers_paint_and_command_round_trip() {
        use crate::{DisplayCommand, PaintOptions, Rgba8, paint_document_layout_with_semantics};
        use rocx_contracts::ResourceLimits;
        use rocx_fonts::{DiscoveryMode, FontRegistry, ShapedTextMeasurer};
        use rocx_layout::{LayoutOptions, PositionedLineNumber, layout_document_full};
        use rocx_store::{
            CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_RELS, CONTENT_TYPE_STYLES,
            OPC_CONTENT_TYPES_NS, OPC_RELS_NS, OoxmlPackage, REL_TYPE_OFFICE_DOCUMENT,
            REL_TYPE_STYLES, WML_NS, write_zip_deterministic,
        };

        let ct = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/></Types>"#
        );
        let root_rels = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
        );
        let doc_rels = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/></Relationships>"#
        );
        let doc = format!(
            r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p><w:r><w:t>Body text line</w:t></w:r></w:p>
                <w:sectPr><w:lnNumType w:countBy="1" w:start="1" w:restart="newPage"/><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
            </w:body></w:document>"#
        );
        let styles_default = format!(r#"<w:styles xmlns:w="{WML_NS}"/>"#);
        let zip = write_zip_deterministic(&[
            ("[Content_Types].xml".to_owned(), ct.as_bytes()),
            ("_rels/.rels".to_owned(), root_rels.as_bytes()),
            (
                "word/_rels/document.xml.rels".to_owned(),
                doc_rels.as_bytes(),
            ),
            ("word/document.xml".to_owned(), doc.as_bytes()),
            ("word/styles.xml".to_owned(), styles_default.as_bytes()),
        ])
        .unwrap();
        let (pkg, _) = OoxmlPackage::from_bytes(&zip, &ResourceLimits::DEFAULT).unwrap();
        let fonts = std::sync::Arc::new(FontRegistry::new(DiscoveryMode::BundledOnly));
        let measurer = ShapedTextMeasurer::new(std::sync::Arc::clone(&fonts));
        let layout =
            layout_document_full(&pkg, &measurer, None, &LayoutOptions::default()).unwrap();
        let ln: &PositionedLineNumber = &layout.pages[0].line_numbers[0];
        assert_eq!(ln.number, 1);

        let (light_pages, _) =
            paint_document_layout_with_semantics(&layout, &pkg, &fonts, &PaintOptions::default())
                .unwrap();
        let muted = Rgba8::rgb(0x66, 0x66, 0x66);
        assert!(light_pages[0].commands.iter().any(|cmd| matches!(
            cmd,
            DisplayCommand::DrawGlyphRun { color, size_pt, glyphs, .. }
                if *color == muted && (*size_pt - 9.0).abs() < 0.01 && !glyphs.is_empty()
        )));

        let dark_opts = PaintOptions {
            dark_canvas: true,
            ..PaintOptions::default()
        };
        let (dark_pages, _) =
            paint_document_layout_with_semantics(&layout, &pkg, &fonts, &dark_opts).unwrap();
        let adapted = super::adapt_color_for_dark_canvas(muted, true);
        assert!(dark_pages[0].commands.iter().any(|cmd| matches!(
            cmd,
            DisplayCommand::DrawGlyphRun { color, .. } if *color == adapted
        )));
    }

    #[test]
    fn subdocument_card_paints_crisp_border_and_link_label_in_light_and_dark_modes() {
        use crate::{DisplayCommand, PaintOptions, paint_document_layout_with_semantics};
        use rocx_contracts::ResourceLimits;
        use rocx_fonts::{DiscoveryMode, FontRegistry, ShapedTextMeasurer};
        use rocx_layout::{LayoutOptions, layout_document_full};
        use rocx_store::{
            CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_RELS, CONTENT_TYPE_STYLES, LifecycleOp,
            OPC_CONTENT_TYPES_NS, OPC_RELS_NS, OoxmlPackage, REL_TYPE_OFFICE_DOCUMENT,
            REL_TYPE_STYLES, TransactionOptions, TreePackageStore, WML_NS, write_zip_deterministic,
        };

        let ct = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/></Types>"#
        );
        let root_rels = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
        );
        let doc_rels = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/></Relationships>"#
        );
        let doc = format!(
            r#"<w:document xmlns:w="{WML_NS}"><w:body><w:p><w:r><w:t>Master Intro</w:t></w:r></w:p><w:sectPr/></w:body></w:document>"#
        );
        let styles = format!(r#"<w:styles xmlns:w="{WML_NS}"/>"#);
        let zip = write_zip_deterministic(&[
            ("[Content_Types].xml".to_owned(), ct.as_bytes()),
            ("_rels/.rels".to_owned(), root_rels.as_bytes()),
            (
                "word/_rels/document.xml.rels".to_owned(),
                doc_rels.as_bytes(),
            ),
            ("word/document.xml".to_owned(), doc.as_bytes()),
            ("word/styles.xml".to_owned(), styles.as_bytes()),
        ])
        .unwrap();
        let (pkg, _) = OoxmlPackage::from_bytes(&zip, &ResourceLimits::DEFAULT).unwrap();
        let mut store = TreePackageStore::new(pkg);
        store
            .apply_lifecycle_op(
                &LifecycleOp::InsertSubDocument {
                    insert_after_block_id: None,
                    target_path: "chapters/ch1.docx".to_owned(),
                },
                TransactionOptions::interactive(),
            )
            .unwrap();

        let fonts = std::sync::Arc::new(FontRegistry::new(DiscoveryMode::BundledOnly));
        let measurer = ShapedTextMeasurer::new(std::sync::Arc::clone(&fonts));
        let layout =
            layout_document_full(store.package(), &measurer, None, &LayoutOptions::default())
                .unwrap();

        let (light_pages, _) = paint_document_layout_with_semantics(
            &layout,
            store.package(),
            &fonts,
            &PaintOptions::default(),
        )
        .unwrap();
        assert!(light_pages[0]
            .commands
            .iter()
            .any(|cmd| matches!(cmd, DisplayCommand::StrokeRect { width_pt, .. } if (*width_pt - 0.75).abs() < 0.01)));
        assert!(light_pages[0].commands.iter().any(
            |cmd| matches!(cmd, DisplayCommand::DrawGlyphRun { glyphs, .. } if !glyphs.is_empty())
        ));

        let dark_opts = PaintOptions {
            dark_canvas: true,
            ..PaintOptions::default()
        };
        let (dark_pages, _) =
            paint_document_layout_with_semantics(&layout, store.package(), &fonts, &dark_opts)
                .unwrap();
        assert_ne!(light_pages[0].content_hash(), dark_pages[0].content_hash());
    }

    #[test]
    fn locked_subdocument_card_formats_locked_label_and_distinct_light_dark_accents() {
        use std::collections::BTreeSet;
        use std::sync::Arc;

        use crate::{DisplayCommand, PaintOptions, Rgba8, paint_document_layout_with_semantics};
        use rocx_contracts::{NodeId, PartId, ResourceLimits};
        use rocx_fonts::{DiscoveryMode, FontRegistry, ShapedTextMeasurer};
        use rocx_layout::{LayoutOptions, SubDocumentBox, layout_document_full};
        use rocx_store::{
            CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_RELS, CONTENT_TYPE_STYLES,
            OPC_CONTENT_TYPES_NS, OPC_RELS_NS, OoxmlPackage, REL_TYPE_OFFICE_DOCUMENT,
            REL_TYPE_STYLES, REL_TYPE_SUBDOCUMENT, RELS_NS, WML_NS, write_zip_deterministic,
        };

        let part_id = PartId::new("word/document.xml").unwrap();
        let unlocked_box = SubDocumentBox {
            part_id: part_id.clone(),
            node_id: NodeId(10),
            rel_id: "rId5".to_owned(),
            target_path: "chapters/ch1.docx".to_owned(),
            rect: kurbo::Rect::new(72.0, 72.0, 540.0, 106.0),
            locked: false,
        };
        assert_eq!(
            super::format_subdocument_card_label(&unlocked_box),
            "Subdocument: chapters/ch1.docx [rId5]"
        );
        let locked_box = SubDocumentBox {
            locked: true,
            ..unlocked_box
        };
        assert_eq!(
            super::format_subdocument_card_label(&locked_box),
            "Subdocument (Locked): chapters/ch1.docx [rId5]"
        );

        let ct = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/></Types>"#
        );
        let root_rels = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
        );
        let doc_rels = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="rId5" Type="{REL_TYPE_SUBDOCUMENT}" Target="chapters/ch1.docx" TargetMode="External"/></Relationships>"#
        );
        let doc = format!(
            r#"<w:document xmlns:w="{WML_NS}" xmlns:r="{RELS_NS}"><w:body><w:p><w:subDoc r:id="rId5"/></w:p><w:sectPr/></w:body></w:document>"#
        );
        let styles = format!(r#"<w:styles xmlns:w="{WML_NS}"/>"#);
        let zip = write_zip_deterministic(&[
            ("[Content_Types].xml".to_owned(), ct.as_bytes()),
            ("_rels/.rels".to_owned(), root_rels.as_bytes()),
            ("word/_rels/document.xml.rels".to_owned(), doc_rels.as_bytes()),
            ("word/document.xml".to_owned(), doc.as_bytes()),
            ("word/styles.xml".to_owned(), styles.as_bytes()),
        ])
        .unwrap();
        let (pkg, _) = OoxmlPackage::from_bytes(&zip, &ResourceLimits::DEFAULT).unwrap();

        let fonts = Arc::new(FontRegistry::new(DiscoveryMode::BundledOnly));
        let measurer = ShapedTextMeasurer::new(Arc::clone(&fonts));
        let unlocked_layout =
            layout_document_full(&pkg, &measurer, None, &LayoutOptions::default()).unwrap();
        let locked_opts = LayoutOptions {
            locked_subdoc_rel_ids: BTreeSet::from(["rId5".to_owned()]),
            ..LayoutOptions::default()
        };
        let locked_layout = layout_document_full(&pkg, &measurer, None, &locked_opts).unwrap();

        let (light_unlocked, _) = paint_document_layout_with_semantics(
            &unlocked_layout,
            &pkg,
            &fonts,
            &PaintOptions::default(),
        )
        .unwrap();
        let (light_locked, _) = paint_document_layout_with_semantics(
            &locked_layout,
            &pkg,
            &fonts,
            &PaintOptions::default(),
        )
        .unwrap();
        assert_ne!(
            light_unlocked[0].content_hash(),
            light_locked[0].content_hash()
        );
        assert!(light_locked[0].commands.iter().any(|cmd| matches!(
            cmd,
            DisplayCommand::StrokeRect { color, width_pt, .. }
                if *color == Rgba8::rgba(217, 155, 56, 220) && (*width_pt - 0.75).abs() < 0.01
        )));

        let dark_opts = PaintOptions {
            dark_canvas: true,
            ..PaintOptions::default()
        };
        let (dark_unlocked, _) =
            paint_document_layout_with_semantics(&unlocked_layout, &pkg, &fonts, &dark_opts)
                .unwrap();
        let (dark_locked, _) =
            paint_document_layout_with_semantics(&locked_layout, &pkg, &fonts, &dark_opts).unwrap();
        assert_ne!(
            dark_unlocked[0].content_hash(),
            dark_locked[0].content_hash()
        );
        assert_ne!(
            light_locked[0].content_hash(),
            dark_locked[0].content_hash()
        );
        assert!(dark_locked[0].commands.iter().any(|cmd| matches!(
            cmd,
            DisplayCommand::StrokeRect { color, width_pt, .. }
                if *color == Rgba8::rgba(217, 166, 78, 220) && (*width_pt - 0.75).abs() < 0.01
        )));
    }

    #[test]
    fn paint_embedded_drawing_effects_and_filtered_cache_work_deterministically() {
        use std::sync::Arc;

        use rocx_contracts::{DocumentViewMode, ImageColorMode, ImageEffectsSpec, ResourceLimits};
        use rocx_fonts::{DiscoveryMode, FontRegistry, ShapedTextMeasurer};
        use rocx_layout::{
            BlockBox, CropRectFraction, DrawingBox, InlineSpacerKind, LayoutOptions,
            layout_document_full,
        };
        use rocx_store::{
            CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_RELS, CONTENT_TYPE_STYLES,
            OPC_CONTENT_TYPES_NS, OPC_RELS_NS, OoxmlPackage, REL_TYPE_OFFICE_DOCUMENT,
            REL_TYPE_STYLES, TransactionOptions, TreeDocOp, TreeDocumentStore, WML_NS,
            write_zip_deterministic,
        };

        use crate::{DisplayCommand, PageDisplayList, PaintOptions, paint_document_layout};

        let mut rgba_img = image::ImageBuffer::<image::Rgba<u8>, Vec<u8>>::new(4, 4);
        for (x, y, px) in rgba_img.enumerate_pixels_mut() {
            *px = image::Rgba([200, (x * 40) as u8, (y * 50) as u8, 220]);
        }
        let mut png_cur = std::io::Cursor::new(Vec::new());
        rgba_img
            .write_to(&mut png_cur, image::ImageFormat::Png)
            .expect("encode png");
        let png_bytes = png_cur.into_inner();

        let ct = format!(
            r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Default Extension="png" ContentType="image/png"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/></Types>"#
        );
        let root_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
        );
        let doc_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/></Relationships>"#
        );
        let doc = format!(
            r#"<w:document xmlns:w="{WML_NS}"><w:body><w:p><w:r><w:t>Pic</w:t></w:r></w:p><w:sectPr/></w:body></w:document>"#
        );
        let styles = format!(r#"<w:styles xmlns:w="{WML_NS}"/>"#);
        let zip = write_zip_deterministic(&[
            ("[Content_Types].xml".to_owned(), ct.as_bytes()),
            ("_rels/.rels".to_owned(), root_rels.as_bytes()),
            (
                "word/_rels/document.xml.rels".to_owned(),
                doc_rels.as_bytes(),
            ),
            ("word/document.xml".to_owned(), doc.as_bytes()),
            ("word/styles.xml".to_owned(), styles.as_bytes()),
        ])
        .unwrap();
        let (pkg, _) = OoxmlPackage::from_bytes(&zip, &ResourceLimits::DEFAULT).unwrap();
        let mut store = TreeDocumentStore::new(pkg);
        let pid = store.index().paragraphs()[0];
        let ins = store
            .transact([TreeDocOp::InsertDrawing {
                paragraph_id: pid,
                offset: 3,
                width_emu: 914_400,
                height_emu: 914_400,
                content_type: "image/png".to_owned(),
                bytes: png_bytes,
                name: "FxPic".to_owned(),
                alt_text: None,
                anchor: None,
            }])
            .unwrap();
        let drawing_id = *ins.created_nodes.last().unwrap();

        let fonts = Arc::new(FontRegistry::new(DiscoveryMode::BundledOnly));
        let measurer = ShapedTextMeasurer::new(Arc::clone(&fonts));
        let layout_base =
            layout_document_full(store.package(), &measurer, None, &LayoutOptions::default())
                .unwrap();
        let pages_base = paint_document_layout(
            &layout_base,
            store.package(),
            &fonts,
            &PaintOptions::default(),
        )
        .unwrap();

        let sepia = ImageEffectsSpec {
            color_mode: ImageColorMode::Sepia,
            brightness: 10,
            ..ImageEffectsSpec::default()
        };
        store
            .transact_with(TransactionOptions::interactive(), |tx| {
                tx.apply(&TreeDocOp::SetDrawingEffects {
                    drawing_id,
                    effects: sepia,
                })
            })
            .unwrap();
        let layout_fx =
            layout_document_full(store.package(), &measurer, None, &LayoutOptions::default())
                .unwrap();
        let pages_fx = paint_document_layout(
            &layout_fx,
            store.package(),
            &fonts,
            &PaintOptions::default(),
        )
        .unwrap();
        assert_ne!(pages_base[0].content_hash(), pages_fx[0].content_hash());

        // Direct PaintCtx::filtered_raster_cache verification: first paint populates cache,
        // repeated paint reuses exact cached Arc<RasterImageData>, different effect gets distinct entry.
        let mut drawing_box = DrawingBox {
            node_id: drawing_id,
            part_id: store.package().main_part_id().clone(),
            embed_rel_id: None,
            rect: kurbo::Rect::new(0.0, 0.0, 72.0, 72.0),
            rotation_deg: 0.0,
            flip_h: false,
            flip_v: false,
            opacity: 1.0,
            crop: CropRectFraction::default(),
            vector_path: None,
            fill_color: None,
            stroke_color: None,
            stroke_width_pt: 0.0,
            textbox_blocks: Arc::from([]),
            image_effects: Some(Box::new(sepia)),
            stroke_dash: rocx_contracts::ShapeStrokeDash::Solid,
            linked_txbx_id: None,
            linked_txbx_seq: None,
            has_overflow: false,
            diagram_shapes: Arc::from([]),
            attachment_card: None,
            shape_fill: None,
            text_warp: None,
            style_extras: None,
        };
        let rel_id = layout_fx.pages[0]
            .columns
            .iter()
            .flat_map(|col| col.blocks.iter())
            .filter_map(|blk| match blk {
                BlockBox::Paragraph(p) => Some(p),
                _ => None,
            })
            .flat_map(|p| p.lines.iter())
            .flat_map(|l| l.spacers.iter())
            .find_map(|sp| match &sp.kind {
                InlineSpacerKind::InlineDrawing(Some(db)) => db.embed_rel_id.as_deref(),
                _ => None,
            })
            .unwrap()
            .to_owned();

        let opts = PaintOptions::default();
        let mut ctx = super::PaintCtx {
            pkg: store.package(),
            fonts: &fonts,
            options: &opts,
            view_mode: DocumentViewMode::PrintLayout,
            page_background: None,
            media_cache: std::collections::BTreeMap::new(),
            filtered_raster_cache: std::collections::BTreeMap::new(),
            semantics: None,
            diagnostics: None,
            style_spotlight_indices: std::collections::BTreeMap::new(),
            language_tag: super::LanguageTagPaintState::default(),
            line_number_color: crate::Rgba8::BLACK,
            active_text_warp: None,
        };
        let mut list1 = PageDisplayList::new(0, 612.0, 792.0).unwrap();
        super::paint_embedded_drawing_media(&mut ctx, &drawing_box, &rel_id, &mut list1).unwrap();
        assert_eq!(ctx.filtered_raster_cache.len(), 1);

        let mut list2 = PageDisplayList::new(0, 612.0, 792.0).unwrap();
        super::paint_embedded_drawing_media(&mut ctx, &drawing_box, &rel_id, &mut list2).unwrap();
        assert_eq!(ctx.filtered_raster_cache.len(), 1);
        let extract_raster = |list: &PageDisplayList| {
            list.commands
                .iter()
                .find_map(|c| match c {
                    DisplayCommand::DrawImage { image, .. } => Some(Arc::clone(image)),
                    _ => None,
                })
                .expect("DrawImage emitted")
        };
        assert!(Arc::ptr_eq(
            &extract_raster(&list1),
            &extract_raster(&list2)
        ));

        drawing_box.image_effects = Some(Box::new(ImageEffectsSpec {
            color_mode: ImageColorMode::Invert,
            ..ImageEffectsSpec::default()
        }));
        let mut list3 = PageDisplayList::new(0, 612.0, 792.0).unwrap();
        super::paint_embedded_drawing_media(&mut ctx, &drawing_box, &rel_id, &mut list3).unwrap();
        assert_eq!(ctx.filtered_raster_cache.len(), 2);
        assert!(!Arc::ptr_eq(
            &extract_raster(&list1),
            &extract_raster(&list3)
        ));
    }

    #[test]
    fn paint_shape_stroke_dash_patterns() {
        use std::collections::BTreeMap;
        use std::sync::Arc;

        use kurbo::Shape;
        use rocx_contracts::{DocumentViewMode, NodeId, ResourceLimits, ShapeStrokeDash};
        use rocx_fonts::{DiscoveryMode, FontRegistry};
        use rocx_layout::{CropRectFraction, DrawingBox, RgbColor};
        use rocx_store::{
            CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_RELS, OPC_CONTENT_TYPES_NS, OPC_RELS_NS,
            OoxmlPackage, REL_TYPE_OFFICE_DOCUMENT, WML_NS, write_zip_deterministic,
        };

        use super::PaintOptions;
        use crate::{DisplayCommand, PageDisplayList, StrokeDash};

        let ct = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/></Types>"#
        );
        let rels = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
        );
        let doc = format!(r#"<w:document xmlns:w="{WML_NS}"><w:body><w:p/></w:body></w:document>"#);
        let zip = write_zip_deterministic(&[
            ("[Content_Types].xml".to_owned(), ct.as_bytes()),
            ("_rels/.rels".to_owned(), rels.as_bytes()),
            ("word/document.xml".to_owned(), doc.as_bytes()),
        ])
        .unwrap();
        let (pkg, _) = OoxmlPackage::from_bytes(&zip, &ResourceLimits::DEFAULT).unwrap();
        let fonts = FontRegistry::new(DiscoveryMode::BundledOnly);
        let opts = PaintOptions::default();
        let mut ctx = super::PaintCtx {
            pkg: &pkg,
            fonts: &fonts,
            options: &opts,
            view_mode: DocumentViewMode::PrintLayout,
            page_background: None,
            media_cache: BTreeMap::new(),
            filtered_raster_cache: BTreeMap::new(),
            semantics: None,
            diagnostics: None,
            style_spotlight_indices: BTreeMap::new(),
            language_tag: super::LanguageTagPaintState::default(),
            line_number_color: crate::Rgba8::BLACK,
            active_text_warp: None,
        };
        let rect = kurbo::Rect::new(10.0, 20.0, 110.0, 70.0);
        let base = DrawingBox {
            node_id: NodeId(77),
            part_id: pkg.main_part_id().clone(),
            embed_rel_id: None,
            rect,
            rotation_deg: 0.0,
            flip_h: false,
            flip_v: false,
            opacity: 1.0,
            crop: CropRectFraction::default(),
            vector_path: Some(rect.to_path(0.25)),
            fill_color: None,
            stroke_color: Some(RgbColor::new(0x11, 0x22, 0x33)),
            stroke_width_pt: 2.0,
            textbox_blocks: Arc::from([]),
            image_effects: None,
            stroke_dash: ShapeStrokeDash::Solid,
            linked_txbx_id: None,
            linked_txbx_seq: None,
            has_overflow: false,
            diagram_shapes: Arc::from([]),
            attachment_card: None,
            shape_fill: None,
            text_warp: None,
            style_extras: None,
        };

        let mut list_solid = PageDisplayList::new(0, 612.0, 792.0).unwrap();
        super::paint_drawing_box(&mut ctx, &base, 0, &mut list_solid).unwrap();
        assert!(matches!(
            list_solid.commands.as_slice(),
            [DisplayCommand::StrokePath { .. }]
        ));

        for (dash, expected) in [
            (ShapeStrokeDash::Dash, StrokeDash::Dashed),
            (ShapeStrokeDash::Dot, StrokeDash::Dotted),
            (ShapeStrokeDash::DashDot, StrokeDash::DashDot),
        ] {
            let mut db = base.clone();
            db.stroke_dash = dash;
            let mut list = PageDisplayList::new(0, 612.0, 792.0).unwrap();
            super::paint_drawing_box(&mut ctx, &db, 0, &mut list).unwrap();
            assert!(matches!(
                list.commands.as_slice(),
                [DisplayCommand::StrokePathStyled { dash: d, .. }] if *d == expected
            ));
        }
    }

    #[test]
    fn smartart_all_six_layouts_synthesize_and_paint_deterministically() {
        use rocx_contracts::{SmartArtColorPalette, SmartArtLayoutKind};
        use rocx_fonts::{BorrowedTextMeasurer, DiscoveryMode, FontRegistry};
        use rocx_layout::{
            DiagramShapeBox, LayoutOptions, ThemeCatalog, layout_document_full,
            smartart::synthesize_smartart_shapes,
        };
        use rocx_store::{
            OoxmlPackage, SmartArtNode, SmartArtNodeRole, SmartArtSpec, TreeDocOp,
            TreeDocumentStore,
        };

        use super::{PaintOptions, paint_diagram_shapes_preview, paint_document_layout};
        use crate::DisplayCommand;

        let fonts = FontRegistry::new(DiscoveryMode::BundledOnly);
        let measurer = BorrowedTextMeasurer::new(&fonts);

        for (idx, layout_kind) in [
            SmartArtLayoutKind::BasicBlockList,
            SmartArtLayoutKind::BasicProcess,
            SmartArtLayoutKind::BasicCycle,
            SmartArtLayoutKind::Hierarchy,
            SmartArtLayoutKind::BasicMatrix,
            SmartArtLayoutKind::BasicPyramid,
            SmartArtLayoutKind::RadialVenn,
            SmartArtLayoutKind::OrgChart,
            SmartArtLayoutKind::ChevronProcess,
            SmartArtLayoutKind::PictureAccentList,
            SmartArtLayoutKind::VerticalTimeline,
        ]
        .into_iter()
        .enumerate()
        {
            let palette = [
                SmartArtColorPalette::Accent1,
                SmartArtColorPalette::Colorful,
                SmartArtColorPalette::Accent2,
                SmartArtColorPalette::Accent3,
                SmartArtColorPalette::Monochrome,
                SmartArtColorPalette::HighContrast,
            ][idx % 6];
            let mut store = TreeDocumentStore::new(OoxmlPackage::new_blank());
            let p0 = store.index().paragraphs()[0];
            let spec = SmartArtSpec {
                layout: layout_kind,
                palette,
                width_emu: 3_657_600,
                height_emu: 2_286_000,
                nodes: vec![
                    SmartArtNode {
                        id: "s1".to_owned(),
                        label: "Input".to_owned(),
                        role: SmartArtNodeRole::Subordinate,
                        children: vec![SmartArtNode {
                            id: "s1a".to_owned(),
                            label: "Detail".to_owned(),
                            role: SmartArtNodeRole::Assistant,
                            children: Vec::new(),
                        }],
                    },
                    SmartArtNode {
                        id: "s2".to_owned(),
                        label: "Process".to_owned(),
                        role: SmartArtNodeRole::Subordinate,
                        children: Vec::new(),
                    },
                    SmartArtNode {
                        id: "s3".to_owned(),
                        label: "Output".to_owned(),
                        role: SmartArtNodeRole::Subordinate,
                        children: Vec::new(),
                    },
                ],
            };
            store
                .transact([TreeDocOp::InsertSmartArt {
                    paragraph_id: p0,
                    offset: 0,
                    spec: spec.clone(),
                    anchor: None,
                }])
                .expect("insert smartart");
            let pkg = store.snapshot();
            let layout = layout_document_full(&pkg, &measurer, None, &LayoutOptions::default())
                .expect("layout");
            let pages_a =
                paint_document_layout(&layout, &pkg, &fonts, &PaintOptions::default()).unwrap();
            let pages_b =
                paint_document_layout(&layout, &pkg, &fonts, &PaintOptions::default()).unwrap();
            assert_eq!(pages_a[0].content_hash(), pages_b[0].content_hash());
            assert!(
                pages_a[0].commands.iter().any(|c| matches!(
                    c,
                    DisplayCommand::FillPath { .. } | DisplayCommand::FillRect { .. }
                )),
                "expected vector fills for {layout_kind:?}"
            );
            assert!(
                pages_a[0]
                    .commands
                    .iter()
                    .any(|c| matches!(c, DisplayCommand::DrawGlyphRun { .. })),
                "expected glyph runs for {layout_kind:?}"
            );

            let dark_pages = paint_document_layout(
                &layout,
                &pkg,
                &fonts,
                &PaintOptions {
                    dark_canvas: true,
                    ..PaintOptions::default()
                },
            )
            .unwrap();
            assert_ne!(pages_a[0].content_hash(), dark_pages[0].content_hash());

            let direct_shapes: Vec<DiagramShapeBox> = synthesize_smartart_shapes(
                &spec,
                kurbo::Rect::new(0.0, 0.0, 288.0, 180.0),
                &ThemeCatalog::default(),
                Some(&measurer),
                pkg.main_part_id(),
                rocx_contracts::NodeId(0),
            );
            let preview_list =
                paint_diagram_shapes_preview(&direct_shapes, 288.0, 180.0, false).unwrap();
            assert!(!preview_list.commands.is_empty());
        }
    }

    #[test]
    fn smartart_dark_canvas_preserves_contrast_for_monochrome_and_all_palettes() {
        use rocx_contracts::{NodeId, SmartArtColorPalette, SmartArtLayoutKind};
        use rocx_fonts::{BorrowedTextMeasurer, DiscoveryMode, FontRegistry};
        use rocx_layout::ThemeCatalog;
        use rocx_layout::smartart::synthesize_smartart_shapes;
        use rocx_store::{SmartArtNode, SmartArtNodeRole, SmartArtSpec};

        use super::{paint_diagram_shapes_preview, relative_luma};
        use crate::DisplayCommand;

        let fonts = FontRegistry::new(DiscoveryMode::BundledOnly);
        let measurer = BorrowedTextMeasurer::new(&fonts);
        let theme = ThemeCatalog::default();
        let part_id = rocx_contracts::PartId::new("word/document.xml").unwrap();
        let nodes: Vec<SmartArtNode> = (1..=6)
            .map(|i| SmartArtNode {
                id: format!("n{i}"),
                label: format!("Node {i}"),
                role: SmartArtNodeRole::Subordinate,
                children: Vec::new(),
            })
            .collect();

        for palette in [
            SmartArtColorPalette::Accent1,
            SmartArtColorPalette::Colorful,
            SmartArtColorPalette::Accent2,
            SmartArtColorPalette::Accent3,
            SmartArtColorPalette::Monochrome,
            SmartArtColorPalette::HighContrast,
        ] {
            let spec = SmartArtSpec {
                layout: SmartArtLayoutKind::BasicBlockList,
                palette,
                width_emu: 3_657_600,
                height_emu: 2_286_000,
                nodes: nodes.clone(),
            };
            let shapes = synthesize_smartart_shapes(
                &spec,
                kurbo::Rect::new(0.0, 0.0, 288.0, 180.0),
                &theme,
                Some(&measurer),
                &part_id,
                NodeId(1),
            );
            for dark_canvas in [false, true] {
                let mut pairs = 0usize;
                for shape in &shapes {
                    if shape.fill_color.is_none() || shape.runs.is_empty() {
                        continue;
                    }
                    let single = paint_diagram_shapes_preview(
                        std::slice::from_ref(shape),
                        288.0,
                        180.0,
                        dark_canvas,
                    )
                    .unwrap();
                    let fill_col = single.commands.iter().rev().find_map(|c| match c {
                        DisplayCommand::FillPath { color, .. }
                        | DisplayCommand::FillRect { color, .. } => Some(*color),
                        _ => None,
                    });
                    let run_col = single.commands.iter().find_map(|c| match c {
                        DisplayCommand::DrawGlyphRun { color, .. } => Some(*color),
                        _ => None,
                    });
                    if let (Some(bg), Some(fg)) = (fill_col, run_col) {
                        let diff = (relative_luma(bg) - relative_luma(fg)).abs();
                        assert!(
                            diff >= 0.40,
                            "low contrast ({diff:.3}) in {palette:?} dark={dark_canvas}: bg={bg:?} fg={fg:?}"
                        );
                        pairs += 1;
                    }
                }
                assert_eq!(pairs, 6);
            }
        }
    }

    #[test]
    fn smartart_drawing_xml_node_images_resolve_via_drawing_rels_and_predecoded_cache() {
        use std::collections::BTreeMap;
        use std::sync::Arc;

        use rocx_contracts::{PartId, ResourceLimits};
        use rocx_fonts::{BorrowedTextMeasurer, DiscoveryMode, FontRegistry};
        use rocx_layout::{LayoutOptions, layout_document_full};
        use rocx_store::{
            CONTENT_TYPE_DIAGRAM_DATA, CONTENT_TYPE_DIAGRAM_DRAWING, CONTENT_TYPE_DOCUMENT_MAIN,
            CONTENT_TYPE_RELS, DGM_NS, DRAWINGML_NS, DSP_NS, OPC_CONTENT_TYPES_NS, OPC_RELS_NS,
            OoxmlPackage, PIC_NS, REL_TYPE_DIAGRAM_DATA, REL_TYPE_DIAGRAM_DRAWING, REL_TYPE_IMAGE,
            REL_TYPE_OFFICE_DOCUMENT, RELS_NS, WML_NS, WP_NS, write_zip_deterministic,
        };

        use super::{
            FidelityDiagnosticKind, PaintOptions, PredecodedMediaEntry, RasterImageData,
            paint_document_layout_with_diagnostics,
        };
        use crate::DisplayCommand;

        let png_1x1: Vec<u8> = vec![
            0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48,
            0x44, 0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00,
            0x00, 0x1F, 0x15, 0xC4, 0x89, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x44, 0x41, 0x54, 0x78,
            0x9C, 0x63, 0xF8, 0xCF, 0xC0, 0xF0, 0x1F, 0x00, 0x05, 0x00, 0x01, 0xFF, 0x89, 0x99,
            0x3D, 0x1D, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4E, 0x44, 0xAE, 0x42, 0x60, 0x82,
        ];
        let ct = format!(
            r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}">
                <Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/>
                <Default Extension="xml" ContentType="application/xml"/>
                <Default Extension="png" ContentType="image/png"/>
                <Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/>
                <Override PartName="/word/diagrams/data1.xml" ContentType="{CONTENT_TYPE_DIAGRAM_DATA}"/>
                <Override PartName="/word/diagrams/drawing1.xml" ContentType="{CONTENT_TYPE_DIAGRAM_DRAWING}"/>
            </Types>"#
        );
        let root_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
        );
        let doc_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rIdDm" Type="{REL_TYPE_DIAGRAM_DATA}" Target="diagrams/data1.xml"/></Relationships>"#
        );
        let data_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rIdDrw" Type="{REL_TYPE_DIAGRAM_DRAWING}" Target="drawing1.xml"/></Relationships>"#
        );
        // Deliberately use rId1 on drawing1.xml.rels (absent from word/_rels/document.xml.rels).
        let drw_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_IMAGE}" Target="../media/node_badge.png"/></Relationships>"#
        );
        let doc_xml = format!(
            r#"<w:document xmlns:w="{WML_NS}" xmlns:r="{RELS_NS}" xmlns:wp="{WP_NS}" xmlns:a="{DRAWINGML_NS}" xmlns:dgm="{DGM_NS}">
                <w:body>
                    <w:p><w:r><w:drawing><wp:inline distT="0" distB="0" distL="0" distR="0">
                        <wp:extent cx="2743200" cy="1371600"/>
                        <wp:docPr id="1" name="SmartArtImg"/>
                        <a:graphic><a:graphicData uri="{DGM_NS}"><dgm:relIds r:dm="rIdDm"/></a:graphicData></a:graphic>
                    </wp:inline></w:drawing></w:r></w:p>
                    <w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
                </w:body>
            </w:document>"#
        );
        let data_xml = format!(
            r#"<dgm:dataModel xmlns:dgm="{DGM_NS}" xmlns:a="{DRAWINGML_NS}" xmlns:dsp="{DSP_NS}">
                <dgm:ptLst>
                    <dgm:pt modelId="{{0}}" type="doc"><dgm:prSet loCatId="list"/></dgm:pt>
                    <dgm:pt modelId="{{1}}" type="node"><dgm:t><a:bodyPr/><a:p><a:r><a:t>Photo Card</a:t></a:r></a:p></dgm:t></dgm:pt>
                </dgm:ptLst>
                <dgm:cxnLst><dgm:cxn modelId="{{2}}" type="parOf" srcId="{{0}}" destId="{{1}}" srcOrd="0"/></dgm:cxnLst>
                <dgm:extLst><dgm:ext uri="{DSP_NS}"><dsp:dataModelExt relId="rIdDrw"/></dgm:ext></dgm:extLst>
            </dgm:dataModel>"#
        );
        let drawing_xml = format!(
            r#"<dsp:drawing xmlns:dsp="{DSP_NS}" xmlns:a="{DRAWINGML_NS}" xmlns:r="{RELS_NS}" xmlns:pic="{PIC_NS}">
                <dsp:spTree>
                    <dsp:nvGrpSpPr><dsp:cNvPr id="0" name=""/><dsp:cNvGrpSpPr/></dsp:nvGrpSpPr>
                    <dsp:grpSpPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="2743200" cy="1371600"/><a:chOff x="0" y="0"/><a:chExt cx="2743200" cy="1371600"/></a:xfrm></dsp:grpSpPr>
                    <dsp:sp>
                        <dsp:nvSpPr><dsp:cNvPr id="1" name="Card"/><dsp:cNvSpPr/></dsp:nvSpPr>
                        <dsp:spPr><a:xfrm><a:off x="914400" y="114300"/><a:ext cx="1600200" cy="1143000"/></a:xfrm><a:prstGeom prst="roundRect"><a:avLst/></a:prstGeom><a:solidFill><a:srgbClr val="2563EB"/></a:solidFill></dsp:spPr>
                        <dsp:txBody><a:bodyPr anchor="ctr"/><a:lstStyle/><a:p><a:r><a:rPr sz="1100"><a:solidFill><a:srgbClr val="FFFFFF"/></a:solidFill></a:rPr><a:t>Photo Card</a:t></a:r></a:p></dsp:txBody>
                    </dsp:sp>
                    <pic:pic>
                        <pic:nvPicPr><pic:cNvPr id="2" name="Badge"/><pic:cNvPicPr/></pic:nvPicPr>
                        <pic:blipFill><a:blip r:embed="rId1"/></pic:blipFill>
                        <pic:spPr><a:xfrm><a:off x="114300" y="228600"/><a:ext cx="685800" cy="685800"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom></pic:spPr>
                    </pic:pic>
                </dsp:spTree>
            </dsp:drawing>"#
        );
        let zip_bytes = write_zip_deterministic(&[
            ("[Content_Types].xml".to_owned(), ct.as_bytes()),
            ("_rels/.rels".to_owned(), root_rels.as_bytes()),
            ("word/_rels/document.xml.rels".to_owned(), doc_rels.as_bytes()),
            ("word/diagrams/_rels/data1.xml.rels".to_owned(), data_rels.as_bytes()),
            ("word/diagrams/_rels/drawing1.xml.rels".to_owned(), drw_rels.as_bytes()),
            ("word/document.xml".to_owned(), doc_xml.as_bytes()),
            ("word/diagrams/data1.xml".to_owned(), data_xml.as_bytes()),
            ("word/diagrams/drawing1.xml".to_owned(), drawing_xml.as_bytes()),
            ("word/media/node_badge.png".to_owned(), &png_1x1),
        ])
        .unwrap();
        let (pkg, _) = OoxmlPackage::from_bytes(&zip_bytes, &ResourceLimits::DEFAULT).unwrap();
        let fonts = FontRegistry::new(DiscoveryMode::BundledOnly);
        let measurer = BorrowedTextMeasurer::new(&fonts);
        let layout =
            layout_document_full(&pkg, &measurer, None, &LayoutOptions::default()).unwrap();

        let (pages, _sem, diags) =
            paint_document_layout_with_diagnostics(&layout, &pkg, &fonts, &PaintOptions::default())
                .unwrap();
        assert!(
            !diags
                .entries()
                .iter()
                .any(|d| d.kind == FidelityDiagnosticKind::MissingMediaRelationship),
            "unexpected MissingMediaRelationship: {:?}",
            diags.entries()
        );
        let draw_imgs = pages[0]
            .commands
            .iter()
            .filter(|c| matches!(c, DisplayCommand::DrawImage { .. }))
            .count();
        assert_eq!(draw_imgs, 1, "expected 1 DrawImage from drawing1.xml.rels");

        // Also confirm strict_predecoded_media mode finds the predecoded image via drawing1.xml.rels.
        let mut predecoded = BTreeMap::new();
        predecoded.insert(
            PartId::new("word/media/node_badge.png").unwrap(),
            PredecodedMediaEntry::Raster {
                raster: Arc::new(RasterImageData {
                    id: 1,
                    width_px: 1,
                    height_px: 1,
                    rgba8: Arc::from(vec![255, 0, 0, 255]),
                }),
                dpi: None,
            },
        );
        let strict_opts = PaintOptions {
            predecoded_media: Some(Arc::new(predecoded)),
            strict_predecoded_media: true,
            ..PaintOptions::default()
        };
        let (strict_pages, _strict_sem, strict_diags) =
            paint_document_layout_with_diagnostics(&layout, &pkg, &fonts, &strict_opts).unwrap();
        assert!(strict_diags.entries().is_empty());
        assert_eq!(
            strict_pages[0]
                .commands
                .iter()
                .filter(|c| matches!(c, DisplayCommand::DrawImage { .. }))
                .count(),
            1
        );
    }

    #[test]
    fn paint_options_redaction_rects_emit_topmost_opaque_rectangles_without_affecting_defaults() {
        use std::sync::Arc;

        use rocx_contracts::{RedactionStyle, ResourceLimits};
        use rocx_fonts::{DiscoveryMode, FontRegistry, ShapedTextMeasurer};
        use rocx_layout::{LayoutOptions, layout_document_full};
        use rocx_store::{
            CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_RELS, CONTENT_TYPE_SETTINGS,
            CONTENT_TYPE_STYLES, OPC_CONTENT_TYPES_NS, OPC_RELS_NS, OoxmlPackage,
            REL_TYPE_OFFICE_DOCUMENT, REL_TYPE_SETTINGS, REL_TYPE_STYLES, WML_NS,
            write_zip_deterministic,
        };

        use crate::{
            DisplayCommand, PaintOptions, Rgba8, paint_document_layout,
            paint_document_layout_with_semantics,
        };

        let defaults = PaintOptions::default();
        assert!(defaults.redaction_rects.is_empty());
        assert!(!defaults.redaction_preview_mode);

        let doc_xml = format!(
            r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p><w:r><w:t>Confidential page one line</w:t></w:r></w:p>
                <w:p><w:r><w:br w:type="page"/></w:r></w:p>
                <w:p><w:r><w:t>Page two body</w:t></w:r></w:p>
                <w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
            </w:body></w:document>"#
        );
        let styles_xml = format!(r#"<w:styles xmlns:w="{WML_NS}"/>"#);
        let settings_xml = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
        let ct = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/></Types>"#
        );
        let root_rels = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
        );
        let doc_rels = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="r1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="r2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/></Relationships>"#
        );
        let zip = write_zip_deterministic(&[
            ("[Content_Types].xml".to_owned(), ct.as_bytes()),
            ("_rels/.rels".to_owned(), root_rels.as_bytes()),
            (
                "word/_rels/document.xml.rels".to_owned(),
                doc_rels.as_bytes(),
            ),
            ("word/document.xml".to_owned(), doc_xml.as_bytes()),
            ("word/styles.xml".to_owned(), styles_xml.as_bytes()),
            ("word/settings.xml".to_owned(), settings_xml.as_bytes()),
        ])
        .expect("zip");
        let pkg = OoxmlPackage::from_bytes(&zip, &ResourceLimits::DEFAULT)
            .expect("pkg")
            .0;
        let fonts = Arc::new(FontRegistry::new(DiscoveryMode::BundledOnly));
        let measurer = ShapedTextMeasurer::new(Arc::clone(&fonts));
        let layout =
            layout_document_full(&pkg, &measurer, None, &LayoutOptions::default()).expect("layout");
        assert_eq!(layout.pages.len(), 2);

        let baseline =
            paint_document_layout(&layout, &pkg, &fonts, &defaults).expect("baseline paint");
        let preview_empty = PaintOptions {
            redaction_preview_mode: true,
            ..PaintOptions::default()
        };
        let empty_preview_pages =
            paint_document_layout(&layout, &pkg, &fonts, &preview_empty).expect("empty preview");
        assert_eq!(
            baseline[0].content_hash(),
            empty_preview_pages[0].content_hash()
        );
        assert_eq!(
            baseline[1].content_hash(),
            empty_preview_pages[1].content_hash()
        );

        let black_rect = kurbo::Rect::new(72.0, 72.0, 260.0, 96.0);
        let white_rect = kurbo::Rect::new(72.0, 120.0, 220.0, 144.0);
        let page1_rect = kurbo::Rect::new(80.0, 80.0, 200.0, 100.0);
        let invalid_zero = kurbo::Rect::new(10.0, 10.0, 10.0, 40.0);
        let invalid_nan = kurbo::Rect::new(f64::NAN, 10.0, 50.0, 40.0);

        let opaque_opts = PaintOptions {
            redaction_rects: vec![
                (0, black_rect, RedactionStyle::Black),
                (0, white_rect, RedactionStyle::White),
                (1, page1_rect, RedactionStyle::Black),
                (0, invalid_zero, RedactionStyle::Black),
                (0, invalid_nan, RedactionStyle::Black),
                (99, black_rect, RedactionStyle::Black),
            ],
            redaction_preview_mode: false,
            ..PaintOptions::default()
        };
        let (opaque_pages, opaque_sem) =
            paint_document_layout_with_semantics(&layout, &pkg, &fonts, &opaque_opts)
                .expect("opaque redaction paint");

        let p0_base_len = baseline[0].commands.len();
        assert_eq!(
            &opaque_pages[0].commands[..p0_base_len],
            &baseline[0].commands[..],
            "existing page commands must remain completely unchanged before redaction overlays"
        );
        let p0_tail = &opaque_pages[0].commands[p0_base_len..];
        assert!(
            matches!(
                p0_tail.first(),
                Some(DisplayCommand::FillRect { rect, color })
                    if *rect == black_rect && *color == Rgba8::BLACK
            ),
            "expected opaque black FillRect first in page 0 tail, got {p0_tail:?}"
        );
        assert!(
            p0_tail.iter().any(|c| matches!(
                c,
                DisplayCommand::FillRect { rect, color }
                    if *rect == white_rect && *color == Rgba8::WHITE
            )),
            "expected opaque white FillRect for White style, got {p0_tail:?}"
        );
        assert!(
            p0_tail.iter().any(|c| matches!(
                c,
                DisplayCommand::StrokeRect { rect, color, width_pt }
                    if *rect == white_rect && color.a == u8::MAX && *width_pt > 0.0
            )),
            "expected thin border StrokeRect for White style, got {p0_tail:?}"
        );
        assert_eq!(p0_tail.len(), 3, "unexpected extra commands: {p0_tail:?}");

        let p1_base_len = baseline[1].commands.len();
        assert_eq!(
            &opaque_pages[1].commands[p1_base_len..],
            &[DisplayCommand::FillRect {
                rect: page1_rect,
                color: Rgba8::BLACK,
            }]
        );
        assert!(
            !opaque_sem[0].blocks.is_empty(),
            "semantics should remain populated"
        );

        let preview_opts = PaintOptions {
            redaction_rects: vec![
                (0, black_rect, RedactionStyle::Black),
                (0, white_rect, RedactionStyle::White),
            ],
            redaction_preview_mode: true,
            ..PaintOptions::default()
        };
        let preview_pages =
            paint_document_layout(&layout, &pkg, &fonts, &preview_opts).expect("preview paint");
        let preview_tail = &preview_pages[0].commands[p0_base_len..];
        let translucent_fills = preview_tail
            .iter()
            .filter(|c| match c {
                DisplayCommand::FillRect { color, .. } => color.a > 0 && color.a < u8::MAX,
                _ => false,
            })
            .count();
        assert_eq!(
            translucent_fills, 2,
            "expected translucent FillRect overlays in preview mode, got {preview_tail:?}"
        );
        assert!(
            preview_tail
                .iter()
                .any(|c| matches!(c, DisplayCommand::StrokePath { color, .. } if color.a > 0)),
            "expected hatched StrokePath in preview mode, got {preview_tail:?}"
        );
        assert!(
            preview_tail
                .iter()
                .any(|c| matches!(c, DisplayCommand::StrokeRect { color, .. } if color.a > 0)),
            "expected border StrokeRect in preview mode, got {preview_tail:?}"
        );
    }

    #[test]
    fn redaction_overlays_cover_headers_images_and_bound_hatch_paths() {
        use std::sync::Arc;

        use rocx_contracts::{RedactionStyle, ResourceLimits};
        use rocx_fonts::{DiscoveryMode, FontRegistry, ShapedTextMeasurer};
        use rocx_layout::{LayoutOptions, layout_document_full};
        use rocx_store::{
            CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_RELS, CONTENT_TYPE_SETTINGS,
            CONTENT_TYPE_STYLES, DRAWINGML_NS, OPC_CONTENT_TYPES_NS, OPC_RELS_NS, OoxmlPackage,
            PIC_NS, REL_TYPE_HEADER, REL_TYPE_IMAGE, REL_TYPE_OFFICE_DOCUMENT, REL_TYPE_SETTINGS,
            REL_TYPE_STYLES, RELS_NS, WML_NS, WP_NS, write_zip_deterministic,
        };

        use super::{MAX_REDACTION_HATCH_LINES, build_redaction_hatch_path};
        use crate::{
            DisplayCommand, PaintOptions, PdfBlockRole, paint_document_layout_with_semantics,
        };

        let mut png_buf = Vec::new();
        let img = image::RgbaImage::from_pixel(4, 4, image::Rgba([20, 40, 200, 255]));
        img.write_to(
            &mut std::io::Cursor::new(&mut png_buf),
            image::ImageFormat::Png,
        )
        .expect("png");

        let header_xml = format!(
            r#"<w:hdr xmlns:w="{WML_NS}"><w:p><w:r><w:t>Header Secret</w:t></w:r></w:p></w:hdr>"#
        );
        let doc_xml = format!(
            r#"<w:document xmlns:w="{WML_NS}" xmlns:r="{RELS_NS}" xmlns:wp="{WP_NS}" xmlns:a="{DRAWINGML_NS}" xmlns:pic="{PIC_NS}"><w:body>
                <w:p><w:r><w:t>Body text</w:t></w:r></w:p>
                <w:p><w:r><w:drawing><wp:inline distT="0" distB="0" distL="0" distR="0"><wp:extent cx="914400" cy="914400"/><wp:docPr id="1" name="Img"/><a:graphic><a:graphicData uri="{PIC_NS}"><pic:pic><pic:nvPicPr><pic:cNvPr id="1" name="Img"/><pic:cNvPicPr/></pic:nvPicPr><pic:blipFill><a:blip r:embed="rImg"/><a:stretch><a:fillRect/></a:stretch></pic:blipFill><pic:spPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="914400" cy="914400"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom></pic:spPr></pic:pic></a:graphicData></a:graphic></wp:inline></w:drawing></w:r></w:p>
                <w:sectPr><w:headerReference w:type="default" r:id="rHdr"/><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
            </w:body></w:document>"#
        );
        let styles_xml = format!(r#"<w:styles xmlns:w="{WML_NS}"/>"#);
        let settings_xml = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
        let ct = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Default Extension="png" ContentType="image/png"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/><Override PartName="/word/header1.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.header+xml"/></Types>"#
        );
        let root_rels = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
        );
        let doc_rels = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="r1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="r2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/><Relationship Id="rHdr" Type="{REL_TYPE_HEADER}" Target="header1.xml"/><Relationship Id="rImg" Type="{REL_TYPE_IMAGE}" Target="media/img1.png"/></Relationships>"#
        );
        let zip = write_zip_deterministic(&[
            ("[Content_Types].xml".to_owned(), ct.as_bytes()),
            ("_rels/.rels".to_owned(), root_rels.as_bytes()),
            (
                "word/_rels/document.xml.rels".to_owned(),
                doc_rels.as_bytes(),
            ),
            ("word/document.xml".to_owned(), doc_xml.as_bytes()),
            ("word/header1.xml".to_owned(), header_xml.as_bytes()),
            ("word/styles.xml".to_owned(), styles_xml.as_bytes()),
            ("word/settings.xml".to_owned(), settings_xml.as_bytes()),
            ("word/media/img1.png".to_owned(), &png_buf),
        ])
        .expect("zip");
        let pkg = OoxmlPackage::from_bytes(&zip, &ResourceLimits::DEFAULT)
            .expect("pkg")
            .0;
        let fonts = Arc::new(FontRegistry::new(DiscoveryMode::BundledOnly));
        let measurer = ShapedTextMeasurer::new(Arc::clone(&fonts));
        let layout =
            layout_document_full(&pkg, &measurer, None, &LayoutOptions::default()).expect("layout");

        let cover_rect = kurbo::Rect::new(0.0, 0.0, 612.0, 792.0);
        let opts = PaintOptions {
            redaction_rects: vec![(0, cover_rect, RedactionStyle::Black)],
            ..PaintOptions::default()
        };
        let (pages, sem) =
            paint_document_layout_with_semantics(&layout, &pkg, &fonts, &opts).expect("paint");
        let cmds = &pages[0].commands;
        let last_idx = cmds.len() - 1;
        assert!(matches!(
            cmds[last_idx],
            DisplayCommand::FillRect { rect, .. } if rect == cover_rect
        ));
        let last_glyph_or_image = cmds[..last_idx]
            .iter()
            .rposition(|c| {
                matches!(
                    c,
                    DisplayCommand::DrawGlyphRun { .. }
                        | DisplayCommand::DrawGlyphRunStyled { .. }
                        | DisplayCommand::DrawImage { .. }
                )
            })
            .expect("expected glyph and image commands before redaction");
        assert!(last_glyph_or_image < last_idx);
        assert!(
            cmds[..last_idx]
                .iter()
                .any(|c| matches!(c, DisplayCommand::DrawImage { .. })),
            "expected DrawImage before redaction"
        );
        assert!(
            sem[0]
                .blocks
                .iter()
                .any(|b| b.role == PdfBlockRole::Artifact && b.end_cmd == cmds.len()),
            "redaction command must be bracketed inside Artifact semantic node"
        );

        let huge_hatch =
            build_redaction_hatch_path(kurbo::Rect::new(0.0, 0.0, 100_000.0, 100_000.0));
        let move_count = huge_hatch
            .elements()
            .iter()
            .filter(|el| matches!(el, kurbo::PathEl::MoveTo(_)))
            .count();
        assert!(
            move_count > 0 && move_count <= MAX_REDACTION_HATCH_LINES,
            "hatch line count {move_count} must stay bounded by {MAX_REDACTION_HATCH_LINES}"
        );
    }

    #[test]
    fn strict_predecoded_media_paints_pretranslated_svg_without_raw_parsing() {
        use std::collections::BTreeMap;

        use rocx_contracts::{PartId, ShapeStrokeDash};
        use rocx_fonts::{DiscoveryMode, FontRegistry};
        use rocx_layout::{CropRectFraction, DrawingBox};

        use super::{PaintCtx, paint_embedded_drawing_media};
        use crate::{
            DisplayCommand, PageDisplayList, PaintOptions, PredecodedMediaCache,
            PredecodedMediaEntry, Rgba8, translate_svg_intrinsic,
        };

        let svg = br##"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="50"><rect x="0" y="0" width="100" height="50" fill="#224466"/></svg>"##;
        let (w_px, h_px, cmds) = translate_svg_intrinsic(svg).expect("intrinsic svg");
        assert!((w_px - 100.0).abs() < 1e-6);
        assert!((h_px - 50.0).abs() < 1e-6);
        assert!(!cmds.is_empty());

        let media_part = PartId::new("word/media/vector1.svg").unwrap();
        let main_part = PartId::new("word/document.xml").unwrap();
        let mut pkg = rocx_store::OoxmlPackage::new_blank();
        // Put intentionally invalid bytes in raw_parts to prove strict mode never invokes usvg on them.
        rocx_store::ensure_raw_part(
            &mut pkg,
            media_part.clone(),
            "image/svg+xml",
            b"corrupt".to_vec(),
        )
        .unwrap();
        let rid = rocx_store::add_relationship(
            &mut pkg,
            Some(&main_part),
            rocx_store::REL_TYPE_IMAGE,
            "media/vector1.svg",
            rocx_store::TargetMode::Internal,
        )
        .unwrap();

        let mut cache = PredecodedMediaCache::new();
        cache.insert(
            media_part,
            PredecodedMediaEntry::Svg {
                width_px: w_px,
                height_px: h_px,
                commands: Arc::from(cmds),
            },
        );
        let opts = PaintOptions {
            predecoded_media: Some(Arc::new(cache)),
            strict_predecoded_media: true,
            ..PaintOptions::default()
        };
        let fonts = FontRegistry::new(DiscoveryMode::BundledOnly);
        let mut ctx = PaintCtx {
            pkg: &pkg,
            fonts: &fonts,
            options: &opts,
            view_mode: rocx_contracts::DocumentViewMode::PrintLayout,
            page_background: None,
            media_cache: BTreeMap::new(),
            filtered_raster_cache: BTreeMap::new(),
            semantics: None,
            diagnostics: None,
            style_spotlight_indices: BTreeMap::new(),
            language_tag: super::LanguageTagPaintState::default(),
            line_number_color: Rgba8::BLACK,
            active_text_warp: None,
        };
        let drawing = DrawingBox {
            node_id: rocx_contracts::NodeId(1),
            part_id: main_part,
            embed_rel_id: Some(Arc::from(rid.as_str())),
            rect: kurbo::Rect::new(10.0, 20.0, 210.0, 120.0),
            rotation_deg: 0.0,
            flip_h: false,
            flip_v: false,
            opacity: 1.0,
            crop: CropRectFraction::default(),
            vector_path: None,
            fill_color: None,
            stroke_color: None,
            stroke_width_pt: 0.0,
            textbox_blocks: Arc::from([]),
            image_effects: None,
            stroke_dash: ShapeStrokeDash::Solid,
            linked_txbx_id: None,
            linked_txbx_seq: None,
            has_overflow: false,
            diagram_shapes: Arc::from([]),
            attachment_card: None,
            shape_fill: None,
            text_warp: None,
            style_extras: None,
        };
        let mut list = PageDisplayList::new(0, 612.0, 792.0).unwrap();
        paint_embedded_drawing_media(&mut ctx, &drawing, &rid, &mut list)
            .expect("pretranslated svg paints");
        assert!(
            list.commands
                .iter()
                .any(|c| matches!(c, DisplayCommand::FillPath { .. })),
            "expected vector fill command from pretranslated svg"
        );

        let strict_empty = PaintOptions {
            predecoded_media: None,
            strict_predecoded_media: true,
            ..PaintOptions::default()
        };
        let mut strict_ctx = PaintCtx {
            pkg: &pkg,
            fonts: &fonts,
            options: &strict_empty,
            view_mode: rocx_contracts::DocumentViewMode::PrintLayout,
            page_background: None,
            media_cache: BTreeMap::new(),
            filtered_raster_cache: BTreeMap::new(),
            semantics: None,
            diagnostics: None,
            style_spotlight_indices: BTreeMap::new(),
            language_tag: super::LanguageTagPaintState::default(),
            line_number_color: Rgba8::BLACK,
            active_text_warp: None,
        };
        let mut empty_list = PageDisplayList::new(0, 612.0, 792.0).unwrap();
        paint_embedded_drawing_media(&mut strict_ctx, &drawing, &rid, &mut empty_list)
            .expect("strict mode skips unverified raw part safely");
        assert!(empty_list.commands.is_empty());
    }

    #[test]
    fn paint_single_page_layout_matches_full_paint_and_checks_bounds() {
        let pkg = rocx_store::OoxmlPackage::new_blank();
        let fonts = rocx_fonts::FontRegistry::new(rocx_fonts::DiscoveryMode::BundledOnly);
        let measurer = rocx_fonts::ShapedTextMeasurer::new(std::sync::Arc::new(
            rocx_fonts::FontRegistry::new(rocx_fonts::DiscoveryMode::BundledOnly),
        ));
        let layout = rocx_layout::layout_document_full(
            &pkg,
            &measurer,
            None,
            &rocx_layout::LayoutOptions::default(),
        )
        .expect("layout");
        let opts = crate::PaintOptions::default();
        let full = super::paint_document_layout(&layout, &pkg, &fonts, &opts).expect("full paint");
        let single =
            super::paint_single_page_layout(&layout, 0, &pkg, &fonts, &opts).expect("single paint");
        assert_eq!(single.content_hash(), full[0].content_hash());
        assert_eq!(single, full[0]);
        assert!(super::paint_single_page_layout(&layout, 99, &pkg, &fonts, &opts).is_err());
    }

    #[test]
    fn paint_document_layout_with_diagnostics_captures_border_and_media_fallbacks() {
        use rocx_contracts::ResourceLimits;
        use rocx_store::{
            CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_RELS, CONTENT_TYPE_SETTINGS,
            CONTENT_TYPE_STYLES, DRAWINGML_NS, OPC_CONTENT_TYPES_NS, OPC_RELS_NS, OoxmlPackage,
            PIC_NS, REL_TYPE_OFFICE_DOCUMENT, REL_TYPE_SETTINGS, REL_TYPE_STYLES, RELS_NS, WML_NS,
            WP_NS, write_zip_deterministic,
        };

        let doc_xml = format!(
            r#"<w:document xmlns:w="{WML_NS}" xmlns:r="{RELS_NS}" xmlns:wp="{WP_NS}" xmlns:a="{DRAWINGML_NS}" xmlns:pic="{PIC_NS}"><w:body>
                <w:p><w:r><w:drawing><wp:inline distT="0" distB="0" distL="0" distR="0"><wp:extent cx="914400" cy="914400"/><wp:docPr id="1" name="Missing"/><a:graphic><a:graphicData uri="{PIC_NS}"><pic:pic><pic:nvPicPr><pic:cNvPr id="1" name="Missing"/><pic:cNvPicPr/></pic:nvPicPr><pic:blipFill><a:blip r:embed="rMissing"/><a:stretch><a:fillRect/></a:stretch></pic:blipFill><pic:spPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="914400" cy="914400"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom></pic:spPr></pic:pic></a:graphicData></a:graphic></wp:inline></w:drawing></w:r></w:p>
                <w:sectPr><w:pgBorders><w:top w:val="customArtClipBorder" w:sz="12" w:space="4" w:color="000000"/></w:pgBorders><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
            </w:body></w:document>"#
        );
        let styles_xml = format!(r#"<w:styles xmlns:w="{WML_NS}"/>"#);
        let settings_xml = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
        let ct = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/></Types>"#
        );
        let root_rels = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
        );
        let doc_rels = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="r1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="r2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/></Relationships>"#
        );
        let zip = write_zip_deterministic(&[
            ("[Content_Types].xml".to_owned(), ct.as_bytes()),
            ("_rels/.rels".to_owned(), root_rels.as_bytes()),
            ("word/_rels/document.xml.rels".to_owned(), doc_rels.as_bytes()),
            ("word/document.xml".to_owned(), doc_xml.as_bytes()),
            ("word/styles.xml".to_owned(), styles_xml.as_bytes()),
            ("word/settings.xml".to_owned(), settings_xml.as_bytes()),
        ])
        .expect("zip");
        let pkg = OoxmlPackage::from_bytes(&zip, &ResourceLimits::DEFAULT)
            .expect("pkg")
            .0;
        let fonts = rocx_fonts::FontRegistry::new(rocx_fonts::DiscoveryMode::BundledOnly);
        let measurer = rocx_fonts::ShapedTextMeasurer::new(std::sync::Arc::new(
            rocx_fonts::FontRegistry::new(rocx_fonts::DiscoveryMode::BundledOnly),
        ));
        let layout = rocx_layout::layout_document_full(
            &pkg,
            &measurer,
            None,
            &rocx_layout::LayoutOptions::default(),
        )
        .expect("layout");
        let opts = crate::PaintOptions::default();
        let (_pages, _sem, diag) =
            super::paint_document_layout_with_diagnostics(&layout, &pkg, &fonts, &opts)
                .expect("paint with diagnostics");
        let entries = diag.entries();
        assert!(entries.iter().any(|e| {
            e.kind == rocx_contracts::FidelityDiagnosticKind::UnsupportedBorderStyle
                && e.code == "border_fallback_solid"
        }));
        assert!(entries.iter().any(|e| {
            e.kind == rocx_contracts::FidelityDiagnosticKind::MissingMediaRelationship
                && e.code == "unresolved_rel_id"
        }));
    }

    #[test]
    fn language_tags_paint_distinct_backgrounds_and_border_pills() {
        use rocx_contracts::{DocumentViewMode, ResourceLimits};
        use rocx_fonts::{DiscoveryMode, FontRegistry, ShapedTextMeasurer};
        use rocx_layout::{LayoutOptions, layout_document_full};
        use rocx_store::{
            CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_RELS, CONTENT_TYPE_SETTINGS,
            CONTENT_TYPE_STYLES, OPC_CONTENT_TYPES_NS, OPC_RELS_NS, OoxmlPackage,
            REL_TYPE_OFFICE_DOCUMENT, REL_TYPE_SETTINGS, REL_TYPE_STYLES, WML_NS,
            write_zip_deterministic,
        };

        use crate::{DisplayCommand, PaintOptions, VisualAidPaintConfig, paint_document_layout};

        assert!(!VisualAidPaintConfig::default().show_language_tags);

        let doc_xml = format!(
            r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p><w:r><w:t>Main English text. </w:t></w:r><w:r><w:rPr><w:lang w:val="pt-BR"/></w:rPr><w:t>Texto em Portugues</w:t></w:r></w:p>
                <w:p><w:r><w:rPr><w:lang w:val="de-DE"/></w:rPr><w:t>Deutscher Text</w:t></w:r></w:p>
            </w:body></w:document>"#
        );
        let styles_xml = format!(
            r#"<w:styles xmlns:w="{WML_NS}">
                <w:docDefaults><w:rPrDefault><w:rPr><w:lang w:val="en-US"/></w:rPr></w:rPrDefault></w:docDefaults>
                <w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style>
            </w:styles>"#
        );
        let settings_xml = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
        let ct = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/></Types>"#
        );
        let root_rels = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
        );
        let doc_rels = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="r1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="r2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/></Relationships>"#
        );
        let zip = write_zip_deterministic(&[
            ("[Content_Types].xml".to_owned(), ct.as_bytes()),
            ("_rels/.rels".to_owned(), root_rels.as_bytes()),
            ("word/_rels/document.xml.rels".to_owned(), doc_rels.as_bytes()),
            ("word/document.xml".to_owned(), doc_xml.as_bytes()),
            ("word/styles.xml".to_owned(), styles_xml.as_bytes()),
            ("word/settings.xml".to_owned(), settings_xml.as_bytes()),
        ])
        .expect("zip");
        let pkg = OoxmlPackage::from_bytes(&zip, &ResourceLimits::DEFAULT)
            .expect("pkg")
            .0;
        let fonts = FontRegistry::new(DiscoveryMode::BundledOnly);
        let measurer =
            ShapedTextMeasurer::new(std::sync::Arc::new(FontRegistry::new(DiscoveryMode::BundledOnly)));
        let layout = layout_document_full(&pkg, &measurer, None, &LayoutOptions::default())
            .expect("layout");

        let base_pages =
            paint_document_layout(&layout, &pkg, &fonts, &PaintOptions::default()).expect("base");

        let lang_opts = PaintOptions {
            visual_aids: VisualAidPaintConfig {
                show_language_tags: true,
                ..VisualAidPaintConfig::default()
            },
            ..PaintOptions::default()
        };
        let lang_pages = paint_document_layout(&layout, &pkg, &fonts, &lang_opts).expect("lang");
        assert!(lang_pages[0].commands.len() > base_pages[0].commands.len());

        let stroke_rects: Vec<_> = lang_pages[0]
            .commands
            .iter()
            .filter_map(|c| match c {
                DisplayCommand::StrokeRect { rect, color, .. } => Some((*rect, *color)),
                _ => None,
            })
            .collect();
        assert_eq!(stroke_rects.len(), 2, "expected 2 language pill borders (BR and DE)");
        assert_ne!(stroke_rects[0].1, stroke_rects[1].1, "each language gets a distinct color");
        assert!(stroke_rects[0].0.x0 < layout.pages[0].content_rect.x0);

        // With Style Spotlight also enabled, Language Tag pills shift to the right text border.
        let both_opts = PaintOptions {
            visual_aids: VisualAidPaintConfig {
                show_style_spotlight: true,
                show_language_tags: true,
                ..VisualAidPaintConfig::default()
            },
            ..PaintOptions::default()
        };
        let both_pages = paint_document_layout(&layout, &pkg, &fonts, &both_opts).expect("both");
        let right_lang_pills: Vec<_> = both_pages[0]
            .commands
            .iter()
            .filter_map(|c| match c {
                DisplayCommand::StrokeRect { rect, .. }
                    if rect.x0 > layout.pages[0].content_rect.x1 =>
                {
                    Some(*rect)
                }
                _ => None,
            })
            .collect();
        assert_eq!(right_lang_pills.len(), 2);

        // Outline mode suppresses Language Tags.
        let mut outline_layout = layout;
        outline_layout.view_mode = DocumentViewMode::Outline;
        let outline_pages =
            paint_document_layout(&outline_layout, &pkg, &fonts, &lang_opts).expect("outline");
        assert!(
            !outline_pages[0]
                .commands
                .iter()
                .any(|c| matches!(c, DisplayCommand::StrokeRect { .. }))
        );
    }

    #[test]
    fn diagonal_table_cell_borders_and_table_caption_semantics_paint_cleanly() {
        use rocx_contracts::ResourceLimits;
        use rocx_fonts::{DiscoveryMode, FontRegistry, ShapedTextMeasurer};
        use rocx_layout::{LayoutOptions, layout_document_full};
        use rocx_store::{
            CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_RELS, CONTENT_TYPE_SETTINGS,
            CONTENT_TYPE_STYLES, OPC_CONTENT_TYPES_NS, OPC_RELS_NS, OoxmlPackage,
            REL_TYPE_OFFICE_DOCUMENT, REL_TYPE_SETTINGS, REL_TYPE_STYLES, WML_NS,
            write_zip_deterministic,
        };

        use crate::{
            DisplayCommand, PaintOptions, PdfBlockRole, StrokeDash, VisualAidPaintConfig,
            paint_document_layout, paint_document_layout_with_semantics,
        };

        let doc_xml = format!(
            r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:tbl>
                    <w:tblPr>
                        <w:tblW w:w="6000" w:type="dxa"/>
                        <w:tblLayout w:type="fixed"/>
                        <w:tblCaption w:val="Matrix Title"/>
                        <w:tblDescription w:val="Diagonal cross-check table"/>
                    </w:tblPr>
                    <w:tblGrid><w:gridCol w:w="3000"/><w:gridCol w:w="3000"/></w:tblGrid>
                    <w:tr>
                        <w:trPr><w:trHeight w:val="720" w:hRule="exact"/></w:trPr>
                        <w:tc>
                            <w:tcPr>
                                <w:tcBorders>
                                    <w:tl2br w:val="single" w:sz="8" w:color="CC0000"/>
                                    <w:tr2bl w:val="double" w:sz="12" w:color="00CC00"/>
                                </w:tcBorders>
                            </w:tcPr>
                            <w:p><w:r><w:t>Cell0</w:t></w:r></w:p>
                        </w:tc>
                        <w:tc>
                            <w:tcPr>
                                <w:tcBorders>
                                    <w:tl2br w:val="dashed" w:sz="8" w:color="0000CC"/>
                                    <w:tr2bl w:val="dotted" w:sz="6" w:color="555555"/>
                                </w:tcBorders>
                            </w:tcPr>
                            <w:p><w:r><w:t>Cell1</w:t></w:r></w:p>
                        </w:tc>
                    </w:tr>
                </w:tbl>
            </w:body></w:document>"#
        );
        let styles_xml = format!(
            r#"<w:styles xmlns:w="{WML_NS}">
                <w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style>
            </w:styles>"#
        );
        let settings_xml = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
        let ct = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/></Types>"#
        );
        let root_rels = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
        );
        let doc_rels = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="r1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="r2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/></Relationships>"#
        );
        let zip = write_zip_deterministic(&[
            ("[Content_Types].xml".to_owned(), ct.as_bytes()),
            ("_rels/.rels".to_owned(), root_rels.as_bytes()),
            ("word/_rels/document.xml.rels".to_owned(), doc_rels.as_bytes()),
            ("word/document.xml".to_owned(), doc_xml.as_bytes()),
            ("word/styles.xml".to_owned(), styles_xml.as_bytes()),
            ("word/settings.xml".to_owned(), settings_xml.as_bytes()),
        ])
        .expect("zip");
        let pkg = OoxmlPackage::from_bytes(&zip, &ResourceLimits::DEFAULT)
            .expect("pkg")
            .0;
        let fonts = FontRegistry::new(DiscoveryMode::BundledOnly);
        let measurer =
            ShapedTextMeasurer::new(std::sync::Arc::new(FontRegistry::new(DiscoveryMode::BundledOnly)));
        let layout =
            layout_document_full(&pkg, &measurer, None, &LayoutOptions::default()).expect("layout");

        let (lists, sems) =
            paint_document_layout_with_semantics(&layout, &pkg, &fonts, &PaintOptions::default())
                .expect("paint with semantics");
        let cmds = &lists[0].commands;
        let has_single_diag = cmds.iter().any(|c| match c {
            DisplayCommand::StrokePath { path, color, .. }
                if *color == crate::Rgba8::rgb(0xCC, 0x00, 0x00) =>
            {
                matches!(
                    path.elements(),
                    [kurbo::PathEl::MoveTo(p0), kurbo::PathEl::LineTo(p1)]
                        if (p1.x - p0.x) > 100.0 && (p1.y - p0.y) > 20.0
                )
            }
            _ => false,
        });
        assert!(has_single_diag, "expected tl2br single diagonal stroke");

        let has_double_diag = cmds.iter().any(|c| match c {
            DisplayCommand::StrokePathStyled {
                path,
                color,
                dash: StrokeDash::Double,
                ..
            } if *color == crate::Rgba8::rgb(0x00, 0xCC, 0x00) => {
                matches!(
                    path.elements(),
                    [kurbo::PathEl::MoveTo(p0), kurbo::PathEl::LineTo(p1)]
                        if (p0.x - p1.x) > 100.0 && (p1.y - p0.y) > 20.0
                )
            }
            _ => false,
        });
        assert!(has_double_diag, "expected tr2bl double diagonal stroke");

        assert!(cmds.iter().any(|c| matches!(
            c,
            DisplayCommand::StrokePathStyled {
                dash: StrokeDash::Dashed,
                color,
                ..
            } if *color == crate::Rgba8::rgb(0x00, 0x00, 0xCC)
        )));
        assert!(cmds.iter().any(|c| matches!(
            c,
            DisplayCommand::StrokePathStyled {
                dash: StrokeDash::Dotted,
                color,
                ..
            } if *color == crate::Rgba8::rgb(0x55, 0x55, 0x55)
        )));

        // Table semantic node carries formatted caption + description alt_text.
        let tbl_node = sems[0]
            .blocks
            .iter()
            .find(|n| n.role == PdfBlockRole::Table)
            .expect("table semantic node");
        assert_eq!(
            tbl_node.alt_text.as_deref(),
            Some("Matrix Title: Diagonal cross-check table")
        );

        // Diagonal borders alone must NOT suppress outer dotted table boundaries aid.
        let aid_opts = PaintOptions {
            visual_aids: VisualAidPaintConfig {
                show_table_boundaries: true,
                ..VisualAidPaintConfig::default()
            },
            ..PaintOptions::default()
        };
        let aid_pages = paint_document_layout(&layout, &pkg, &fonts, &aid_opts).expect("aid");
        assert!(aid_pages[0].commands.len() > lists[0].commands.len());
    }

    #[test]
    fn paints_custom_note_separator_blocks_and_propagates_paper_tray_id() {
        use crate::{DisplayCommand, PaintOptions, paint_document_layout};
        use rocx_layout::{LayoutOptions, layout_document_full};
        use rocx_store::{
            CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_FOOTNOTES, CONTENT_TYPE_RELS,
            CONTENT_TYPE_SETTINGS, CONTENT_TYPE_STYLES, OPC_CONTENT_TYPES_NS, OPC_RELS_NS,
            OoxmlPackage, REL_TYPE_FOOTNOTES, REL_TYPE_OFFICE_DOCUMENT, REL_TYPE_SETTINGS,
            REL_TYPE_STYLES, WML_NS, write_zip_deterministic,
        };

        let doc = format!(
            r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p><w:r><w:t>Cited text</w:t><w:footnoteReference w:id="1"/></w:r></w:p>
                <w:sectPr><w:paperSrc w:first="7" w:other="2"/><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
            </w:body></w:document>"#
        );
        let footnotes = format!(
            r#"<w:footnotes xmlns:w="{WML_NS}">
                <w:footnote w:type="separator" w:id="-1"><w:p><w:r><w:t>CustomSepBanner</w:t></w:r></w:p></w:footnote>
                <w:footnote w:id="1"><w:p><w:r><w:footnoteRef/><w:t> Footnote body</w:t></w:r></w:p></w:footnote>
            </w:footnotes>"#
        );
        let styles = format!(
            r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:rPr><w:rFonts w:ascii="Calibri"/><w:sz w:val="22"/></w:rPr></w:style></w:styles>"#
        );
        let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
        let ct = format!(
            r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/><Override PartName="/word/footnotes.xml" ContentType="{CONTENT_TYPE_FOOTNOTES}"/></Types>"#
        );
        let root_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
        );
        let doc_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rIdS" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="rIdSet" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/><Relationship Id="rIdFn" Type="{REL_TYPE_FOOTNOTES}" Target="footnotes.xml"/></Relationships>"#
        );
        let bytes = write_zip_deterministic(&[
            ("[Content_Types].xml".to_owned(), ct.as_bytes()),
            ("_rels/.rels".to_owned(), root_rels.as_bytes()),
            ("word/_rels/document.xml.rels".to_owned(), doc_rels.as_bytes()),
            ("word/document.xml".to_owned(), doc.as_bytes()),
            ("word/styles.xml".to_owned(), styles.as_bytes()),
            ("word/settings.xml".to_owned(), settings.as_bytes()),
            ("word/footnotes.xml".to_owned(), footnotes.as_bytes()),
        ])
        .unwrap();
        let (pkg, _) = OoxmlPackage::from_bytes(&bytes, &rocx_contracts::ResourceLimits::DEFAULT).unwrap();
        let fonts = rocx_fonts::FontRegistry::new(rocx_fonts::DiscoveryMode::BundledOnly);
        let measurer = rocx_fonts::ShapedTextMeasurer::new(std::sync::Arc::new(
            rocx_fonts::FontRegistry::new(rocx_fonts::DiscoveryMode::BundledOnly),
        ));
        let layout =
            layout_document_full(&pkg, &measurer, None, &LayoutOptions::default()).expect("layout");
        assert_eq!(layout.pages[0].paper_tray_id, Some(7));
        assert!(!layout.pages[0].note_separator_blocks.is_empty());

        let lists = paint_document_layout(&layout, &pkg, &fonts, &PaintOptions::default())
            .expect("paint");
        assert_eq!(lists[0].paper_tray_id, Some(7));
        let glyph_runs = lists[0]
            .commands
            .iter()
            .filter(|c| matches!(c, DisplayCommand::DrawGlyphRun { .. }))
            .count();
        assert!(glyph_runs >= 3, "body + custom separator + footnote must paint");
    }

    #[test]
    fn vertical_and_rotated_runs_paint_balanced_transforms_decorations_and_links() {
        use crate::{DisplayCommand, PaintOptions, paint_document_layout_with_semantics};
        use rocx_layout::{LayoutOptions, layout_document_full};
        use rocx_store::{
            CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_RELS, CONTENT_TYPE_SETTINGS,
            CONTENT_TYPE_STYLES, OPC_CONTENT_TYPES_NS, OPC_RELS_NS, OoxmlPackage,
            REL_TYPE_HYPERLINK, REL_TYPE_OFFICE_DOCUMENT, REL_TYPE_SETTINGS, REL_TYPE_STYLES,
            WML_NS, write_zip_deterministic,
        };

        let doc = format!(
            r#"<w:document xmlns:w="{WML_NS}" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships">
                <w:body>
                    <w:p>
                        <w:r><w:rPr><w:u w:val="single"/></w:rPr><w:t>縦書日本語</w:t></w:r>
                        <w:hyperlink r:id="rIdLink"><w:r><w:rPr><w:u w:val="single"/></w:rPr><w:t>VertLink</w:t></w:r></w:hyperlink>
                    </w:p>
                    <w:tbl>
                        <w:tblGrid><w:gridCol w:w="720"/><w:gridCol w:w="2160"/></w:tblGrid>
                        <w:tr>
                            <w:tc><w:tcPr><w:textDirection w:val="btLr"/></w:tcPr><w:p><w:r><w:t>Header</w:t></w:r></w:p></w:tc>
                            <w:tc><w:p><w:r><w:t>Value</w:t></w:r></w:p></w:tc>
                        </w:tr>
                    </w:tbl>
                    <w:p><w:pPr><w:textDirection w:val="lrTbV"/></w:pPr><w:r><w:t>日本語</w:t></w:r></w:p>
                    <w:sectPr><w:pgSz w:w="7200" w:h="7200"/><w:pgMar w:top="720" w:right="720" w:bottom="720" w:left="720"/><w:textDirection w:val="tbRl"/></w:sectPr>
                </w:body>
            </w:document>"#
        );
        let styles = format!(
            r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:rPr><w:rFonts w:ascii="Calibri"/><w:sz w:val="22"/></w:rPr></w:style></w:styles>"#
        );
        let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
        let ct = format!(
            r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/></Types>"#
        );
        let root_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
        );
        let doc_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rIdS" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="rIdSet" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/><Relationship Id="rIdLink" Type="{REL_TYPE_HYPERLINK}" Target="https://example.com" TargetMode="External"/></Relationships>"#
        );
        let bytes = write_zip_deterministic(&[
            ("[Content_Types].xml".to_owned(), ct.as_bytes()),
            ("_rels/.rels".to_owned(), root_rels.as_bytes()),
            ("word/_rels/document.xml.rels".to_owned(), doc_rels.as_bytes()),
            ("word/document.xml".to_owned(), doc.as_bytes()),
            ("word/styles.xml".to_owned(), styles.as_bytes()),
            ("word/settings.xml".to_owned(), settings.as_bytes()),
        ])
        .unwrap();
        let (pkg, _) =
            OoxmlPackage::from_bytes(&bytes, &rocx_contracts::ResourceLimits::DEFAULT).unwrap();
        let fonts = rocx_fonts::FontRegistry::new(rocx_fonts::DiscoveryMode::BundledOnly);
        let measurer = rocx_fonts::ShapedTextMeasurer::new(std::sync::Arc::new(
            rocx_fonts::FontRegistry::new(rocx_fonts::DiscoveryMode::BundledOnly),
        ));
        let layout =
            layout_document_full(&pkg, &measurer, None, &LayoutOptions::default()).expect("layout");
        let (lists, sems) =
            paint_document_layout_with_semantics(&layout, &pkg, &fonts, &PaintOptions::default())
                .expect("paint");

        let pushes = lists[0]
            .commands
            .iter()
            .filter(|c| matches!(c, DisplayCommand::PushTransform(_)))
            .count();
        let pops = lists[0]
            .commands
            .iter()
            .filter(|c| matches!(c, DisplayCommand::PopTransform))
            .count();
        assert!(pushes > 0 && pushes == pops, "pushes={pushes} pops={pops}");

        // Underlined upright Japanese run + rotated Latin + btLr cell must all emit stroke/fill underline ops.
        let link = sems[0]
            .links
            .iter()
            .find(|l| l.target.as_ref() == "https://example.com")
            .expect("vertical hyperlink semantic target");
        assert!(
            link.rect.height() > link.rect.width(),
            "vertical rotated link rect must be taller than wide: {:?}",
            link.rect
        );
    }

    #[test]
    fn multi_glyph_lrtbv_records_per_glyph_semantics_and_short_vertical_tab_leader_rotates() {
        use std::collections::BTreeMap;

        use crate::{DisplayCommand, PaintOptions, paint_document_layout_with_semantics};
        use rocx_contracts::{
            DocumentViewMode, MarkupFilter, MarkupViewMode, ParagraphComposerMode,
        };
        use rocx_fonts::{
            FontKey, GlyphSynthesis, VerticalLayoutMode, VerticalRunOrientation,
        };
        use rocx_layout::{
            BlockBox, CompatibilityModeClass, DocumentLayout, GlyphPositionSlot, LineBox,
            PageLayout, ParagraphBox, PositionedRun, PositionedRunKind, RgbColor, SectionColumnBox,
            TabLeaderBox, TabStopLeader, UnderlineStyle, VerticalAlign,
        };
        use rocx_store::{
            CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_RELS, CONTENT_TYPE_SETTINGS,
            CONTENT_TYPE_STYLES, OPC_CONTENT_TYPES_NS, OPC_RELS_NS, OoxmlPackage,
            REL_TYPE_OFFICE_DOCUMENT, REL_TYPE_SETTINGS, REL_TYPE_STYLES, WML_NS,
            write_zip_deterministic,
        };

        // 1. Multi-glyph lrTbV East Asian text ("漢字表示") emits one 1-glyph DrawGlyphRun per glyph
        // and records a matching 1-glyph GlyphRunSemantics for EVERY emitted command.
        let doc = format!(
            r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p><w:pPr><w:textDirection w:val="lrTbV"/></w:pPr><w:r><w:t>漢字表示</w:t></w:r></w:p>
                <w:sectPr><w:pgSz w:w="7200" w:h="7200"/><w:pgMar w:top="720" w:right="720" w:bottom="720" w:left="720"/></w:sectPr>
            </w:body></w:document>"#
        );
        let styles = format!(r#"<w:styles xmlns:w="{WML_NS}"/>"#);
        let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
        let ct = format!(
            r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/></Types>"#
        );
        let root_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
        );
        let doc_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rIdS" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="rIdSet" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/></Relationships>"#
        );
        let bytes = write_zip_deterministic(&[
            ("[Content_Types].xml".to_owned(), ct.as_bytes()),
            ("_rels/.rels".to_owned(), root_rels.as_bytes()),
            ("word/_rels/document.xml.rels".to_owned(), doc_rels.as_bytes()),
            ("word/document.xml".to_owned(), doc.as_bytes()),
            ("word/styles.xml".to_owned(), styles.as_bytes()),
            ("word/settings.xml".to_owned(), settings.as_bytes()),
        ])
        .unwrap();
        let (pkg, _) =
            OoxmlPackage::from_bytes(&bytes, &rocx_contracts::ResourceLimits::DEFAULT).unwrap();
        let fonts = rocx_fonts::FontRegistry::new(rocx_fonts::DiscoveryMode::BundledOnly);
        let part_id = pkg.main_part_id().clone();
        let para_id = pkg.main_part().root.children[0]
            .as_element()
            .unwrap()
            .children[0]
            .as_element()
            .unwrap()
            .id;

        let run = PositionedRun {
            part_id: part_id.clone(),
            paragraph_id: para_id,
            utf16_start: 0,
            utf16_len: 4,
            is_rtl: false,
            kind: PositionedRunKind::Text,
            font_key: FontKey(1),
            font_size_pt: 12.0,
            x_pt: 72.0,
            baseline_y_pt: 82.0,
            baseline_shift_pt: 0.0,
            width_pt: 48.0,
            ascent_pt: 10.0,
            descent_pt: 3.0,
            color: RgbColor::new(0, 0, 0),
            synthesis: GlyphSynthesis::default(),
            underline: UnderlineStyle::None,
            underline_color: None,
            strike: false,
            double_strike: false,
            vertical_align: VerticalAlign::Baseline,
            hyperlink_target: None,
            extras: None,
            revision_decoration: None,
            vertical_orientation: VerticalRunOrientation::RotatedCcw90,
            emphasis_mark: rocx_contracts::EmphasisMark::None,
            legacy_effects: rocx_layout::LegacyTextEffects::default(),
            glyphs: Arc::from([
                GlyphPositionSlot {
                    glyph_id: 1,
                    cluster_utf16: 0,
                    x_pt: 72.0,
                    y_pt: 82.0,
                    advance_pt: 12.0,
                    utf16_len: 1,
                },
                GlyphPositionSlot {
                    glyph_id: 2,
                    cluster_utf16: 1,
                    x_pt: 84.0,
                    y_pt: 82.0,
                    advance_pt: 12.0,
                    utf16_len: 1,
                },
                GlyphPositionSlot {
                    glyph_id: 3,
                    cluster_utf16: 2,
                    x_pt: 96.0,
                    y_pt: 82.0,
                    advance_pt: 12.0,
                    utf16_len: 1,
                },
                GlyphPositionSlot {
                    glyph_id: 4,
                    cluster_utf16: 3,
                    x_pt: 108.0,
                    y_pt: 82.0,
                    advance_pt: 12.0,
                    utf16_len: 1,
                },
            ]),
        };
        let vert_line_short_tab = LineBox {
            line_index: 0,
            rect: kurbo::Rect::new(120.0, 30.0, 134.0, 35.0),
            baseline_y_pt: 127.0,
            ascent_pt: 10.0,
            descent_pt: 4.0,
            is_rtl: false,
            is_last_line_of_paragraph: true,
            ended_by_manual_break: false,
            ended_by_page_break: false,
            ended_with_hyphen: false,
            utf16_start: 0,
            utf16_end: 0,
            runs: Arc::from([]),
            spacers: Arc::from([]),
            shadings: Arc::from([]),
            inline_borders: Arc::from([]),
            tab_leaders: Arc::from([TabLeaderBox {
                rect: kurbo::Rect::new(120.0, 30.0, 134.0, 35.0),
                baseline_y_pt: 127.0,
                leader: TabStopLeader::Dot,
                leader_char: '.',
                offset_pt: 0.5,
                glyph_count: 2,
                glyph_id: 10,
                font_key: FontKey(1),
                font_size_pt: 10.0,
                advance_pt: 2.0,
                color: RgbColor::new(0, 0, 0),
                synthesis: GlyphSynthesis::default(),
            }]),
            list_bullet_image: None,
            formatting_marks: Arc::from([]),
            proof_squiggles: Arc::from([]),
            language_spans: Arc::from([]),
            has_change_bar: false,
            change_bar_author_color: None,
            vertical_mode: VerticalLayoutMode::VerticalUax50Rl,
        };

        let lrtbv_line = LineBox {
            line_index: 0,
            rect: kurbo::Rect::new(72.0, 72.0, 120.0, 86.0),
            baseline_y_pt: 82.0,
            ascent_pt: 10.0,
            descent_pt: 4.0,
            is_rtl: false,
            is_last_line_of_paragraph: true,
            ended_by_manual_break: false,
            ended_by_page_break: false,
            ended_with_hyphen: false,
            utf16_start: 0,
            utf16_end: 4,
            runs: Arc::from([run]),
            spacers: Arc::from([]),
            shadings: Arc::from([]),
            inline_borders: Arc::from([]),
            tab_leaders: Arc::from([]),
            list_bullet_image: None,
            formatting_marks: Arc::from([]),
            proof_squiggles: Arc::from([]),
            language_spans: Arc::from([]),
            has_change_bar: false,
            change_bar_author_color: None,
            vertical_mode: VerticalLayoutMode::HorizontalRotatedCcw,
        };
        let para = ParagraphBox {
            part_id: part_id.clone(),
            paragraph_id: para_id,
            style_id: None,
            rect: kurbo::Rect::new(72.0, 72.0, 200.0, 100.0),
            content_rect: kurbo::Rect::new(72.0, 72.0, 200.0, 100.0),
            utf16_len: 4,
            is_rtl: false,
            empty_line_height_pt: 14.0,
            empty_baseline_y_pt: 10.0,
            empty_caret_x_pt: 72.0,
            lines: Arc::from([lrtbv_line, vert_line_short_tab]),
            borders: Arc::from([]),
            shadings: Arc::from([]),
            proof_spans: Arc::from([]),
            proof_squiggles: Arc::from([]),
            space_before_collapsed_pt: 0.0,
            space_after_collapsed_pt: 0.0,
            contextual_spacing_applied: false,
            keep_next: false,
            keep_lines: false,
            page_break_before: false,
            vertical_mode: VerticalLayoutMode::HorizontalRotatedCcw,
            sdt_controls: Arc::from([]),
        };
        let layout = DocumentLayout {
            pages: Arc::from([Arc::new(PageLayout {
                page_index: 0,
                display_page_number: 1,
                formatted_page_number: Arc::from("1"),
                section_index: 0,
                section_page_index: 0,
                section_page_count: 1,
                width_pt: 400.0,
                height_pt: 400.0,
                content_rect: kurbo::Rect::new(36.0, 36.0, 364.0, 364.0),
                is_blank_filler: false,
                columns: Arc::from([SectionColumnBox {
                    column_index: 0,
                    rect: kurbo::Rect::new(36.0, 36.0, 364.0, 364.0),
                    blocks: Arc::from([BlockBox::Paragraph(Arc::new(para))]),
                }]),
                column_separators: Arc::from([]),
                headers: Arc::from([]),
                footers: Arc::from([]),
                watermarks: Arc::from([]),
                footnotes: Arc::from([]),
                endnotes: Arc::from([]),
                note_separators: Arc::from([]),
                note_separator_blocks: Arc::from([]),
                page_borders: Arc::from([]),
                page_borders_in_front: true,
                paper_tray_id: None,
                forms_protected: false,
                floating_anchors: Arc::from([]),
                comment_highlights: Vec::new(),
                comment_anchors: Vec::new(),
                comment_balloons: Vec::new(),
                author_colors: BTreeMap::new(),
                line_numbers: Arc::from([]),
                text_direction: rocx_fonts::TextDirection::LrTb,
            })]),
            bookmarks: Default::default(),
            section_count: 1,
            style_cache_token: [0; 32],
            compat_mode_class: CompatibilityModeClass::Modern,
            toc_entries: Default::default(),
            caption_entries: Default::default(),
            index_entries: Default::default(),
            cited_tags: Default::default(),
            markup_mode: MarkupViewMode::NoMarkup,
            markup_filter: MarkupFilter::default(),
            view_mode: DocumentViewMode::PrintLayout,
            viewport_width_pt: None,
            paragraph_composer: ParagraphComposerMode::Greedy,
            page_background: None,
            query_index: Default::default(),
            mail_merge_skipped: false,
        };

        let (lists, sems) =
            paint_document_layout_with_semantics(&layout, &pkg, &fonts, &PaintOptions::default())
                .expect("paint");
        // First 4 DrawGlyphRun commands come from `漢字表示` lrTbV; each must have a 1-glyph run_texts entry.
        let glyph_cmd_indices: Vec<usize> = lists[0]
            .commands
            .iter()
            .enumerate()
            .filter_map(|(i, c)| matches!(c, DisplayCommand::DrawGlyphRun { .. }).then_some(i))
            .collect();
        assert_eq!(glyph_cmd_indices.len(), 5);
        for (idx, expected_char) in ["漢", "字", "表", "示"].iter().enumerate() {
            let cmd_i = glyph_cmd_indices[idx];
            let sem = sems[0]
                .run_texts
                .get(&cmd_i)
                .expect("lrTbV per-glyph semantic record");
            assert_eq!(sem.text.as_ref(), *expected_char);
            assert_eq!(
                sem.glyph_byte_ranges.as_ref(),
                std::slice::from_ref(&(0..expected_char.len()))
            );
        }
        // Short vertical tab leader (height 5pt < width 14pt) still pushes rotation transform at x=127.0!
        assert!(lists[0].commands.iter().any(|c| matches!(
            c,
            DisplayCommand::PushTransform(a)
                if (a.as_coeffs()[4] - 127.0).abs() < 1e-6 && a.as_coeffs()[1].abs() > 0.99
        )));
    }

    #[test]
    fn paint_ruby_and_emphasis_marks_horizontal_and_vertical() {
        use crate::{DisplayCommand, PaintOptions, paint_document_layout};
        use rocx_contracts::ResourceLimits;
        use rocx_fonts::{DiscoveryMode, FontRegistry, ShapedTextMeasurer};
        use rocx_layout::{LayoutOptions, layout_document_full};
        use rocx_store::{
            CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_RELS, CONTENT_TYPE_SETTINGS,
            CONTENT_TYPE_STYLES, OPC_CONTENT_TYPES_NS, OPC_RELS_NS, OoxmlPackage,
            REL_TYPE_OFFICE_DOCUMENT, REL_TYPE_SETTINGS, REL_TYPE_STYLES, WML_NS,
            write_zip_deterministic,
        };

        let doc_xml = format!(
            r#"<w:document xmlns:w="{WML_NS}">
              <w:body>
                <w:p>
                  <w:r>
                    <w:ruby>
                      <w:rubyPr><w:rubyAlign w:val="center"/><w:hps w:val="10"/><w:hpsRaise w:val="18"/><w:hpsBaseText w:val="20"/><w:lid w:val="ja-JP"/></w:rubyPr>
                      <w:rt><w:r><w:t>rt</w:t></w:r></w:rt>
                      <w:rubyBase><w:r><w:t>BASE</w:t></w:r></w:rubyBase>
                    </w:ruby>
                  </w:r>
                  <w:r><w:rPr><w:em w:val="dot"/></w:rPr><w:t>AB</w:t></w:r>
                  <w:r><w:rPr><w:em w:val="comma"/></w:rPr><w:t>CD</w:t></w:r>
                  <w:r><w:rPr><w:em w:val="circle"/></w:rPr><w:t>EF</w:t></w:r>
                  <w:r><w:rPr><w:em w:val="underDot"/></w:rPr><w:t>GH</w:t></w:r>
                </w:p>
                <w:p>
                  <w:pPr><w:textDirection w:val="tbRl"/></w:pPr>
                  <w:r><w:rPr><w:em w:val="dot"/></w:rPr><w:t>漢字</w:t></w:r>
                </w:p>
              </w:body>
            </w:document>"#
        );
        let styles = format!(r#"<w:styles xmlns:w="{WML_NS}"/>"#);
        let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
        let ct = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/></Types>"#
        );
        let root_rels = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
        );
        let doc_rels = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="rId2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/></Relationships>"#
        );
        let parts = [
            ("[Content_Types].xml".to_owned(), ct.as_bytes()),
            ("_rels/.rels".to_owned(), root_rels.as_bytes()),
            ("word/_rels/document.xml.rels".to_owned(), doc_rels.as_bytes()),
            ("word/document.xml".to_owned(), doc_xml.as_bytes()),
            ("word/styles.xml".to_owned(), styles.as_bytes()),
            ("word/settings.xml".to_owned(), settings.as_bytes()),
        ];
        let zip = write_zip_deterministic(&parts).expect("zip");
        let pkg = OoxmlPackage::from_bytes(&zip, &ResourceLimits::DEFAULT).expect("pkg").0;
        let fonts = Arc::new(FontRegistry::new(DiscoveryMode::BundledOnly));
        let measurer = ShapedTextMeasurer::new(Arc::clone(&fonts));
        let layout = layout_document_full(&pkg, &measurer, None, &LayoutOptions::default())
            .expect("layout");
        let lists = paint_document_layout(&layout, &pkg, fonts.as_ref(), &PaintOptions::default())
            .expect("paint");
        assert_eq!(lists.len(), 1);
        let fill_count = lists[0]
            .commands
            .iter()
            .filter(|c| matches!(c, DisplayCommand::FillPath { .. }))
            .count();
        let stroke_count = lists[0]
            .commands
            .iter()
            .filter(|c| matches!(c, DisplayCommand::StrokePath { .. }))
            .count();
        let glyph_runs = lists[0]
            .commands
            .iter()
            .filter(|c| matches!(c, DisplayCommand::DrawGlyphRun { .. }))
            .count();
        // Ruby base + ruby rt + 4 horizontal em runs + vertical em run => >= 7 glyph runs.
        assert!(glyph_runs >= 7, "expected >=7 DrawGlyphRun commands, got {glyph_runs}");
        // Dot (2) + Comma (2) + UnderDot (2) + Vertical Dot (2) => >= 8 FillPath commands.
        assert!(fill_count >= 8, "expected >=8 FillPath commands, got {fill_count}");
        // Circle (2) => >= 2 StrokePath commands.
        assert!(stroke_count >= 2, "expected >=2 StrokePath commands, got {stroke_count}");
    }

    #[test]
    fn ink_strokes_paint_smoothed_round_capped_vector_paths_within_caps() {
        use rocx_contracts::{NodeId, PartId, ShapeStrokeDash};
        use rocx_layout::{
            CropRectFraction, DrawingBox, DrawingStyleExtras, InkStroke, MAX_INK_STROKES,
        };

        use crate::{DisplayCommand, PageDisplayList, StrokeCap, StrokeJoin};

        let part_id = PartId::new("word/document.xml").unwrap();
        let mut strokes = vec![
            InkStroke {
                points_pt: vec![(5.0, 5.0), (20.0, 15.0), (40.0, 10.0), (60.0, 25.0)],
                width_pt: 3.0,
                color: RgbColor::new(10, 20, 30),
                alpha: 0.8,
            },
            InkStroke {
                points_pt: vec![(12.0, 12.0)],
                width_pt: 2.0,
                color: RgbColor::new(200, 40, 20),
                alpha: 1.0,
            },
        ];
        // Add extra strokes past MAX_INK_STROKES to verify bounded cap enforcement.
        for _ in 0..(MAX_INK_STROKES + 16) {
            strokes.push(InkStroke {
                points_pt: vec![(0.0, 0.0), (1.0, 1.0)],
                width_pt: 1.0,
                color: RgbColor::new(0, 0, 0),
                alpha: 1.0,
            });
        }
        let drawing = DrawingBox {
            node_id: NodeId(99),
            part_id,
            embed_rel_id: None,
            rect: kurbo::Rect::new(100.0, 120.0, 200.0, 180.0),
            rotation_deg: 0.0,
            flip_h: false,
            flip_v: false,
            opacity: 1.0,
            crop: CropRectFraction::default(),
            vector_path: None,
            fill_color: None,
            stroke_color: None,
            stroke_width_pt: 0.0,
            textbox_blocks: Arc::from([]),
            image_effects: None,
            stroke_dash: ShapeStrokeDash::Solid,
            linked_txbx_id: None,
            linked_txbx_seq: None,
            has_overflow: false,
            diagram_shapes: Arc::from([]),
            attachment_card: None,
            shape_fill: None,
            text_warp: None,
            style_extras: Some(Arc::new(DrawingStyleExtras {
                ink_strokes: Arc::from(strokes),
                ..DrawingStyleExtras::default()
            })),
        };
        let mut list = PageDisplayList::new(0, 612.0, 792.0).unwrap();
        super::paint_ink_strokes_for_drawing(
            &drawing,
            &drawing.style_extras.as_ref().unwrap().ink_strokes,
            false,
            &mut list,
        );
        assert_eq!(list.commands.len(), MAX_INK_STROKES);
        let DisplayCommand::StrokePathBrush(first) = &list.commands[0] else {
            panic!("expected StrokePathBrush");
        };
        assert_eq!(first.style.cap, StrokeCap::Round);
        assert_eq!(first.style.join, StrokeJoin::Round);
        assert!(
            first
                .path
                .elements()
                .iter()
                .any(|el| matches!(el, kurbo::PathEl::QuadTo(..))),
            "expected smoothed QuadTo segments for multi-point ink stroke"
        );
        let bb = kurbo::Shape::bounding_box(&first.path);
        assert!(bb.x0 >= 100.0 && bb.y0 >= 120.0);

        // Dark canvas adapts dark ink color cleanly.
        let mut dark_list = PageDisplayList::new(0, 612.0, 792.0).unwrap();
        super::paint_ink_strokes_for_drawing(
            &drawing,
            &drawing.style_extras.as_ref().unwrap().ink_strokes,
            true,
            &mut dark_list,
        );
        let DisplayCommand::StrokePathBrush(dark_first) = &dark_list.commands[0] else {
            panic!("expected StrokePathBrush");
        };
        assert_ne!(dark_first.style.brush, first.style.brush);
    }

    #[test]
    fn paint_diagram_run_rotates_vertical_chart_axis_titles() {
        use rocx_contracts::ResourceLimits;
        use rocx_fonts::{DiscoveryMode, FontRegistry, ShapedTextMeasurer};
        use rocx_layout::{LayoutOptions, layout_document_full};
        use rocx_store::{
            CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_RELS, CONTENT_TYPE_SETTINGS,
            CONTENT_TYPE_STYLES, OPC_CONTENT_TYPES_NS, OPC_RELS_NS, OoxmlPackage,
            REL_TYPE_CHART, REL_TYPE_OFFICE_DOCUMENT, REL_TYPE_SETTINGS, REL_TYPE_STYLES, WML_NS,
            write_zip_deterministic,
        };
        use super::{PaintOptions, paint_document_layout};
        use crate::DisplayCommand;

        const A_NS: &str = "http://schemas.openxmlformats.org/drawingml/2006/main";
        const C_NS: &str = "http://schemas.openxmlformats.org/drawingml/2006/chart";
        const R_NS: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
        const WP_NS: &str = "http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing";

        let doc_xml = format!(
            r#"<w:document xmlns:w="{WML_NS}" xmlns:r="{R_NS}" xmlns:wp="{WP_NS}" xmlns:a="{A_NS}" xmlns:c="{C_NS}">
  <w:body>
    <w:p><w:r><w:drawing><wp:inline><wp:extent cx="4572000" cy="3048000"/><a:graphic><a:graphicData uri="{C_NS}"><c:chart r:id="rIdC"/></a:graphicData></a:graphic></wp:inline></w:drawing></w:r></w:p>
    <w:sectPr><w:pgSz w:w="12240" w:h="15840"/></w:sectPr>
  </w:body>
</w:document>"#
        );
        let chart_xml = format!(
            r#"<c:chartSpace xmlns:c="{C_NS}" xmlns:a="{A_NS}"><c:chart><c:plotArea>
  <c:barChart><c:barDir val="col"/><c:ser><c:idx val="0"/><c:order val="0"/><c:val><c:numLit><c:ptCount val="2"/><c:pt idx="0"><c:v>10</c:v></c:pt><c:pt idx="1"><c:v>20</c:v></c:pt></c:numLit></c:val></c:ser><c:axId val="1"/><c:axId val="2"/></c:barChart>
  <c:lineChart><c:ser><c:idx val="1"/><c:order val="1"/><c:val><c:numLit><c:ptCount val="2"/><c:pt idx="0"><c:v>50</c:v></c:pt><c:pt idx="1"><c:v>75</c:v></c:pt></c:numLit></c:val></c:ser><c:axId val="1"/><c:axId val="3"/></c:lineChart>
  <c:catAx><c:axId val="1"/><c:scaling/><c:axPos val="b"/></c:catAx>
  <c:valAx><c:axId val="2"/><c:scaling/><c:axPos val="l"/><c:title><c:tx><c:rich><a:p><a:r><a:t>LeftY</a:t></a:r></a:p></c:rich></c:tx></c:title></c:valAx>
  <c:valAx><c:axId val="3"/><c:scaling/><c:axPos val="r"/><c:title><c:tx><c:rich><a:p><a:r><a:t>RightY</a:t></a:r></a:p></c:rich></c:tx></c:title></c:valAx>
</c:plotArea></c:chart></c:chartSpace>"#
        );
        let ct = format!(
            r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/><Override PartName="/word/charts/chart1.xml" ContentType="application/vnd.openxmlformats-officedocument.drawingml.chart+xml"/></Types>"#
        );
        let root_rels = format!(r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#);
        let doc_rels = format!(r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="rId2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/><Relationship Id="rIdC" Type="{REL_TYPE_CHART}" Target="charts/chart1.xml"/></Relationships>"#);
        let bytes = write_zip_deterministic(&[
            ("[Content_Types].xml".into(), ct.as_bytes()),
            ("_rels/.rels".into(), root_rels.as_bytes()),
            ("word/_rels/document.xml.rels".into(), doc_rels.as_bytes()),
            ("word/document.xml".into(), doc_xml.as_bytes()),
            ("word/styles.xml".into(), format!(r#"<w:styles xmlns:w="{WML_NS}"/>"#).as_bytes()),
            ("word/settings.xml".into(), format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#).as_bytes()),
            ("word/charts/chart1.xml".into(), chart_xml.as_bytes()),
        ]).unwrap();
        let (pkg, _) = OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT).unwrap();
        let fonts = Arc::new(FontRegistry::new(DiscoveryMode::BundledOnly));
        let measurer = ShapedTextMeasurer::new(Arc::clone(&fonts));
        let layout = layout_document_full(&pkg, &measurer, None, &LayoutOptions::default()).unwrap();
        let pages = paint_document_layout(&layout, &pkg, &fonts, &PaintOptions::default()).unwrap();

        let cmds = &pages[0].commands;
        let rotated_glyph_runs = cmds
            .windows(3)
            .filter(|w| {
                matches!(
                    w,
                    [
                        DisplayCommand::PushTransform(xf),
                        DisplayCommand::DrawGlyphRun { .. },
                        DisplayCommand::PopTransform
                    ] if xf.as_coeffs()[1].abs() > 0.9
                )
            })
            .count();
        assert_eq!(rotated_glyph_runs, 2, "expected -90 and +90 rotated chart axis titles");
    }

    #[test]
    fn task_4_3_math_border_box_strikes_color_and_highlights_paint_deterministically() {
        use rocx_contracts::ResourceLimits;
        use rocx_fonts::{DiscoveryMode, FontRegistry, ShapedTextMeasurer};
        use rocx_layout::{LayoutOptions, layout_document_full};
        use rocx_store::{
            CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_RELS, CONTENT_TYPE_SETTINGS,
            CONTENT_TYPE_STYLES, OPC_CONTENT_TYPES_NS, OPC_RELS_NS, OoxmlPackage,
            REL_TYPE_OFFICE_DOCUMENT, REL_TYPE_SETTINGS, REL_TYPE_STYLES, WML_NS,
            write_zip_deterministic,
        };
        use super::{PaintOptions, paint_document_layout};
        use crate::{DisplayCommand, Rgba8};

        const OMML_NS: &str = "http://schemas.openxmlformats.org/officeDocument/2006/math";
        let doc_xml = format!(
            r#"<w:document xmlns:w="{WML_NS}" xmlns:m="{OMML_NS}">
  <w:body>
    <w:p>
      <m:oMathPara>
        <m:oMath>
          <m:borderBox>
            <m:borderBoxPr>
              <m:hideTop m:val="1"/><m:hideBot m:val="1"/>
              <m:hideLeft m:val="1"/><m:hideRight m:val="1"/>
              <m:strikeBLTR m:val="1"/><m:strikeTLBR m:val="1"/>
              <m:strikeH m:val="1"/>
            </m:borderBoxPr>
            <m:e>
              <m:r>
                <w:rPr><w:color w:val="FF0000"/><w:highlight w:val="yellow"/></w:rPr>
                <m:t>z</m:t>
              </m:r>
            </m:e>
          </m:borderBox>
        </m:oMath>
      </m:oMathPara>
    </w:p>
    <w:sectPr><w:pgSz w:w="12240" w:h="15840"/></w:sectPr>
  </w:body>
</w:document>"#
        );
        let ct = format!(
            r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/></Types>"#
        );
        let root_rels = format!(r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#);
        let doc_rels = format!(r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="rId2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/></Relationships>"#);
        let bytes = write_zip_deterministic(&[
            ("[Content_Types].xml".into(), ct.as_bytes()),
            ("_rels/.rels".into(), root_rels.as_bytes()),
            ("word/_rels/document.xml.rels".into(), doc_rels.as_bytes()),
            ("word/document.xml".into(), doc_xml.as_bytes()),
            ("word/styles.xml".into(), format!(r#"<w:styles xmlns:w="{WML_NS}"/>"#).as_bytes()),
            ("word/settings.xml".into(), format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#).as_bytes()),
        ]).unwrap();
        let (pkg, _) = OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT).unwrap();
        let fonts = Arc::new(FontRegistry::new(DiscoveryMode::BundledOnly));
        let measurer = ShapedTextMeasurer::new(Arc::clone(&fonts));
        let layout = layout_document_full(&pkg, &measurer, None, &LayoutOptions::default()).unwrap();
        let pages_a = paint_document_layout(&layout, &pkg, &fonts, &PaintOptions::default()).unwrap();
        let pages_b = paint_document_layout(&layout, &pkg, &fonts, &PaintOptions::default()).unwrap();
        assert_eq!(pages_a[0].content_hash(), pages_b[0].content_hash());

        let cmds = &pages_a[0].commands;
        let has_yellow_hl = cmds.iter().any(|c| {
            matches!(c, DisplayCommand::FillRect { color, .. } if *color == Rgba8::rgb(255, 255, 0))
        });
        assert!(has_yellow_hl, "expected yellow w:highlight FillRect behind math run");

        let has_red_glyph = cmds.iter().any(|c| {
            matches!(c, DisplayCommand::DrawGlyphRun { color, .. } if *color == Rgba8::rgb(255, 0, 0))
        });
        assert!(has_red_glyph, "expected red DrawGlyphRun from m:r/w:rPr/w:color");

        let diagonal_strokes = cmds
            .iter()
            .filter(|c| matches!(c, DisplayCommand::StrokePath { path, .. } if path.elements().len() == 2))
            .count();
        assert_eq!(diagonal_strokes, 2, "expected both BLTR and TLBR diagonal strike StrokePaths");

        let black_rules = cmds
            .iter()
            .filter(|c| {
                matches!(
                    c,
                    DisplayCommand::FillRect { rect, color }
                        if *color == Rgba8::BLACK && rect.width() > 2.0 && rect.height() < 3.0
                )
            })
            .count();
        assert_eq!(black_rules, 1, "expected horizontal strikeH rule without hidden box borders");
    }
}
