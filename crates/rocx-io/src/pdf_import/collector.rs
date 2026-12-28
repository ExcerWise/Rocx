//! `hayro-interpret::Device` collector for PDF glyphs, axis-aligned rules, and raster images.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use hayro_interpret::font::{Glyph, GlyphRun};
use hayro_interpret::hayro_cmap::BfString;
use hayro_interpret::hayro_syntax::Pdf;
use hayro_interpret::hayro_syntax::content::TypedIter;
use hayro_interpret::hayro_syntax::content::ops::TypedInstruction;
use hayro_interpret::hayro_syntax::object::dict::keys::{
    ACTUAL_TEXT, ANNOTS, AP, AS, BASE_STATE, BBOX, D, F, N, OC, OCGS, OCMD, OCPROPERTIES, OFF, ON,
    P, RECT, RESOURCES, SUBTYPE, TYPE,
};
use hayro_interpret::hayro_syntax::object::{
    Array, Dict, Name, Object, Rect as PdfRect, Stream, String as PdfString,
};
use hayro_interpret::hayro_syntax::page::{Page, Resources};
use hayro_interpret::hayro_syntax::xref::XRef;
use hayro_interpret::kurbo::{Affine, BezPath, PathEl, Point, Rect, Shape};
use hayro_interpret::{
    BlendMode, CacheKey, ClipPath, Context, Device, DrawMode, DrawProps, Image, ImageData,
    ImageDrawProps, InterpreterCache, InterpreterSettings, LumaData, Paint, SoftMask,
    interpret_page,
};
use image::codecs::png::{CompressionType, FilterType, PngEncoder};
use image::{ColorType, ImageEncoder};
use rocx_paint_ir::{MAX_IMAGE_DIMENSION_PX, MAX_RASTER_PIXELS, Rgba8};

use crate::limits::{
    MAX_PDF_FORM_DEPTH, MAX_PDF_GLYPHS_PER_PAGE, MAX_PDF_IMAGES, MAX_PDF_PATHS_PER_PAGE,
    MAX_PDF_STATE_DEPTH, MAX_PDF_TEXT_BYTES,
};
use crate::pdf_import::tagged::PageMarks;
use crate::pdf_import::text_decode::{
    PdfFontDecoder, decode_pdf_text_string, infer_style_from_font_name, normalize_font_family,
};
use crate::{ImportOptions, IoError};

const MAX_RULE_THICKNESS_PT: f64 = 4.0;
const MIN_RULE_LENGTH_PT: f64 = 8.0;
const AXIS_TOLERANCE_PT: f64 = 0.75;
const SPACE_GAP_RATIO: f64 = 0.22;
const BACKWARD_SPAN_RATIO: f64 = 0.15;
const BASELINE_SPAN_RATIO: f64 = 0.25;
const MAX_TEXT_OP_LOOKAHEAD: usize = 128;
const MAX_PREWALK_FORM_INVOCATIONS: usize = 4_096;
const MAX_PREWALK_OPS_PER_PAGE: usize = 1_000_000;
const MAX_PREWALK_TEXT_OPS_PER_PAGE: usize = MAX_PDF_GLYPHS_PER_PAGE * 2;
const MAX_MARKED_CONTENT_DEPTH: usize = 1_024;
const MAX_RECENT_GLYPH_PATHS: usize = 512;
const MAX_CACHED_PDF_XOBJECT_IMAGES: usize = 256;
const MAX_CACHED_PDF_XOBJECT_BYTES: usize = 32 * 1024 * 1024;
const SPAN_DEDUP_CELL_PT: f64 = 4.0;
const MAX_SPAN_DEDUP_CELL_SCAN: usize = 32;
const ANNOTATION_HIDDEN: u32 = 1 << 1;
const ANNOTATION_NO_VIEW: u32 = 1 << 5;

/// Extracted Unicode text span with bounding box, baseline, style, and color in page points.
#[derive(Debug, Clone, PartialEq)]
pub struct ExtractedGlyphSpan {
    /// Decoded UTF-8 text of the span.
    pub text: String,
    /// Left edge in top-down page points.
    pub x0: f64,
    /// Top edge in top-down page points.
    pub y0: f64,
    /// Right edge in top-down page points.
    pub x1: f64,
    /// Bottom edge in top-down page points.
    pub y1: f64,
    /// Baseline vertical coordinate in top-down page points.
    pub baseline_y: f64,
    /// Baseline horizontal coordinate in top-down page points.
    pub baseline_x: f64,
    /// Text advance orientation (`0` = horizontal, `1` = 90° CCW bottom-to-top, `-1` = 90° CW top-to-bottom).
    pub vertical_dir: i8,
    /// Effective font size in page points.
    pub font_size_pt: f64,
    /// Normalized font family name (subset tags and style suffixes stripped).
    pub font_family: String,
    /// `true` when bold weight is detected.
    pub bold: bool,
    /// `true` when italic or oblique posture is detected.
    pub italic: bool,
    /// Text fill/stroke sRGB color.
    pub color: Rgba8,
    /// `true` when an explicit PDF space glyph preceded this span.
    pub preceded_by_space: bool,
    /// `true` when an explicit PDF space glyph or whitespace `/ActualText` immediately followed this span.
    pub followed_by_space: bool,
    /// `true` when extracted from a `/Span << /ActualText ... >>` marked-content frame (logical Unicode order).
    pub from_actual_text: bool,
    /// `true` when drawn with `3 Tr` (`DrawMode::Invisible`) or zero opacity (searchable OCR layer).
    pub invisible: bool,
}

/// Axis-aligned horizontal or vertical stroke or thin filled rule in top-down page points.
#[derive(Debug, Clone, PartialEq)]
pub struct ExtractedRule {
    /// Left edge in page points.
    pub x0: f64,
    /// Top edge in page points.
    pub y0: f64,
    /// Right edge in page points.
    pub x1: f64,
    /// Bottom edge in page points.
    pub y1: f64,
    /// `true` for horizontal rules, `false` for vertical rules.
    pub horizontal: bool,
    /// Rule thickness in page points (`<= 4.0`).
    pub thickness_pt: f64,
    /// Rule sRGB color.
    pub color: Rgba8,
}

/// Extracted raster image encoded deterministically as PNG bytes with page placement rect.
#[derive(Debug, Clone, PartialEq)]
pub struct ExtractedImage {
    /// Left edge in top-down page points.
    pub x0: f64,
    /// Top edge in top-down page points.
    pub y0: f64,
    /// Right edge in top-down page points.
    pub x1: f64,
    /// Bottom edge in top-down page points.
    pub y1: f64,
    /// Pixel width of the PNG image.
    pub width_px: u32,
    /// Pixel height of the PNG image.
    pub height_px: u32,
    /// Encoded PNG payload.
    pub png_bytes: Vec<u8>,
}

/// Extracted geometric primitives for a single PDF page in top-down point coordinates.
#[derive(Debug, Clone)]
pub struct ExtractedPage {
    /// Zero-based page index.
    pub page_index: usize,
    /// Page width in points after `/CropBox` and `/Rotate`.
    pub width_pt: f64,
    /// Page height in points after `/CropBox` and `/Rotate`.
    pub height_pt: f64,
    /// Extracted text spans.
    pub spans: Vec<ExtractedGlyphSpan>,
    /// Extracted axis-aligned rules (`<= 4.0 pt` thick, `>= 8.0 pt` long).
    pub rules: Vec<ExtractedRule>,
    /// Extracted raster images encoded as PNG.
    pub images: Vec<ExtractedImage>,
}

#[derive(Debug, Clone)]
struct TextOpRecord {
    font_idx: Option<usize>,
    codes: Vec<u32>,
}

struct OcgTracker {
    inactive_ocgs: Arc<BTreeSet<(u32, i32)>>,
    visibility_stack: Vec<bool>,
}

mod image_encode;
pub(crate) use self::image_encode::EncodedPdfImage;
pub(crate) use self::image_encode::encode_opaque_rgba_for_pdf;
use self::image_encode::{encode_raster_image, try_passthrough_pdf_jpeg};

mod optional_content;

mod walk_ops;
#[cfg(test)]
use self::walk_ops::encode_raster_png;
pub use self::walk_ops::extract_pdf_pages;
pub(crate) use self::walk_ops::extract_pdf_pages_with_dropped_images;
use self::walk_ops::{
    apply_ocg_toggle_array, build_fill_signature, can_merge_into_span, classify_vertical_dir,
    decode_glyph_unicode, encode_stencil_png, extract_rules_from_path, extract_rules_from_rect,
    glyph_page_bounds, is_axis_aligned_rect_path, is_near_white, paint_to_rgba,
    resolve_glyph_style, space_coords,
};

struct StreamPrewalk {
    fonts: Vec<Arc<PdfFontDecoder>>,
    font_index_by_key: BTreeMap<u128, usize>,
    text_ops: Vec<TextOpRecord>,
    form_invocations: usize,
    op_count: usize,
    ocg: OcgTracker,
}

impl StreamPrewalk {
    fn new(inactive_ocgs: Arc<BTreeSet<(u32, i32)>>) -> Self {
        Self {
            fonts: Vec::new(),
            font_index_by_key: BTreeMap::new(),
            text_ops: Vec::new(),
            form_invocations: 0,
            op_count: 0,
            ocg: OcgTracker::from_inactive(inactive_ocgs),
        }
    }

    fn record_op(&mut self, opts: &ImportOptions) -> Result<(), IoError> {
        self.op_count = self.op_count.saturating_add(1);
        if self.op_count.is_multiple_of(1024) {
            opts.cancel.check()?;
        }
        if self.op_count > MAX_PREWALK_OPS_PER_PAGE {
            return Err(IoError::LimitExceeded(format!(
                "PDF page prewalk operator count exceeds {MAX_PREWALK_OPS_PER_PAGE}"
            )));
        }
        Ok(())
    }

    fn record_form_entry(&mut self) -> Result<(), IoError> {
        self.form_invocations = self.form_invocations.saturating_add(1);
        if self.form_invocations > MAX_PREWALK_FORM_INVOCATIONS {
            return Err(IoError::LimitExceeded(format!(
                "PDF page Form XObject invocation count exceeds {MAX_PREWALK_FORM_INVOCATIONS}"
            )));
        }
        Ok(())
    }

    fn push_text_op(&mut self, font_idx: Option<usize>, codes: Vec<u32>) -> Result<(), IoError> {
        if codes.is_empty() || !self.ocg.is_visible() {
            return Ok(());
        }
        if self.text_ops.len() >= MAX_PREWALK_TEXT_OPS_PER_PAGE {
            return Err(IoError::LimitExceeded(format!(
                "PDF page text operator count exceeds {MAX_PREWALK_TEXT_OPS_PER_PAGE}"
            )));
        }
        self.text_ops.push(TextOpRecord { font_idx, codes });
        Ok(())
    }

    fn resolve_font_idx(
        &mut self,
        font_dict: &Dict<'_>,
        doc_fonts: &mut BTreeMap<u128, Arc<PdfFontDecoder>>,
    ) -> usize {
        let key = font_dict.cache_key();
        if let Some(&idx) = self.font_index_by_key.get(&key) {
            return idx;
        }
        let decoder = match doc_fonts.get(&key) {
            Some(cached) => Arc::clone(cached),
            None => {
                let parsed = Arc::new(PdfFontDecoder::from_dict(font_dict));
                doc_fonts.insert(key, Arc::clone(&parsed));
                parsed
            }
        };
        let idx = self.fonts.len();
        self.fonts.push(decoder);
        self.font_index_by_key.insert(key, idx);
        idx
    }
}

struct CollectorBudgets {
    remaining_mark_items: usize,
    max_media_bytes: usize,
    total_text_bytes: usize,
    global_image_count: usize,
    total_media_bytes: usize,
    dropped_images: usize,
    doc_images: BTreeMap<u128, (u32, u32, Arc<[u8]>)>,
    doc_image_cache_bytes: usize,
}

#[derive(Default)]
struct ActiveForms {
    cache_keys: Vec<u128>,
    obj_ids: Vec<(u32, i32)>,
}

#[derive(Debug, Clone, PartialEq)]
struct FillRunSignature {
    glyph_count: usize,
    first_coeffs: [u64; 6],
    codes: Vec<u32>,
}

mod marked_content;
use self::marked_content::MarkedContentFrame;

struct PdfExtractDevice<'p> {
    page_index: usize,
    prewalk: &'p StreamPrewalk,
    op_cursor: usize,
    glyph_count: usize,
    path_count: usize,
    max_media_bytes: usize,
    total_text_bytes: usize,
    global_image_count: usize,
    total_media_bytes: usize,
    dropped_images: usize,
    doc_images: &'p mut BTreeMap<u128, (u32, u32, Arc<[u8]>)>,
    doc_image_cache_bytes: &'p mut usize,
    pending_space: Option<(i8, f64, f64, f64)>,
    marked_content_stack: Vec<MarkedContentFrame>,
    marked_content_overflow: usize,
    marks: PageMarks,
    alpha_stack: Vec<f32>,
    last_fill_sig: Option<FillRunSignature>,
    recent_glyph_paths: std::collections::VecDeque<(Rect, Rgba8)>,
    spans: Vec<ExtractedGlyphSpan>,
    span_is_stroke: Vec<bool>,
    span_grid: BTreeMap<(i8, bool, i32, i32), Vec<usize>>,
    recorded_glyphs: Vec<RecordedGlyph>,
    glyph_grid: BTreeMap<(i8, bool, i32, i32), Vec<usize>>,
    clip_stack: Vec<Rect>,
    rules: Vec<ExtractedRule>,
    images: Vec<ExtractedImage>,
    error: Option<IoError>,
}

impl<'p> PdfExtractDevice<'p> {
    #[allow(clippy::too_many_arguments)]
    fn new(
        page_index: usize,
        page_bbox: Rect,
        prewalk: &'p StreamPrewalk,
        max_media_bytes: usize,
        total_text_bytes: usize,
        global_image_count: usize,
        total_media_bytes: usize,
        doc_images: &'p mut BTreeMap<u128, (u32, u32, Arc<[u8]>)>,
        doc_image_cache_bytes: &'p mut usize,
    ) -> Self {
        Self {
            page_index,
            prewalk,
            op_cursor: 0,
            glyph_count: 0,
            path_count: 0,
            max_media_bytes,
            total_text_bytes,
            global_image_count,
            total_media_bytes,
            dropped_images: 0,
            doc_images,
            doc_image_cache_bytes,
            pending_space: None,
            marked_content_stack: Vec::new(),
            marked_content_overflow: 0,
            marks: PageMarks::default(),
            alpha_stack: Vec::new(),
            last_fill_sig: None,
            recent_glyph_paths: std::collections::VecDeque::new(),
            spans: Vec::new(),
            span_is_stroke: Vec::new(),
            span_grid: BTreeMap::new(),
            recorded_glyphs: Vec::new(),
            glyph_grid: BTreeMap::new(),
            clip_stack: vec![page_bbox],
            rules: Vec::new(),
            images: Vec::new(),
            error: None,
        }
    }

    fn active_actual_text_index(&self) -> Option<usize> {
        self.marked_content_stack
            .iter()
            .position(|frame| frame.actual_text.is_some())
    }

    fn set_pending_space(&mut self, vertical_dir: i8, base: f64, adv: f64, font_size_pt: f64) {
        // A space at a soft wrap belongs to the logical text even if the
        // next glyph is on a different baseline.
        self.marks.space();
        // Keep an explicit space after a hyphen when the next word wraps.
        // Otherwise reconstruction treats the hyphen as part of a compound.
        if let Some(last) = self.spans.last_mut() {
            let (last_base, last_end_adv) = match vertical_dir {
                0 => (last.baseline_y, last.x1),
                1 => (last.baseline_x, -last.y0),
                _ => (last.baseline_x, last.y1),
            };
            if last.vertical_dir == vertical_dir
                && (last_base - base).abs() <= BASELINE_SPAN_RATIO * font_size_pt
                && (last_end_adv - adv).abs() <= 0.35 * font_size_pt
            {
                last.followed_by_space = true;
                if vertical_dir == 0
                    && !last.from_actual_text
                    && last.text.ends_with(['-', '\u{2013}'])
                    && !last.text.chars().any(|c| {
                        matches!(
                            unicode_bidi::bidi_class(c),
                            unicode_bidi::BidiClass::R | unicode_bidi::BidiClass::AL
                        )
                    })
                {
                    last.text.push(' ');
                }
            }
        }
        self.pending_space = Some((vertical_dir, base, adv, font_size_pt));
    }

    fn take_pending_space(
        &mut self,
        vertical_dir: i8,
        base: f64,
        adv: f64,
        font_size_pt: f64,
    ) -> bool {
        let Some((sp_dir, sp_base, sp_adv, sp_fs)) = self.pending_space.take() else {
            return false;
        };
        if sp_dir != vertical_dir {
            return false;
        }
        let max_fs = sp_fs.max(font_size_pt).max(1.0);
        (base - sp_base).abs() <= BASELINE_SPAN_RATIO * max_fs && adv >= sp_adv - 0.25 * max_fs
    }

    fn current_group_opacity(&self) -> f32 {
        self.alpha_stack
            .iter()
            .copied()
            .fold(1.0_f32, |acc, a| (acc * a).clamp(0.0, 1.0))
    }

    fn match_text_op_font(&mut self, run_codes: &[u32]) -> Option<usize> {
        let end = self
            .prewalk
            .text_ops
            .len()
            .min(self.op_cursor + MAX_TEXT_OP_LOOKAHEAD);
        for idx in self.op_cursor..end {
            if self.prewalk.text_ops[idx].codes == run_codes {
                self.op_cursor = idx + 1;
                return self.prewalk.text_ops[idx].font_idx;
            }
        }
        None
    }

    fn record_path_budget(&mut self) -> bool {
        self.path_count = self.path_count.saturating_add(1);
        if self.path_count > MAX_PDF_PATHS_PER_PAGE {
            self.error = Some(IoError::LimitExceeded(format!(
                "PDF page {} path count exceeds {MAX_PDF_PATHS_PER_PAGE}",
                self.page_index + 1
            )));
            return false;
        }
        true
    }

    fn is_rect_clipped_out(&self, gx0: f64, gy0: f64, gx1: f64, gy1: f64) -> bool {
        let Some(&clip) = self.clip_stack.last() else {
            return false;
        };
        if !clip.is_finite() {
            return false;
        }
        if clip.x0 >= clip.x1 || clip.y0 >= clip.y1 {
            return true;
        }
        gx1 <= clip.x0 - 1.0 || gx0 >= clip.x1 + 1.0 || gy1 <= clip.y0 - 1.0 || gy0 >= clip.y1 + 1.0
    }

    fn find_overprint_duplicate(&self, span: &ExtractedGlyphSpan) -> Option<usize> {
        let (b0, a0) = span_grid_bucket(span);
        for db in -1..=1 {
            for da in -1..=1 {
                let key = (span.vertical_dir, span.invisible, b0 + db, a0 + da);
                if let Some(indices) = self.span_grid.get(&key) {
                    for &idx in indices.iter().rev().take(MAX_SPAN_DEDUP_CELL_SCAN) {
                        if spans_overlap_as_overprint(&self.spans[idx], span) {
                            return Some(idx);
                        }
                    }
                }
            }
        }
        None
    }

    fn find_overprint_glyph(
        &self,
        cand: &PendingGlyph,
        vertical_dir: i8,
        invisible: bool,
        text: &str,
    ) -> Option<usize> {
        let (b0, a0) = coord_grid_bucket(
            vertical_dir,
            cand.baseline_x,
            cand.baseline_y,
            cand.x0,
            cand.y0,
        );
        for db in -1..=1 {
            for da in -1..=1 {
                let key = (vertical_dir, invisible, b0 + db, a0 + da);
                if let Some(indices) = self.glyph_grid.get(&key) {
                    for &gidx in indices.iter().rev().take(MAX_SPAN_DEDUP_CELL_SCAN) {
                        let prev = &self.recorded_glyphs[gidx];
                        if glyph_overlaps_as_overprint(prev, cand, vertical_dir, invisible, text) {
                            return Some(prev.span_idx);
                        }
                    }
                }
            }
        }
        None
    }

    fn record_span_glyphs(
        &mut self,
        glyphs: Vec<PendingGlyph>,
        vertical_dir: i8,
        invisible: bool,
        span_idx: usize,
    ) {
        for g in glyphs {
            let (b0, a0) = coord_grid_bucket(vertical_dir, g.baseline_x, g.baseline_y, g.x0, g.y0);
            let gidx = self.recorded_glyphs.len();
            self.recorded_glyphs.push(RecordedGlyph {
                text: g.text,
                x0: g.x0,
                y0: g.y0,
                x1: g.x1,
                y1: g.y1,
                baseline_x: g.baseline_x,
                baseline_y: g.baseline_y,
                font_size_pt: g.font_size_pt,
                vertical_dir,
                invisible,
                span_idx,
            });
            self.glyph_grid
                .entry((vertical_dir, invisible, b0, a0))
                .or_default()
                .push(gidx);
        }
    }

    fn push_span(&mut self, span: ExtractedGlyphSpan, is_stroke: bool) {
        self.push_span_with_glyphs(span, Vec::new(), is_stroke);
    }

    fn push_span_with_glyphs(
        &mut self,
        span: ExtractedGlyphSpan,
        glyphs: Vec<PendingGlyph>,
        is_stroke: bool,
    ) {
        if glyphs.is_empty()
            && let Some(prev_idx) = self.find_overprint_duplicate(&span)
        {
            if self.span_is_stroke[prev_idx] && !is_stroke {
                self.spans[prev_idx].color = span.color;
                self.span_is_stroke[prev_idx] = false;
            }
            return;
        }
        self.total_text_bytes = self.total_text_bytes.saturating_add(span.text.len());
        if self.total_text_bytes > MAX_PDF_TEXT_BYTES {
            self.error = Some(IoError::LimitExceeded(format!(
                "PDF extracted text bytes exceed {MAX_PDF_TEXT_BYTES}"
            )));
            return;
        }
        let idx = self.spans.len();
        let vertical_dir = span.vertical_dir;
        let invisible = span.invisible;
        let (b0, a0) = span_grid_bucket(&span);
        self.span_grid
            .entry((vertical_dir, invisible, b0, a0))
            .or_default()
            .push(idx);
        self.span_is_stroke.push(is_stroke);
        self.marks.span(idx);
        self.spans.push(span);
        if !glyphs.is_empty() {
            self.record_span_glyphs(glyphs, vertical_dir, invisible, idx);
        }
    }

    fn flush_open_span(
        &mut self,
        open_span: &mut Option<ExtractedGlyphSpan>,
        open_glyphs: &mut Vec<PendingGlyph>,
        is_stroke: bool,
    ) -> bool {
        if let Some(done) = open_span.take() {
            self.push_span_with_glyphs(done, std::mem::take(open_glyphs), is_stroke);
        } else {
            open_glyphs.clear();
        }
        self.error.is_some()
    }

    fn decode_glyph_run_items(
        &mut self,
        glyph_run: &GlyphRun<'_, '_>,
        props: &DrawProps<'_>,
        matched_font: Option<&PdfFontDecoder>,
        invisible: bool,
    ) -> Option<Vec<DecodedRunItem>> {
        let mut items = Vec::with_capacity(glyph_run.glyphs().len());
        for glyph in glyph_run.glyphs() {
            self.glyph_count = self.glyph_count.saturating_add(1);
            if self.glyph_count > MAX_PDF_GLYPHS_PER_PAGE {
                self.error = Some(IoError::LimitExceeded(format!(
                    "PDF page {} glyph count exceeds {MAX_PDF_GLYPHS_PER_PAGE}",
                    self.page_index + 1
                )));
                return None;
            }
            let full_t = props.transform * glyph.transform();
            let coeffs = full_t.as_coeffs();
            let font_size_pt = 1000.0 * coeffs[2].hypot(coeffs[3]);
            if !font_size_pt.is_finite() || font_size_pt <= 0.1 {
                continue;
            }
            let Some(text) = decode_glyph_unicode(glyph, matched_font) else {
                continue;
            };
            let vertical_dir = classify_vertical_dir(coeffs);
            let (gx0, gy0, gx1, gy1, baseline_x, baseline_y) =
                glyph_page_bounds(glyph, full_t, font_size_pt, vertical_dir);
            let is_zw = text.chars().all(is_zero_width_or_format_char);
            if !invisible && !is_zw && self.is_rect_clipped_out(gx0, gy0, gx1, gy1) {
                items.push(DecodedRunItem::Clipped);
                continue;
            }
            let (sp_base, sp_adv) =
                space_coords(vertical_dir, gx0, gy0, gy1, baseline_x, baseline_y);
            if text.chars().all(char::is_whitespace) {
                items.push(DecodedRunItem::Whitespace {
                    vertical_dir,
                    sp_base,
                    sp_adv,
                    font_size_pt,
                });
                continue;
            }
            let cand_glyph = (!is_zw).then(|| PendingGlyph {
                text: GlyphTextKey::from_text(&text),
                x0: gx0,
                y0: gy0,
                x1: gx1,
                y1: gy1,
                baseline_x,
                baseline_y,
                font_size_pt,
            });
            let (font_family, bold, italic) = resolve_glyph_style(glyph, matched_font);
            items.push(DecodedRunItem::Glyph(Box::new(DecodedGlyphItem {
                text,
                gx0,
                gy0,
                gx1,
                gy1,
                baseline_x,
                baseline_y,
                vertical_dir,
                font_size_pt,
                font_family,
                bold,
                italic,
                sp_base,
                sp_adv,
                is_zw,
                cand_glyph,
            })));
        }
        Some(items)
    }

    fn next_item_is_non_dup_glyph(
        &self,
        items: &[DecodedRunItem],
        idx: usize,
        invisible: bool,
    ) -> bool {
        let Some(DecodedRunItem::Glyph(next)) = items.get(idx + 1) else {
            return false;
        };
        let Some(ref next_cg) = next.cand_glyph else {
            return false;
        };
        self.find_overprint_glyph(next_cg, next.vertical_dir, invisible, &next.text)
            .is_none()
    }

    fn append_glyph_run(
        &mut self,
        glyph_run: &GlyphRun<'_, '_>,
        props: &DrawProps<'_>,
        invisible: bool,
        is_stroke: bool,
        override_color: Option<Rgba8>,
    ) {
        let run_codes: Vec<u32> = glyph_run.glyphs().iter().map(|g| g.char_code()).collect();
        let prewalk = self.prewalk;
        let matched_font = self
            .match_text_op_font(&run_codes)
            .and_then(|fi| prewalk.fonts.get(fi))
            .map(Arc::as_ref);
        let color = override_color
            .unwrap_or_else(|| paint_to_rgba(&props.paint, self.current_group_opacity()));
        if !invisible && color.a == 0 {
            return;
        }

        if let Some(frame_idx) = self.active_actual_text_index() {
            self.record_glyph_run_in_actual_text(
                frame_idx,
                glyph_run,
                props,
                matched_font,
                color,
                invisible,
            );
            return;
        }

        let Some(items) = self.decode_glyph_run_items(glyph_run, props, matched_font, invisible)
        else {
            return;
        };
        let mut open_span: Option<ExtractedGlyphSpan> = None;
        let mut open_glyphs: Vec<PendingGlyph> = Vec::new();
        let mut prev_was_kept_glyph = false;

        for idx in 0..items.len() {
            match &items[idx] {
                DecodedRunItem::Clipped => {
                    if self.flush_open_span(&mut open_span, &mut open_glyphs, is_stroke) {
                        return;
                    }
                    prev_was_kept_glyph = false;
                }
                DecodedRunItem::Whitespace {
                    vertical_dir,
                    sp_base,
                    sp_adv,
                    font_size_pt,
                } => {
                    if self.flush_open_span(&mut open_span, &mut open_glyphs, is_stroke) {
                        return;
                    }
                    self.set_pending_space(*vertical_dir, *sp_base, *sp_adv, *font_size_pt);
                    prev_was_kept_glyph = false;
                }
                DecodedRunItem::Glyph(g) => {
                    if let Some(ref cg) = g.cand_glyph
                        && let Some(prev_span_idx) =
                            self.find_overprint_glyph(cg, g.vertical_dir, invisible, &g.text)
                    {
                        let isolated_interior = prev_was_kept_glyph
                            && self.next_item_is_non_dup_glyph(&items, idx, invisible);
                        if !isolated_interior {
                            if self.span_is_stroke[prev_span_idx] && !is_stroke {
                                self.spans[prev_span_idx].color = color;
                                self.span_is_stroke[prev_span_idx] = false;
                            }
                            if self.flush_open_span(&mut open_span, &mut open_glyphs, is_stroke) {
                                return;
                            }
                            prev_was_kept_glyph = false;
                            continue;
                        }
                    }

                    let preceded_by_space = self.take_pending_space(
                        g.vertical_dir,
                        g.sp_base,
                        g.sp_adv,
                        g.font_size_pt,
                    );
                    let cand_glyph = g.cand_glyph.clone();
                    if let Some(current) = open_span.as_mut()
                        && !preceded_by_space
                        && can_merge_into_span(
                            current,
                            &SpanCandidate {
                                gx0: g.gx0,
                                gy0: g.gy0,
                                gy1: g.gy1,
                                baseline_x: g.baseline_x,
                                baseline_y: g.baseline_y,
                                vertical_dir: g.vertical_dir,
                                font_size_pt: g.font_size_pt,
                                font_family: &g.font_family,
                                bold: g.bold,
                                italic: g.italic,
                                color,
                                invisible,
                            },
                        )
                    {
                        current.text.push_str(&g.text);
                        current.x0 = current.x0.min(g.gx0);
                        current.y0 = current.y0.min(g.gy0);
                        current.x1 = current.x1.max(g.gx1);
                        current.y1 = current.y1.max(g.gy1);
                        if let Some(cg) = cand_glyph {
                            open_glyphs.push(cg);
                        }
                    } else {
                        if self.flush_open_span(&mut open_span, &mut open_glyphs, is_stroke) {
                            return;
                        }
                        if let Some(cg) = cand_glyph {
                            open_glyphs.push(cg);
                        }
                        open_span = Some(ExtractedGlyphSpan {
                            text: g.text.clone(),
                            x0: g.gx0,
                            y0: g.gy0,
                            x1: g.gx1,
                            y1: g.gy1,
                            baseline_y: g.baseline_y,
                            baseline_x: g.baseline_x,
                            vertical_dir: g.vertical_dir,
                            font_size_pt: g.font_size_pt,
                            font_family: g.font_family.clone(),
                            bold: g.bold,
                            italic: g.italic,
                            color,
                            preceded_by_space,
                            followed_by_space: false,
                            from_actual_text: false,
                            invisible,
                        });
                    }
                    prev_was_kept_glyph = !g.is_zw;
                }
            }
        }

        self.flush_open_span(&mut open_span, &mut open_glyphs, is_stroke);
    }

    fn record_glyph_run_in_actual_text(
        &mut self,
        frame_idx: usize,
        glyph_run: &GlyphRun<'_, '_>,
        props: &DrawProps<'_>,
        matched_font: Option<&PdfFontDecoder>,
        color: Rgba8,
        invisible: bool,
    ) {
        for glyph in glyph_run.glyphs() {
            self.glyph_count = self.glyph_count.saturating_add(1);
            if self.glyph_count > MAX_PDF_GLYPHS_PER_PAGE {
                self.error = Some(IoError::LimitExceeded(format!(
                    "PDF page {} glyph count exceeds {MAX_PDF_GLYPHS_PER_PAGE}",
                    self.page_index + 1
                )));
                return;
            }
            let full_t = props.transform * glyph.transform();
            let coeffs = full_t.as_coeffs();
            let font_size_pt = 1000.0 * coeffs[2].hypot(coeffs[3]);
            if !font_size_pt.is_finite() || font_size_pt <= 0.1 {
                continue;
            }
            let vertical_dir = classify_vertical_dir(coeffs);
            let bounds = glyph_page_bounds(glyph, full_t, font_size_pt, vertical_dir);
            let (font_family, bold, italic) = resolve_glyph_style(glyph, matched_font);
            if let Some(frame) = self.marked_content_stack.get_mut(frame_idx) {
                frame.record_glyph_box(marked_content::GlyphBoxMeta {
                    bounds,
                    vertical_dir,
                    font_size_pt,
                    font_family,
                    bold,
                    italic,
                    color,
                    invisible,
                });
            }
        }
    }

    fn check_image_count_budget(&mut self) -> bool {
        if self.global_image_count >= MAX_PDF_IMAGES {
            self.dropped_images = self.dropped_images.saturating_add(1);
            return false;
        }
        true
    }

    fn check_image_dimensions(&mut self, width: u32, height: u32) -> bool {
        if width == 0
            || height == 0
            || width > MAX_IMAGE_DIMENSION_PX
            || height > MAX_IMAGE_DIMENSION_PX
        {
            self.error = Some(IoError::LimitExceeded(format!(
                "PDF image dimensions {width}x{height} exceed {MAX_IMAGE_DIMENSION_PX}"
            )));
            return false;
        }
        let pixels = u64::from(width).saturating_mul(u64::from(height));
        if pixels > MAX_RASTER_PIXELS {
            self.error = Some(IoError::LimitExceeded(format!(
                "PDF image pixel count {pixels} exceeds {MAX_RASTER_PIXELS}"
            )));
            return false;
        }
        true
    }

    fn record_encoded_image(
        &mut self,
        rect: Rect,
        width_px: u32,
        height_px: u32,
        png_bytes: Vec<u8>,
    ) {
        if self.error.is_some() {
            return;
        }
        if self.total_media_bytes.saturating_add(png_bytes.len()) > self.max_media_bytes {
            self.error = Some(IoError::LimitExceeded(format!(
                "PDF decoded media bytes exceed limit {}",
                self.max_media_bytes
            )));
            return;
        }
        self.global_image_count = self.global_image_count.saturating_add(1);
        self.total_media_bytes = self.total_media_bytes.saturating_add(png_bytes.len());
        self.marks.image(self.images.len());
        self.images.push(ExtractedImage {
            x0: rect.x0,
            y0: rect.y0,
            x1: rect.x1,
            y1: rect.y1,
            width_px,
            height_px,
            png_bytes,
        });
    }
}

impl<'a> Device<'a> for PdfExtractDevice<'_> {
    fn draw_path(&mut self, path: &BezPath, props: DrawProps<'a>, draw_mode: &DrawMode) {
        self.last_fill_sig = None;
        if self.error.is_some() || !self.record_path_budget() {
            return;
        }
        let opacity = self.current_group_opacity();
        if !matches!(draw_mode, DrawMode::Invisible) {
            let color = paint_to_rgba(&props.paint, opacity);
            let transformed = props.transform * path.clone();
            let bbox = transformed.bounding_box();
            if let Some(frame_idx) = self.active_actual_text_index()
                && let Some(frame) = self.marked_content_stack.get_mut(frame_idx)
            {
                frame.record_path_rect(bbox, color);
            }
            let w = bbox.width();
            let h = bbox.height();
            let is_wide_rect = is_axis_aligned_rect_path(&transformed)
                && (w > 2.0 * h || (h <= MAX_RULE_THICKNESS_PT && w >= MIN_RULE_LENGTH_PT));
            if color.a > 0
                && !is_near_white(color)
                && bbox.is_finite()
                && w > 0.0
                && h > 0.0
                && w <= 144.0
                && h <= 144.0
                && !is_wide_rect
            {
                if self.recent_glyph_paths.len() >= MAX_RECENT_GLYPH_PATHS {
                    self.recent_glyph_paths.pop_front();
                }
                self.recent_glyph_paths.push_back((bbox, color));
            }
        }
        extract_rules_from_path(path, props, draw_mode, opacity, &mut self.rules);
    }

    fn draw_rect(&mut self, rect: &Rect, props: DrawProps<'a>, draw_mode: &DrawMode) {
        self.last_fill_sig = None;
        if self.error.is_some() || !self.record_path_budget() {
            return;
        }
        let opacity = self.current_group_opacity();
        if let Some(frame_idx) = self.active_actual_text_index()
            && !matches!(draw_mode, DrawMode::Invisible)
        {
            let bbox = props.transform.transform_rect_bbox(*rect);
            let color = paint_to_rgba(&props.paint, opacity);
            if let Some(frame) = self.marked_content_stack.get_mut(frame_idx) {
                frame.record_path_rect(bbox, color);
            }
        }
        extract_rules_from_rect(*rect, props, draw_mode, opacity, &mut self.rules);
    }

    fn begin_marked_content(&mut self, _tag: &[u8], properties: Option<&Dict<'_>>) {
        if self.marked_content_stack.len() >= MAX_MARKED_CONTENT_DEPTH {
            self.marked_content_overflow = self.marked_content_overflow.saturating_add(1);
            return;
        }
        let actual_text = properties
            .and_then(|dict| dict.get::<PdfString<'_>>(ACTUAL_TEXT))
            .and_then(|s| decode_pdf_text_string(s.as_bytes()))
            .map(|s| s.replace('\0', ""));
        let mut frame = MarkedContentFrame::new(actual_text);
        frame.mark = properties
            .and_then(|dict| dict.get::<u32>(b"MCID"))
            .map(|id| (id, self.marks.start()));
        self.marked_content_stack.push(frame);
    }

    fn end_marked_content(&mut self) {
        if self.marked_content_overflow > 0 {
            self.marked_content_overflow -= 1;
            return;
        }
        let Some(frame) = self.marked_content_stack.pop() else {
            return;
        };
        let mark = frame.mark;
        self.finish_actual_text(frame);
        if let Some((id, start)) = mark {
            self.marks.finish(id, start);
        }
    }

    fn push_clip_path(&mut self, clip_path: &ClipPath) {
        self.last_fill_sig = None;
        let bbox = clip_path.path.bounding_box();
        let next = if bbox.is_finite() {
            let b = bbox.abs();
            match self.clip_stack.last().copied() {
                Some(top) if top.is_finite() => Rect::new(
                    top.x0.max(b.x0),
                    top.y0.max(b.y0),
                    top.x1.min(b.x1),
                    top.y1.min(b.y1),
                ),
                _ => b,
            }
        } else {
            Rect::new(
                f64::NEG_INFINITY,
                f64::NEG_INFINITY,
                f64::INFINITY,
                f64::INFINITY,
            )
        };
        self.clip_stack.push(next);
    }

    fn push_transparency_group(&mut self, opacity: f32, _: Option<SoftMask<'a>>, _: BlendMode) {
        self.last_fill_sig = None;
        self.alpha_stack.push(opacity.clamp(0.0, 1.0));
    }

    fn pop_clip(&mut self) {
        self.last_fill_sig = None;
        if self.clip_stack.len() > 1 {
            self.clip_stack.pop();
        }
    }

    fn pop_transparency_group(&mut self) {
        self.last_fill_sig = None;
        self.alpha_stack.pop();
    }

    fn draw_glyph_run(
        &mut self,
        glyph_run: &GlyphRun<'_, 'a>,
        props: DrawProps<'a>,
        draw_mode: &DrawMode,
    ) {
        if self.error.is_some() {
            return;
        }
        let color = paint_to_rgba(&props.paint, self.current_group_opacity());
        if matches!(draw_mode, DrawMode::Invisible) {
            self.last_fill_sig = None;
            self.append_glyph_run(glyph_run, &props, true, false, None);
            return;
        }
        if color.a == 0 {
            self.last_fill_sig = None;
            if let Some(outline_color) = self.match_outlined_glyph_overlay(glyph_run, &props) {
                self.append_glyph_run(glyph_run, &props, false, false, Some(outline_color));
            } else {
                self.append_glyph_run(glyph_run, &props, true, false, None);
            }
            return;
        }

        let is_stroke = matches!(draw_mode, DrawMode::Stroke(_));
        let sig = build_fill_signature(glyph_run);
        match draw_mode {
            DrawMode::Fill(_) => {
                self.last_fill_sig = sig;
            }
            DrawMode::Stroke(_) => {
                if sig.is_some() && self.last_fill_sig == sig {
                    self.last_fill_sig = None;
                    return;
                }
                self.last_fill_sig = None;
            }
            DrawMode::FillAndStroke(_, _) | DrawMode::Invisible => {
                self.last_fill_sig = None;
            }
        }

        self.append_glyph_run(glyph_run, &props, false, is_stroke, None);
    }

    fn draw_image(&mut self, image: Image<'a, '_>, props: ImageDrawProps<'a>) {
        self.last_fill_sig = None;
        if self.error.is_some() || self.current_group_opacity() <= 0.01 {
            return;
        }
        let decl_w = image.width();
        let decl_h = image.height();
        if !self.check_image_dimensions(decl_w, decl_h) {
            return;
        }
        let page_rect = props.transform.transform_rect_bbox(Rect::new(
            0.0,
            0.0,
            f64::from(decl_w),
            f64::from(decl_h),
        ));
        if !page_rect.is_finite()
            || page_rect.width() <= 0.0
            || page_rect.height() <= 0.0
            || self.is_rect_clipped_out(page_rect.x0, page_rect.y0, page_rect.x1, page_rect.y1)
        {
            return;
        }
        if !self.check_image_count_budget() {
            return;
        }

        match image {
            Image::Raster(raster) => {
                let opaque_group = self.current_group_opacity() >= 0.999;
                let cache_key = opaque_group.then(|| raster.stream().cache_key());
                if let Some(key) = cache_key
                    && let Some(&(w, h, ref bytes)) = self.doc_images.get(&key)
                {
                    let cloned = bytes.to_vec();
                    self.record_encoded_image(page_rect, w, h, cloned);
                    return;
                }
                if opaque_group {
                    let rem_bytes = self.max_media_bytes.saturating_sub(self.total_media_bytes);
                    if let Some((w, h, jpeg)) = try_passthrough_pdf_jpeg(&raster, rem_bytes) {
                        if let Some(key) = cache_key {
                            self.cache_xobject_image(key, w, h, &jpeg);
                        }
                        self.record_encoded_image(page_rect, w, h, jpeg);
                        return;
                    }
                }
                let mut decoded_result: Option<(u32, u32, Vec<u8>)> = None;
                let mut dim_err: Option<(u32, u32)> = None;
                raster.with_rgba(
                    |img_data, alpha| {
                        let w = img_data.width();
                        let h = img_data.height();
                        if w == 0
                            || h == 0
                            || w > MAX_IMAGE_DIMENSION_PX
                            || h > MAX_IMAGE_DIMENSION_PX
                            || u64::from(w).saturating_mul(u64::from(h)) > MAX_RASTER_PIXELS
                        {
                            dim_err = Some((w, h));
                            return;
                        }
                        if let Some(encoded) = encode_raster_image(img_data, alpha) {
                            decoded_result = Some((w, h, encoded));
                        }
                    },
                    None,
                );
                if let Some((w, h)) = dim_err {
                    let _ = self.check_image_dimensions(w, h);
                    return;
                }
                if let Some((w, h, encoded)) = decoded_result {
                    if let Some(key) = cache_key {
                        self.cache_xobject_image(key, w, h, &encoded);
                    }
                    self.record_encoded_image(page_rect, w, h, encoded);
                }
            }
            Image::Stencil(stencil) => {
                let mut decoded_result: Option<(u32, u32, Vec<u8>)> = None;
                let mut dim_err: Option<(u32, u32)> = None;
                let group_alpha = self.current_group_opacity();
                stencil.with_stencil(
                    |luma, paint| {
                        if luma.width == 0
                            || luma.height == 0
                            || luma.width > MAX_IMAGE_DIMENSION_PX
                            || luma.height > MAX_IMAGE_DIMENSION_PX
                            || u64::from(luma.width).saturating_mul(u64::from(luma.height))
                                > MAX_RASTER_PIXELS
                        {
                            dim_err = Some((luma.width, luma.height));
                            return;
                        }
                        let color = paint_to_rgba(paint, group_alpha);
                        if let Some(png) = encode_stencil_png(&luma, color) {
                            decoded_result = Some((luma.width, luma.height, png));
                        }
                    },
                    None,
                );
                if let Some((w, h)) = dim_err {
                    let _ = self.check_image_dimensions(w, h);
                    return;
                }
                if let Some((w, h, png)) = decoded_result {
                    self.record_encoded_image(page_rect, w, h, png);
                }
            }
        }
    }
}

impl PdfExtractDevice<'_> {
    fn cache_xobject_image(&mut self, key: u128, w: u32, h: u32, encoded: &[u8]) {
        if self.doc_images.len() >= MAX_CACHED_PDF_XOBJECT_IMAGES {
            return;
        }
        let next_bytes = self.doc_image_cache_bytes.saturating_add(encoded.len());
        if next_bytes > MAX_CACHED_PDF_XOBJECT_BYTES {
            return;
        }
        self.doc_images.insert(key, (w, h, Arc::from(encoded)));
        *self.doc_image_cache_bytes = next_bytes;
    }

    fn match_outlined_glyph_overlay(
        &self,
        glyph_run: &GlyphRun<'_, '_>,
        props: &DrawProps<'_>,
    ) -> Option<Rgba8> {
        if self.recent_glyph_paths.is_empty() {
            return None;
        }
        let mut total = 0usize;
        let mut matched = 0usize;
        let mut first_color = None;
        for glyph in glyph_run.glyphs() {
            if total >= 32 {
                break;
            }
            if matches!(glyph.as_unicode(), Some(BfString::Char(c)) if c.is_whitespace()) {
                continue;
            }
            let full_t = props.transform * glyph.transform();
            let coeffs = full_t.as_coeffs();
            let font_size_pt = 1000.0 * coeffs[2].hypot(coeffs[3]);
            if !font_size_pt.is_finite() || font_size_pt <= 0.1 {
                continue;
            }
            let vertical_dir = classify_vertical_dir(coeffs);
            let (gx0, gy0, gx1, gy1, _, _) =
                glyph_page_bounds(glyph, full_t, font_size_pt, vertical_dir);
            if gx1 <= gx0 {
                continue;
            }
            total += 1;
            if let Some(&(_, pcol)) = self.recent_glyph_paths.iter().rev().find(|&&(pbox, _)| {
                let ph = pbox.height();
                let pw = pbox.width();
                ph >= 0.15 * font_size_pt
                    && ph <= 2.4 * font_size_pt
                    && pw <= 3.0 * font_size_pt
                    && pbox.x1 >= gx0 - 1.5
                    && pbox.x0 <= gx1 + 1.5
                    && pbox.y1 >= gy0 - 1.5
                    && pbox.y0 <= gy1 + 1.5
            }) {
                matched += 1;
                if first_color.is_none() {
                    first_color = Some(pcol);
                }
            }
        }
        (total > 0 && matched * 2 >= total)
            .then_some(first_color)
            .flatten()
    }

    fn finish_actual_text(&mut self, frame: MarkedContentFrame) {
        if self.active_actual_text_index().is_some() || frame.actual_text.is_none() {
            return;
        }
        let is_ws = frame
            .actual_text
            .as_deref()
            .is_some_and(|t| !t.is_empty() && t.chars().all(char::is_whitespace));
        if is_ws {
            if let Some((gx0, gy0, _, gy1)) = frame.glyph_bounds {
                let (sp_base, sp_adv) = space_coords(
                    frame.vertical_dir,
                    gx0,
                    gy0,
                    gy1,
                    frame.baseline_x,
                    frame.baseline_y,
                );
                self.set_pending_space(
                    frame.vertical_dir,
                    sp_base,
                    sp_adv,
                    frame.font_size_pt.max(1.0),
                );
            } else if let Some((px0, py0, _, py1)) = frame.path_bounds {
                let fs = (py1 - py0).clamp(6.0, 144.0);
                let base_y = py1 - 0.15 * fs;
                self.set_pending_space(0, base_y, px0, fs);
            }
            return;
        }
        let Some(mut span) = frame.into_span(false) else {
            return;
        };
        if !span.invisible
            && !span.text.chars().all(is_zero_width_or_format_char)
            && self.is_rect_clipped_out(span.x0, span.y0, span.x1, span.y1)
        {
            return;
        }
        if !span.text.is_empty() {
            let (sp_base, sp_adv) = space_coords(
                span.vertical_dir,
                span.x0,
                span.y0,
                span.y1,
                span.baseline_x,
                span.baseline_y,
            );
            span.preceded_by_space =
                self.take_pending_space(span.vertical_dir, sp_base, sp_adv, span.font_size_pt);
            self.push_span(span, false);
        }
    }
}

#[derive(Clone)]
enum GlyphTextKey {
    Single(char),
    Multi(Box<str>),
}

enum DecodedRunItem {
    Clipped,
    Whitespace {
        vertical_dir: i8,
        sp_base: f64,
        sp_adv: f64,
        font_size_pt: f64,
    },
    Glyph(Box<DecodedGlyphItem>),
}

struct DecodedGlyphItem {
    text: String,
    gx0: f64,
    gy0: f64,
    gx1: f64,
    gy1: f64,
    baseline_x: f64,
    baseline_y: f64,
    vertical_dir: i8,
    font_size_pt: f64,
    font_family: String,
    bold: bool,
    italic: bool,
    sp_base: f64,
    sp_adv: f64,
    is_zw: bool,
    cand_glyph: Option<PendingGlyph>,
}

impl GlyphTextKey {
    fn from_text(text: &str) -> Self {
        let mut chars = text.chars();
        if let (Some(ch), None) = (chars.next(), chars.next()) {
            Self::Single(ch)
        } else {
            Self::Multi(text.into())
        }
    }

    fn matches(&self, text: &str) -> bool {
        match self {
            Self::Single(ch) => {
                let mut chars = text.chars();
                chars.next() == Some(*ch) && chars.next().is_none()
            }
            Self::Multi(s) => s.as_ref() == text,
        }
    }
}

struct RecordedGlyph {
    text: GlyphTextKey,
    x0: f64,
    y0: f64,
    x1: f64,
    y1: f64,
    baseline_x: f64,
    baseline_y: f64,
    font_size_pt: f64,
    vertical_dir: i8,
    invisible: bool,
    span_idx: usize,
}

#[derive(Clone)]
struct PendingGlyph {
    text: GlyphTextKey,
    x0: f64,
    y0: f64,
    x1: f64,
    y1: f64,
    baseline_x: f64,
    baseline_y: f64,
    font_size_pt: f64,
}

fn coord_grid_bucket(
    vertical_dir: i8,
    baseline_x: f64,
    baseline_y: f64,
    x0: f64,
    y0: f64,
) -> (i32, i32) {
    if vertical_dir == 0 {
        (
            (baseline_y / SPAN_DEDUP_CELL_PT).round() as i32,
            (x0 / SPAN_DEDUP_CELL_PT).round() as i32,
        )
    } else {
        (
            (baseline_x / SPAN_DEDUP_CELL_PT).round() as i32,
            (y0 / SPAN_DEDUP_CELL_PT).round() as i32,
        )
    }
}

fn span_grid_bucket(span: &ExtractedGlyphSpan) -> (i32, i32) {
    coord_grid_bucket(
        span.vertical_dir,
        span.baseline_x,
        span.baseline_y,
        span.x0,
        span.y0,
    )
}

fn glyph_overlaps_as_overprint(
    prev: &RecordedGlyph,
    cand: &PendingGlyph,
    vertical_dir: i8,
    invisible: bool,
    text: &str,
) -> bool {
    if prev.vertical_dir != vertical_dir || prev.invisible != invisible || !prev.text.matches(text)
    {
        return false;
    }
    let fs = prev.font_size_pt.max(cand.font_size_pt).max(1.0);
    if (prev.font_size_pt - cand.font_size_pt).abs() > 0.08 * fs {
        return false;
    }
    let tol = (0.15 * fs).min(2.0);
    if (prev.baseline_y - cand.baseline_y).abs() > tol
        || (prev.baseline_x - cand.baseline_x).abs() > tol
        || (prev.x0 - cand.x0).abs() > tol
        || (prev.x1 - cand.x1).abs() > tol
        || (prev.y0 - cand.y0).abs() > tol
        || (prev.y1 - cand.y1).abs() > tol
    {
        return false;
    }
    let (min_ext, overlap) = if vertical_dir == 0 {
        (
            (prev.x1 - prev.x0).min(cand.x1 - cand.x0),
            prev.x1.min(cand.x1) - prev.x0.max(cand.x0),
        )
    } else {
        (
            (prev.y1 - prev.y0).min(cand.y1 - cand.y0),
            prev.y1.min(cand.y1) - prev.y0.max(cand.y0),
        )
    };
    min_ext > 0.0 && overlap >= 0.70 * min_ext
}

fn is_zero_width_or_format_char(ch: char) -> bool {
    matches!(
        ch,
        '\u{00AD}'
            | '\u{034F}'
            | '\u{061C}'
            | '\u{180E}'
            | '\u{200B}'..='\u{200F}'
            | '\u{202A}'..='\u{202E}'
            | '\u{2060}'..='\u{206F}'
            | '\u{FEFF}'
            | '\u{FFF9}'..='\u{FFFB}'
    )
}

fn spans_overlap_as_overprint(prev: &ExtractedGlyphSpan, cand: &ExtractedGlyphSpan) -> bool {
    if cand.text.chars().all(is_zero_width_or_format_char) {
        return false;
    }
    if prev.text != cand.text
        || prev.vertical_dir != cand.vertical_dir
        || prev.invisible != cand.invisible
    {
        return false;
    }
    let fs = prev.font_size_pt.max(cand.font_size_pt).max(1.0);
    if (prev.font_size_pt - cand.font_size_pt).abs() > 0.08 * fs {
        return false;
    }
    let tol = (0.15 * fs).min(2.0);
    if (prev.baseline_y - cand.baseline_y).abs() > tol
        || (prev.baseline_x - cand.baseline_x).abs() > tol
        || (prev.x0 - cand.x0).abs() > tol
        || (prev.x1 - cand.x1).abs() > tol
        || (prev.y0 - cand.y0).abs() > tol
        || (prev.y1 - cand.y1).abs() > tol
    {
        return false;
    }
    let (min_ext, overlap) = if cand.vertical_dir == 0 {
        (
            (prev.x1 - prev.x0).min(cand.x1 - cand.x0),
            prev.x1.min(cand.x1) - prev.x0.max(cand.x0),
        )
    } else {
        (
            (prev.y1 - prev.y0).min(cand.y1 - cand.y0),
            prev.y1.min(cand.y1) - prev.y0.max(cand.y0),
        )
    };
    min_ext > 0.0 && overlap >= 0.70 * min_ext
}

struct SpanCandidate<'a> {
    gx0: f64,
    gy0: f64,
    gy1: f64,
    baseline_x: f64,
    baseline_y: f64,
    vertical_dir: i8,
    font_size_pt: f64,
    font_family: &'a str,
    bold: bool,
    italic: bool,
    color: Rgba8,
    invisible: bool,
}

#[cfg(test)]
mod tests;
