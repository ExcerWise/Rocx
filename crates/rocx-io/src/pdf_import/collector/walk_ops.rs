use std::sync::Arc;

use super::PageMarks;
use super::{
    ANNOTATION_HIDDEN, ANNOTATION_NO_VIEW, ANNOTS, AP, AS, AXIS_TOLERANCE_PT, ActiveForms, Affine,
    Array, BACKWARD_SPAN_RATIO, BASELINE_SPAN_RATIO, BBOX, BTreeMap, BTreeSet, BezPath, BfString,
    CacheKey, CollectorBudgets, ColorType, CompressionType, Context, Dict, DrawMode, DrawProps,
    ExtractedGlyphSpan, ExtractedPage, ExtractedRule, F, FillRunSignature, FilterType, Glyph,
    GlyphRun, ImageData, ImageEncoder, ImportOptions, InterpreterCache, InterpreterSettings,
    IoError, LumaData, MAX_PDF_FORM_DEPTH, MAX_PDF_STATE_DEPTH, MAX_RULE_THICKNESS_PT,
    MIN_RULE_LENGTH_PT, N, Name, Object, OcgTracker, Page, Paint, PathEl, Pdf, PdfExtractDevice,
    PdfFontDecoder, PdfRect, PngEncoder, Point, RECT, RESOURCES, Rect, Resources, Rgba8,
    SPACE_GAP_RATIO, SUBTYPE, Shape, SpanCandidate, Stream, StreamPrewalk, TypedInstruction,
    TypedIter, infer_style_from_font_name, interpret_page, normalize_font_family,
};

pub(super) fn apply_ocg_toggle_array(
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
) -> Result<(Vec<ExtractedPage>, usize, Vec<PageMarks>), IoError> {
    let pages = pdf.pages();
    let cache = InterpreterCache::new();
    let settings = InterpreterSettings::default();
    let mut budgets = CollectorBudgets {
        remaining_mark_items: crate::pdf_import::tagged::MAX_STRUCTURE_NODES,
        max_media_bytes: opts
            .limits
            .max_memory_bytes
            .min(opts.limits.max_package_bytes),
        total_text_bytes: 0,
        global_image_count: 0,
        total_media_bytes: 0,
        dropped_images: 0,
        doc_images: BTreeMap::new(),
        doc_image_cache_bytes: 0,
    };

    let inactive_ocgs = OcgTracker::collect_inactive_ocgs(pdf.xref());
    let mut doc_fonts: BTreeMap<u128, Arc<PdfFontDecoder>> = BTreeMap::new();
    let mut marks = Vec::with_capacity(pages.len());
    let mut extracted = Vec::with_capacity(pages.len());
    for (page_index, page) in pages.iter().enumerate() {
        opts.cancel.check()?;
        let (page_out, page_marks) = extract_single_page(
            page_index,
            page,
            pdf,
            &cache,
            &settings,
            opts,
            &mut budgets,
            &inactive_ocgs,
            &mut doc_fonts,
        )?;
        extracted.push(page_out);
        marks.push(page_marks);
    }

    Ok((extracted, budgets.dropped_images, marks))
}

#[allow(clippy::too_many_arguments)]
pub(super) fn extract_single_page<'a>(
    page_index: usize,
    page: &Page<'a>,
    pdf: &'a Pdf,
    cache: &InterpreterCache<'a>,
    settings: &InterpreterSettings,
    opts: &ImportOptions,
    budgets: &mut CollectorBudgets,
    inactive_ocgs: &Arc<BTreeSet<(u32, i32)>>,
    doc_fonts: &mut BTreeMap<u128, Arc<PdfFontDecoder>>,
) -> Result<(ExtractedPage, PageMarks), IoError> {
    let prewalk = prewalk_page_streams(page, opts, inactive_ocgs, doc_fonts)?;
    opts.cancel.check()?;

    let (width_f32, height_f32) = page.render_dimensions();
    let width_pt = f64::from(width_f32).max(1.0);
    let height_pt = f64::from(height_f32).max(1.0);
    let initial_transform = Affine::new(page.initial_transform(true).as_coeffs());
    let bbox = Rect::new(0.0, 0.0, width_pt, height_pt);

    let mut context = Context::new(initial_transform, bbox, cache, pdf.xref(), settings.clone());
    let mut device = PdfExtractDevice::new(
        page_index,
        bbox,
        &prewalk,
        budgets.max_media_bytes,
        budgets.total_text_bytes,
        budgets.global_image_count,
        budgets.total_media_bytes,
        &mut budgets.doc_images,
        &mut budgets.doc_image_cache_bytes,
    );

    device.marks.remaining_items = budgets.remaining_mark_items;
    interpret_page(page, &mut context, &mut device);
    budgets.remaining_mark_items = device.marks.remaining_items;
    if let Some(err) = device.error.take() {
        return Err(err);
    }

    budgets.total_text_bytes = device.total_text_bytes;
    budgets.global_image_count = device.global_image_count;
    budgets.total_media_bytes = device.total_media_bytes;
    budgets.dropped_images = budgets.dropped_images.saturating_add(device.dropped_images);

    Ok((
        ExtractedPage {
            page_index,
            width_pt,
            height_pt,
            spans: device.spans,
            rules: device.rules,
            images: device.images,
        },
        device.marks,
    ))
}

pub(super) fn prewalk_page_streams(
    page: &Page<'_>,
    opts: &ImportOptions,
    inactive_ocgs: &Arc<BTreeSet<(u32, i32)>>,
    doc_fonts: &mut BTreeMap<u128, Arc<PdfFontDecoder>>,
) -> Result<StreamPrewalk, IoError> {
    let mut prewalk = StreamPrewalk::new(Arc::clone(inactive_ocgs));
    let mut active_forms = ActiveForms::default();
    let resources = page.resources();

    walk_ops(
        page.typed_operations(),
        resources,
        &mut prewalk,
        doc_fonts,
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
                        doc_fonts,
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

pub(super) fn resolve_annotation_ap<'a>(annot: &Dict<'a>) -> Option<Stream<'a>> {
    match annot.get::<Dict<'_>>(AP)?.get::<Object<'_>>(N)? {
        Object::Stream(stream) => Some(stream),
        Object::Dict(states) => annot
            .get::<Name<'_>>(AS)
            .and_then(|state| states.get::<Stream<'_>>(state))
            .or_else(|| states.get::<Stream<'_>>(b"Off")),
        _ => None,
    }
}

pub(super) fn walk_ops<'a>(
    mut ops: TypedIter<'_>,
    resources: &Resources<'a>,
    prewalk: &mut StreamPrewalk,
    doc_fonts: &mut BTreeMap<u128, Arc<PdfFontDecoder>>,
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
                        .map(|dict| prewalk.resolve_font_idx(&dict, doc_fonts));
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
                            doc_fonts,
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

pub(super) fn enter_form_stream<'a>(
    stream: &Stream<'a>,
    parent_resources: &Resources<'a>,
    prewalk: &mut StreamPrewalk,
    doc_fonts: &mut BTreeMap<u128, Arc<PdfFontDecoder>>,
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
        doc_fonts,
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

pub(super) fn record_text_op(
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

pub(super) fn decode_raw_codes(
    prewalk: &StreamPrewalk,
    font_idx: Option<usize>,
    bytes: &[u8],
) -> Vec<u32> {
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

pub(super) fn build_fill_signature(glyph_run: &GlyphRun<'_, '_>) -> Option<FillRunSignature> {
    let first = glyph_run.glyphs().first()?;
    let coeffs = first.transform().as_coeffs();
    Some(FillRunSignature {
        glyph_count: glyph_run.glyphs().len(),
        first_coeffs: coeffs.map(f64::to_bits),
        codes: glyph_run.glyphs().iter().map(|g| g.char_code()).collect(),
    })
}

pub(super) fn decode_glyph_unicode(
    glyph: &Glyph<'_>,
    matched_font: Option<&PdfFontDecoder>,
) -> Option<String> {
    let from_hayro = match glyph.as_unicode() {
        Some(BfString::Char(ch)) if ch != '\0' => Some(ch.to_string()),
        Some(BfString::String(s)) if !s.is_empty() && !s.contains('\0') => Some(s),
        _ => None,
    };
    from_hayro
        .or_else(|| matched_font.and_then(|f| f.decode_code(glyph.char_code())))
        .map(normalize_single_glyph_rtl_ligature)
}

/// Converts a single glyph's multi-character logical RTL ligature string (e.g. Arabic `لا`
/// from `/ToUnicode <06440627>`) into visual left-to-right order so line-level bidi reordering
/// produces the original logical sequence instead of reversing it.
fn normalize_single_glyph_rtl_ligature(text: String) -> String {
    use unicode_bidi::{BidiClass, bidi_class};

    if text.chars().count() < 2 {
        return text;
    }
    let mut clusters: Vec<(usize, usize, char)> = Vec::new();
    for (idx, ch) in text.char_indices() {
        let end = idx + ch.len_utf8();
        if bidi_class(ch) == BidiClass::NSM
            && let Some(last) = clusters.last_mut()
        {
            last.1 = end;
        } else {
            clusters.push((idx, end, ch));
        }
    }
    if clusters.len() < 2 {
        return text;
    }
    let all_rtl = clusters
        .iter()
        .all(|&(_, _, ch)| matches!(bidi_class(ch), BidiClass::R | BidiClass::AL));
    if !all_rtl {
        return text;
    }
    let mut out = String::with_capacity(text.len());
    for (start, end, _) in clusters.into_iter().rev() {
        out.push_str(&text[start..end]);
    }
    out
}

pub(super) fn classify_vertical_dir(coeffs: [f64; 6]) -> i8 {
    if coeffs[1].abs() > coeffs[0].abs() * 2.0 && coeffs[1].abs() > 1e-6 {
        if coeffs[1] < 0.0 { 1 } else { -1 }
    } else {
        0
    }
}

pub(super) fn space_coords(
    vertical_dir: i8,
    gx0: f64,
    gy0: f64,
    gy1: f64,
    baseline_x: f64,
    baseline_y: f64,
) -> (f64, f64) {
    match vertical_dir {
        0 => (baseline_y, gx0),
        1 => (baseline_x, -gy1),
        _ => (baseline_x, gy0),
    }
}

pub(super) fn glyph_page_bounds(
    glyph: &Glyph<'_>,
    full_t: Affine,
    font_size_pt: f64,
    vertical_dir: i8,
) -> (f64, f64, f64, f64, f64, f64) {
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
    let (y0, y1) = if vertical_dir == 0 {
        (
            top_left
                .y
                .min(bot_right.y)
                .min(origin.y - 0.8 * font_size_pt),
            top_left
                .y
                .max(bot_right.y)
                .max(origin.y + 0.2 * font_size_pt),
        )
    } else {
        (
            origin.y.min(end_origin.y).min(top_left.y).min(bot_right.y),
            origin.y.max(end_origin.y).max(top_left.y).max(bot_right.y),
        )
    };

    (x0, y0, x1.max(x0), y1.max(y0), origin.x, origin.y)
}

pub(super) fn resolve_glyph_style(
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

pub(super) fn can_merge_into_span(current: &ExtractedGlyphSpan, next: &SpanCandidate<'_>) -> bool {
    if current.vertical_dir != next.vertical_dir
        || current.bold != next.bold
        || current.italic != next.italic
        || current.invisible != next.invisible
        || current.color != next.color
        || current.font_family != next.font_family
        || (current.font_size_pt - next.font_size_pt).abs() > 0.4
    {
        return false;
    }
    match next.vertical_dir {
        0 => {
            if (next.baseline_y - current.baseline_y).abs()
                > BASELINE_SPAN_RATIO * next.font_size_pt
            {
                return false;
            }
            let gap = next.gx0 - current.x1;
            gap <= SPACE_GAP_RATIO * next.font_size_pt
                && next.gx0 >= current.x0 - BACKWARD_SPAN_RATIO * next.font_size_pt
        }
        1 => {
            if (next.baseline_x - current.baseline_x).abs()
                > BASELINE_SPAN_RATIO * next.font_size_pt
            {
                return false;
            }
            let gap = current.y0 - next.gy1;
            gap <= SPACE_GAP_RATIO * next.font_size_pt
                && next.gy1 <= current.y1 + BACKWARD_SPAN_RATIO * next.font_size_pt
        }
        _ => {
            if (next.baseline_x - current.baseline_x).abs()
                > BASELINE_SPAN_RATIO * next.font_size_pt
            {
                return false;
            }
            let gap = next.gy0 - current.y1;
            gap <= SPACE_GAP_RATIO * next.font_size_pt
                && next.gy0 >= current.y0 - BACKWARD_SPAN_RATIO * next.font_size_pt
        }
    }
}

pub(super) fn paint_to_rgba(paint: &Paint<'_>, group_opacity: f32) -> Rgba8 {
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

pub(super) fn extract_rules_from_rect(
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

pub(super) fn extract_rules_from_path(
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

pub(super) fn transform_stroke_scale(transform: Affine) -> f64 {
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

pub(super) fn maybe_push_filled_rect_rule(
    rect: Rect,
    color: Rgba8,
    rules: &mut Vec<ExtractedRule>,
) {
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

pub(super) fn push_rect_stroke_rules(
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

pub(super) fn push_path_stroke_rules(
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

pub(super) fn maybe_push_segment_rule(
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

pub(super) fn is_axis_aligned_rect_path(path: &BezPath) -> bool {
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

pub(super) const fn is_near_white(color: Rgba8) -> bool {
    color.r >= 250 && color.g >= 250 && color.b >= 250
}

pub(super) fn encode_raster_png(img_data: ImageData, alpha: Option<LumaData>) -> Option<Vec<u8>> {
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

pub(super) fn encode_stencil_png(mask: &LumaData, color: Rgba8) -> Option<Vec<u8>> {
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

pub(super) fn interleave_rgb_alpha(
    rgb: &[u8],
    width: u32,
    height: u32,
    mask: &LumaData,
) -> Option<Vec<u8>> {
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

pub(super) fn interleave_luma_alpha(
    luma: &[u8],
    width: u32,
    height: u32,
    mask: &LumaData,
) -> Option<Vec<u8>> {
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

pub(super) fn encode_png_buffer(
    pixels: &[u8],
    width: u32,
    height: u32,
    color_type: ColorType,
) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    let encoder = PngEncoder::new_with_quality(&mut out, CompressionType::Fast, FilterType::Sub);
    encoder
        .write_image(pixels, width, height, color_type.into())
        .ok()?;
    Some(out)
}
