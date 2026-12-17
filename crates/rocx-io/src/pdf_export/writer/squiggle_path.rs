use super::{
    BrushSpread, FidelityDiagnosticKind, IoError, KrillaPaint, KrillaPattern, LayerBlendMode,
    LinearGradient, MAX_PAINT_COORD_PT, MAX_PATTERN_TILE_DIM_PT, MAX_PDF_STATE_DEPTH,
    MAX_SQUIGGLE_HALF_PERIODS, NormalizedF32, PaintBrush, PaintGradientStop, Path, PathBuilder,
    PdfComplianceProfile, PdfPageWriter, PdfPushKind, RadialBrushSpec, RadialGradient,
    RasterImageData, Rect, Rgba8, SQUIGGLE_AMPLITUDE_PT, SQUIGGLE_BASELINE_OFFSET_PT,
    SQUIGGLE_HALF_PERIOD_PT, SQUIGGLE_STROKE_WIDTH_PT, Size, SpreadMethod, alpha_to_normalized,
    is_finite_f32, krilla_blend_mode, krilla_spread, kurbo, make_fill, make_stroke,
    narrow_finite_f32, normalize_krilla_stops, rect_is_finite_f32, rgb, squiggle_y_at,
    to_invertible_krilla_transform, validate_raster_payload,
};

impl<'a, 'b, 'f, 'c, 'e, 's> PdfPageWriter<'a, 'b, 'f, 'c, 'e, 's> {
    pub(super) fn push_layer(
        &mut self,
        blend_mode: LayerBlendMode,
        opacity: f32,
        blur_radius_pt: f32,
    ) {
        if self.push_stack.len() >= MAX_PDF_STATE_DEPTH {
            return;
        }
        if blur_radius_pt.is_finite() && blur_radius_pt > 0.0 {
            self.diagnostics.record(
                FidelityDiagnosticKind::UnsupportedFillPattern,
                "layer_blur_fallback",
            );
        }
        let clamped = if opacity.is_finite() {
            opacity.clamp(0.0, 1.0)
        } else {
            1.0
        };
        let norm = NormalizedF32::new(clamped).unwrap_or(NormalizedF32::ONE);
        let has_blend = blend_mode != LayerBlendMode::Normal;
        let has_opacity = norm != NormalizedF32::ONE;
        if !has_blend && !has_opacity {
            self.push_stack.push(PdfPushKind::Layer {
                pops: 0,
                q_delta: 0,
            });
            return;
        }
        let q_delta = u8::from(has_blend) + u8::from(has_opacity || has_blend);
        if !self.push_budget_available(usize::from(q_delta)) {
            self.push_stack.push(PdfPushKind::Layer {
                pops: 0,
                q_delta: 0,
            });
            return;
        }
        let pops = if has_blend {
            self.surface.push_blend_mode(krilla_blend_mode(blend_mode));
            if has_opacity {
                self.surface.push_opacity(norm);
            } else {
                self.surface.push_isolated();
            }
            2
        } else {
            self.surface.push_opacity(norm);
            1
        };
        self.active_q_depth += usize::from(q_delta);
        self.push_stack.push(PdfPushKind::Layer { pops, q_delta });
    }

    pub(super) fn pop_layer(&mut self) {
        if let Some(PdfPushKind::Layer { pops, q_delta }) = self.push_stack.last().copied() {
            self.push_stack.pop();
            for _ in 0..pops {
                self.surface.pop();
            }
            self.active_q_depth = self.active_q_depth.saturating_sub(usize::from(q_delta));
        }
    }

    pub(super) fn pop_all_state(&mut self) {
        while let Some(kind) = self.push_stack.pop() {
            match kind {
                PdfPushKind::Clip { active: true } | PdfPushKind::Transform { active: true } => {
                    self.surface.pop();
                    self.active_q_depth = self.active_q_depth.saturating_sub(1);
                }
                PdfPushKind::Opacity {
                    active: true,
                    q_delta,
                } => {
                    self.surface.pop();
                    self.active_q_depth = self.active_q_depth.saturating_sub(usize::from(q_delta));
                }
                PdfPushKind::Layer { pops, q_delta } => {
                    for _ in 0..pops {
                        self.surface.pop();
                    }
                    self.active_q_depth = self.active_q_depth.saturating_sub(usize::from(q_delta));
                }
                PdfPushKind::Clip { active: false }
                | PdfPushKind::Transform { active: false }
                | PdfPushKind::Opacity { active: false, .. } => {}
            }
        }
    }

    pub(super) fn build_krilla_paint(
        &mut self,
        brush: &PaintBrush,
    ) -> Result<Option<(KrillaPaint, NormalizedF32)>, IoError> {
        match brush {
            PaintBrush::Solid(color) => {
                if color.a == 0 {
                    return Ok(None);
                }
                Ok(Some((
                    rgb::Color::new(color.r, color.g, color.b).into(),
                    alpha_to_normalized(color.a),
                )))
            }
            PaintBrush::LinearGradient {
                start,
                end,
                spread,
                stops,
                transform,
            } => Ok(self.build_linear_gradient_paint(*start, *end, *spread, stops, *transform)),
            PaintBrush::RadialGradient {
                center0,
                radius0,
                center1,
                radius1,
                spread,
                stops,
                transform,
            } => Ok(self.build_radial_gradient_paint(&RadialBrushSpec {
                center0: *center0,
                radius0: *radius0,
                center1: *center1,
                radius1: *radius1,
                spread: *spread,
                stops,
                transform: *transform,
            })),
            PaintBrush::Pattern {
                image,
                tile_width_pt,
                tile_height_pt,
                opacity,
                transform,
            } => self.build_pattern_paint(
                image,
                *tile_width_pt,
                *tile_height_pt,
                *opacity,
                *transform,
            ),
        }
    }

    pub(super) fn build_linear_gradient_paint(
        &self,
        start: kurbo::Point,
        end: kurbo::Point,
        spread: BrushSpread,
        stops: &[PaintGradientStop],
        transform: kurbo::Affine,
    ) -> Option<(KrillaPaint, NormalizedF32)> {
        let (x1, y1) = self.to_f32_point(start)?;
        let (x2, y2) = self.to_f32_point(end)?;
        let kr_transform = to_invertible_krilla_transform(transform)?;
        let kr_stops = normalize_krilla_stops(stops)?;
        let last = kr_stops.last()?.clone();
        if kr_stops.len() == 1 || (x2 - x1).hypot(y2 - y1) <= 1e-6 {
            return Some((last.color.into(), last.opacity));
        }
        let mut spread_method = krilla_spread(spread);
        if self.compliance_profile == PdfComplianceProfile::PdfA2b
            && spread_method != SpreadMethod::Pad
        {
            spread_method = SpreadMethod::Pad;
        }
        let grad = LinearGradient {
            x1,
            y1,
            x2,
            y2,
            transform: kr_transform,
            spread_method,
            stops: kr_stops,
            anti_alias: false,
        };
        Some((grad.into(), NormalizedF32::ONE))
    }

    pub(super) fn build_radial_gradient_paint(
        &self,
        spec: &RadialBrushSpec<'_>,
    ) -> Option<(KrillaPaint, NormalizedF32)> {
        if !spec.radius0.is_finite()
            || !spec.radius1.is_finite()
            || spec.radius0 < 0.0
            || spec.radius1 < 0.0
            || f64::from(spec.radius0) > MAX_PAINT_COORD_PT
            || f64::from(spec.radius1) > MAX_PAINT_COORD_PT
        {
            return None;
        }
        let (fx, fy) = self.to_f32_point(spec.center0)?;
        let (cx, cy) = self.to_f32_point(spec.center1)?;
        let kr_transform = to_invertible_krilla_transform(spec.transform)?;
        let kr_stops = normalize_krilla_stops(spec.stops)?;
        let last = kr_stops.last()?.clone();
        let degenerate =
            (cx - fx).hypot(cy - fy) <= 1e-6 && (spec.radius1 - spec.radius0).abs() <= 1e-6;
        if kr_stops.len() == 1 || degenerate {
            return Some((last.color.into(), last.opacity));
        }
        let spread_method = if self.compliance_profile == PdfComplianceProfile::PdfA2b {
            SpreadMethod::Pad
        } else {
            krilla_spread(spec.spread)
        };
        let grad = RadialGradient {
            fx,
            fy,
            fr: spec.radius0,
            cx,
            cy,
            cr: spec.radius1,
            transform: kr_transform,
            spread_method,
            stops: kr_stops,
            anti_alias: false,
        };
        Some((grad.into(), NormalizedF32::ONE))
    }

    pub(super) fn build_pattern_paint(
        &mut self,
        image: &RasterImageData,
        tile_width_pt: f64,
        tile_height_pt: f64,
        opacity: f32,
        transform: kurbo::Affine,
    ) -> Result<Option<(KrillaPaint, NormalizedF32)>, IoError> {
        validate_raster_payload(image)?;
        if !opacity.is_finite() {
            return Ok(None);
        }
        let alpha = opacity.clamp(0.0, 1.0);
        if alpha <= 0.0
            || !tile_width_pt.is_finite()
            || !tile_height_pt.is_finite()
            || tile_width_pt <= 0.0
            || tile_height_pt <= 0.0
            || tile_width_pt > MAX_PATTERN_TILE_DIM_PT
            || tile_height_pt > MAX_PATTERN_TILE_DIM_PT
        {
            return Ok(None);
        }
        let (Some(w), Some(h)) = (
            narrow_finite_f32(tile_width_pt),
            narrow_finite_f32(tile_height_pt),
        ) else {
            return Ok(None);
        };
        let Some(tile_size) = Size::from_wh(w, h) else {
            return Ok(None);
        };
        let Some(kr_transform) = to_invertible_krilla_transform(transform) else {
            return Ok(None);
        };
        let kr_img = self.cached_krilla_image(image)?;
        let mut builder = self.surface.stream_builder();
        {
            let mut sub_surface = builder.surface();
            sub_surface.draw_image(kr_img, tile_size);
            sub_surface.finish();
        }
        let stream = builder.finish();
        let pattern = KrillaPattern {
            stream,
            transform: kr_transform,
            width: w,
            height: h,
        };
        let norm_alpha = NormalizedF32::new(alpha).unwrap_or(NormalizedF32::ONE);
        Ok(Some((pattern.into(), norm_alpha)))
    }

    pub(super) fn draw_spell_squiggle(
        &mut self,
        start_x: f64,
        end_x: f64,
        baseline_y: f64,
        color: Rgba8,
    ) {
        if !is_finite_f32(start_x)
            || !is_finite_f32(end_x)
            || !is_finite_f32(baseline_y)
            || end_x <= start_x
        {
            return;
        }

        let Some(path) = self.build_squiggle_path(start_x, end_x, baseline_y) else {
            return;
        };
        self.stroke_path(&path, color, SQUIGGLE_STROKE_WIDTH_PT as f32);
    }

    pub(super) fn fill_path(&mut self, path: &Path, color: Rgba8) {
        if color.a == 0 {
            return;
        }
        self.surface.set_stroke(None);
        self.surface.set_fill(Some(make_fill(color)));
        self.surface.draw_path(path);
    }

    pub(super) fn stroke_path(&mut self, path: &Path, color: Rgba8, width: f32) {
        if color.a == 0 {
            return;
        }
        self.surface.set_fill(None);
        self.surface.set_stroke(Some(make_stroke(color, width)));
        self.surface.draw_path(path);
    }

    pub(super) fn build_rect_path(&self, rect: kurbo::Rect) -> Option<Path> {
        if !rect_is_finite_f32(rect) {
            return None;
        }
        let norm = rect.abs();
        let (l, t) = self.to_f32_coords(norm.x0, norm.y0)?;
        let (r, b) = self.to_f32_coords(norm.x1, norm.y1)?;
        let kr_rect = Rect::from_ltrb(l, t, r, b)?;
        let mut pb = PathBuilder::new();
        pb.push_rect(kr_rect);
        pb.finish()
    }

    pub(super) fn build_bez_path(&self, path: &kurbo::BezPath) -> Option<Path> {
        if !matches!(path.elements().first(), Some(kurbo::PathEl::MoveTo(_))) {
            return None;
        }

        let mut pb = PathBuilder::new();
        for &el in path.elements() {
            match el {
                kurbo::PathEl::MoveTo(p) => {
                    let (x, y) = self.to_f32_point(p)?;
                    pb.move_to(x, y);
                }
                kurbo::PathEl::LineTo(p) => {
                    let (x, y) = self.to_f32_point(p)?;
                    pb.line_to(x, y);
                }
                kurbo::PathEl::QuadTo(c, p) => {
                    let (cx, cy) = self.to_f32_point(c)?;
                    let (px, py) = self.to_f32_point(p)?;
                    pb.quad_to(cx, cy, px, py);
                }
                kurbo::PathEl::CurveTo(c1, c2, p) => {
                    let (c1x, c1y) = self.to_f32_point(c1)?;
                    let (c2x, c2y) = self.to_f32_point(c2)?;
                    let (px, py) = self.to_f32_point(p)?;
                    pb.cubic_to(c1x, c1y, c2x, c2y, px, py);
                }
                kurbo::PathEl::ClosePath => pb.close(),
            }
        }
        pb.finish()
    }

    pub(super) fn build_squiggle_path(
        &self,
        start_x: f64,
        end_x: f64,
        baseline_y: f64,
    ) -> Option<Path> {
        let y_mid = baseline_y + SQUIGGLE_BASELINE_OFFSET_PT;
        let y_margin = SQUIGGLE_AMPLITUDE_PT + SQUIGGLE_STROKE_WIDTH_PT;
        if y_mid + y_margin < 0.0 || y_mid - y_margin > self.page_height_pt {
            return None;
        }

        let x_margin = SQUIGGLE_HALF_PERIOD_PT + SQUIGGLE_STROKE_WIDTH_PT;
        let vis_min_x = -x_margin;
        let vis_max_x = self.page_width_pt + x_margin;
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

        let mut pb = PathBuilder::new();
        let max_exact_step = (1_u64 << 50) as f64;
        if k_end_f > max_exact_step || (k_end_f - k_start_f) > MAX_SQUIGGLE_HALF_PERIODS {
            let (sx, sy) = self.to_f32_coords(vis_start, y_mid)?;
            let (ex, ey) = self.to_f32_coords(vis_end, y_mid)?;
            pb.move_to(sx, sy);
            pb.line_to(ex, ey);
            return pb.finish();
        }

        let k_start = k_start_f as u64;
        let k_end = k_end_f as u64;
        let first_x = start_x + k_start as f64 * SQUIGGLE_HALF_PERIOD_PT;
        if first_x >= end_x || k_end <= k_start {
            return None;
        }

        let (fx, fy) = self.to_f32_coords(first_x, squiggle_y_at(k_start, y_mid))?;
        pb.move_to(fx, fy);

        for k in (k_start + 1)..=k_end {
            let prev_x = start_x + (k - 1) as f64 * SQUIGGLE_HALF_PERIOD_PT;
            let prev_y = squiggle_y_at(k - 1, y_mid);
            let next_x = start_x + k as f64 * SQUIGGLE_HALF_PERIOD_PT;
            let next_y = squiggle_y_at(k, y_mid);

            if next_x >= end_x {
                let t = ((end_x - prev_x) / SQUIGGLE_HALF_PERIOD_PT).clamp(0.0, 1.0);
                let y = prev_y + (next_y - prev_y) * t;
                let (ex, ey) = self.to_f32_coords(end_x, y)?;
                pb.line_to(ex, ey);
                break;
            }
            let (nx, ny) = self.to_f32_coords(next_x, next_y)?;
            pb.line_to(nx, ny);
        }

        pb.finish()
    }

    pub(super) fn to_f32_point(&self, point: kurbo::Point) -> Option<(f32, f32)> {
        self.to_f32_coords(point.x, point.y)
    }

    pub(super) fn to_f32_coords(&self, x: f64, y: f64) -> Option<(f32, f32)> {
        let xf = narrow_finite_f32(x)?;
        let yf = narrow_finite_f32(y)?;
        if !(self.page_height_f32 - yf).is_finite() || !(self.page_width_f32 - xf).is_finite() {
            return None;
        }
        Some((xf, yf))
    }
}
