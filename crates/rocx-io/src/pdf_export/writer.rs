//! Hardened display-list replay onto `krilla::surface::Surface`.

use std::any::Any;
use std::collections::BTreeMap;

use krilla::blend::BlendMode as KrillaBlendMode;
use krilla::color::rgb;
use krilla::geom::{Path, PathBuilder, Rect, Size, Transform};
use krilla::image::Image as KrillaImage;
use krilla::num::NormalizedF32;
use krilla::page::PageSettings;
use krilla::paint::{
    Fill, FillRule, LineCap as KrillaLineCap, LineJoin as KrillaLineJoin, LinearGradient,
    Paint as KrillaPaint, Pattern as KrillaPattern, RadialGradient, SpreadMethod,
    Stop as KrillaStop, Stroke, StrokeDash as KrillaStrokeDash,
};
use krilla::surface::Surface;
use rocx_contracts::{FidelityDiagnosticKind, FidelityDiagnostics, FontVariationCoord, Points};
use rocx_fonts::{FontKey, FontRegistry};
use rocx_paint_ir::{
    BrushFillPath, BrushSpread, BrushStrokePath, BrushStrokeStyle, ClipPathCommand, DisplayCommand,
    LayerBlendMode, MAX_BRUSH_STOPS, MAX_CUSTOM_DASH_ELEMENTS, MAX_IMAGE_DIMENSION_PX,
    MAX_PAINT_COORD_PT, MAX_PATTERN_TILE_DIM_PT, MAX_RASTER_PIXELS, PageDisplayList,
    PagePdfSemantics, PaintBrush, PaintFillRule, PaintGradientStop, PositionedGlyph,
    RasterImageData, Rgba8, StrokeCap, StrokeDash, StrokeJoin, StrokedGlyphRun, VariableGlyphRun,
    double_border_subpaths, kurbo, stroke_dash_intervals, unpack_synthesis_flags,
};

use crate::error::IoError;
use crate::limits::{
    MAX_PDF_CACHED_IMAGES, MAX_PDF_EXPORT_STROKE_WIDTH_PT, MAX_PDF_GLYPHS_PER_PAGE,
    MAX_PDF_PATHS_PER_PAGE, MAX_PDF_STATE_DEPTH,
};
use crate::pdf_export::PdfComplianceProfile;
use crate::pdf_export::fonts::{
    CidEmbedContext, CidRunInput, try_draw_glyph_run_cid, try_draw_invisible_searchable_cid,
    try_draw_stroked_glyph_run_cid,
};
use crate::pdf_export::semantic::PageTagSession;

const SQUIGGLE_HALF_PERIOD_PT: f64 = 2.0;
const SQUIGGLE_AMPLITUDE_PT: f64 = 1.0;
const SQUIGGLE_BASELINE_OFFSET_PT: f64 = 1.5;
const SQUIGGLE_STROKE_WIDTH_PT: f64 = 0.85;
const MAX_SQUIGGLE_HALF_PERIODS: f64 = 16_384.0;
/// Conservative q/Q nesting ceiling under PDF/A-2b (ISO 19005-2 allows max 28).
const MAX_PDFA2B_STATE_DEPTH: usize = 20;

mod replay_command;

mod squiggle_path;

mod krilla_stroke;
use self::krilla_stroke::{
    alpha_to_normalized, build_krilla_stroke, empty_clip_path, is_finite_f32, krilla_blend_mode,
    krilla_fill_rule, krilla_spread, load_glyph_outline_for_pdf, make_fill, make_stroke,
    normalize_krilla_stops, rect_is_finite_f32, sanitize_stroke_width, squiggle_y_at,
    to_invertible_krilla_transform, to_krilla_transform, validate_raster_payload,
};
pub(crate) use self::krilla_stroke::{
    narrow_finite_f32, panic_message, validate_page_complexity, validate_page_settings,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PdfPushKind {
    Clip { active: bool },
    Transform { active: bool },
    Opacity { active: bool, q_delta: u8 },
    Layer { pops: u8, q_delta: u8 },
}

pub(crate) struct PdfPageWriter<'a, 'b, 'f, 'c, 'e, 's> {
    pub(crate) surface: &'a mut Surface<'b>,
    pub(crate) fonts: &'f FontRegistry,
    pub(crate) page_width_pt: f64,
    pub(crate) page_height_pt: f64,
    pub(crate) page_width_f32: f32,
    pub(crate) page_height_f32: f32,
    push_stack: Vec<PdfPushKind>,
    active_q_depth: usize,
    compliance_profile: PdfComplianceProfile,
    image_cache: &'c mut BTreeMap<u64, KrillaImage>,
    cid_ctx: Option<CidEmbedContext<'e>>,
    semantics: Option<&'s PagePdfSemantics>,
    diagnostics: FidelityDiagnostics,
    active_surface_tag: bool,
}

impl Drop for PdfPageWriter<'_, '_, '_, '_, '_, '_> {
    fn drop(&mut self) {
        if self.active_surface_tag {
            self.surface.end_tagged();
            self.active_surface_tag = false;
        }
        self.pop_all_state();
    }
}

impl<'a, 'b, 'f, 'c, 'e, 's> PdfPageWriter<'a, 'b, 'f, 'c, 'e, 's> {
    #[cfg(test)]
    pub(crate) fn replay_command(&mut self, cmd: &DisplayCommand) -> Result<(), IoError> {
        self.replay_command_at(0, cmd)
    }
}

struct RadialBrushSpec<'a> {
    center0: kurbo::Point,
    radius0: f32,
    center1: kurbo::Point,
    radius1: f32,
    spread: BrushSpread,
    stops: &'a [PaintGradientStop],
    transform: kurbo::Affine,
}

#[cfg(test)]
mod tests;
