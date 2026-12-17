use super::*;

/// Deterministically rasterizes a rectangular tile of `page` into straight RGBA8 pixels.
pub fn rasterize_page_tile(
    page: &PageDisplayList,
    req: &TileRequest,
    glyphs: &dyn GlyphOutlineProvider,
) -> Result<RgbaTile, RenderError> {
    let (width_u16, height_u16) = validate_request(page, req)?;

    let mut ctx = RenderContext::new(width_u16, height_u16);
    let base_transform =
        kurbo::Affine::translate((-f64::from(req.origin_px.0), -f64::from(req.origin_px.1)))
            * kurbo::Affine::scale(req.scale_factor);
    ctx.set_transform(base_transform);

    // Paint the explicit white page surface within the tile transform so page bounds remain
    // opaque white even before TargetInit::Clear handles regions outside page bounds.
    ctx.set_paint(peniko::Color::WHITE);
    ctx.fill_rect(&kurbo::Rect::new(0.0, 0.0, page.width_pt, page.height_pt));

    let tile_bounds_pt = compute_tile_bounds_pt(req);
    let mut session = RenderSession {
        root_ctx: &mut ctx,
        base_transform,
        tile_origin_px: req.origin_px,
        tile_width_px: width_u16,
        tile_height_px: height_u16,
        scale_factor: req.scale_factor,
        tile_bounds_pt,
        glyphs,
        current_local_transform: kurbo::Affine::IDENTITY,
        push_stack: Vec::new(),
        blur_layers: Vec::new(),
        pixmap_cache: BTreeMap::new(),
        glyph_outline_cache: BTreeMap::new(),
    };

    for cmd in &page.commands {
        session.replay_command(cmd)?;
    }
    session.pop_all_state();
    drop(session);

    ctx.flush();

    let mut pixmap = Pixmap::new(width_u16, height_u16);
    let mut resources = Resources::new();
    let settings = RasterizerSettings {
        target_init: TargetInit::Clear(peniko::Color::WHITE),
        ..Default::default()
    };
    ctx.render_with(&mut pixmap, &mut resources, settings);

    let pixels = pixmap.take_rgba8(peniko::ImageAlphaType::Alpha);
    Ok(RgbaTile {
        width_px: req.width_px,
        height_px: req.height_px,
        pixels,
    })
}

pub(super) fn validate_request(
    page: &PageDisplayList,
    req: &TileRequest,
) -> Result<(u16, u16), RenderError> {
    let page_w = Points::new_finite(page.width_pt)
        .map_err(|err| RenderError::InvalidDimensions(err.to_string()))?
        .value();
    let page_h = Points::new_finite(page.height_pt)
        .map_err(|err| RenderError::InvalidDimensions(err.to_string()))?
        .value();
    if page_w <= 0.0 || page_h <= 0.0 {
        return Err(RenderError::InvalidDimensions(format!(
            "page dimensions must be positive: width_pt={}, height_pt={}",
            page.width_pt, page.height_pt
        )));
    }

    if !req.scale_factor.is_finite()
        || req.scale_factor <= 0.0
        || req.scale_factor > MAX_SCALE_FACTOR
    {
        return Err(RenderError::InvalidDimensions(format!(
            "scale_factor must be finite and in (0.0..={MAX_SCALE_FACTOR}]: {}",
            req.scale_factor
        )));
    }

    if req.width_px == 0 || req.height_px == 0 {
        return Err(RenderError::InvalidDimensions(format!(
            "tile dimensions must be non-zero: {}x{}",
            req.width_px, req.height_px
        )));
    }

    let pixel_count = u64::from(req.width_px) * u64::from(req.height_px);
    if pixel_count > MAX_TILE_PIXELS as u64 {
        return Err(RenderError::TileBudgetExceeded {
            width_px: req.width_px,
            height_px: req.height_px,
            max_pixels: MAX_TILE_PIXELS,
        });
    }

    let width_u16 = u16::try_from(req.width_px).map_err(|_| {
        RenderError::InvalidDimensions(format!(
            "tile width {} exceeds rasterizer u16 limit ({})",
            req.width_px,
            u16::MAX
        ))
    })?;
    let height_u16 = u16::try_from(req.height_px).map_err(|_| {
        RenderError::InvalidDimensions(format!(
            "tile height {} exceeds rasterizer u16 limit ({})",
            req.height_px,
            u16::MAX
        ))
    })?;

    Ok((width_u16, height_u16))
}

pub(super) fn compute_tile_bounds_pt(req: &TileRequest) -> kurbo::Rect {
    let x0 = f64::from(req.origin_px.0) / req.scale_factor;
    let y0 = f64::from(req.origin_px.1) / req.scale_factor;
    let x1 = (f64::from(req.origin_px.0) + f64::from(req.width_px)) / req.scale_factor;
    let y1 = (f64::from(req.origin_px.1) + f64::from(req.height_px)) / req.scale_factor;
    kurbo::Rect::new(x0, y0, x1, y1)
}

pub(super) fn build_squiggle_path(
    start_x: f64,
    end_x: f64,
    baseline_y: f64,
    tile_bounds_pt: kurbo::Rect,
) -> Option<kurbo::BezPath> {
    let y_mid = baseline_y + SQUIGGLE_BASELINE_OFFSET_PT;
    let y_margin = SQUIGGLE_AMPLITUDE_PT + SQUIGGLE_STROKE_WIDTH_PT;
    if y_mid + y_margin < tile_bounds_pt.y0 || y_mid - y_margin > tile_bounds_pt.y1 {
        return None;
    }

    let x_margin = SQUIGGLE_HALF_PERIOD_PT + SQUIGGLE_STROKE_WIDTH_PT;
    let vis_min_x = tile_bounds_pt.x0 - x_margin;
    let vis_max_x = tile_bounds_pt.x1 + x_margin;
    if end_x <= vis_min_x || start_x >= vis_max_x {
        return None;
    }

    let vis_start = start_x.max(vis_min_x);
    let vis_end = end_x.min(vis_max_x);
    let k_start_f = ((vis_start - start_x) / SQUIGGLE_HALF_PERIOD_PT)
        .floor()
        .max(0.0);
    let k_end_f = ((vis_end - start_x) / SQUIGGLE_HALF_PERIOD_PT)
        .ceil()
        .max(0.0);

    let mut path = kurbo::BezPath::new();
    let max_exact_step = (1_u64 << 50) as f64;
    if k_end_f > max_exact_step || (k_end_f - k_start_f) > MAX_SQUIGGLE_HALF_PERIODS {
        // Bound geometry allocation and avoid u64 saturation at extreme coordinates/zooms.
        path.move_to((vis_start, y_mid));
        path.line_to((vis_end, y_mid));
        return Some(path);
    }

    let k_start = k_start_f as u64;
    let k_end = k_end_f as u64;
    let first_x = start_x + k_start as f64 * SQUIGGLE_HALF_PERIOD_PT;
    if first_x >= end_x || k_end <= k_start {
        return None;
    }

    path.move_to((first_x, squiggle_y_at(k_start, y_mid)));

    for k in (k_start + 1)..=k_end {
        let prev_x = start_x + (k - 1) as f64 * SQUIGGLE_HALF_PERIOD_PT;
        let prev_y = squiggle_y_at(k - 1, y_mid);
        let next_x = start_x + k as f64 * SQUIGGLE_HALF_PERIOD_PT;
        let next_y = squiggle_y_at(k, y_mid);

        if next_x >= end_x {
            let t = ((end_x - prev_x) / SQUIGGLE_HALF_PERIOD_PT).clamp(0.0, 1.0);
            let y = prev_y + (next_y - prev_y) * t;
            path.line_to((end_x, y));
            break;
        }
        path.line_to((next_x, next_y));
    }

    Some(path)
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

pub(super) fn validate_raster_payload(
    image: &RasterImageData,
) -> Result<(u16, u16, usize), RenderError> {
    if image.width_px == 0 || image.height_px == 0 {
        return Err(RenderError::InvalidDimensions(
            "raster image must have non-zero width and height".to_owned(),
        ));
    }
    if image.width_px > MAX_IMAGE_DIMENSION_PX || image.height_px > MAX_IMAGE_DIMENSION_PX {
        return Err(RenderError::ImageLimitExceeded(format!(
            "raster image dimensions {}x{} exceed max edge {MAX_IMAGE_DIMENSION_PX}",
            image.width_px, image.height_px
        )));
    }
    let pixels = u64::from(image.width_px).saturating_mul(u64::from(image.height_px));
    if pixels > MAX_RASTER_PIXELS {
        return Err(RenderError::ImageLimitExceeded(format!(
            "raster image pixel count {pixels} exceeds {MAX_RASTER_PIXELS}"
        )));
    }
    let w = u16::try_from(image.width_px).map_err(|_| {
        RenderError::ImageLimitExceeded(format!(
            "raster image width {} exceeds u16 limit",
            image.width_px
        ))
    })?;
    let h = u16::try_from(image.height_px).map_err(|_| {
        RenderError::ImageLimitExceeded(format!(
            "raster image height {} exceeds u16 limit",
            image.height_px
        ))
    })?;
    let expected_len = usize::from(w)
        .checked_mul(usize::from(h))
        .and_then(|p| p.checked_mul(4))
        .ok_or_else(|| {
            RenderError::ImageLimitExceeded("raster pixel buffer overflow".to_owned())
        })?;
    if image.rgba8.len() != expected_len {
        return Err(RenderError::InvalidDimensions(format!(
            "raster image RGBA8 length {} does not match {}x{} ({expected_len} bytes)",
            image.rgba8.len(),
            image.width_px,
            image.height_px
        )));
    }
    Ok((w, h, expected_len))
}

pub(super) fn coord_is_bounded(value: f64) -> bool {
    value.is_finite() && value.abs() <= MAX_COORD_PT
}

pub(super) fn stroke_width_is_bounded(width_pt: f64) -> bool {
    width_pt.is_finite() && width_pt > 0.0 && width_pt <= MAX_STROKE_WIDTH_PT
}

pub(super) fn point_is_finite(pt: kurbo::Point) -> bool {
    coord_is_bounded(pt.x) && coord_is_bounded(pt.y)
}

pub(super) fn rect_is_finite(rect: kurbo::Rect) -> bool {
    coord_is_bounded(rect.x0)
        && coord_is_bounded(rect.y0)
        && coord_is_bounded(rect.x1)
        && coord_is_bounded(rect.y1)
}

pub(super) fn is_renderable_path(path: &kurbo::BezPath) -> bool {
    matches!(path.elements().first(), Some(kurbo::PathEl::MoveTo(_))) && path_is_finite(path)
}

pub(super) fn path_is_finite(path: &kurbo::BezPath) -> bool {
    path.elements().iter().all(|el| match *el {
        kurbo::PathEl::MoveTo(p) | kurbo::PathEl::LineTo(p) => point_is_finite(p),
        kurbo::PathEl::QuadTo(c, p) => point_is_finite(c) && point_is_finite(p),
        kurbo::PathEl::CurveTo(c1, c2, p) => {
            point_is_finite(c1) && point_is_finite(c2) && point_is_finite(p)
        }
        kurbo::PathEl::ClosePath => true,
    })
}

pub(super) fn affine_is_finite(affine: kurbo::Affine) -> bool {
    affine
        .as_coeffs()
        .iter()
        .all(|c| c.is_finite() && c.abs() <= MAX_COORD_PT)
}

pub(super) fn radius_is_bounded(radius: f32) -> bool {
    let r = f64::from(radius);
    r.is_finite() && (0.0..=MAX_COORD_PT).contains(&r)
}

pub(super) fn tile_dim_is_bounded(dim_pt: f64) -> bool {
    dim_pt.is_finite() && dim_pt > 0.0 && dim_pt <= MAX_PATTERN_TILE_DIM_PT
}

pub(super) const fn peniko_fill_rule(rule: PaintFillRule) -> peniko::Fill {
    match rule {
        PaintFillRule::NonZero => peniko::Fill::NonZero,
        PaintFillRule::EvenOdd => peniko::Fill::EvenOdd,
    }
}

pub(super) const fn peniko_extend(spread: BrushSpread) -> peniko::Extend {
    match spread {
        BrushSpread::Pad => peniko::Extend::Pad,
        BrushSpread::Repeat => peniko::Extend::Repeat,
        BrushSpread::Reflect => peniko::Extend::Reflect,
    }
}

pub(super) fn peniko_blend_mode(mode: LayerBlendMode) -> peniko::BlendMode {
    let mix = match mode {
        LayerBlendMode::Normal => peniko::Mix::Normal,
        LayerBlendMode::Multiply => peniko::Mix::Multiply,
        LayerBlendMode::Screen => peniko::Mix::Screen,
        LayerBlendMode::Overlay => peniko::Mix::Overlay,
        LayerBlendMode::Darken => peniko::Mix::Darken,
        LayerBlendMode::Lighten => peniko::Mix::Lighten,
        LayerBlendMode::ColorDodge => peniko::Mix::ColorDodge,
        LayerBlendMode::ColorBurn => peniko::Mix::ColorBurn,
        LayerBlendMode::HardLight => peniko::Mix::HardLight,
        LayerBlendMode::SoftLight => peniko::Mix::SoftLight,
        LayerBlendMode::Difference => peniko::Mix::Difference,
        LayerBlendMode::Exclusion => peniko::Mix::Exclusion,
        LayerBlendMode::Hue => peniko::Mix::Hue,
        LayerBlendMode::Saturation => peniko::Mix::Saturation,
        LayerBlendMode::Color => peniko::Mix::Color,
        LayerBlendMode::Luminosity => peniko::Mix::Luminosity,
    };
    peniko::BlendMode::from(mix)
}

pub(super) const fn peniko_cap(cap: StrokeCap) -> kurbo::Cap {
    match cap {
        StrokeCap::Butt => kurbo::Cap::Butt,
        StrokeCap::Round => kurbo::Cap::Round,
        StrokeCap::Square => kurbo::Cap::Square,
    }
}

pub(super) const fn peniko_join(join: StrokeJoin) -> kurbo::Join {
    match join {
        StrokeJoin::Miter => kurbo::Join::Miter,
        StrokeJoin::Round => kurbo::Join::Round,
        StrokeJoin::Bevel => kurbo::Join::Bevel,
    }
}

pub(super) fn normalize_gradient_stops(stops: &[PaintGradientStop]) -> Vec<peniko::ColorStop> {
    let mut out = Vec::with_capacity(stops.len().min(MAX_BRUSH_STOPS));
    for stop in stops.iter().take(MAX_BRUSH_STOPS) {
        if stop.offset.is_finite() {
            out.push((stop.offset.clamp(0.0, 1.0), stop.color.to_peniko()));
        }
    }
    out.sort_by(|a, b| a.0.total_cmp(&b.0));
    out.into_iter()
        .map(|(offset, color)| peniko::ColorStop::from((offset, color)))
        .collect()
}

pub(super) fn build_stroke_plan(style: &BrushStrokeStyle) -> Option<StrokePlan> {
    let width_pt = f64::from(style.width_pt);
    if !stroke_width_is_bounded(width_pt) {
        return None;
    }
    let miter = if style.miter_limit.is_finite() && style.miter_limit >= 1.0 {
        f64::from(style.miter_limit).min(1_000.0)
    } else {
        4.0
    };
    let mut stroke = kurbo::Stroke::new(width_pt)
        .with_caps(peniko_cap(style.cap))
        .with_join(peniko_join(style.join))
        .with_miter_limit(miter);

    if let Some((intervals, offset)) = &style.custom_dash {
        let mut clean = Vec::with_capacity(intervals.len().min(MAX_CUSTOM_DASH_ELEMENTS));
        let mut total = 0.0_f64;
        for &val in intervals.iter().take(MAX_CUSTOM_DASH_ELEMENTS) {
            let d = f64::from(val);
            if d.is_finite() && (0.0..=MAX_STROKE_WIDTH_PT).contains(&d) {
                clean.push(d);
                total += d;
            }
        }
        if !clean.is_empty() && total > 0.0 {
            let off = if offset.is_finite() {
                f64::from(*offset).clamp(-MAX_STROKE_WIDTH_PT, MAX_STROKE_WIDTH_PT)
            } else {
                0.0
            };
            stroke = stroke.with_dashes(off, clean);
        }
        return Some(StrokePlan {
            stroke,
            is_double: false,
        });
    }

    if style.dash == StrokeDash::Double {
        return Some(StrokePlan {
            stroke,
            is_double: true,
        });
    }
    if let Some(intervals) = stroke_dash_intervals(style.dash, width_pt) {
        stroke = stroke.with_dashes(0.0, intervals);
    }
    Some(StrokePlan {
        stroke,
        is_double: false,
    })
}

pub(super) fn compute_rect_bounds_pt(
    origin_px: (i64, i64),
    width_px: u16,
    height_px: u16,
    scale_factor: f64,
) -> kurbo::Rect {
    let inv = 1.0 / scale_factor;
    let x0 = (origin_px.0 as f64) * inv;
    let y0 = (origin_px.1 as f64) * inv;
    let x1 = ((origin_px.0 + i64::from(width_px)) as f64) * inv;
    let y1 = ((origin_px.1 + i64::from(height_px)) as f64) * inv;
    kurbo::Rect::new(x0, y0, x1, y1)
}

pub(super) fn bounded_blur_pad(base_w: u32, base_h: u32, requested_pad: u32) -> u32 {
    let mut lo = 0_u32;
    let mut hi = requested_pad.min(MAX_BLUR_PAD_PX);
    while lo < hi {
        let mid = lo + (hi - lo).div_ceil(2);
        let w = u64::from(base_w).saturating_add(u64::from(mid) * 2);
        let h = u64::from(base_h).saturating_add(u64::from(mid) * 2);
        let fits_u16 = w <= u64::from(u16::MAX) && h <= u64::from(u16::MAX);
        let fits_budget = w.saturating_mul(h) <= MAX_TILE_PIXELS as u64;
        if fits_u16 && fits_budget {
            lo = mid;
        } else {
            hi = mid - 1;
        }
    }
    lo
}

pub(super) fn blur_pixmap_separable(pixmap: &mut Pixmap, sigma_px: f64) {
    let w = usize::from(pixmap.width());
    let h = usize::from(pixmap.height());
    if w == 0 || h == 0 || !sigma_px.is_finite() || sigma_px <= 0.25 {
        return;
    }
    let len = w.saturating_mul(h);
    let data = pixmap.data_mut();
    if data.len() != len {
        return;
    }
    let mut buf: Vec<[f32; 4]> = data
        .iter()
        .map(|px| {
            [
                f32::from(px.r),
                f32::from(px.g),
                f32::from(px.b),
                f32::from(px.a),
            ]
        })
        .collect();
    let mut scratch = vec![[0.0_f32; 4]; len];

    if sigma_px <= EXACT_GAUSSIAN_SIGMA_THRESHOLD {
        let weights = gaussian_kernel_1d(sigma_px);
        convolve_gaussian_axis(&buf, &mut scratch, w, h, &weights, true);
        convolve_gaussian_axis(&scratch, &mut buf, w, h, &weights, false);
    } else {
        for radius in boxes_for_gauss(sigma_px) {
            if radius > 0 {
                box_blur_axis(&buf, &mut scratch, w, h, radius, true);
                box_blur_axis(&scratch, &mut buf, w, h, radius, false);
            }
        }
    }

    for (dst, src) in data.iter_mut().zip(buf.iter()) {
        let a = src[3].round().clamp(0.0, 255.0) as u8;
        let r = (src[0].round().clamp(0.0, 255.0) as u8).min(a);
        let g = (src[1].round().clamp(0.0, 255.0) as u8).min(a);
        let b = (src[2].round().clamp(0.0, 255.0) as u8).min(a);
        *dst = PremulRgba8 { r, g, b, a };
    }
}

pub(super) fn gaussian_kernel_1d(sigma_px: f64) -> Vec<f32> {
    let radius = (sigma_px * 3.0).ceil().clamp(1.0, 36.0) as isize;
    let len = (radius * 2 + 1) as usize;
    let mut weights = Vec::with_capacity(len);
    let inv_two_sigma2 = 1.0 / (2.0 * sigma_px * sigma_px);
    let mut sum = 0.0_f64;
    for d in -radius..=radius {
        let w = (-(d as f64 * d as f64) * inv_two_sigma2).exp();
        sum += w;
        weights.push(w);
    }
    let norm = if sum > 0.0 { 1.0 / sum } else { 1.0 };
    weights.into_iter().map(|w| (w * norm) as f32).collect()
}

pub(super) fn convolve_gaussian_axis(
    src: &[[f32; 4]],
    dst: &mut [[f32; 4]],
    w: usize,
    h: usize,
    weights: &[f32],
    horizontal: bool,
) {
    let radius = (weights.len() / 2) as isize;
    let (outer_len, line_len, step, outer_step) = if horizontal {
        (h, w, 1, w)
    } else {
        (w, h, w, 1)
    };
    let max_idx = (line_len - 1) as isize;
    for outer in 0..outer_len {
        let base = outer * outer_step;
        for i in 0..line_len {
            let mut acc = [0.0_f32; 4];
            for (k_idx, &weight) in weights.iter().enumerate() {
                let sample = (i as isize + k_idx as isize - radius).clamp(0, max_idx) as usize;
                let px = src[base + sample * step];
                acc[0] += px[0] * weight;
                acc[1] += px[1] * weight;
                acc[2] += px[2] * weight;
                acc[3] += px[3] * weight;
            }
            dst[base + i * step] = acc;
        }
    }
}

pub(super) fn boxes_for_gauss(sigma: f64) -> [usize; 3] {
    let n = 3.0_f64;
    let w_ideal = ((12.0 * sigma * sigma / n) + 1.0).sqrt();
    let mut wl = w_ideal.floor() as usize;
    if wl.is_multiple_of(2) {
        wl = wl.saturating_sub(1);
    }
    let wl = wl.max(1);
    let wu = wl + 2;
    let m_ideal = (12.0 * sigma * sigma - n * (wl * wl) as f64 - 4.0 * n * wl as f64 - 3.0 * n)
        / (-4.0 * wl as f64 - 4.0);
    let m = m_ideal.round().clamp(0.0, n) as usize;
    let mut radii = [0_usize; 3];
    for (idx, radius) in radii.iter_mut().enumerate() {
        let width = if idx < m { wl } else { wu };
        *radius = (width.saturating_sub(1)) / 2;
    }
    radii
}

pub(super) fn box_blur_axis(
    src: &[[f32; 4]],
    dst: &mut [[f32; 4]],
    w: usize,
    h: usize,
    radius: usize,
    horizontal: bool,
) {
    let (outer_len, line_len, step, outer_step) = if horizontal {
        (h, w, 1, w)
    } else {
        (w, h, w, 1)
    };
    let max_idx = (line_len - 1) as isize;
    let r = radius as isize;
    let inv = 1.0 / (2 * radius + 1) as f64;
    for outer in 0..outer_len {
        let base = outer * outer_step;
        let mut acc = [0.0_f64; 4];
        for k in -r..=r {
            let px = src[base + (k.clamp(0, max_idx) as usize) * step];
            for ch in 0..4 {
                acc[ch] += f64::from(px[ch]);
            }
        }
        dst[base] = [
            (acc[0] * inv) as f32,
            (acc[1] * inv) as f32,
            (acc[2] * inv) as f32,
            (acc[3] * inv) as f32,
        ];
        for i in 1..line_len {
            let rem = ((i as isize - 1 - r).clamp(0, max_idx) as usize) * step + base;
            let add = ((i as isize + r).clamp(0, max_idx) as usize) * step + base;
            for ch in 0..4 {
                acc[ch] += f64::from(src[add][ch]) - f64::from(src[rem][ch]);
            }
            dst[base + i * step] = [
                (acc[0] * inv) as f32,
                (acc[1] * inv) as f32,
                (acc[2] * inv) as f32,
                (acc[3] * inv) as f32,
            ];
        }
    }
}
