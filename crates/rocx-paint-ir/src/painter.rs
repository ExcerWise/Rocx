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
    MAX_INK_STROKES, MathLayoutBox, PageBackground, PageLayout, ParagraphBox, PositionedProofSpan,
    PositionedRun, PositionedRunKind, RgbColor, RubyLayoutBox, SdtControlBox, SelectionRect,
    ShadingBox, ShadingKind, ShadingPatternSpec, ShapeFill, StyleCascade, SubDocumentBox,
    TabLeaderBox, TableBox, ThemeCatalog, UnderlineStyle, VmlBackgroundFill, WatermarkBox,
    build_language_short_badges, normalize_bcp47_tag, resolve_document_main_language,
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

mod paint;
pub use self::paint::{
    author_markup_color, comment_highlight_fill, language_tag_color, language_tag_color_map,
    paint_document_layout, paint_document_layout_with_diagnostics,
    paint_document_layout_with_semantics, paint_single_page_layout, style_spotlight_color,
};
use self::paint::{
    paint_page_form_chrome, paint_page_line_numbers, sanitize_spacing_pt, suppresses_page_chrome,
};

mod break_labels_para;
use self::break_labels_para::{
    build_language_tag_paint_state, collect_document_style_spotlight_indices,
    is_finite_positive_rect, paint_page_break_labels, paint_page_style_spotlight,
    paint_page_visual_aids_behind_text, shape_ui_label_runs,
};

mod language_tag_badge;
use self::language_tag_badge::{
    collect_foreign_langs_from_blocks, emit_direct_override_indicators, emit_shaped_watermark_run,
    paint_blocks, paint_floating_anchors, paint_line_language_backgrounds,
    paint_page_language_tags, paint_watermark, paragraph_has_direct_formatting,
};

mod paint_lrtbv_rotated;
#[cfg(test)]
use self::paint_lrtbv_rotated::format_subdocument_card_label;
pub(crate) use self::paint_lrtbv_rotated::positioned_run_page_rect;
use self::paint_lrtbv_rotated::{
    paint_paragraph, paint_run_inner, paint_subdocument, paint_table, rotated_local_xy,
};

mod paint_underline;
pub(crate) use self::paint_underline::push_glyph_run;
use self::paint_underline::{
    linear_segment_endpoints, offset_segment_path, paint_border_box, paint_page_border_box,
    paint_revision_decoration, paint_revision_format_tint, paint_run_decorations, paint_tab_leader,
    paint_table_cell_revision_overlay, revision_glyph_color,
};

mod styled_border_geometry;
#[cfg(test)]
use self::styled_border_geometry::paint_ink_strokes_for_drawing;
pub(crate) use self::styled_border_geometry::shape_stroke_dash_to_ir;
use self::styled_border_geometry::{
    border_rect_to_path, border_style_to_dash, emit_border_stroke, emit_styled_border_geometry,
    paint_diagram_run, paint_drawing_box, rect_to_closed_path,
};

mod paint_diagram_shapes_drawing;
pub use self::paint_diagram_shapes_drawing::paint_diagram_shapes_preview;
use self::paint_diagram_shapes_drawing::{
    emit_brush_fill, load_cached_media_part_rel, paint_attachment_card,
    paint_diagram_shapes_for_drawing, record_pattern_fallback_diag,
};

mod paint_shape_fill;
use self::paint_shape_fill::{
    looks_like_svg, paint_embedded_drawing_media, paint_list_bullet_image, paint_page_background,
    paint_procedural_shape_fill, paint_ruby_box, paint_shading_box, paint_shape_fill,
    paint_shape_fill_with_extras,
};

mod paint_paragraph_draft_breaks;
#[cfg(test)]
use self::paint_paragraph_draft_breaks::build_redaction_hatch_path;
pub use self::paint_paragraph_draft_breaks::paint_math_box_preview;
use self::paint_paragraph_draft_breaks::{
    column_ends_with_section_break, paint_comment_highlights, paint_draft_break_rules,
    paint_emphasis_marks_horizontal, paint_emphasis_marks_rotated,
    paint_emphasis_marks_upright_vertical, paint_math_box, paint_page_change_bars,
    paint_page_formatting_marks, paint_page_redaction_overlays, shows_markup_overlays,
};

mod formatting_mark_color;
pub use self::formatting_mark_color::{
    adapt_color_for_dark_canvas, adapt_paper_color_for_dark_canvas,
};
pub(crate) use self::formatting_mark_color::{
    adapt_shading_for_dark_canvas, fill_positive_rect, rgb_to_rgba8,
};
use self::formatting_mark_color::{
    circle_bez_path, emit_break_rule, emit_formatting_mark_with_color, finite_rect_x_span,
    paint_page_squiggles, relative_luma, resolve_line_rule_span,
};

/// Deterministic accessible 12-hue Language Tag palette for non-main document languages.
pub const LANGUAGE_TAG_PALETTE: [Rgba8; 12] = [
    Rgba8::rgb(13, 148, 136), // Teal
    Rgba8::rgb(217, 119, 6),  // Amber
    Rgba8::rgb(147, 51, 234), // Purple
    Rgba8::rgb(225, 29, 72),  // Rose
    Rgba8::rgb(5, 150, 105),  // Emerald
    Rgba8::rgb(37, 99, 235),  // Cobalt
    Rgba8::rgb(234, 88, 12),  // Orange
    Rgba8::rgb(192, 38, 211), // Fuchsia
    Rgba8::rgb(101, 163, 13), // Lime
    Rgba8::rgb(2, 132, 199),  // Sky
    Rgba8::rgb(185, 28, 28),  // Crimson
    Rgba8::rgb(79, 70, 229),  // Indigo
];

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

#[derive(Clone, Copy)]
struct BreakLabelCandidate {
    label: &'static str,
    x0: f64,
    x1: f64,
    y_pt: f64,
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

struct RunPaintEnv<'a, 's> {
    options: &'a PaintOptions,
    fonts: Option<&'a FontRegistry>,
    semantics: Option<&'a mut SemanticCollector<'s>>,
    active_warp: Option<&'a mut WordArtWarpContext>,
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

#[cfg(test)]
fn emit_formatting_mark(
    mark: &FormattingMarkBox,
    rule_span: Option<(f64, f64)>,
    list: &mut PageDisplayList,
) {
    emit_formatting_mark_with_color(mark, rule_span, FORMATTING_MARK_RGBA, list);
}

#[cfg(test)]
mod tests;
