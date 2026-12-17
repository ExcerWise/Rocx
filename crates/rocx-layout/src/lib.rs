#![forbid(unsafe_code)]

//! Layer 2 Word-faithful layout foundations: compatibility rules, theme catalog,
//! style cascade, and numbering resolution.

use rocx_contracts::EngineError;
use thiserror::Error;

pub mod cascade;
pub(crate) mod chart;
pub(crate) mod chart_3d;
pub(crate) mod chart_ex;
pub mod compat;
pub mod composer;
pub mod drawing;
pub(crate) mod ea_ornaments;
pub mod field_eq;
pub mod field_switches;
pub mod field_toa;
pub mod fields;
pub mod header_footer;
pub mod incremental;
mod inkml;
pub mod limits;
pub mod line_break;
pub mod model;
pub mod notes;
pub mod numbering;
pub mod omml;
pub mod query;
pub mod section;
pub(crate) mod shape_geom;
pub mod smartart;
pub mod table;
pub mod text_effects;
pub mod theme;
pub(crate) mod theme_fmt;
pub(crate) mod vml;
pub mod walker;

pub use cascade::{
    DropCapLayoutSpec, HighlightColor, LineSpacing, LineSpacingRule, ParagraphAlignment,
    ParagraphTextAlignment, ResolvedBorderEdge, ResolvedParagraphBorders, ResolvedParagraphStyle,
    ResolvedRunStyle, ResolvedTabStop, RunStyleExtras, StyleCascade, TabStopAlignment,
    TabStopLeader, TableCellStyleContext, TableLookFlags, UnderlineStyle, VerticalAlign,
    build_language_short_badges, normalize_bcp47_tag, resolve_document_main_language,
};
pub use compat::{CompatibilityModeClass, CompatibilityProfile, CompatibilityRule, SettingState};
pub use drawing::{
    CropRectFraction, MediaProbeMap, ProbedMediaInfo, ProbedSvg, fit_image_size_to_bounds_pt,
    is_jxl_signature, probe_image_natural_size_pt, probe_raster_dimensions, probe_raster_dpi,
    probe_svg_dimensions,
};
pub use fields::{
    CollectedTaEntry, CollectedTaField, CompiledIndexEntry, CompiledIndexGroup,
    CompiledIndexPageRef, CompiledToaEntry, CompiledToaGroup, EqNode, FieldCaseTransform,
    FieldDateTime, FieldKind, FieldPreserveFormat, FieldSettlementState, GeneralFieldSwitches,
    IndexSpec, MailMergePreviewData, PackageMetadata, ToaSpec, TocSpec,
    build_alphabetical_index_entries,
    build_toa_entries, format_index_paragraphs, parse_index_spec, parse_toa_spec, parse_toc_spec,
};
pub use incremental::{
    IncrementalLayoutCache, IncrementalLayoutStats, layout_document_incremental,
};
pub use limits::{
    MAX_BOOKMARK_TEXT_BYTES, MAX_BORDER_SPACE_PT, MAX_BORDER_WIDTH_PT, MAX_DRAWING_EXTENT_PT,
    MAX_FIELD_EXPANSION_DEPTH, MAX_IMAGE_ALLOC_BYTES, MAX_IMAGE_BYTES, MAX_IMAGE_DIMENSION_PX,
    MAX_INK_POINTS, MAX_INK_STROKES, MAX_INK_XML_BYTES, MAX_INK_XML_NODES,
    MAX_LAYOUT_PAGES, MAX_LEVEL_INDENT_PT, MAX_LINKED_TEXTBOX_CHAIN, MAX_LIST_VALUE,
    MAX_LVL_OVERRIDES, MAX_LVL_TEXT_LENGTH, MAX_MARKER_TEXT_LENGTH, MAX_MATH_DEPTH, MAX_MATH_NODES,
    MAX_NUM_STYLE_LINK_HOPS, MAX_NUMBERING_DEFINITIONS, MAX_PARAGRAPH_LINES,
    MAX_PARAGRAPH_REF_OUTPUT_BYTES, MAX_PARAGRAPH_SPACING_PT, MAX_RASTER_PIXELS,
    MAX_SECTION_COLUMNS,
    MAX_SHAPE_POINTS, MAX_SHAPE_TEXTBOX_DEPTH, MAX_STYLE_DEFINITIONS, MAX_STYLE_ID_LEN,
    MAX_SVG_BYTES, MAX_SVG_XML_NODES, MAX_TABLE_DEPTH, MAX_TABS_PER_LINE, MAX_THEME_SEARCH_NODES,
};
pub use line_break::{
    LayoutOptions, MAX_VIEWPORT_WIDTH_PT, MIN_VIEWPORT_WIDTH_PT, ParagraphProofRun,
    collect_settled_field_values, extract_paragraph_proof_runs, layout_document_full,
    quantize_viewport_width_pt, strip_caption_label_and_number,
};
pub use model::{
    AnchorPlacement, AttachmentCardKind, BlockBox, BookmarkPageLocation, BorderBox, BorderEdgeKind,
    CollectedCaptionEntry, CollectedIndexEntry, CollectedTocEntry, CommentBalloonBox,
    DocumentLayout, DrawingBox, DrawingStyleExtras,
    FormattingMarkBox, FormattingMarkKind, GlyphPositionSlot, GradientStop, HeaderFooterBox,
    HeaderFooterRole, InkStroke, InlineAttachmentCard, InlineSpacerBox, InlineSpacerKind, LineBox,
    ListMarkerImage, MathLayoutBox, PageBackground, PageCommentAnchor, PageLayout, ParagraphBox,
    PositionedCommentHighlight, PositionedLanguageSpan, PositionedLineNumber, PositionedProofSpan,
    PositionedRun, PositionedRunExtras, PositionedRunKind, RubyLayoutBox, SdtControlBox,
    SectionColumnBox, ShadingBox,
    ShadingKind, ShadingPattern, ShadingPatternSpec, ShapeFill, SubDocumentBox, TabLeaderBox,
    TableBox, TableCellBox, TableRowBox, VmlBackgroundFill, WatermarkBox,
};
pub use text_effects::{
    BevelPreset3d, CameraPreset3d, EffectRectAlign, LegacyTextEffects, LightRig3d,
    MaterialPreset3d, ShapeEffectsSpec, TextBevelSpec, TextEffectsSpec, TextFillEffect,
    TextGlowEffect, TextOutlineCap, TextOutlineCompound, TextOutlineDash, TextOutlineEffect,
    TextOutlineFill, TextOutlineJoin, TextProps3dEffect, TextReflectionEffect, TextScene3dEffect,
    TextShadowEffect, TextWarpPreset, TextWarpSpec,
};
pub use shape_geom::{ShapePathFillMode, ShapeSubpath};
pub use rocx_contracts::{
    CombineBrackets, EastAsianLayoutSpec, EmphasisMark, FitTextSpec, RubyAlign,
};
pub use numbering::{
    LegacyNumberingSpec, ListMarkerAlign, MultiLevelType, NumberFormat, NumberingCounterSnapshot,
    NumberingLevel, NumberingLevelIndent, NumberingResolver, NumberingSuffix, ResolvedListItem,
    ResolvedPicBullet,
};
pub use query::{
    CaretPosition, CaretRect, HitTargetKind, HitTestResult, HitTestScope, SelectionRect, caret_at,
    hit_test, selection_rects,
};
pub use section::{SectionContentBoundsPt, resolve_section_content_size_pt};
pub use smartart::{DiagramShapeBox, DiagramShapeImage};
pub use theme::{RgbColor, ThemeCatalog, ThemeColorSlot, ThemeFonts, apply_theme_tint_shade};
pub use walker::{
    MarkupCatalog, MarkupWalkOptions, ParaChangeMarker, ParaCommentSpan, SdtKind, StoryBlock,
    StoryParagraph, StoryTable, WalkedParagraph, walk_paragraph_inlines,
    walk_paragraph_inlines_for_mode, walk_paragraph_inlines_for_story, walk_story_blocks,
    walk_story_blocks_for_mode, walk_story_blocks_with_package_for_mode,
    walk_story_blocks_with_scope_for_mode, walk_table_cell_blocks_for_mode,
    walk_table_cell_blocks_with_scope_for_mode,
};

/// Errors produced by layout resolution and pagination passes.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum LayoutError {
    /// Error lifted from Layer 0 contract validation or security boundaries.
    #[error(transparent)]
    Contract(#[from] EngineError),
    /// Layout resource limit exceeded (`MAX_LAYOUT_PAGES`, `MAX_TABLE_DEPTH`, etc.).
    #[error("layout resource limit exceeded: {0}")]
    ResourceLimitExceeded(String),
    /// Malformed or cyclic style / numbering definition.
    #[error("invalid layout definition: {0}")]
    InvalidDefinition(String),
}

impl From<LayoutError> for EngineError {
    fn from(err: LayoutError) -> Self {
        match err {
            LayoutError::Contract(inner) => inner,
            LayoutError::ResourceLimitExceeded(msg) => Self::ResourceLimitExceeded(msg),
            LayoutError::InvalidDefinition(msg) => Self::InvalidIdentifier(msg),
        }
    }
}

#[cfg(test)]
pub(crate) mod tests;
