use super::{
    Any, BrushSpread, BrushStrokeStyle, DisplayCommand, Fill, FillRule, FontKey, FontRegistry,
    FontVariationCoord, IoError, KrillaBlendMode, KrillaLineCap, KrillaLineJoin, KrillaPaint,
    KrillaStop, KrillaStrokeDash, LayerBlendMode, MAX_BRUSH_STOPS, MAX_CUSTOM_DASH_ELEMENTS,
    MAX_IMAGE_DIMENSION_PX, MAX_PDF_EXPORT_STROKE_WIDTH_PT, MAX_PDF_GLYPHS_PER_PAGE,
    MAX_PDF_PATHS_PER_PAGE, MAX_RASTER_PIXELS, NormalizedF32, PageDisplayList, PageSettings,
    PaintFillRule, PaintGradientStop, Path, PathBuilder, Points, RasterImageData, Rect, Rgba8,
    SQUIGGLE_AMPLITUDE_PT, SpreadMethod, Stroke, StrokeCap, StrokeJoin, Transform, kurbo, rgb,
    stroke_dash_intervals,
};

pub(crate) fn panic_message(payload: &(dyn Any + Send)) -> &str {
    if let Some(msg) = payload.downcast_ref::<&str>() {
        msg
    } else if let Some(msg) = payload.downcast_ref::<String>() {
        msg.as_str()
    } else {
        "unknown panic payload"
    }
}

pub(crate) fn validate_page_settings(
    page: &PageDisplayList,
) -> Result<(f32, f32, PageSettings), IoError> {
    let width_pt = Points::new_finite(page.width_pt)
        .map_err(|err| IoError::PdfExport(err.to_string()))?
        .value();
    let height_pt = Points::new_finite(page.height_pt)
        .map_err(|err| IoError::PdfExport(err.to_string()))?
        .value();

    let (Some(width_f32), Some(height_f32)) =
        (narrow_finite_f32(width_pt), narrow_finite_f32(height_pt))
    else {
        return Err(IoError::PdfExport(format!(
            "page dimensions overflow f32: width_pt={width_pt}, height_pt={height_pt}"
        )));
    };

    let settings = PageSettings::from_wh(width_f32, height_f32).ok_or_else(|| {
        IoError::PdfExport(format!(
            "page dimensions must be finite and positive: width_pt={width_pt}, height_pt={height_pt}"
        ))
    })?;

    Ok((width_f32, height_f32, settings))
}

pub(crate) fn validate_page_complexity(page: &PageDisplayList) -> Result<(), IoError> {
    let mut glyph_count = 0usize;
    let mut path_count = 0usize;
    for cmd in &page.commands {
        match cmd {
            DisplayCommand::DrawGlyphRun { glyphs, .. }
            | DisplayCommand::DrawGlyphRunStyled { glyphs, .. } => {
                glyph_count = glyph_count.saturating_add(glyphs.len());
            }
            DisplayCommand::DrawGlyphRunVariable(run) => {
                glyph_count = glyph_count.saturating_add(run.glyphs.len());
            }
            DisplayCommand::StrokeGlyphRun(run) => {
                glyph_count = glyph_count.saturating_add(run.glyphs.len());
            }
            DisplayCommand::FillRect { .. }
            | DisplayCommand::StrokeRect { .. }
            | DisplayCommand::FillPath { .. }
            | DisplayCommand::FillPathBrush(_)
            | DisplayCommand::StrokePath { .. }
            | DisplayCommand::StrokePathStyled { .. }
            | DisplayCommand::StrokePathBrush(_)
            | DisplayCommand::PushClipPath(_)
            | DisplayCommand::SpellSquiggle { .. } => {
                path_count = path_count.saturating_add(1);
            }
            _ => {}
        }
    }
    if glyph_count > MAX_PDF_GLYPHS_PER_PAGE {
        return Err(IoError::LimitExceeded(format!(
            "page {} glyph count {glyph_count} exceeds {MAX_PDF_GLYPHS_PER_PAGE}",
            page.page_index
        )));
    }
    if path_count > MAX_PDF_PATHS_PER_PAGE {
        return Err(IoError::LimitExceeded(format!(
            "page {} path count {path_count} exceeds {MAX_PDF_PATHS_PER_PAGE}",
            page.page_index
        )));
    }
    Ok(())
}

pub(super) fn validate_raster_payload(image: &RasterImageData) -> Result<usize, IoError> {
    if image.width_px == 0 || image.height_px == 0 {
        return Err(IoError::PdfExport(
            "raster image must have non-zero width and height".to_owned(),
        ));
    }
    if image.width_px > MAX_IMAGE_DIMENSION_PX || image.height_px > MAX_IMAGE_DIMENSION_PX {
        return Err(IoError::PdfExport(format!(
            "raster image dimensions {}x{} exceed max edge {MAX_IMAGE_DIMENSION_PX}",
            image.width_px, image.height_px
        )));
    }
    let pixels = u64::from(image.width_px).saturating_mul(u64::from(image.height_px));
    if pixels > MAX_RASTER_PIXELS {
        return Err(IoError::PdfExport(format!(
            "raster image pixel count {pixels} exceeds {MAX_RASTER_PIXELS}"
        )));
    }
    let expected = usize::try_from(pixels)
        .ok()
        .and_then(|p| p.checked_mul(4))
        .ok_or_else(|| IoError::PdfExport("raster image buffer size overflow".to_owned()))?;
    if image.rgba8.len() != expected {
        return Err(IoError::PdfExport(format!(
            "raster image RGBA8 length {} does not match {}x{} ({expected} bytes)",
            image.rgba8.len(),
            image.width_px,
            image.height_px
        )));
    }
    Ok(expected)
}

pub(super) fn empty_clip_path() -> Path {
    let mut pb = PathBuilder::new();
    let zero = Rect::from_ltrb(0.0, 0.0, 0.0, 0.0).expect("zero rect is valid");
    pb.push_rect(zero);
    pb.finish().expect("zero rect path is valid")
}

pub(super) fn is_finite_f32(value: f64) -> bool {
    value.is_finite() && (value as f32).is_finite()
}

pub(crate) fn narrow_finite_f32(value: f64) -> Option<f32> {
    if !value.is_finite() {
        return None;
    }
    let narrowed = value as f32;
    narrowed.is_finite().then_some(narrowed)
}

pub(super) fn rect_is_finite_f32(rect: kurbo::Rect) -> bool {
    is_finite_f32(rect.x0)
        && is_finite_f32(rect.y0)
        && is_finite_f32(rect.x1)
        && is_finite_f32(rect.y1)
}

pub(super) fn sanitize_stroke_width(width_pt: f64) -> Option<f32> {
    if !width_pt.is_finite() || width_pt <= 0.0 || width_pt > MAX_PDF_EXPORT_STROKE_WIDTH_PT {
        return None;
    }
    let width_f32 = narrow_finite_f32(width_pt)?;
    (width_f32 > 0.0).then_some(width_f32)
}

pub(super) fn squiggle_y_at(step_index: u64, y_mid: f64) -> f64 {
    if step_index == 0 {
        y_mid
    } else if step_index.is_multiple_of(2) {
        y_mid + SQUIGGLE_AMPLITUDE_PT
    } else {
        y_mid - SQUIGGLE_AMPLITUDE_PT
    }
}

pub(super) fn alpha_to_normalized(alpha: u8) -> NormalizedF32 {
    NormalizedF32::new(f32::from(alpha) / 255.0).unwrap_or(NormalizedF32::ONE)
}

pub(super) fn make_fill(color: Rgba8) -> Fill {
    Fill {
        paint: rgb::Color::new(color.r, color.g, color.b).into(),
        opacity: alpha_to_normalized(color.a),
        rule: FillRule::NonZero,
    }
}

pub(super) fn make_stroke(color: Rgba8, width: f32) -> Stroke {
    Stroke {
        paint: rgb::Color::new(color.r, color.g, color.b).into(),
        width,
        opacity: alpha_to_normalized(color.a),
        ..Stroke::default()
    }
}

pub(super) fn load_glyph_outline_for_pdf(
    fonts: &FontRegistry,
    key: FontKey,
    glyph_id: u32,
    size_pt: f32,
    synthesis: rocx_fonts::GlyphSynthesis,
    coords: &[FontVariationCoord],
) -> Option<kurbo::BezPath> {
    if !coords.is_empty() {
        fonts.glyph_outline_styled_with_variations(key, glyph_id, size_pt, synthesis, coords)
    } else if !synthesis.faux_bold && !synthesis.faux_italic {
        fonts.glyph_outline(key, glyph_id, size_pt)
    } else {
        fonts.glyph_outline_styled(key, glyph_id, size_pt, synthesis)
    }
}

pub(super) const fn krilla_fill_rule(rule: PaintFillRule) -> FillRule {
    match rule {
        PaintFillRule::NonZero => FillRule::NonZero,
        PaintFillRule::EvenOdd => FillRule::EvenOdd,
    }
}

pub(super) const fn krilla_spread(spread: BrushSpread) -> SpreadMethod {
    match spread {
        BrushSpread::Pad => SpreadMethod::Pad,
        BrushSpread::Repeat => SpreadMethod::Repeat,
        BrushSpread::Reflect => SpreadMethod::Reflect,
    }
}

pub(super) const fn krilla_blend_mode(mode: LayerBlendMode) -> KrillaBlendMode {
    match mode {
        LayerBlendMode::Normal => KrillaBlendMode::Normal,
        LayerBlendMode::Multiply => KrillaBlendMode::Multiply,
        LayerBlendMode::Screen => KrillaBlendMode::Screen,
        LayerBlendMode::Overlay => KrillaBlendMode::Overlay,
        LayerBlendMode::Darken => KrillaBlendMode::Darken,
        LayerBlendMode::Lighten => KrillaBlendMode::Lighten,
        LayerBlendMode::ColorDodge => KrillaBlendMode::ColorDodge,
        LayerBlendMode::ColorBurn => KrillaBlendMode::ColorBurn,
        LayerBlendMode::HardLight => KrillaBlendMode::HardLight,
        LayerBlendMode::SoftLight => KrillaBlendMode::SoftLight,
        LayerBlendMode::Difference => KrillaBlendMode::Difference,
        LayerBlendMode::Exclusion => KrillaBlendMode::Exclusion,
        LayerBlendMode::Hue => KrillaBlendMode::Hue,
        LayerBlendMode::Saturation => KrillaBlendMode::Saturation,
        LayerBlendMode::Color => KrillaBlendMode::Color,
        LayerBlendMode::Luminosity => KrillaBlendMode::Luminosity,
    }
}

pub(super) const fn krilla_cap(cap: StrokeCap) -> KrillaLineCap {
    match cap {
        StrokeCap::Butt => KrillaLineCap::Butt,
        StrokeCap::Round => KrillaLineCap::Round,
        StrokeCap::Square => KrillaLineCap::Square,
    }
}

pub(super) const fn krilla_join(join: StrokeJoin) -> KrillaLineJoin {
    match join {
        StrokeJoin::Miter => KrillaLineJoin::Miter,
        StrokeJoin::Round => KrillaLineJoin::Round,
        StrokeJoin::Bevel => KrillaLineJoin::Bevel,
    }
}

pub(super) fn to_krilla_transform(affine: kurbo::Affine) -> Option<Transform> {
    let c = affine.as_coeffs();
    Some(Transform::from_row(
        narrow_finite_f32(c[0])?,
        narrow_finite_f32(c[1])?,
        narrow_finite_f32(c[2])?,
        narrow_finite_f32(c[3])?,
        narrow_finite_f32(c[4])?,
        narrow_finite_f32(c[5])?,
    ))
}

pub(super) fn to_invertible_krilla_transform(affine: kurbo::Affine) -> Option<Transform> {
    let kr = to_krilla_transform(affine)?;
    let det = kr.sx() * kr.sy() - kr.kx() * kr.ky();
    if !det.is_finite() || det.abs() <= 1e-9 || kr.invert().is_none() {
        return None;
    }
    Some(kr)
}

pub(super) fn normalize_krilla_stops(stops: &[PaintGradientStop]) -> Option<Vec<KrillaStop>> {
    let mut pairs = Vec::with_capacity(stops.len().min(MAX_BRUSH_STOPS));
    for stop in stops.iter().take(MAX_BRUSH_STOPS) {
        if stop.offset.is_finite() {
            pairs.push((stop.offset.clamp(0.0, 1.0), stop.color));
        }
    }
    if pairs.is_empty() {
        return None;
    }
    pairs.sort_by(|a, b| a.0.total_cmp(&b.0));
    Some(
        pairs
            .into_iter()
            .map(|(offset, color)| KrillaStop {
                offset: NormalizedF32::new(offset).unwrap_or(NormalizedF32::ZERO),
                color: rgb::Color::new(color.r, color.g, color.b).into(),
                opacity: alpha_to_normalized(color.a),
            })
            .collect(),
    )
}

pub(super) fn build_krilla_stroke(
    paint: KrillaPaint,
    opacity: NormalizedF32,
    width: f32,
    style: &BrushStrokeStyle,
    is_double_subpath: bool,
) -> Stroke {
    let miter_limit = if style.miter_limit.is_finite() && style.miter_limit >= 1.0 {
        style.miter_limit.min(1_000.0)
    } else {
        4.0
    };
    let dash = if let Some((intervals, offset)) = &style.custom_dash {
        let mut array = Vec::with_capacity(intervals.len().min(MAX_CUSTOM_DASH_ELEMENTS));
        for &val in intervals.iter().take(MAX_CUSTOM_DASH_ELEMENTS) {
            let d = f64::from(val);
            if d.is_finite() && (0.0..=MAX_PDF_EXPORT_STROKE_WIDTH_PT).contains(&d) {
                array.push(val);
            }
        }
        if !array.is_empty() && array.iter().any(|&v| v > 0.0) {
            let off = if offset.is_finite() {
                offset.clamp(-10_000.0, 10_000.0)
            } else {
                0.0
            };
            Some(KrillaStrokeDash { array, offset: off })
        } else {
            None
        }
    } else if !is_double_subpath {
        stroke_dash_intervals(style.dash, f64::from(width)).and_then(|intervals| {
            let array: Vec<f32> = intervals
                .into_iter()
                .filter_map(narrow_finite_f32)
                .filter(|&v| v > 0.0)
                .collect();
            (!array.is_empty()).then_some(KrillaStrokeDash { array, offset: 0.0 })
        })
    } else {
        None
    };
    Stroke {
        paint,
        width,
        miter_limit,
        line_cap: krilla_cap(style.cap),
        line_join: krilla_join(style.join),
        opacity,
        dash,
    }
}
