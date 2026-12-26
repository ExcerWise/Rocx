use super::*;

impl RenderSession<'_> {
    pub(super) fn active_ctx(&mut self) -> &mut RenderContext {
        self.blur_layers
            .last_mut()
            .map_or(&mut *self.root_ctx, |layer| &mut layer.ctx)
    }

    pub(super) fn active_base_transform(&self) -> kurbo::Affine {
        self.blur_layers
            .last()
            .map_or(self.base_transform, |layer| layer.base_transform)
    }

    pub(super) fn current_transform(&self) -> kurbo::Affine {
        self.active_base_transform() * self.current_local_transform
    }

    pub(super) fn replay_command(&mut self, cmd: &DisplayCommand) -> Result<(), RenderError> {
        match cmd {
            DisplayCommand::FillRect { rect, color } => self.draw_fill_rect(*rect, *color),
            DisplayCommand::StrokeRect {
                rect,
                color,
                width_pt,
            } => self.draw_stroke_rect(*rect, *color, *width_pt),
            DisplayCommand::FillPath { path, color } => self.draw_fill_path(path, *color),
            DisplayCommand::FillPathBrush(fill) => return self.draw_fill_path_brush(fill),
            DisplayCommand::StrokePath {
                path,
                color,
                width_pt,
            } => self.draw_stroke_path(path, *color, *width_pt),
            DisplayCommand::StrokePathStyled {
                path,
                color,
                width_pt,
                dash,
            } => self.draw_stroke_path_styled(path, *color, f64::from(*width_pt), *dash),
            DisplayCommand::StrokePathBrush(stroke) => return self.draw_stroke_path_brush(stroke),
            DisplayCommand::DrawGlyphRun {
                font_key,
                size_pt,
                color,
                glyphs,
            } => self.draw_glyph_run(*font_key, *size_pt, *color, 0, glyphs),
            DisplayCommand::DrawGlyphRunStyled {
                font_key,
                size_pt,
                color,
                synthesis_flags,
                glyphs,
            } => self.draw_glyph_run(*font_key, *size_pt, *color, *synthesis_flags, glyphs),
            DisplayCommand::DrawGlyphRunVariable(run) => self.draw_glyph_run_variable(run),
            DisplayCommand::StrokeGlyphRun(run) => return self.draw_stroke_glyph_run(run),
            DisplayCommand::PushClip(rect) => self.push_clip(*rect),
            DisplayCommand::PushClipPath(clip) => self.push_clip_path(clip),
            DisplayCommand::PopClip => self.pop_clip(),
            DisplayCommand::PushTransform(affine) => self.push_transform(*affine),
            DisplayCommand::PopTransform => self.pop_transform(),
            DisplayCommand::PushOpacity(opacity) => self.push_opacity(*opacity),
            DisplayCommand::PopOpacity => self.pop_opacity(),
            DisplayCommand::PushLayer {
                blend_mode,
                opacity,
                blur_radius_pt,
            } => self.push_layer(*blend_mode, *opacity, *blur_radius_pt),
            DisplayCommand::PopLayer => self.pop_layer(),
            DisplayCommand::DrawImage {
                rect,
                image,
                opacity,
            } => return self.draw_image(*rect, image, *opacity),
            DisplayCommand::SpellSquiggle {
                start_x,
                end_x,
                baseline_y,
                color,
            } => self.draw_spell_squiggle(*start_x, *end_x, *baseline_y, *color),
        }
        Ok(())
    }

    pub(super) fn can_cull_in_page_space(&self) -> bool {
        self.current_local_transform == kurbo::Affine::IDENTITY
    }

    pub(super) fn intersects_tile(&self, rect: kurbo::Rect, pad: f64) -> bool {
        if !self.can_cull_in_page_space() {
            return true;
        }
        let b = self.tile_bounds_pt;
        let x0 = rect.x0.min(rect.x1);
        let x1 = rect.x0.max(rect.x1);
        let y0 = rect.y0.min(rect.y1);
        let y1 = rect.y0.max(rect.y1);
        x1 >= b.x0 - pad && x0 <= b.x1 + pad && y1 >= b.y0 - pad && y0 <= b.y1 + pad
    }

    pub(super) fn draw_fill_rect(&mut self, rect: kurbo::Rect, color: Rgba8) {
        if !rect_is_finite(rect) || !self.intersects_tile(rect, 0.5) {
            return;
        }
        let ctx = self.active_ctx();
        ctx.set_paint(color.to_peniko());
        ctx.fill_rect(&rect);
    }

    pub(super) fn draw_stroke_rect(&mut self, rect: kurbo::Rect, color: Rgba8, width_pt: f64) {
        if !rect_is_finite(rect)
            || !stroke_width_is_bounded(width_pt)
            || !self.intersects_tile(rect, width_pt * 0.5 + 1.0)
        {
            return;
        }
        let ctx = self.active_ctx();
        ctx.set_paint(color.to_peniko());
        ctx.set_stroke(kurbo::Stroke::new(width_pt).with_join(kurbo::Join::Miter));
        ctx.stroke_rect(&rect);
    }

    pub(super) fn draw_fill_path(&mut self, path: &kurbo::BezPath, color: Rgba8) {
        if !is_renderable_path(path) || !self.intersects_tile(path.bounding_box(), 1.0) {
            return;
        }
        let ctx = self.active_ctx();
        ctx.set_fill_rule(peniko::Fill::NonZero);
        ctx.set_paint(color.to_peniko());
        ctx.fill_path(path);
    }

    pub(super) fn draw_fill_path_brush(&mut self, fill: &BrushFillPath) -> Result<(), RenderError> {
        if !is_renderable_path(&fill.path) || !self.intersects_tile(fill.path.bounding_box(), 1.0) {
            return Ok(());
        }
        if !self.apply_paint_brush(&fill.brush)? {
            return Ok(());
        }
        let ctx = self.active_ctx();
        ctx.set_fill_rule(peniko_fill_rule(fill.fill_rule));
        ctx.fill_path(&fill.path);
        ctx.set_fill_rule(peniko::Fill::NonZero);
        ctx.reset_paint_transform();
        Ok(())
    }

    pub(super) fn draw_stroke_path(&mut self, path: &kurbo::BezPath, color: Rgba8, width_pt: f64) {
        if !is_renderable_path(path)
            || !stroke_width_is_bounded(width_pt)
            || !self.intersects_tile(path.bounding_box(), width_pt * 0.5 + 1.0)
        {
            return;
        }
        let ctx = self.active_ctx();
        ctx.set_paint(color.to_peniko());
        ctx.set_stroke(kurbo::Stroke::new(width_pt));
        ctx.stroke_path(path);
    }

    pub(super) fn draw_stroke_path_styled(
        &mut self,
        path: &kurbo::BezPath,
        color: Rgba8,
        width_pt: f64,
        dash: StrokeDash,
    ) {
        let pad = if dash == StrokeDash::Double {
            width_pt * 1.5 + 1.0
        } else {
            width_pt * 0.5 + 1.0
        };
        if !is_renderable_path(path)
            || !stroke_width_is_bounded(width_pt)
            || color.a == 0
            || !self.intersects_tile(path.bounding_box(), pad)
        {
            return;
        }
        let ctx = self.active_ctx();
        ctx.set_paint(color.to_peniko());
        if dash == StrokeDash::Double {
            let (sub_w, subpaths) = double_border_subpaths(path, width_pt);
            ctx.set_stroke(kurbo::Stroke::new(sub_w));
            for sub in &subpaths {
                ctx.stroke_path(sub);
            }
            return;
        }
        let mut stroke = kurbo::Stroke::new(width_pt);
        if let Some(intervals) = stroke_dash_intervals(dash, width_pt) {
            stroke = stroke.with_dashes(0.0, intervals);
        }
        ctx.set_stroke(stroke);
        ctx.stroke_path(path);
    }

    pub(super) fn draw_stroke_path_brush(
        &mut self,
        stroke_cmd: &BrushStrokePath,
    ) -> Result<(), RenderError> {
        let Some(plan) = build_stroke_plan(&stroke_cmd.style) else {
            return Ok(());
        };
        let width_pt = f64::from(stroke_cmd.style.width_pt);
        let pad = if plan.is_double {
            width_pt * 1.5 + 1.0
        } else {
            width_pt * (plan.stroke.miter_limit.clamp(1.0, 100.0) * 0.5) + 1.0
        };
        if !is_renderable_path(&stroke_cmd.path)
            || !self.intersects_tile(stroke_cmd.path.bounding_box(), pad)
        {
            return Ok(());
        }
        if !self.apply_paint_brush(&stroke_cmd.style.brush)? {
            return Ok(());
        }
        let ctx = self.active_ctx();
        if plan.is_double {
            let (sub_w, subpaths) = double_border_subpaths(&stroke_cmd.path, width_pt);
            let mut sub_stroke = plan.stroke;
            sub_stroke.width = sub_w;
            ctx.set_stroke(sub_stroke);
            for sub in &subpaths {
                ctx.stroke_path(sub);
            }
        } else {
            ctx.set_stroke(plan.stroke);
            ctx.stroke_path(&stroke_cmd.path);
        }
        ctx.reset_paint_transform();
        Ok(())
    }

    pub(super) fn draw_glyph_run(
        &mut self,
        font_key: u64,
        size_pt: f32,
        color: Rgba8,
        synthesis_flags: u8,
        glyphs: &[PositionedGlyph],
    ) {
        self.draw_glyph_run_inner(font_key, size_pt, color, synthesis_flags, &[], glyphs);
    }

    pub(super) fn draw_glyph_run_variable(&mut self, run: &VariableGlyphRun) {
        self.draw_glyph_run_inner(
            run.font_key,
            run.size_pt,
            run.color,
            run.synthesis_flags,
            &run.variations,
            &run.glyphs,
        );
    }

    pub(super) fn resolve_cached_glyph_outline(
        &mut self,
        font_key: u64,
        glyph_id: u32,
        size_pt: f32,
        synthesis_flags: u8,
        variations: &[(u32, f32)],
    ) -> Option<Arc<kurbo::BezPath>> {
        if !variations.is_empty() {
            return self
                .glyphs
                .glyph_outline_variable(font_key, glyph_id, size_pt, synthesis_flags, variations)
                .filter(is_renderable_path)
                .map(Arc::new);
        }
        let cache_key = (font_key, glyph_id, size_pt.to_bits(), synthesis_flags);
        if let Some(cached) = self.glyph_outline_cache.get(&cache_key) {
            return cached.clone();
        }
        let loaded = if synthesis_flags == 0 {
            self.glyphs.glyph_outline(font_key, glyph_id, size_pt)
        } else {
            self.glyphs
                .glyph_outline_styled(font_key, glyph_id, size_pt, synthesis_flags)
        }
        .filter(is_renderable_path)
        .map(Arc::new);
        if self.glyph_outline_cache.len() < MAX_TILE_GLYPH_OUTLINES {
            self.glyph_outline_cache.insert(cache_key, loaded.clone());
        }
        loaded
    }

    pub(super) fn draw_glyph_run_inner(
        &mut self,
        font_key: u64,
        size_pt: f32,
        color: Rgba8,
        synthesis_flags: u8,
        variations: &[(u32, f32)],
        glyphs: &[PositionedGlyph],
    ) {
        let size_f64 = f64::from(size_pt);
        if !size_f64.is_finite() || size_pt <= 0.0 || size_f64 > MAX_COORD_PT || glyphs.is_empty() {
            return;
        }
        let active_transform = self.current_transform();
        let can_cull = self.can_cull_in_page_space();
        let cull_margin = size_f64.mul_add(2.0, 2.0);
        let min_x = self.tile_bounds_pt.x0 - cull_margin;
        let max_x = self.tile_bounds_pt.x1 + cull_margin;
        let min_y = self.tile_bounds_pt.y0 - cull_margin;
        let max_y = self.tile_bounds_pt.y1 + cull_margin;
        self.active_ctx().set_paint(color.to_peniko());

        for glyph in glyphs {
            let gx = f64::from(glyph.x);
            let gy = f64::from(glyph.y);
            if !coord_is_bounded(gx) || !coord_is_bounded(gy) {
                continue;
            }
            if can_cull && (gx < min_x || gx > max_x || gy < min_y || gy > max_y) {
                continue;
            }
            let Some(outline) = self.resolve_cached_glyph_outline(
                font_key,
                glyph.glyph_id,
                size_pt,
                synthesis_flags,
                variations,
            ) else {
                continue;
            };
            let glyph_transform = active_transform * kurbo::Affine::translate((gx, gy));
            let ctx = self.active_ctx();
            ctx.set_transform(glyph_transform);
            ctx.fill_path(&outline);
        }

        self.active_ctx().set_transform(active_transform);
    }

    pub(super) fn draw_stroke_glyph_run(
        &mut self,
        run: &StrokedGlyphRun,
    ) -> Result<(), RenderError> {
        let size_f64 = f64::from(run.size_pt);
        if !size_f64.is_finite()
            || run.size_pt <= 0.0
            || size_f64 > MAX_COORD_PT
            || run.glyphs.is_empty()
        {
            return Ok(());
        }
        let Some(plan) = build_stroke_plan(&run.stroke) else {
            return Ok(());
        };
        if !self.apply_paint_brush(&run.stroke.brush)? {
            return Ok(());
        }
        let width_pt = f64::from(run.stroke.width_pt);
        let active_transform = self.current_transform();
        let can_cull = self.can_cull_in_page_space();
        let cull_margin = size_f64.mul_add(2.0, width_pt + 2.0);
        let min_x = self.tile_bounds_pt.x0 - cull_margin;
        let max_x = self.tile_bounds_pt.x1 + cull_margin;
        let min_y = self.tile_bounds_pt.y0 - cull_margin;
        let max_y = self.tile_bounds_pt.y1 + cull_margin;

        let mut stroke = plan.stroke;
        if plan.is_double {
            stroke.width = (width_pt.abs().max(0.5) / 3.0).max(0.35);
        }
        {
            let ctx = self.active_ctx();
            ctx.set_transform(active_transform);
            ctx.set_stroke(stroke);
        }

        for glyph in &run.glyphs {
            let gx = f64::from(glyph.x);
            let gy = f64::from(glyph.y);
            if !coord_is_bounded(gx) || !coord_is_bounded(gy) {
                continue;
            }
            if can_cull && (gx < min_x || gx > max_x || gy < min_y || gy > max_y) {
                continue;
            }
            let Some(outline) = self.resolve_cached_glyph_outline(
                run.font_key,
                glyph.glyph_id,
                run.size_pt,
                run.synthesis_flags,
                &run.variations,
            ) else {
                continue;
            };
            let mut positioned = (*outline).clone();
            positioned.apply_affine(kurbo::Affine::translate((gx, gy)));
            let ctx = self.active_ctx();
            if plan.is_double {
                let (_, subpaths) = double_border_subpaths(&positioned, width_pt);
                for sub in &subpaths {
                    ctx.stroke_path(sub);
                }
            } else {
                ctx.stroke_path(&positioned);
            }
        }

        self.active_ctx().reset_paint_transform();
        Ok(())
    }

    pub(super) fn apply_paint_brush(&mut self, brush: &PaintBrush) -> Result<bool, RenderError> {
        match brush {
            PaintBrush::Solid(color) => {
                if color.a == 0 {
                    return Ok(false);
                }
                let ctx = self.active_ctx();
                ctx.set_paint(color.to_peniko());
                ctx.reset_paint_transform();
                Ok(true)
            }
            PaintBrush::LinearGradient {
                start,
                end,
                spread,
                stops,
                transform,
            } => Ok(self.apply_linear_gradient_brush(*start, *end, *spread, stops, *transform)),
            PaintBrush::RadialGradient {
                center0,
                radius0,
                center1,
                radius1,
                spread,
                stops,
                transform,
            } => Ok(self.apply_radial_gradient_brush(&RadialBrushSpec {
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
            } => self.apply_pattern_brush(
                image,
                *tile_width_pt,
                *tile_height_pt,
                *opacity,
                *transform,
            ),
        }
    }

    pub(super) fn apply_linear_gradient_brush(
        &mut self,
        start: kurbo::Point,
        end: kurbo::Point,
        spread: BrushSpread,
        stops: &[PaintGradientStop],
        transform: kurbo::Affine,
    ) -> bool {
        if !point_is_finite(start) || !point_is_finite(end) || !affine_is_finite(transform) {
            return false;
        }
        let normalized = normalize_gradient_stops(stops);
        let Some(last) = normalized.last().copied() else {
            return false;
        };
        let ctx = self.active_ctx();
        if normalized.len() == 1 || start.distance(end) <= 1e-6 {
            ctx.set_paint(last.color);
            ctx.reset_paint_transform();
            return true;
        }
        let grad = peniko::Gradient::new_linear(start, end)
            .with_extend(peniko_extend(spread))
            .with_stops(normalized.as_slice());
        ctx.set_paint(grad);
        ctx.set_paint_transform(transform);
        true
    }

    pub(super) fn apply_radial_gradient_brush(&mut self, spec: &RadialBrushSpec<'_>) -> bool {
        if !point_is_finite(spec.center0)
            || !point_is_finite(spec.center1)
            || !radius_is_bounded(spec.radius0)
            || !radius_is_bounded(spec.radius1)
            || !affine_is_finite(spec.transform)
        {
            return false;
        }
        let normalized = normalize_gradient_stops(spec.stops);
        let Some(last) = normalized.last().copied() else {
            return false;
        };
        let ctx = self.active_ctx();
        let degenerate = spec.center0.distance(spec.center1) <= 1e-6
            && f64::from((spec.radius1 - spec.radius0).abs()) <= 1e-6;
        if normalized.len() == 1 || degenerate {
            ctx.set_paint(last.color);
            ctx.reset_paint_transform();
            return true;
        }
        let grad = peniko::Gradient::new_two_point_radial(
            spec.center0,
            spec.radius0,
            spec.center1,
            spec.radius1,
        )
        .with_extend(peniko_extend(spec.spread))
        .with_stops(normalized.as_slice());
        ctx.set_paint(grad);
        ctx.set_paint_transform(spec.transform);
        true
    }

    pub(super) fn apply_pattern_brush(
        &mut self,
        image: &Arc<RasterImageData>,
        tile_width_pt: f64,
        tile_height_pt: f64,
        opacity: f32,
        transform: kurbo::Affine,
    ) -> Result<bool, RenderError> {
        let (w, h, expected_len) = validate_raster_payload(image)?;
        let alpha = if opacity.is_finite() {
            opacity.clamp(0.0, 1.0)
        } else {
            return Ok(false);
        };
        if alpha <= 0.0
            || !tile_dim_is_bounded(tile_width_pt)
            || !tile_dim_is_bounded(tile_height_pt)
            || !affine_is_finite(transform)
        {
            return Ok(false);
        }
        let pixmap = self.cached_pixmap_validated(image, w, h, expected_len);
        let img_paint = VelloImage {
            image: ImageSource::Pixmap(pixmap),
            sampler: peniko::ImageSampler::new()
                .with_extend(peniko::Extend::Repeat)
                .with_alpha(alpha),
        };
        let paint_xform = transform
            * kurbo::Affine::scale_non_uniform(
                tile_width_pt / f64::from(image.width_px),
                tile_height_pt / f64::from(image.height_px),
            );
        let ctx = self.active_ctx();
        ctx.set_paint(img_paint);
        ctx.set_paint_transform(paint_xform);
        Ok(true)
    }

    pub(super) fn push_transform(&mut self, affine: kurbo::Affine) {
        if self.push_stack.len() >= MAX_STATE_DEPTH {
            return;
        }
        let coeffs = affine.as_coeffs();
        let prev = self.current_local_transform;
        let next = if coeffs.iter().all(|c| c.is_finite()) {
            prev * affine
        } else {
            prev
        };
        self.push_stack.push(RenderPushKind::Transform(prev));
        self.current_local_transform = next;
        let xform = self.current_transform();
        self.active_ctx().set_transform(xform);
    }

    pub(super) fn pop_transform(&mut self) {
        if let Some(RenderPushKind::Transform(prev)) = self.push_stack.last().copied() {
            self.push_stack.pop();
            self.current_local_transform = prev;
            let xform = self.current_transform();
            self.active_ctx().set_transform(xform);
        }
    }

    pub(super) fn push_opacity(&mut self, opacity: f32) {
        if self.push_stack.len() >= MAX_STATE_DEPTH {
            return;
        }
        let clamped = if opacity.is_finite() {
            opacity.clamp(0.0, 1.0)
        } else {
            1.0
        };
        self.active_ctx().push_opacity_layer(clamped);
        self.push_stack.push(RenderPushKind::Opacity);
    }

    pub(super) fn pop_opacity(&mut self) {
        if matches!(self.push_stack.last(), Some(RenderPushKind::Opacity)) {
            self.push_stack.pop();
            self.active_ctx().pop_layer();
        }
    }

    pub(super) fn push_layer(
        &mut self,
        blend_mode: LayerBlendMode,
        opacity: f32,
        blur_radius_pt: f32,
    ) {
        if self.push_stack.len() >= MAX_STATE_DEPTH {
            return;
        }
        let alpha = if opacity.is_finite() {
            opacity.clamp(0.0, 1.0)
        } else {
            1.0
        };
        let radius_pt = if blur_radius_pt.is_finite() && blur_radius_pt > 0.0 {
            blur_radius_pt.min(MAX_LAYER_BLUR_RADIUS_PT)
        } else {
            0.0
        };
        if radius_pt > 0.0
            && self.blur_layers.len() < MAX_BLUR_LAYER_DEPTH
            && let Some(layer) = self.build_blur_layer_state(blend_mode, alpha, radius_pt)
        {
            self.tile_bounds_pt = compute_rect_bounds_pt(
                layer.origin_px,
                layer.width_px,
                layer.height_px,
                self.scale_factor,
            );
            self.blur_layers.push(layer);
            let xform = self.current_transform();
            self.active_ctx().set_transform(xform);
            self.push_stack.push(RenderPushKind::BlurLayer);
            return;
        }
        self.active_ctx().push_layer(
            None,
            Some(peniko_blend_mode(blend_mode)),
            Some(alpha),
            None,
            None,
        );
        self.push_stack.push(RenderPushKind::Layer);
    }

    pub(super) fn build_blur_layer_state(
        &self,
        blend_mode: LayerBlendMode,
        opacity: f32,
        radius_pt: f32,
    ) -> Option<BlurLayerState> {
        let sigma_px = (f64::from(radius_pt) * self.scale_factor).min(f64::from(MAX_BLUR_PAD_PX));
        if sigma_px <= 0.25 {
            return None;
        }
        let requested_pad = (3.0 * sigma_px).ceil().min(f64::from(MAX_BLUR_PAD_PX)) as u32;
        let (base_origin, base_w, base_h) = self.blur_layers.last().map_or(
            (
                (
                    i64::from(self.tile_origin_px.0),
                    i64::from(self.tile_origin_px.1),
                ),
                u32::from(self.tile_width_px),
                u32::from(self.tile_height_px),
            ),
            |outer| {
                (
                    outer.origin_px,
                    u32::from(outer.width_px),
                    u32::from(outer.height_px),
                )
            },
        );
        let pad_px = bounded_blur_pad(base_w, base_h, requested_pad);
        let padded_w = u16::try_from(base_w.saturating_add(pad_px.saturating_mul(2))).ok()?;
        let padded_h = u16::try_from(base_h.saturating_add(pad_px.saturating_mul(2))).ok()?;
        let origin_x = base_origin.0 - i64::from(pad_px);
        let origin_y = base_origin.1 - i64::from(pad_px);
        let ctx = RenderContext::new(padded_w, padded_h);
        let base_transform = kurbo::Affine::translate((-(origin_x as f64), -(origin_y as f64)))
            * kurbo::Affine::scale(self.scale_factor);
        Some(BlurLayerState {
            ctx,
            base_transform,
            origin_px: (origin_x, origin_y),
            width_px: padded_w,
            height_px: padded_h,
            saved_tile_bounds_pt: self.tile_bounds_pt,
            blend_mode,
            opacity,
            sigma_px,
        })
    }

    pub(super) fn pop_layer(&mut self) {
        match self.push_stack.last().copied() {
            Some(RenderPushKind::Layer) => {
                self.push_stack.pop();
                self.active_ctx().pop_layer();
            }
            Some(RenderPushKind::BlurLayer) => {
                self.push_stack.pop();
                self.finish_blur_layer();
            }
            _ => {}
        }
    }

    pub(super) fn finish_blur_layer(&mut self) {
        let Some(mut layer) = self.blur_layers.pop() else {
            return;
        };
        self.tile_bounds_pt = layer.saved_tile_bounds_pt;
        layer.ctx.flush();
        let mut pixmap = Pixmap::new(layer.width_px, layer.height_px);
        let mut resources = Resources::new();
        let settings = RasterizerSettings {
            target_init: TargetInit::Clear(peniko::Color::TRANSPARENT),
            ..Default::default()
        };
        layer.ctx.render_with(&mut pixmap, &mut resources, settings);
        blur_pixmap_separable(&mut pixmap, layer.sigma_px);

        let parent_origin_px = self.blur_layers.last().map_or(
            (
                i64::from(self.tile_origin_px.0),
                i64::from(self.tile_origin_px.1),
            ),
            |outer| outer.origin_px,
        );
        let dx = (layer.origin_px.0 - parent_origin_px.0) as f64;
        let dy = (layer.origin_px.1 - parent_origin_px.1) as f64;
        let dest_rect = kurbo::Rect::new(
            dx,
            dy,
            dx + f64::from(layer.width_px),
            dy + f64::from(layer.height_px),
        );
        let restore_xform = self.current_transform();
        let parent_ctx = self.active_ctx();
        let needs_blend_layer = layer.blend_mode != LayerBlendMode::Normal || layer.opacity < 1.0;
        parent_ctx.set_transform(kurbo::Affine::IDENTITY);
        if needs_blend_layer {
            parent_ctx.push_layer(
                None,
                Some(peniko_blend_mode(layer.blend_mode)),
                Some(layer.opacity),
                None,
                None,
            );
        }
        let img_paint = VelloImage {
            image: ImageSource::Pixmap(Arc::new(pixmap)),
            sampler: peniko::ImageSampler::new().with_quality(peniko::ImageQuality::Low),
        };
        parent_ctx.set_paint(img_paint);
        parent_ctx.set_paint_transform(kurbo::Affine::translate((dx, dy)));
        parent_ctx.fill_rect(&dest_rect);
        parent_ctx.reset_paint_transform();
        if needs_blend_layer {
            parent_ctx.pop_layer();
        }
        parent_ctx.set_transform(restore_xform);
    }

    pub(super) fn draw_image(
        &mut self,
        rect: kurbo::Rect,
        image: &Arc<RasterImageData>,
        opacity: f32,
    ) -> Result<(), RenderError> {
        let (w, h, expected_len) = validate_raster_payload(image)?;
        let alpha = if opacity.is_finite() {
            opacity.clamp(0.0, 1.0)
        } else {
            return Ok(());
        };
        if alpha <= 0.0
            || !rect_is_finite(rect)
            || rect.width() <= 0.0
            || rect.height() <= 0.0
            || !self.intersects_tile(rect, 1.0)
        {
            return Ok(());
        }
        let pixmap = self.cached_pixmap_validated(image, w, h, expected_len);
        let img_paint = VelloImage {
            image: ImageSource::Pixmap(pixmap),
            sampler: peniko::ImageSampler::default().with_alpha(alpha),
        };
        let paint_xform = kurbo::Affine::translate((rect.x0, rect.y0))
            * kurbo::Affine::scale_non_uniform(
                rect.width() / f64::from(image.width_px),
                rect.height() / f64::from(image.height_px),
            );
        let ctx = self.active_ctx();
        ctx.set_paint(img_paint);
        ctx.set_paint_transform(paint_xform);
        ctx.fill_rect(&rect);
        ctx.reset_paint_transform();
        Ok(())
    }

    pub(super) fn cached_pixmap_validated(
        &mut self,
        image: &Arc<RasterImageData>,
        w: u16,
        h: u16,
        expected_len: usize,
    ) -> Arc<Pixmap> {
        if let Some(existing) = self.pixmap_cache.get(&image.id) {
            return Arc::clone(existing);
        }
        let mut owned = Vec::with_capacity(expected_len);
        owned.extend_from_slice(&image.rgba8);
        let pixmap = Arc::new(Pixmap::from_parts(
            owned,
            w,
            h,
            PixelMetadata {
                may_have_transparency: true,
                alpha_type: peniko::ImageAlphaType::Alpha,
            },
        ));
        if self.pixmap_cache.len() < MAX_CACHED_IMAGES {
            self.pixmap_cache.insert(image.id, Arc::clone(&pixmap));
        }
        pixmap
    }

    pub(super) fn push_clip(&mut self, rect: kurbo::Rect) {
        if self.push_stack.len() >= MAX_STATE_DEPTH {
            return;
        }
        // Keep clip depth balanced on malformed coordinates by clipping to an empty rectangle.
        let safe_rect = if rect_is_finite(rect) {
            rect
        } else {
            kurbo::Rect::ZERO
        };
        let ctx = self.active_ctx();
        ctx.set_fill_rule(peniko::Fill::NonZero);
        ctx.push_clip_rect(&safe_rect);
        self.push_stack.push(RenderPushKind::Clip);
    }

    pub(super) fn push_clip_path(&mut self, clip: &ClipPathCommand) {
        if self.push_stack.len() >= MAX_STATE_DEPTH {
            return;
        }
        let ctx = self.active_ctx();
        if is_renderable_path(&clip.path) {
            ctx.set_fill_rule(peniko_fill_rule(clip.fill_rule));
            ctx.push_clip_path(&clip.path);
            ctx.set_fill_rule(peniko::Fill::NonZero);
        } else {
            ctx.push_clip_rect(&kurbo::Rect::ZERO);
        }
        self.push_stack.push(RenderPushKind::Clip);
    }

    pub(super) fn pop_clip(&mut self) {
        if matches!(self.push_stack.last(), Some(RenderPushKind::Clip)) {
            self.push_stack.pop();
            self.active_ctx().pop_clip();
        }
    }

    pub(super) fn pop_all_state(&mut self) {
        while let Some(kind) = self.push_stack.pop() {
            match kind {
                RenderPushKind::Clip => self.active_ctx().pop_clip(),
                RenderPushKind::Opacity | RenderPushKind::Layer => self.active_ctx().pop_layer(),
                RenderPushKind::BlurLayer => self.finish_blur_layer(),
                RenderPushKind::Transform(prev) => {
                    self.current_local_transform = prev;
                    let xform = self.current_transform();
                    self.active_ctx().set_transform(xform);
                }
            }
        }
        self.current_local_transform = kurbo::Affine::IDENTITY;
        self.root_ctx.set_transform(self.base_transform);
    }

    pub(super) fn draw_spell_squiggle(
        &mut self,
        start_x: f64,
        end_x: f64,
        baseline_y: f64,
        color: Rgba8,
    ) {
        if !coord_is_bounded(start_x)
            || !coord_is_bounded(end_x)
            || !coord_is_bounded(baseline_y)
            || end_x <= start_x
        {
            return;
        }

        let cull_bounds = if self.can_cull_in_page_space() {
            self.tile_bounds_pt
        } else {
            kurbo::Rect::new(start_x, baseline_y - 8.0, end_x, baseline_y + 8.0)
        };
        let Some(path) = build_squiggle_path(start_x, end_x, baseline_y, cull_bounds) else {
            return;
        };

        let ctx = self.active_ctx();
        ctx.set_paint(color.to_peniko());
        ctx.set_stroke(kurbo::Stroke::new(SQUIGGLE_STROKE_WIDTH_PT));
        ctx.stroke_path(&path);
    }
}
