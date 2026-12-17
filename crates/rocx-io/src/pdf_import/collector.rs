//! `hayro-interpret::Device` collector for PDF glyphs, axis-aligned rules, and raster images.

use std::collections::{BTreeMap, BTreeSet};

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
    inactive_ocgs: BTreeSet<(u32, i32)>,
    visibility_stack: Vec<bool>,
}

impl OcgTracker {
    fn from_xref(xref: &XRef) -> Self {
        if !xref.has_optional_content_groups() {
            return Self {
                inactive_ocgs: BTreeSet::new(),
                visibility_stack: Vec::new(),
            };
        }
        let Some(catalog) = xref.get::<Dict<'_>>(xref.root_id()) else {
            return Self {
                inactive_ocgs: BTreeSet::new(),
                visibility_stack: Vec::new(),
            };
        };
        let Some(oc_props) = catalog.get::<Dict<'_>>(OCPROPERTIES) else {
            return Self {
                inactive_ocgs: BTreeSet::new(),
                visibility_stack: Vec::new(),
            };
        };
        let Some(config) = oc_props.get::<Dict<'_>>(D) else {
            return Self {
                inactive_ocgs: BTreeSet::new(),
                visibility_stack: Vec::new(),
            };
        };

        let mut inactive = BTreeSet::new();
        let base_off = config
            .get::<Name<'_>>(BASE_STATE)
            .is_some_and(|n| n.as_ref() == b"OFF");
        if base_off && let Some(ocgs) = oc_props.get::<Array<'_>>(OCGS) {
            for item in ocgs.raw_iter() {
                if let Some(r) = item.as_obj_ref() {
                    inactive.insert((r.obj_number, r.gen_number));
                }
            }
        }
        apply_ocg_toggle_array(&config, ON, false, &mut inactive);
        apply_ocg_toggle_array(&config, OFF, true, &mut inactive);

        Self {
            inactive_ocgs: inactive,
            visibility_stack: Vec::new(),
        }
    }

    fn is_visible(&self) -> bool {
        self.visibility_stack.last().copied().unwrap_or(true)
    }

    fn begin_plain(&mut self) {
        self.visibility_stack.push(self.is_visible());
    }

    fn end(&mut self) {
        self.visibility_stack.pop();
    }

    fn begin_with_props(&mut self, props: &Object<'_>, resources: &Resources<'_>) {
        if self.inactive_ocgs.is_empty() && props.clone().into_name().is_none() {
            self.begin_plain();
            return;
        }
        if let Some(name) = props.clone().into_name() {
            if let Some(oc_ref) = resources.properties.get_ref(name.as_ref()) {
                let dict = resources
                    .properties
                    .get::<Dict<'_>>(name)
                    .unwrap_or_default();
                self.begin_ocg(&dict, (oc_ref.obj_number, oc_ref.gen_number));
            } else {
                self.begin_plain();
            }
            return;
        }
        let dict_opt = match props {
            Object::Dict(d) => Some(d.clone()),
            Object::Stream(s) => Some(s.dict().clone()),
            _ => None,
        };
        if let Some(dict) = dict_opt
            && let Some(oc_ref) = dict.get_ref(OC)
        {
            let oc_dict = dict.get::<Dict<'_>>(OC).unwrap_or_default();
            self.begin_ocg(&oc_dict, (oc_ref.obj_number, oc_ref.gen_number));
            return;
        }
        self.begin_plain();
    }

    fn begin_xobject_oc(&mut self, dict: &Dict<'_>) -> bool {
        let Some(oc_dict) = dict.get::<Dict<'_>>(OC) else {
            return false;
        };
        if let Some(oc_ref) = dict.get_ref(OC) {
            self.begin_ocg(&oc_dict, (oc_ref.obj_number, oc_ref.gen_number));
        } else {
            self.begin_ocmd(&oc_dict);
        }
        true
    }

    fn begin_ocg(&mut self, props: &Dict<'_>, id: (u32, i32)) {
        if props.get::<Name<'_>>(TYPE).as_deref() == Some(OCMD) {
            self.begin_ocmd(props);
        } else {
            let active = !self.inactive_ocgs.contains(&id);
            self.visibility_stack.push(self.is_visible() && active);
        }
    }

    fn begin_ocmd(&mut self, ocmd: &Dict<'_>) {
        let mut ids = Vec::new();
        if let Some(arr) = ocmd.get::<Array<'_>>(OCGS) {
            for item in arr.raw_iter() {
                if let Some(r) = item.as_obj_ref() {
                    ids.push((r.obj_number, r.gen_number));
                }
            }
        } else if let Some(r) = ocmd.get_ref(OCGS) {
            ids.push((r.obj_number, r.gen_number));
        }

        let active = if ids.is_empty() {
            true
        } else {
            match ocmd.get::<Name<'_>>(P).as_deref() {
                Some(b"AllOn") => ids.iter().all(|id| !self.inactive_ocgs.contains(id)),
                Some(b"AnyOff") => ids.iter().any(|id| self.inactive_ocgs.contains(id)),
                Some(b"AllOff") => ids.iter().all(|id| self.inactive_ocgs.contains(id)),
                _ => ids.iter().any(|id| !self.inactive_ocgs.contains(id)),
            }
        };
        self.visibility_stack.push(self.is_visible() && active);
    }
}

fn apply_ocg_toggle_array(
    config: &Dict<'_>,
    key: &[u8],
    mark_inactive: bool,
    inactive: &mut BTreeSet<(u32, i32)>,
) {
    if let Some(arr) = config.get::<Array<'_>>(key) {
        for item in arr.raw_iter() {
            if let Some(r) = item.as_obj_ref() {
                let id = (r.obj_number, r.gen_number);
                if mark_inactive {
                    inactive.insert(id);
                } else {
                    inactive.remove(&id);
                }
            }
        }
    }
}

struct StreamPrewalk {
    fonts: Vec<PdfFontDecoder>,
    font_index_by_key: BTreeMap<u128, usize>,
    text_ops: Vec<TextOpRecord>,
    form_invocations: usize,
    op_count: usize,
    ocg: OcgTracker,
}

impl StreamPrewalk {
    fn new(xref: &XRef) -> Self {
        Self {
            fonts: Vec::new(),
            font_index_by_key: BTreeMap::new(),
            text_ops: Vec::new(),
            form_invocations: 0,
            op_count: 0,
            ocg: OcgTracker::from_xref(xref),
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

    fn resolve_font_idx(&mut self, font_dict: &Dict<'_>) -> usize {
        let key = font_dict.cache_key();
        if let Some(&idx) = self.font_index_by_key.get(&key) {
            return idx;
        }
        let idx = self.fonts.len();
        self.fonts.push(PdfFontDecoder::from_dict(font_dict));
        self.font_index_by_key.insert(key, idx);
        idx
    }
}

struct CollectorBudgets {
    max_media_bytes: usize,
    total_text_bytes: usize,
    global_image_count: usize,
    total_media_bytes: usize,
    dropped_images: usize,
}

/// Extracts spans, rules, and PNG-encoded images from every page of `pdf`.
///
/// # Errors
///
/// Returns [`IoError::Cancelled`] on cancellation or [`IoError::LimitExceeded`] when any
/// PDF form-depth, glyph, path, image, text-byte, or memory budget is exceeded.
pub fn extract_pdf_pages(pdf: &Pdf, opts: &ImportOptions) -> Result<Vec<ExtractedPage>, IoError> {
    Ok(extract_pdf_pages_with_dropped_images(pdf, opts)?.0)
}

/// Extracts pages and also reports how many images were omitted after reaching `MAX_PDF_IMAGES`.
///
/// # Errors
///
/// Returns [`IoError::Cancelled`] on cancellation or [`IoError::LimitExceeded`] when any
/// PDF form-depth, glyph, path, text-byte, or memory budget is exceeded.
pub(crate) fn extract_pdf_pages_with_dropped_images(
    pdf: &Pdf,
    opts: &ImportOptions,
) -> Result<(Vec<ExtractedPage>, usize), IoError> {
    let pages = pdf.pages();
    let cache = InterpreterCache::new();
    let settings = InterpreterSettings::default();
    let mut budgets = CollectorBudgets {
        max_media_bytes: opts
            .limits
            .max_memory_bytes
            .min(opts.limits.max_package_bytes),
        total_text_bytes: 0,
        global_image_count: 0,
        total_media_bytes: 0,
        dropped_images: 0,
    };

    let mut extracted = Vec::with_capacity(pages.len());
    for (page_index, page) in pages.iter().enumerate() {
        opts.cancel.check()?;
        let page_out =
            extract_single_page(page_index, page, pdf, &cache, &settings, opts, &mut budgets)?;
        extracted.push(page_out);
    }

    Ok((extracted, budgets.dropped_images))
}

fn extract_single_page<'a>(
    page_index: usize,
    page: &Page<'a>,
    pdf: &'a Pdf,
    cache: &InterpreterCache<'a>,
    settings: &InterpreterSettings,
    opts: &ImportOptions,
    budgets: &mut CollectorBudgets,
) -> Result<ExtractedPage, IoError> {
    let prewalk = prewalk_page_streams(page, opts)?;
    opts.cancel.check()?;

    let (width_f32, height_f32) = page.render_dimensions();
    let width_pt = f64::from(width_f32).max(1.0);
    let height_pt = f64::from(height_f32).max(1.0);
    let initial_transform = Affine::new(page.initial_transform(true).as_coeffs());
    let bbox = Rect::new(0.0, 0.0, width_pt, height_pt);

    let mut context = Context::new(initial_transform, bbox, cache, pdf.xref(), settings.clone());
    let mut device = PdfExtractDevice::new(
        page_index,
        &prewalk,
        budgets.max_media_bytes,
        budgets.total_text_bytes,
        budgets.global_image_count,
        budgets.total_media_bytes,
    );

    interpret_page(page, &mut context, &mut device);
    if let Some(err) = device.error.take() {
        return Err(err);
    }

    budgets.total_text_bytes = device.total_text_bytes;
    budgets.global_image_count = device.global_image_count;
    budgets.total_media_bytes = device.total_media_bytes;
    budgets.dropped_images = budgets.dropped_images.saturating_add(device.dropped_images);

    Ok(ExtractedPage {
        page_index,
        width_pt,
        height_pt,
        spans: device.spans,
        rules: device.rules,
        images: device.images,
    })
}

#[derive(Default)]
struct ActiveForms {
    cache_keys: Vec<u128>,
    obj_ids: Vec<(u32, i32)>,
}

fn prewalk_page_streams(page: &Page<'_>, opts: &ImportOptions) -> Result<StreamPrewalk, IoError> {
    let mut prewalk = StreamPrewalk::new(page.xref());
    let mut active_forms = ActiveForms::default();
    let resources = page.resources();

    walk_ops(
        page.typed_operations(),
        resources,
        &mut prewalk,
        &mut active_forms,
        None,
        opts,
    )?;

    if let Some(annot_arr) = page.raw().get::<Array<'_>>(ANNOTS) {
        for annot in annot_arr.iter::<Dict<'_>>() {
            opts.cancel.check()?;
            let flags = annot.get::<u32>(F).unwrap_or(0);
            if flags & (ANNOTATION_HIDDEN | ANNOTATION_NO_VIEW) != 0 {
                continue;
            }
            if annot.get::<PdfRect>(RECT).is_none() {
                continue;
            }
            if let Some(ap_stream) = resolve_annotation_ap(&annot)
                && ap_stream.dict().get::<Name<'_>>(SUBTYPE).as_deref() == Some(b"Form")
                && ap_stream.dict().get::<[f32; 4]>(BBOX).is_some()
            {
                let has_oc = prewalk.ocg.begin_xobject_oc(ap_stream.dict());
                if prewalk.ocg.is_visible() {
                    enter_form_stream(
                        &ap_stream,
                        resources,
                        &mut prewalk,
                        &mut active_forms,
                        None,
                        opts,
                    )?;
                }
                if has_oc {
                    prewalk.ocg.end();
                }
            }
        }
    }

    Ok(prewalk)
}

fn resolve_annotation_ap<'a>(annot: &Dict<'a>) -> Option<Stream<'a>> {
    match annot.get::<Dict<'_>>(AP)?.get::<Object<'_>>(N)? {
        Object::Stream(stream) => Some(stream),
        Object::Dict(states) => annot
            .get::<Name<'_>>(AS)
            .and_then(|state| states.get::<Stream<'_>>(state))
            .or_else(|| states.get::<Stream<'_>>(b"Off")),
        _ => None,
    }
}

fn walk_ops<'a>(
    mut ops: TypedIter<'_>,
    resources: &Resources<'a>,
    prewalk: &mut StreamPrewalk,
    active_forms: &mut ActiveForms,
    inherited_font: Option<usize>,
    opts: &ImportOptions,
) -> Result<(), IoError> {
    let mut font_stack: Vec<Option<usize>> = vec![inherited_font];
    let mut font_cache: BTreeMap<Vec<u8>, Option<usize>> = BTreeMap::new();

    while let Some(op) = ops.next() {
        prewalk.record_op(opts)?;

        match op {
            TypedInstruction::SaveState(_) => {
                if font_stack.len() >= MAX_PDF_STATE_DEPTH {
                    return Err(IoError::LimitExceeded(format!(
                        "PDF graphics state depth exceeds {MAX_PDF_STATE_DEPTH}"
                    )));
                }
                let top = font_stack.last().copied().flatten();
                font_stack.push(top);
            }
            TypedInstruction::RestoreState(_) => {
                if font_stack.len() > 1 {
                    font_stack.pop();
                }
            }
            TypedInstruction::TextFont(tf) => {
                let key = tf.0.as_ref();
                let font_idx = if let Some(&cached) = font_cache.get(key) {
                    cached
                } else {
                    let resolved = resources
                        .get_font(tf.0)
                        .map(|dict| prewalk.resolve_font_idx(&dict));
                    font_cache.insert(key.to_vec(), resolved);
                    resolved
                };
                if let Some(top) = font_stack.last_mut() {
                    *top = font_idx;
                }
            }
            TypedInstruction::BeginMarkedContent(_)
            | TypedInstruction::MarkedContentPoint(_)
            | TypedInstruction::MarkedContentPointWithProperties(_) => {
                if matches!(op, TypedInstruction::BeginMarkedContent(_)) {
                    prewalk.ocg.begin_plain();
                }
            }
            TypedInstruction::BeginMarkedContentWithProperties(bdc) => {
                prewalk.ocg.begin_with_props(bdc.1, resources);
            }
            TypedInstruction::EndMarkedContent(_) => {
                prewalk.ocg.end();
            }
            TypedInstruction::ShowText(s) => {
                let font_idx = font_stack.last().copied().flatten();
                record_text_op(prewalk, font_idx, s.0.as_bytes())?;
            }
            TypedInstruction::NextLineAndShowText(s) => {
                let font_idx = font_stack.last().copied().flatten();
                record_text_op(prewalk, font_idx, s.0.as_bytes())?;
            }
            TypedInstruction::ShowTextWithParameters(s) => {
                let font_idx = font_stack.last().copied().flatten();
                record_text_op(prewalk, font_idx, s.2.as_bytes())?;
            }
            TypedInstruction::ShowTexts(arr) => {
                let font_idx = font_stack.last().copied().flatten();
                let mut combined = Vec::new();
                for obj in arr.0.iter::<Object<'_>>() {
                    if let Object::String(text) = obj
                        && (font_idx.is_some() || text.as_bytes().is_ascii())
                    {
                        let codes = decode_raw_codes(prewalk, font_idx, text.as_bytes());
                        combined.extend(codes);
                    }
                }
                prewalk.push_text_op(font_idx, combined)?;
            }
            TypedInstruction::XObject(xo) => {
                if let Some(obj_ref) = resources.x_objects.get_ref(xo.0)
                    && active_forms
                        .obj_ids
                        .contains(&(obj_ref.obj_number, obj_ref.gen_number))
                {
                    return Err(IoError::LimitExceeded(
                        "cyclic PDF Form XObject reference detected".to_owned(),
                    ));
                }
                if let Some(stream) = resources.get_x_object(xo.0)
                    && stream.dict().get::<Name<'_>>(SUBTYPE).as_deref() == Some(b"Form")
                    && stream.dict().get::<[f32; 4]>(BBOX).is_some()
                {
                    let has_oc = prewalk.ocg.begin_xobject_oc(stream.dict());
                    if prewalk.ocg.is_visible() {
                        let cur_font = font_stack.last().copied().flatten();
                        enter_form_stream(
                            &stream,
                            resources,
                            prewalk,
                            active_forms,
                            cur_font,
                            opts,
                        )?;
                    }
                    if has_oc {
                        prewalk.ocg.end();
                    }
                }
            }
            _ => {}
        }
    }

    Ok(())
}

fn enter_form_stream<'a>(
    stream: &Stream<'a>,
    parent_resources: &Resources<'a>,
    prewalk: &mut StreamPrewalk,
    active_forms: &mut ActiveForms,
    inherited_font: Option<usize>,
    opts: &ImportOptions,
) -> Result<(), IoError> {
    let key = stream.cache_key();
    if active_forms.cache_keys.contains(&key) {
        return Err(IoError::LimitExceeded(
            "cyclic PDF Form XObject reference detected".to_owned(),
        ));
    }
    if active_forms.cache_keys.len() >= MAX_PDF_FORM_DEPTH {
        return Err(IoError::LimitExceeded(format!(
            "PDF Form XObject nesting depth exceeds {MAX_PDF_FORM_DEPTH}"
        )));
    }
    prewalk.record_form_entry()?;
    let Ok(decoded) = stream.decoded_data() else {
        return Ok(());
    };
    let form_resources = stream.dict().get::<Dict<'a>>(RESOURCES).map(Resources::new);
    let res_ref = form_resources.as_ref().unwrap_or(parent_resources);

    active_forms.cache_keys.push(key);
    let pushed_id = stream
        .dict()
        .obj_id()
        .map(|id| (id.obj_number, id.gen_number));
    if let Some(id) = pushed_id {
        active_forms.obj_ids.push(id);
    }
    let res = walk_ops(
        TypedIter::new(decoded.as_ref()),
        res_ref,
        prewalk,
        active_forms,
        inherited_font,
        opts,
    );
    if pushed_id.is_some() {
        active_forms.obj_ids.pop();
    }
    active_forms.cache_keys.pop();
    res
}

fn record_text_op(
    prewalk: &mut StreamPrewalk,
    font_idx: Option<usize>,
    bytes: &[u8],
) -> Result<(), IoError> {
    if !prewalk.ocg.is_visible() || (font_idx.is_none() && !bytes.is_ascii()) {
        return Ok(());
    }
    let codes = decode_raw_codes(prewalk, font_idx, bytes);
    prewalk.push_text_op(font_idx, codes)
}

fn decode_raw_codes(prewalk: &StreamPrewalk, font_idx: Option<usize>, bytes: &[u8]) -> Vec<u32> {
    let Some(decoder) = font_idx.and_then(|idx| prewalk.fonts.get(idx)) else {
        return bytes.iter().copied().map(u32::from).collect();
    };
    let mut codes = Vec::new();
    let mut offset = 0_usize;
    while let Some((code, len)) = decoder.read_code(bytes, offset) {
        codes.push(code);
        offset = offset.saturating_add(len.max(1));
    }
    codes
}

#[derive(Debug, Clone, PartialEq)]
struct FillRunSignature {
    glyph_count: usize,
    first_coeffs: [u64; 6],
    codes: Vec<u32>,
}

struct MarkedContentFrame {
    actual_text: Option<String>,
    glyph_bounds: Option<(f64, f64, f64, f64)>,
    baseline_y: f64,
    font_size_pt: f64,
    font_family: String,
    bold: bool,
    italic: bool,
    color: Rgba8,
    path_bounds: Option<(f64, f64, f64, f64)>,
    path_color: Rgba8,
}

impl MarkedContentFrame {
    fn new(actual_text: Option<String>) -> Self {
        Self {
            actual_text,
            glyph_bounds: None,
            baseline_y: 0.0,
            font_size_pt: 0.0,
            font_family: "Calibri".to_owned(),
            bold: false,
            italic: false,
            color: Rgba8::BLACK,
            path_bounds: None,
            path_color: Rgba8::BLACK,
        }
    }

    fn record_glyph_box(
        &mut self,
        bounds: (f64, f64, f64, f64, f64),
        font_size_pt: f64,
        font_family: String,
        bold: bool,
        italic: bool,
        color: Rgba8,
    ) {
        let (gx0, gy0, gx1, gy1, base_y) = bounds;
        if let Some((bx0, by0, bx1, by1)) = self.glyph_bounds.as_mut() {
            *bx0 = bx0.min(gx0);
            *by0 = by0.min(gy0);
            *bx1 = bx1.max(gx1);
            *by1 = by1.max(gy1);
        } else {
            self.glyph_bounds = Some((gx0, gy0, gx1, gy1));
            self.baseline_y = base_y;
            self.font_size_pt = font_size_pt;
            self.font_family = font_family;
            self.bold = bold;
            self.italic = italic;
            self.color = color;
        }
    }

    fn record_path_rect(&mut self, rect: Rect, color: Rgba8) {
        if self.glyph_bounds.is_some()
            || color.a == 0
            || !rect.is_finite()
            || rect.width() <= 0.0
            || rect.height() <= 0.0
        {
            return;
        }
        if let Some((bx0, by0, bx1, by1)) = self.path_bounds.as_mut() {
            *bx0 = bx0.min(rect.x0);
            *by0 = by0.min(rect.y0);
            *bx1 = bx1.max(rect.x1);
            *by1 = by1.max(rect.y1);
        } else {
            self.path_bounds = Some((rect.x0, rect.y0, rect.x1, rect.y1));
            self.path_color = color;
        }
    }

    fn into_span(self, preceded_by_space: bool) -> Option<ExtractedGlyphSpan> {
        let text = self.actual_text?;
        if let Some((x0, y0, x1, y1)) = self.glyph_bounds {
            return Some(ExtractedGlyphSpan {
                text,
                x0,
                y0,
                x1,
                y1,
                baseline_y: self.baseline_y,
                font_size_pt: self.font_size_pt.max(1.0),
                font_family: self.font_family,
                bold: self.bold,
                italic: self.italic,
                color: self.color,
                preceded_by_space,
            });
        }
        let (x0, y0, x1, y1) = self.path_bounds?;
        let font_size_pt = (y1 - y0).clamp(6.0, 144.0);
        let baseline_y = y1 - 0.15 * font_size_pt;
        Some(ExtractedGlyphSpan {
            text,
            x0,
            y0,
            x1,
            y1,
            baseline_y,
            font_size_pt,
            font_family: "Calibri".to_owned(),
            bold: false,
            italic: false,
            color: self.path_color,
            preceded_by_space,
        })
    }
}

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
    pending_space: Option<(f64, f64, f64)>,
    marked_content_stack: Vec<MarkedContentFrame>,
    marked_content_overflow: usize,
    alpha_stack: Vec<f32>,
    last_fill_sig: Option<FillRunSignature>,
    spans: Vec<ExtractedGlyphSpan>,
    rules: Vec<ExtractedRule>,
    images: Vec<ExtractedImage>,
    error: Option<IoError>,
}

impl<'p> PdfExtractDevice<'p> {
    fn new(
        page_index: usize,
        prewalk: &'p StreamPrewalk,
        max_media_bytes: usize,
        total_text_bytes: usize,
        global_image_count: usize,
        total_media_bytes: usize,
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
            pending_space: None,
            marked_content_stack: Vec::new(),
            marked_content_overflow: 0,
            alpha_stack: Vec::new(),
            last_fill_sig: None,
            spans: Vec::new(),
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

    fn set_pending_space(&mut self, baseline_y: f64, x0: f64, font_size_pt: f64) {
        self.pending_space = Some((baseline_y, x0, font_size_pt));
    }

    fn take_pending_space(&mut self, baseline_y: f64, gx0: f64, font_size_pt: f64) -> bool {
        let Some((sp_base, sp_x0, sp_fs)) = self.pending_space.take() else {
            return false;
        };
        let max_fs = sp_fs.max(font_size_pt).max(1.0);
        (baseline_y - sp_base).abs() <= BASELINE_SPAN_RATIO * max_fs && gx0 >= sp_x0 - 0.25 * max_fs
    }

    fn current_group_opacity(&self) -> f32 {
        self.alpha_stack
            .iter()
            .copied()
            .fold(1.0_f32, |acc, a| (acc * a).clamp(0.0, 1.0))
    }

    fn match_text_op_font(&mut self, run_codes: &[u32]) -> Option<&PdfFontDecoder> {
        let end = self
            .prewalk
            .text_ops
            .len()
            .min(self.op_cursor + MAX_TEXT_OP_LOOKAHEAD);
        for idx in self.op_cursor..end {
            if self.prewalk.text_ops[idx].codes == run_codes {
                self.op_cursor = idx + 1;
                return self.prewalk.text_ops[idx]
                    .font_idx
                    .and_then(|fi| self.prewalk.fonts.get(fi));
            }
        }
        None
    }

    fn consume_invisible_text_op(&mut self, glyph_run: &GlyphRun<'_, '_>) {
        let run_codes: Vec<u32> = glyph_run.glyphs().iter().map(|g| g.char_code()).collect();
        if !run_codes.is_empty() {
            let _ = self.match_text_op_font(&run_codes);
        }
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

    fn push_span(&mut self, span: ExtractedGlyphSpan) {
        self.total_text_bytes = self.total_text_bytes.saturating_add(span.text.len());
        if self.total_text_bytes > MAX_PDF_TEXT_BYTES {
            self.error = Some(IoError::LimitExceeded(format!(
                "PDF extracted text bytes exceed {MAX_PDF_TEXT_BYTES}"
            )));
            return;
        }
        self.spans.push(span);
    }

    fn append_glyph_run(&mut self, glyph_run: &GlyphRun<'_, '_>, props: &DrawProps<'_>) {
        let run_codes: Vec<u32> = glyph_run.glyphs().iter().map(|g| g.char_code()).collect();
        let matched_font = self.match_text_op_font(&run_codes).cloned();
        let color = paint_to_rgba(&props.paint, self.current_group_opacity());
        if color.a == 0 {
            return;
        }

        if let Some(frame_idx) = self.active_actual_text_index() {
            self.record_glyph_run_in_actual_text(
                frame_idx,
                glyph_run,
                props,
                matched_font.as_ref(),
                color,
            );
            return;
        }

        let mut open_span: Option<ExtractedGlyphSpan> = None;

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

            let Some(text) = decode_glyph_unicode(glyph, matched_font.as_ref()) else {
                continue;
            };

            let bounds = glyph_page_bounds(glyph, full_t, font_size_pt);
            let (gx0, gy0, gx1, gy1, baseline_y) = bounds;

            if text.chars().all(char::is_whitespace) {
                if let Some(done) = open_span.take() {
                    self.push_span(done);
                    if self.error.is_some() {
                        return;
                    }
                }
                self.set_pending_space(baseline_y, gx0, font_size_pt);
                continue;
            }

            let preceded_by_space = self.take_pending_space(baseline_y, gx0, font_size_pt);
            let (font_family, bold, italic) = resolve_glyph_style(glyph, matched_font.as_ref());

            if let Some(current) = open_span.as_mut()
                && !preceded_by_space
                && can_merge_into_span(
                    current,
                    &SpanCandidate {
                        gx0,
                        baseline_y,
                        font_size_pt,
                        font_family: &font_family,
                        bold,
                        italic,
                        color,
                    },
                )
            {
                current.text.push_str(&text);
                current.x0 = current.x0.min(gx0);
                current.y0 = current.y0.min(gy0);
                current.x1 = current.x1.max(gx1);
                current.y1 = current.y1.max(gy1);
            } else {
                if let Some(done) = open_span.take() {
                    self.push_span(done);
                    if self.error.is_some() {
                        return;
                    }
                }
                open_span = Some(ExtractedGlyphSpan {
                    text,
                    x0: gx0,
                    y0: gy0,
                    x1: gx1,
                    y1: gy1,
                    baseline_y,
                    font_size_pt,
                    font_family,
                    bold,
                    italic,
                    color,
                    preceded_by_space,
                });
            }
        }

        if let Some(done) = open_span {
            self.push_span(done);
        }
    }

    fn record_glyph_run_in_actual_text(
        &mut self,
        frame_idx: usize,
        glyph_run: &GlyphRun<'_, '_>,
        props: &DrawProps<'_>,
        matched_font: Option<&PdfFontDecoder>,
        color: Rgba8,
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
            let bounds = glyph_page_bounds(glyph, full_t, font_size_pt);
            let (font_family, bold, italic) = resolve_glyph_style(glyph, matched_font);
            if let Some(frame) = self.marked_content_stack.get_mut(frame_idx) {
                frame.record_glyph_box(bounds, font_size_pt, font_family, bold, italic, color);
            }
        }
    }

    fn check_image_budget(&mut self, width: u32, height: u32) -> bool {
        if self.global_image_count >= MAX_PDF_IMAGES {
            self.dropped_images = self.dropped_images.saturating_add(1);
            return false;
        }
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
        if let Some(frame_idx) = self.active_actual_text_index()
            && !matches!(draw_mode, DrawMode::Invisible)
        {
            let bbox = (props.transform * path.clone()).bounding_box();
            let color = paint_to_rgba(&props.paint, opacity);
            if let Some(frame) = self.marked_content_stack.get_mut(frame_idx) {
                frame.record_path_rect(bbox, color);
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
        self.marked_content_stack
            .push(MarkedContentFrame::new(actual_text));
    }

    fn end_marked_content(&mut self) {
        if self.marked_content_overflow > 0 {
            self.marked_content_overflow -= 1;
            return;
        }
        let Some(frame) = self.marked_content_stack.pop() else {
            return;
        };
        if self.active_actual_text_index().is_some() || frame.actual_text.is_none() {
            return;
        }
        let is_ws = frame
            .actual_text
            .as_deref()
            .is_some_and(|t| !t.is_empty() && t.chars().all(char::is_whitespace));
        if is_ws {
            if let Some((gx0, _, _, _)) = frame.glyph_bounds {
                self.set_pending_space(frame.baseline_y, gx0, frame.font_size_pt.max(1.0));
            } else if let Some((px0, py0, _, py1)) = frame.path_bounds {
                let fs = (py1 - py0).clamp(6.0, 144.0);
                let base_y = py1 - 0.15 * fs;
                self.set_pending_space(base_y, px0, fs);
            }
            return;
        }
        let Some(mut span) = frame.into_span(false) else {
            return;
        };
        if !span.text.is_empty() {
            span.preceded_by_space =
                self.take_pending_space(span.baseline_y, span.x0, span.font_size_pt);
            self.push_span(span);
        }
    }

    fn push_clip_path(&mut self, _: &ClipPath) {
        self.last_fill_sig = None;
    }

    fn push_transparency_group(&mut self, opacity: f32, _: Option<SoftMask<'a>>, _: BlendMode) {
        self.last_fill_sig = None;
        self.alpha_stack.push(opacity.clamp(0.0, 1.0));
    }

    fn pop_clip(&mut self) {
        self.last_fill_sig = None;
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
        if matches!(draw_mode, DrawMode::Invisible) {
            self.consume_invisible_text_op(glyph_run);
            self.last_fill_sig = None;
            return;
        }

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

        self.append_glyph_run(glyph_run, &props);
    }

    fn draw_image(&mut self, image: Image<'a, '_>, props: ImageDrawProps<'a>) {
        self.last_fill_sig = None;
        if self.error.is_some() || self.current_group_opacity() <= 0.01 {
            return;
        }
        let decl_w = image.width();
        let decl_h = image.height();
        if !self.check_image_budget(decl_w, decl_h) {
            return;
        }
        let page_rect = props.transform.transform_rect_bbox(Rect::new(
            0.0,
            0.0,
            f64::from(decl_w),
            f64::from(decl_h),
        ));
        if !page_rect.is_finite() || page_rect.width() <= 0.0 || page_rect.height() <= 0.0 {
            return;
        }

        match image {
            Image::Raster(raster) => {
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
                        if let Some(png) = encode_raster_png(img_data, alpha) {
                            decoded_result = Some((w, h, png));
                        }
                    },
                    None,
                );
                if let Some((w, h)) = dim_err {
                    let _ = self.check_image_budget(w, h);
                    return;
                }
                if let Some((w, h, png)) = decoded_result {
                    self.record_encoded_image(page_rect, w, h, png);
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
                    let _ = self.check_image_budget(w, h);
                    return;
                }
                if let Some((w, h, png)) = decoded_result {
                    self.record_encoded_image(page_rect, w, h, png);
                }
            }
        }
    }
}

fn build_fill_signature(glyph_run: &GlyphRun<'_, '_>) -> Option<FillRunSignature> {
    let first = glyph_run.glyphs().first()?;
    let coeffs = first.transform().as_coeffs();
    Some(FillRunSignature {
        glyph_count: glyph_run.glyphs().len(),
        first_coeffs: coeffs.map(f64::to_bits),
        codes: glyph_run.glyphs().iter().map(|g| g.char_code()).collect(),
    })
}

fn decode_glyph_unicode(
    glyph: &Glyph<'_>,
    matched_font: Option<&PdfFontDecoder>,
) -> Option<String> {
    let from_hayro = match glyph.as_unicode() {
        Some(BfString::Char(ch)) if ch != '\0' => Some(ch.to_string()),
        Some(BfString::String(s)) if !s.is_empty() && !s.contains('\0') => Some(s),
        _ => None,
    };
    from_hayro.or_else(|| matched_font.and_then(|f| f.decode_code(glyph.char_code())))
}

fn glyph_page_bounds(
    glyph: &Glyph<'_>,
    full_t: Affine,
    font_size_pt: f64,
) -> (f64, f64, f64, f64, f64) {
    let origin = full_t * Point::ZERO;
    let adv_raw = match glyph {
        Glyph::Outline(og) => og.advance_width(),
        Glyph::Type3(t3) => t3.advance_width(),
    };
    let adv_em = adv_raw
        .filter(|w| w.is_finite() && *w >= 0.0)
        .map_or(500.0, f64::from)
        .min(3000.0);

    let end_origin = full_t * Point::new(adv_em, 0.0);
    let top_left = full_t * Point::new(0.0, 800.0);
    let bot_right = full_t * Point::new(adv_em, -200.0);

    let x0 = origin.x.min(end_origin.x).min(top_left.x).min(bot_right.x);
    let x1 = origin.x.max(end_origin.x).max(top_left.x).max(bot_right.x);
    let y0 = top_left
        .y
        .min(bot_right.y)
        .min(origin.y - 0.8 * font_size_pt);
    let y1 = top_left
        .y
        .max(bot_right.y)
        .max(origin.y + 0.2 * font_size_pt);

    (x0, y0, x1.max(x0), y1.max(y0), origin.y)
}

fn resolve_glyph_style(
    glyph: &Glyph<'_>,
    matched_font: Option<&PdfFontDecoder>,
) -> (String, bool, bool) {
    if let Glyph::Outline(og) = glyph
        && let Some(fd) = og.font_data()
    {
        let raw_ps = fd.postscript_name.as_deref().unwrap_or("");
        let (name_bold, name_italic) = infer_style_from_font_name(raw_ps);
        let family = if let Some(mf) = matched_font {
            mf.meta.family.clone()
        } else if !raw_ps.is_empty() {
            normalize_font_family(raw_ps)
        } else {
            "Calibri".to_owned()
        };
        let bold = fd.weight.is_some_and(|w| w >= 600)
            || name_bold
            || matched_font.is_some_and(|m| m.meta.bold);
        let italic = fd.is_italic || name_italic || matched_font.is_some_and(|m| m.meta.italic);
        return (family, bold, italic);
    }

    if let Some(mf) = matched_font {
        return (mf.meta.family.clone(), mf.meta.bold, mf.meta.italic);
    }

    ("Calibri".to_owned(), false, false)
}

struct SpanCandidate<'a> {
    gx0: f64,
    baseline_y: f64,
    font_size_pt: f64,
    font_family: &'a str,
    bold: bool,
    italic: bool,
    color: Rgba8,
}

fn can_merge_into_span(current: &ExtractedGlyphSpan, next: &SpanCandidate<'_>) -> bool {
    if current.bold != next.bold
        || current.italic != next.italic
        || current.color != next.color
        || current.font_family != next.font_family
        || (current.font_size_pt - next.font_size_pt).abs() > 0.4
    {
        return false;
    }
    if (next.baseline_y - current.baseline_y).abs() > BASELINE_SPAN_RATIO * next.font_size_pt {
        return false;
    }
    let gap = next.gx0 - current.x1;
    gap <= SPACE_GAP_RATIO * next.font_size_pt
        && next.gx0 >= current.x0 - BACKWARD_SPAN_RATIO * next.font_size_pt
}

fn paint_to_rgba(paint: &Paint<'_>, group_opacity: f32) -> Rgba8 {
    match paint {
        Paint::Color(color) => {
            let [r, g, b, a] = color.to_rgba().to_rgba8();
            let eff_a = (f32::from(a) * group_opacity).round().clamp(0.0, 255.0) as u8;
            Rgba8::rgba(r, g, b, eff_a)
        }
        Paint::Pattern(_) => {
            let eff_a = (255.0 * group_opacity).round().clamp(0.0, 255.0) as u8;
            Rgba8::rgba(0, 0, 0, eff_a)
        }
    }
}

fn extract_rules_from_rect(
    rect: Rect,
    props: DrawProps<'_>,
    draw_mode: &DrawMode,
    group_opacity: f32,
    rules: &mut Vec<ExtractedRule>,
) {
    let color = paint_to_rgba(&props.paint, group_opacity);
    if color.a == 0 {
        return;
    }

    let c = props.transform.as_coeffs();
    let axis_aligned =
        (c[1].abs() < 1e-4 && c[2].abs() < 1e-4) || (c[0].abs() < 1e-4 && c[3].abs() < 1e-4);

    if !axis_aligned {
        extract_rules_from_path(&rect.to_path(0.1), props, draw_mode, group_opacity, rules);
        return;
    }

    let page_rect = props.transform.transform_rect_bbox(rect);
    if !page_rect.is_finite() {
        return;
    }

    match draw_mode {
        DrawMode::Fill(_) => {
            maybe_push_filled_rect_rule(page_rect, color, rules);
        }
        DrawMode::Stroke(sp) => {
            let scale = transform_stroke_scale(props.transform);
            let thickness = (f64::from(sp.line_width) * scale).max(0.25);
            push_rect_stroke_rules(page_rect, thickness, color, rules);
        }
        DrawMode::FillAndStroke(_, sp) => {
            maybe_push_filled_rect_rule(page_rect, color, rules);
            let scale = transform_stroke_scale(props.transform);
            let thickness = (f64::from(sp.line_width) * scale).max(0.25);
            push_rect_stroke_rules(page_rect, thickness, color, rules);
        }
        DrawMode::Invisible => {}
    }
}

fn extract_rules_from_path(
    path: &BezPath,
    props: DrawProps<'_>,
    draw_mode: &DrawMode,
    group_opacity: f32,
    rules: &mut Vec<ExtractedRule>,
) {
    let color = paint_to_rgba(&props.paint, group_opacity);
    if color.a == 0 {
        return;
    }
    let transformed = props.transform * path.clone();

    match draw_mode {
        DrawMode::Fill(_) => {
            if is_axis_aligned_rect_path(&transformed) {
                let bbox = transformed.bounding_box();
                maybe_push_filled_rect_rule(bbox, color, rules);
            }
        }
        DrawMode::Stroke(sp) => {
            let thickness =
                (f64::from(sp.line_width) * transform_stroke_scale(props.transform)).max(0.25);
            push_path_stroke_rules(&transformed, thickness, color, rules);
        }
        DrawMode::FillAndStroke(_, sp) => {
            if is_axis_aligned_rect_path(&transformed) {
                maybe_push_filled_rect_rule(transformed.bounding_box(), color, rules);
            }
            let thickness =
                (f64::from(sp.line_width) * transform_stroke_scale(props.transform)).max(0.25);
            push_path_stroke_rules(&transformed, thickness, color, rules);
        }
        DrawMode::Invisible => {}
    }
}

fn transform_stroke_scale(transform: Affine) -> f64 {
    let c = transform.as_coeffs();
    let sx = c[0].hypot(c[1]);
    let sy = c[2].hypot(c[3]);
    let avg = 0.5 * (sx + sy);
    if avg.is_finite() && avg > 0.0 {
        avg
    } else {
        1.0
    }
}

fn maybe_push_filled_rect_rule(rect: Rect, color: Rgba8, rules: &mut Vec<ExtractedRule>) {
    if is_near_white(color) {
        return;
    }
    let w = rect.width();
    let h = rect.height();
    if w >= MIN_RULE_LENGTH_PT && h > 0.0 && h <= MAX_RULE_THICKNESS_PT {
        rules.push(ExtractedRule {
            x0: rect.x0,
            y0: rect.y0,
            x1: rect.x1,
            y1: rect.y1,
            horizontal: true,
            thickness_pt: h,
            color,
        });
    } else if h >= MIN_RULE_LENGTH_PT && w > 0.0 && w <= MAX_RULE_THICKNESS_PT {
        rules.push(ExtractedRule {
            x0: rect.x0,
            y0: rect.y0,
            x1: rect.x1,
            y1: rect.y1,
            horizontal: false,
            thickness_pt: w,
            color,
        });
    }
}

fn push_rect_stroke_rules(
    rect: Rect,
    thickness: f64,
    color: Rgba8,
    rules: &mut Vec<ExtractedRule>,
) {
    if thickness > MAX_RULE_THICKNESS_PT {
        return;
    }
    let half = thickness * 0.5;
    if rect.width() >= MIN_RULE_LENGTH_PT {
        rules.push(ExtractedRule {
            x0: rect.x0,
            y0: rect.y0 - half,
            x1: rect.x1,
            y1: rect.y0 + half,
            horizontal: true,
            thickness_pt: thickness,
            color,
        });
        if rect.height() > AXIS_TOLERANCE_PT {
            rules.push(ExtractedRule {
                x0: rect.x0,
                y0: rect.y1 - half,
                x1: rect.x1,
                y1: rect.y1 + half,
                horizontal: true,
                thickness_pt: thickness,
                color,
            });
        }
    }
    if rect.height() >= MIN_RULE_LENGTH_PT {
        rules.push(ExtractedRule {
            x0: rect.x0 - half,
            y0: rect.y0,
            x1: rect.x0 + half,
            y1: rect.y1,
            horizontal: false,
            thickness_pt: thickness,
            color,
        });
        if rect.width() > AXIS_TOLERANCE_PT {
            rules.push(ExtractedRule {
                x0: rect.x1 - half,
                y0: rect.y0,
                x1: rect.x1 + half,
                y1: rect.y1,
                horizontal: false,
                thickness_pt: thickness,
                color,
            });
        }
    }
}

fn push_path_stroke_rules(
    path: &BezPath,
    thickness: f64,
    color: Rgba8,
    rules: &mut Vec<ExtractedRule>,
) {
    if thickness > MAX_RULE_THICKNESS_PT {
        return;
    }
    let mut start_pt: Option<Point> = None;
    let mut cur_pt: Option<Point> = None;

    for el in path.elements() {
        match *el {
            PathEl::MoveTo(pt) => {
                start_pt = Some(pt);
                cur_pt = Some(pt);
            }
            PathEl::LineTo(pt) => {
                if let Some(prev) = cur_pt {
                    maybe_push_segment_rule(prev, pt, thickness, color, rules);
                }
                cur_pt = Some(pt);
            }
            PathEl::ClosePath => {
                if let (Some(prev), Some(start)) = (cur_pt, start_pt) {
                    maybe_push_segment_rule(prev, start, thickness, color, rules);
                }
                cur_pt = start_pt;
            }
            PathEl::QuadTo(_, p2) => {
                cur_pt = Some(p2);
            }
            PathEl::CurveTo(_, _, p3) => {
                cur_pt = Some(p3);
            }
        }
    }
}

fn maybe_push_segment_rule(
    p0: Point,
    p1: Point,
    thickness: f64,
    color: Rgba8,
    rules: &mut Vec<ExtractedRule>,
) {
    if !p0.x.is_finite() || !p0.y.is_finite() || !p1.x.is_finite() || !p1.y.is_finite() {
        return;
    }
    let dx = (p1.x - p0.x).abs();
    let dy = (p1.y - p0.y).abs();
    let half = thickness * 0.5;
    if dy <= AXIS_TOLERANCE_PT && dx >= MIN_RULE_LENGTH_PT {
        let mid_y = 0.5 * (p0.y + p1.y);
        rules.push(ExtractedRule {
            x0: p0.x.min(p1.x),
            y0: mid_y - half,
            x1: p0.x.max(p1.x),
            y1: mid_y + half,
            horizontal: true,
            thickness_pt: thickness,
            color,
        });
    } else if dx <= AXIS_TOLERANCE_PT && dy >= MIN_RULE_LENGTH_PT {
        let mid_x = 0.5 * (p0.x + p1.x);
        rules.push(ExtractedRule {
            x0: mid_x - half,
            y0: p0.y.min(p1.y),
            x1: mid_x + half,
            y1: p0.y.max(p1.y),
            horizontal: false,
            thickness_pt: thickness,
            color,
        });
    }
}

fn is_axis_aligned_rect_path(path: &BezPath) -> bool {
    let points: [Point; 5] = match path.elements() {
        [
            PathEl::MoveTo(a),
            PathEl::LineTo(b),
            PathEl::LineTo(c),
            PathEl::LineTo(d),
            PathEl::ClosePath,
        ] => [*a, *b, *c, *d, *a],
        [
            PathEl::MoveTo(a),
            PathEl::LineTo(b),
            PathEl::LineTo(c),
            PathEl::LineTo(d),
            PathEl::LineTo(e),
        ] if (a.x - e.x).abs() <= AXIS_TOLERANCE_PT && (a.y - e.y).abs() <= AXIS_TOLERANCE_PT => {
            [*a, *b, *c, *d, *e]
        }
        _ => return false,
    };

    let mut prev_horiz: Option<bool> = None;
    for edge in points.windows(2) {
        let is_horiz = (edge[0].y - edge[1].y).abs() <= AXIS_TOLERANCE_PT;
        let is_vert = (edge[0].x - edge[1].x).abs() <= AXIS_TOLERANCE_PT;
        if is_horiz == is_vert || prev_horiz == Some(is_horiz) {
            return false;
        }
        prev_horiz = Some(is_horiz);
    }
    true
}

const fn is_near_white(color: Rgba8) -> bool {
    color.r >= 250 && color.g >= 250 && color.b >= 250
}

fn encode_raster_png(img_data: ImageData, alpha: Option<LumaData>) -> Option<Vec<u8>> {
    match (img_data, alpha) {
        (ImageData::Rgb(rgb), None) => {
            encode_png_buffer(&rgb.data, rgb.width, rgb.height, ColorType::Rgb8)
        }
        (ImageData::Rgb(rgb), Some(mask)) => {
            let rgba = interleave_rgb_alpha(&rgb.data, rgb.width, rgb.height, &mask)?;
            encode_png_buffer(&rgba, rgb.width, rgb.height, ColorType::Rgba8)
        }
        (ImageData::Luma(luma), None) => {
            encode_png_buffer(&luma.data, luma.width, luma.height, ColorType::L8)
        }
        (ImageData::Luma(luma), Some(mask)) => {
            let rgba = interleave_luma_alpha(&luma.data, luma.width, luma.height, &mask)?;
            encode_png_buffer(&rgba, luma.width, luma.height, ColorType::Rgba8)
        }
    }
}

fn encode_stencil_png(mask: &LumaData, color: Rgba8) -> Option<Vec<u8>> {
    let pixel_count = usize::try_from(mask.width)
        .ok()?
        .checked_mul(usize::try_from(mask.height).ok()?)?;
    if mask.data.len() != pixel_count {
        return None;
    }
    let mut rgba = Vec::with_capacity(pixel_count.checked_mul(4)?);
    let base_alpha = u16::from(color.a);
    for &m in &mask.data {
        let a = ((u16::from(m) * base_alpha) / 255) as u8;
        rgba.extend_from_slice(&[color.r, color.g, color.b, a]);
    }
    encode_png_buffer(&rgba, mask.width, mask.height, ColorType::Rgba8)
}

fn interleave_rgb_alpha(rgb: &[u8], width: u32, height: u32, mask: &LumaData) -> Option<Vec<u8>> {
    let w = usize::try_from(width).ok()?;
    let h = usize::try_from(height).ok()?;
    let pixel_count = w.checked_mul(h)?;
    if rgb.len() != pixel_count.checked_mul(3)? {
        return None;
    }
    let mut out = Vec::with_capacity(pixel_count.checked_mul(4)?);
    if mask.width == width && mask.height == height && mask.data.len() == pixel_count {
        for (px, &a) in rgb.as_chunks::<3>().0.iter().zip(&mask.data) {
            out.extend_from_slice(&[px[0], px[1], px[2], a]);
        }
        return Some(out);
    }

    let mw = usize::try_from(mask.width).ok()?.max(1);
    let mh = usize::try_from(mask.height).ok()?.max(1);
    let has_valid_mask =
        mask.width > 0 && mask.height > 0 && mask.data.len() == mw.saturating_mul(mh);
    for y in 0..h {
        let my = if has_valid_mask { (y * mh) / h } else { 0 };
        for x in 0..w {
            let idx = (y * w + x) * 3;
            let a = if has_valid_mask {
                let mx = (x * mw) / w;
                mask.data[my * mw + mx]
            } else {
                255
            };
            out.extend_from_slice(&[rgb[idx], rgb[idx + 1], rgb[idx + 2], a]);
        }
    }
    Some(out)
}

fn interleave_luma_alpha(luma: &[u8], width: u32, height: u32, mask: &LumaData) -> Option<Vec<u8>> {
    let w = usize::try_from(width).ok()?;
    let h = usize::try_from(height).ok()?;
    let pixel_count = w.checked_mul(h)?;
    if luma.len() != pixel_count {
        return None;
    }
    let mw = usize::try_from(mask.width).ok()?.max(1);
    let mh = usize::try_from(mask.height).ok()?.max(1);
    let has_valid_mask =
        mask.width > 0 && mask.height > 0 && mask.data.len() == mw.saturating_mul(mh);
    let mut out = Vec::with_capacity(pixel_count.checked_mul(4)?);
    for y in 0..h {
        let my = if has_valid_mask { (y * mh) / h } else { 0 };
        for x in 0..w {
            let g = luma[y * w + x];
            let a = if has_valid_mask {
                let mx = (x * mw) / w;
                mask.data[my * mw + mx]
            } else {
                255
            };
            out.extend_from_slice(&[g, g, g, a]);
        }
    }
    Some(out)
}

fn encode_png_buffer(
    pixels: &[u8],
    width: u32,
    height: u32,
    color_type: ColorType,
) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    let encoder =
        PngEncoder::new_with_quality(&mut out, CompressionType::Default, FilterType::Adaptive);
    encoder
        .write_image(pixels, width, height, color_type.into())
        .ok()?;
    Some(out)
}

#[cfg(test)]
mod tests;
