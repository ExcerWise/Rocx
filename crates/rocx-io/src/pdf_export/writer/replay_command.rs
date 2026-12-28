use super::{
    BTreeMap, BrushFillPath, BrushStrokePath, CidEmbedContext, CidRunInput, ClipPathCommand,
    DisplayCommand, FidelityDiagnosticKind, FidelityDiagnostics, Fill, FillRule, FontKey,
    FontRegistry, FontVariationCoord, IoError, KrillaImage, KrillaPaint, KrillaStrokeDash,
    MAX_PDF_CACHED_IMAGES, MAX_PDF_STATE_DEPTH, MAX_PDFA2B_STATE_DEPTH, NormalizedF32,
    PageDisplayList, PagePdfSemantics, PageTagSession, PdfComplianceProfile, PdfPageWriter,
    PdfPushKind, PositionedGlyph, RasterImageData, Rgba8, Size, StrokeDash, StrokedGlyphRun,
    Surface, Transform, VariableGlyphRun, build_krilla_stroke, double_border_subpaths,
    empty_clip_path, is_finite_f32, krilla_fill_rule, kurbo, load_glyph_outline_for_pdf,
    make_stroke, narrow_finite_f32, rect_is_finite_f32, sanitize_stroke_width,
    stroke_dash_intervals, to_krilla_transform, try_draw_glyph_run_cid,
    try_draw_invisible_searchable_cid, try_draw_stroked_glyph_run_cid, unpack_synthesis_flags,
    validate_raster_payload,
};

impl<'a, 'b, 'f, 'c, 'e, 's> PdfPageWriter<'a, 'b, 'f, 'c, 'e, 's> {
    pub(crate) fn new(
        surface: &'a mut Surface<'b>,
        fonts: &'f FontRegistry,
        page: &PageDisplayList,
        dims_f32: (f32, f32),
        image_cache: &'c mut BTreeMap<u64, KrillaImage>,
        cid_ctx: Option<CidEmbedContext<'e>>,
        semantics: Option<&'s PagePdfSemantics>,
    ) -> Self {
        Self {
            surface,
            fonts,
            page_width_pt: page.width_pt,
            page_height_pt: page.height_pt,
            page_width_f32: dims_f32.0,
            page_height_f32: dims_f32.1,
            push_stack: Vec::new(),
            active_q_depth: 0,
            compliance_profile: PdfComplianceProfile::Standard,
            image_cache,
            cid_ctx,
            semantics,
            diagnostics: FidelityDiagnostics::new(),
            active_surface_tag: false,
        }
    }

    pub(crate) fn with_compliance_profile(mut self, profile: PdfComplianceProfile) -> Self {
        self.compliance_profile = profile;
        self
    }

    pub(super) fn push_budget_available(&self, needed_q: usize) -> bool {
        if self.push_stack.len() >= MAX_PDF_STATE_DEPTH {
            return false;
        }
        if self.compliance_profile == PdfComplianceProfile::PdfA2b {
            return self.active_q_depth.saturating_add(needed_q) <= MAX_PDFA2B_STATE_DEPTH;
        }
        true
    }

    pub(crate) fn take_diagnostics(&mut self) -> FidelityDiagnostics {
        std::mem::take(&mut self.diagnostics)
    }

    pub(crate) fn replay_page(
        &mut self,
        commands: &[DisplayCommand],
        mut tag_session: Option<&mut PageTagSession<'_>>,
    ) -> Result<(), IoError> {
        for (cmd_idx, cmd) in commands.iter().enumerate() {
            if let Some(session) = tag_session.as_deref_mut() {
                self.active_surface_tag = session.begin_leaf_command(cmd_idx, cmd, self.surface);
            }
            let res = self.replay_command_at(cmd_idx, cmd);
            if let Some(session) = tag_session.as_deref_mut() {
                session.end_leaf_command(self.surface);
                self.active_surface_tag = false;
            }
            res?;
        }
        Ok(())
    }

    pub(super) fn replay_command_at(
        &mut self,
        cmd_idx: usize,
        cmd: &DisplayCommand,
    ) -> Result<(), IoError> {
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
            } => self.draw_glyph_run(cmd_idx, *font_key, *size_pt, *color, 0, glyphs),
            DisplayCommand::DrawGlyphRunStyled {
                font_key,
                size_pt,
                color,
                synthesis_flags,
                glyphs,
            } => self.draw_glyph_run(
                cmd_idx,
                *font_key,
                *size_pt,
                *color,
                *synthesis_flags,
                glyphs,
            ),
            DisplayCommand::DrawGlyphRunVariable(run) => self.draw_glyph_run_variable(cmd_idx, run),
            DisplayCommand::StrokeGlyphRun(run) => return self.draw_stroke_glyph_run(cmd_idx, run),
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

    pub(super) fn draw_fill_rect(&mut self, rect: kurbo::Rect, color: Rgba8) {
        if let Some(path) = self.build_rect_path(rect) {
            self.fill_path(&path, color);
        }
    }

    pub(super) fn draw_stroke_rect(&mut self, rect: kurbo::Rect, color: Rgba8, width_pt: f64) {
        let Some(width) = sanitize_stroke_width(width_pt) else {
            return;
        };
        if let Some(path) = self.build_rect_path(rect) {
            self.stroke_path(&path, color, width);
        }
    }

    pub(super) fn draw_fill_path(&mut self, path: &kurbo::BezPath, color: Rgba8) {
        if let Some(kr_path) = self.build_bez_path(path) {
            self.fill_path(&kr_path, color);
        }
    }

    pub(super) fn draw_fill_path_brush(&mut self, fill: &BrushFillPath) -> Result<(), IoError> {
        let Some(kr_path) = self.build_bez_path(&fill.path) else {
            return Ok(());
        };
        let Some((paint, opacity)) = self.build_krilla_paint(&fill.brush)? else {
            return Ok(());
        };
        self.surface.set_stroke(None);
        self.surface.set_fill(Some(Fill {
            paint,
            opacity,
            rule: krilla_fill_rule(fill.fill_rule),
        }));
        self.surface.draw_path(&kr_path);
        Ok(())
    }

    pub(super) fn draw_stroke_path(&mut self, path: &kurbo::BezPath, color: Rgba8, width_pt: f64) {
        let Some(width) = sanitize_stroke_width(width_pt) else {
            return;
        };
        if let Some(kr_path) = self.build_bez_path(path) {
            self.stroke_path(&kr_path, color, width);
        }
    }

    pub(super) fn draw_stroke_path_styled(
        &mut self,
        path: &kurbo::BezPath,
        color: Rgba8,
        width_pt: f64,
        dash: StrokeDash,
    ) {
        let Some(width) = sanitize_stroke_width(width_pt) else {
            return;
        };
        if color.a == 0 {
            return;
        }
        if dash == StrokeDash::Double {
            let (sub_w, subpaths) = double_border_subpaths(path, width_pt);
            let Some(sub_width) = sanitize_stroke_width(sub_w) else {
                return;
            };
            for sub in &subpaths {
                if let Some(kr_path) = self.build_bez_path(sub) {
                    self.stroke_path(&kr_path, color, sub_width);
                }
            }
            return;
        }
        let Some(kr_path) = self.build_bez_path(path) else {
            return;
        };
        let mut stroke = make_stroke(color, width);
        if let Some(intervals) = stroke_dash_intervals(dash, width_pt) {
            let array: Vec<f32> = intervals
                .into_iter()
                .filter_map(narrow_finite_f32)
                .filter(|&v| v > 0.0)
                .collect();
            if !array.is_empty() {
                stroke.dash = Some(KrillaStrokeDash { array, offset: 0.0 });
            }
        }
        self.surface.set_fill(None);
        self.surface.set_stroke(Some(stroke));
        self.surface.draw_path(&kr_path);
    }

    pub(super) fn draw_stroke_path_brush(
        &mut self,
        stroke_cmd: &BrushStrokePath,
    ) -> Result<(), IoError> {
        if !matches!(
            stroke_cmd.path.elements().first(),
            Some(kurbo::PathEl::MoveTo(_))
        ) {
            return Ok(());
        }
        let width_pt = f64::from(stroke_cmd.style.width_pt);
        let Some(width) = sanitize_stroke_width(width_pt) else {
            return Ok(());
        };
        let Some((paint, opacity)) = self.build_krilla_paint(&stroke_cmd.style.brush)? else {
            return Ok(());
        };
        if stroke_cmd.style.custom_dash.is_none() && stroke_cmd.style.dash == StrokeDash::Double {
            let (sub_w, subpaths) = double_border_subpaths(&stroke_cmd.path, width_pt);
            let Some(sub_width) = sanitize_stroke_width(sub_w) else {
                return Ok(());
            };
            let kr_stroke = build_krilla_stroke(paint, opacity, sub_width, &stroke_cmd.style, true);
            for sub in &subpaths {
                if let Some(kr_path) = self.build_bez_path(sub) {
                    self.surface.set_fill(None);
                    self.surface.set_stroke(Some(kr_stroke.clone()));
                    self.surface.draw_path(&kr_path);
                }
            }
            return Ok(());
        }
        let Some(kr_path) = self.build_bez_path(&stroke_cmd.path) else {
            return Ok(());
        };
        let kr_stroke = build_krilla_stroke(paint, opacity, width, &stroke_cmd.style, false);
        self.surface.set_fill(None);
        self.surface.set_stroke(Some(kr_stroke));
        self.surface.draw_path(&kr_path);
        Ok(())
    }

    pub(super) fn draw_glyph_run(
        &mut self,
        cmd_idx: usize,
        font_key: u64,
        size_pt: f32,
        color: Rgba8,
        synthesis_flags: u8,
        glyphs: &[PositionedGlyph],
    ) {
        if color.a == 0 || !size_pt.is_finite() || size_pt <= 0.0 || glyphs.is_empty() {
            return;
        }
        if let Some(cid_ctx) = self.cid_ctx.as_mut() {
            let run_sem = self.semantics.and_then(|sem| sem.run_texts.get(&cmd_idx));
            let input = CidRunInput {
                font_key,
                size_pt,
                color,
                synthesis_flags,
                glyphs,
                semantics: run_sem,
            };
            if try_draw_glyph_run_cid(self.surface, self.fonts, cid_ctx, &input) {
                return;
            }
            if synthesis_flags != 0 {
                self.diagnostics.record(
                    FidelityDiagnosticKind::FontOutlineFallbackSynthesized,
                    "synthesized_style",
                );
            } else if cid_ctx.outlined_fonts.contains(&FontKey(font_key)) {
                self.diagnostics.record(
                    FidelityDiagnosticKind::FontOutlineFallbackUnsubsettable,
                    "subset_retry_outlined",
                );
            } else {
                self.diagnostics.record(
                    FidelityDiagnosticKind::FontOutlineFallbackUnsubsettable,
                    "cid_fallback_outline",
                );
            }
        }
        self.draw_glyph_run_outlined(font_key, size_pt, color, synthesis_flags, glyphs);
        if synthesis_flags != 0
            && let Some(cid_ctx) = self.cid_ctx.as_mut()
        {
            let run_sem = self.semantics.and_then(|sem| sem.run_texts.get(&cmd_idx));
            let input = CidRunInput {
                font_key,
                size_pt,
                color,
                synthesis_flags,
                glyphs,
                semantics: run_sem,
            };
            let _ = try_draw_invisible_searchable_cid(self.surface, self.fonts, cid_ctx, &input);
        }
    }

    pub(super) fn draw_glyph_run_variable(&mut self, cmd_idx: usize, run: &VariableGlyphRun) {
        if run.color.a == 0
            || !run.size_pt.is_finite()
            || run.size_pt <= 0.0
            || run.glyphs.is_empty()
        {
            return;
        }
        let coords: Vec<FontVariationCoord> = run
            .variations
            .iter()
            .filter_map(|&(tag, value)| FontVariationCoord::new(tag.to_be_bytes(), value).ok())
            .collect();
        if self.cid_ctx.is_some() {
            self.diagnostics.record(
                FidelityDiagnosticKind::FontOutlineFallbackVariable,
                "variable_font",
            );
        }
        self.draw_glyph_run_outlined_inner(
            run.font_key,
            run.size_pt,
            run.color,
            run.synthesis_flags,
            &coords,
            &run.glyphs,
        );
        if let Some(cid_ctx) = self.cid_ctx.as_mut() {
            let run_sem = self.semantics.and_then(|sem| sem.run_texts.get(&cmd_idx));
            let input = CidRunInput {
                font_key: run.font_key,
                size_pt: run.size_pt,
                color: run.color,
                synthesis_flags: run.synthesis_flags,
                glyphs: &run.glyphs,
                semantics: run_sem,
            };
            let _ = try_draw_invisible_searchable_cid(self.surface, self.fonts, cid_ctx, &input);
        }
    }

    pub(super) fn draw_stroke_glyph_run(
        &mut self,
        cmd_idx: usize,
        run: &StrokedGlyphRun,
    ) -> Result<(), IoError> {
        if !run.size_pt.is_finite() || run.size_pt <= 0.0 || run.glyphs.is_empty() {
            return Ok(());
        }
        let width_pt = f64::from(run.stroke.width_pt);
        let Some(width) = sanitize_stroke_width(width_pt) else {
            return Ok(());
        };
        let Some((paint, opacity)) = self.build_krilla_paint(&run.stroke.brush)? else {
            return Ok(());
        };
        let is_double = run.stroke.custom_dash.is_none() && run.stroke.dash == StrokeDash::Double;
        let can_try_cid = run.variations.is_empty() && run.synthesis_flags == 0 && !is_double;
        if can_try_cid && let Some(cid_ctx) = self.cid_ctx.as_mut() {
            let run_sem = self.semantics.and_then(|sem| sem.run_texts.get(&cmd_idx));
            let input = CidRunInput {
                font_key: run.font_key,
                size_pt: run.size_pt,
                color: Rgba8::BLACK,
                synthesis_flags: 0,
                glyphs: &run.glyphs,
                semantics: run_sem,
            };
            let kr_stroke = build_krilla_stroke(paint.clone(), opacity, width, &run.stroke, false);
            if try_draw_stroked_glyph_run_cid(self.surface, self.fonts, cid_ctx, &input, kr_stroke)
            {
                return Ok(());
            }
        }
        self.record_stroked_glyph_fallback_diagnostic(run);
        self.draw_stroke_glyph_run_outlined(run, paint, opacity, width, is_double);
        if let Some(cid_ctx) = self.cid_ctx.as_mut() {
            let run_sem = self.semantics.and_then(|sem| sem.run_texts.get(&cmd_idx));
            let input = CidRunInput {
                font_key: run.font_key,
                size_pt: run.size_pt,
                color: Rgba8::BLACK,
                synthesis_flags: run.synthesis_flags,
                glyphs: &run.glyphs,
                semantics: run_sem,
            };
            let _ = try_draw_invisible_searchable_cid(self.surface, self.fonts, cid_ctx, &input);
        }
        Ok(())
    }

    pub(super) fn record_stroked_glyph_fallback_diagnostic(&mut self, run: &StrokedGlyphRun) {
        let Some(cid_ctx) = self.cid_ctx.as_ref() else {
            return;
        };
        let is_double = run.stroke.custom_dash.is_none() && run.stroke.dash == StrokeDash::Double;
        if !run.variations.is_empty() {
            self.diagnostics.record(
                FidelityDiagnosticKind::FontOutlineFallbackVariable,
                "variable_font",
            );
        } else if run.synthesis_flags != 0 {
            self.diagnostics.record(
                FidelityDiagnosticKind::FontOutlineFallbackSynthesized,
                "synthesized_style",
            );
        } else if is_double {
            self.diagnostics.record(
                FidelityDiagnosticKind::FontOutlineFallbackUnsubsettable,
                "double_stroke_outline",
            );
        } else if cid_ctx.outlined_fonts.contains(&FontKey(run.font_key)) {
            self.diagnostics.record(
                FidelityDiagnosticKind::FontOutlineFallbackUnsubsettable,
                "subset_retry_outlined",
            );
        } else {
            self.diagnostics.record(
                FidelityDiagnosticKind::FontOutlineFallbackUnsubsettable,
                "cid_fallback_outline",
            );
        }
    }

    pub(super) fn draw_stroke_glyph_run_outlined(
        &mut self,
        run: &StrokedGlyphRun,
        paint: KrillaPaint,
        opacity: NormalizedF32,
        width: f32,
        is_double: bool,
    ) {
        let coords: Vec<FontVariationCoord> = run
            .variations
            .iter()
            .filter_map(|&(tag, value)| FontVariationCoord::new(tag.to_be_bytes(), value).ok())
            .collect();
        let synthesis = unpack_synthesis_flags(run.synthesis_flags);
        let key = FontKey(run.font_key);
        let width_pt = f64::from(run.stroke.width_pt);
        let sub_width = is_double
            .then(|| sanitize_stroke_width((width_pt / 3.0).max(0.35)))
            .flatten();
        let stroke = if let Some(sw) = sub_width {
            build_krilla_stroke(paint, opacity, sw, &run.stroke, true)
        } else {
            build_krilla_stroke(paint, opacity, width, &run.stroke, false)
        };
        for glyph in &run.glyphs {
            if !is_finite_f32(f64::from(glyph.x)) || !is_finite_f32(f64::from(glyph.y)) {
                continue;
            }
            let outline = load_glyph_outline_for_pdf(
                self.fonts,
                key,
                glyph.glyph_id,
                run.size_pt,
                synthesis,
                &coords,
            );
            let Some(outline) = outline.filter(|o| !o.elements().is_empty()) else {
                continue;
            };
            let shifted =
                kurbo::Affine::translate((f64::from(glyph.x), f64::from(glyph.y))) * outline;
            if is_double && sub_width.is_some() {
                let (_, subpaths) = double_border_subpaths(&shifted, width_pt);
                for sub in &subpaths {
                    if let Some(kr_path) = self.build_bez_path(sub) {
                        self.surface.set_fill(None);
                        self.surface.set_stroke(Some(stroke.clone()));
                        self.surface.draw_path(&kr_path);
                    }
                }
            } else if let Some(kr_path) = self.build_bez_path(&shifted) {
                self.surface.set_fill(None);
                self.surface.set_stroke(Some(stroke.clone()));
                self.surface.draw_path(&kr_path);
            }
        }
    }

    pub(super) fn draw_glyph_run_outlined(
        &mut self,
        font_key: u64,
        size_pt: f32,
        color: Rgba8,
        synthesis_flags: u8,
        glyphs: &[PositionedGlyph],
    ) {
        self.draw_glyph_run_outlined_inner(font_key, size_pt, color, synthesis_flags, &[], glyphs);
    }

    pub(super) fn draw_glyph_run_outlined_inner(
        &mut self,
        font_key: u64,
        size_pt: f32,
        color: Rgba8,
        synthesis_flags: u8,
        variations: &[FontVariationCoord],
        glyphs: &[PositionedGlyph],
    ) {
        let synthesis = unpack_synthesis_flags(synthesis_flags);
        let key = FontKey(font_key);
        for glyph in glyphs {
            if !is_finite_f32(f64::from(glyph.x)) || !is_finite_f32(f64::from(glyph.y)) {
                continue;
            }
            let outline = if !variations.is_empty() {
                self.fonts.glyph_outline_styled_with_variations(
                    key,
                    glyph.glyph_id,
                    size_pt,
                    synthesis,
                    variations,
                )
            } else if synthesis_flags == 0 {
                self.fonts.glyph_outline(key, glyph.glyph_id, size_pt)
            } else {
                self.fonts
                    .glyph_outline_styled(key, glyph.glyph_id, size_pt, synthesis)
            };
            let Some(outline) = outline else {
                continue;
            };
            if outline.elements().is_empty() {
                continue;
            }
            let shifted =
                kurbo::Affine::translate((f64::from(glyph.x), f64::from(glyph.y))) * outline;
            if let Some(kr_path) = self.build_bez_path(&shifted) {
                self.fill_path(&kr_path, color);
            }
        }
    }

    pub(super) fn draw_image(
        &mut self,
        rect: kurbo::Rect,
        image: &RasterImageData,
        opacity: f32,
    ) -> Result<(), IoError> {
        validate_raster_payload(image)?;
        if !opacity.is_finite() || !rect_is_finite_f32(rect) {
            return Ok(());
        }
        let alpha = opacity.clamp(0.0, 1.0);
        if alpha <= 0.0 {
            return Ok(());
        }
        let norm = rect.abs();
        let w_f32 = narrow_finite_f32(norm.width());
        let h_f32 = narrow_finite_f32(norm.height());
        let Some((x0, y0)) = self.to_f32_coords(norm.x0, norm.y0) else {
            return Ok(());
        };
        let (Some(w), Some(h)) = (w_f32, h_f32) else {
            return Ok(());
        };
        let Some(size) = Size::from_wh(w, h) else {
            return Ok(());
        };
        let kr_img = self.cached_krilla_image(image)?;

        let pushed_opacity = if alpha < 1.0 - f32::EPSILON {
            self.surface
                .push_opacity(NormalizedF32::new(alpha).unwrap_or(NormalizedF32::ONE));
            true
        } else {
            false
        };
        self.surface
            .push_transform(&Transform::from_translate(x0, y0));
        self.surface.draw_image(kr_img, size);
        self.surface.pop();
        if pushed_opacity {
            self.surface.pop();
        }
        Ok(())
    }

    pub(super) fn cached_krilla_image(
        &mut self,
        image: &RasterImageData,
    ) -> Result<KrillaImage, IoError> {
        validate_raster_payload(image)?;
        if let Some(existing) = self.image_cache.get(&image.id) {
            return Ok(existing.clone());
        }
        let kr_img = encode_krilla_image(image);
        if self.image_cache.len() < MAX_PDF_CACHED_IMAGES {
            self.image_cache.insert(image.id, kr_img.clone());
        }
        Ok(kr_img)
    }

    pub(super) fn push_clip(&mut self, rect: kurbo::Rect) {
        if self.push_stack.len() >= MAX_PDF_STATE_DEPTH {
            return;
        }
        if !self.push_budget_available(1) {
            self.push_stack.push(PdfPushKind::Clip { active: false });
            return;
        }
        let clip_path = self.build_rect_path(rect).unwrap_or_else(empty_clip_path);
        self.surface.push_clip_path(&clip_path, &FillRule::NonZero);
        self.active_q_depth += 1;
        self.push_stack.push(PdfPushKind::Clip { active: true });
    }

    pub(super) fn push_clip_path(&mut self, clip: &ClipPathCommand) {
        if self.push_stack.len() >= MAX_PDF_STATE_DEPTH {
            return;
        }
        if !self.push_budget_available(1) {
            self.push_stack.push(PdfPushKind::Clip { active: false });
            return;
        }
        let clip_path = self
            .build_bez_path(&clip.path)
            .unwrap_or_else(empty_clip_path);
        self.surface
            .push_clip_path(&clip_path, &krilla_fill_rule(clip.fill_rule));
        self.active_q_depth += 1;
        self.push_stack.push(PdfPushKind::Clip { active: true });
    }

    pub(super) fn pop_clip(&mut self) {
        if let Some(PdfPushKind::Clip { active }) = self.push_stack.last().copied() {
            self.push_stack.pop();
            if active {
                self.surface.pop();
                self.active_q_depth = self.active_q_depth.saturating_sub(1);
            }
        }
    }

    pub(super) fn push_transform(&mut self, affine: kurbo::Affine) {
        if self.push_stack.len() >= MAX_PDF_STATE_DEPTH {
            return;
        }
        if !self.push_budget_available(1) {
            self.push_stack
                .push(PdfPushKind::Transform { active: false });
            return;
        }
        let kr = to_krilla_transform(affine).unwrap_or_else(Transform::identity);
        self.surface.push_transform(&kr);
        self.active_q_depth += 1;
        self.push_stack
            .push(PdfPushKind::Transform { active: true });
    }

    pub(super) fn pop_transform(&mut self) {
        if let Some(PdfPushKind::Transform { active }) = self.push_stack.last().copied() {
            self.push_stack.pop();
            if active {
                self.surface.pop();
                self.active_q_depth = self.active_q_depth.saturating_sub(1);
            }
        }
    }

    pub(super) fn push_opacity(&mut self, opacity: f32) {
        if self.push_stack.len() >= MAX_PDF_STATE_DEPTH {
            return;
        }
        let clamped = if opacity.is_finite() {
            opacity.clamp(0.0, 1.0)
        } else {
            1.0
        };
        let norm = NormalizedF32::new(clamped).unwrap_or(NormalizedF32::ONE);
        let q_delta = u8::from(norm != NormalizedF32::ONE);
        if !self.push_budget_available(usize::from(q_delta)) {
            self.push_stack.push(PdfPushKind::Opacity {
                active: false,
                q_delta: 0,
            });
            return;
        }
        self.surface.push_opacity(norm);
        self.active_q_depth += usize::from(q_delta);
        self.push_stack.push(PdfPushKind::Opacity {
            active: true,
            q_delta,
        });
    }

    pub(super) fn pop_opacity(&mut self) {
        if let Some(PdfPushKind::Opacity { active, q_delta }) = self.push_stack.last().copied() {
            self.push_stack.pop();
            if active {
                self.surface.pop();
                self.active_q_depth = self.active_q_depth.saturating_sub(usize::from(q_delta));
            }
        }
    }
}

fn encode_krilla_image(image: &RasterImageData) -> KrillaImage {
    use crate::pdf_import::collector::{EncodedPdfImage, encode_opaque_rgba_for_pdf};
    if let Some(encoded) = encode_opaque_rgba_for_pdf(&image.rgba8, image.width_px, image.height_px)
    {
        let res = match encoded {
            EncodedPdfImage::Png(bytes) => KrillaImage::from_png(krilla::Data::from(bytes), true),
            EncodedPdfImage::Jpeg(bytes) => KrillaImage::from_jpeg(krilla::Data::from(bytes), true),
        };
        if let Ok(img) = res {
            return img;
        }
    }
    KrillaImage::from_rgba8(image.rgba8.to_vec(), image.width_px, image.height_px)
}
