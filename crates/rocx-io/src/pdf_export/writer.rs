//! Hardened display-list replay onto `krilla::surface::Surface`.

use std::any::Any;
use std::collections::BTreeMap;

use krilla::color::rgb;
use krilla::geom::{Path, PathBuilder, Rect, Size, Transform};
use krilla::image::Image as KrillaImage;
use krilla::num::NormalizedF32;
use krilla::page::PageSettings;
use krilla::paint::{Fill, FillRule, Stroke, StrokeDash as KrillaStrokeDash};
use krilla::surface::Surface;
use rocx_contracts::{FidelityDiagnosticKind, FidelityDiagnostics, FontVariationCoord, Points};
use rocx_fonts::{FontKey, FontRegistry};
use rocx_paint_ir::{
    DisplayCommand, MAX_IMAGE_DIMENSION_PX, MAX_RASTER_PIXELS, PageDisplayList, PagePdfSemantics,
    PositionedGlyph, RasterImageData, Rgba8, StrokeDash, VariableGlyphRun, double_border_subpaths,
    kurbo, stroke_dash_intervals, unpack_synthesis_flags,
};

use crate::error::IoError;
use crate::limits::{
    MAX_PDF_CACHED_IMAGES, MAX_PDF_EXPORT_STROKE_WIDTH_PT, MAX_PDF_GLYPHS_PER_PAGE,
    MAX_PDF_PATHS_PER_PAGE, MAX_PDF_STATE_DEPTH,
};
use crate::pdf_export::fonts::{
    CidEmbedContext, CidRunInput, try_draw_glyph_run_cid, try_draw_invisible_searchable_cid,
};
use crate::pdf_export::semantic::PageTagSession;

const SQUIGGLE_HALF_PERIOD_PT: f64 = 2.0;
const SQUIGGLE_AMPLITUDE_PT: f64 = 1.0;
const SQUIGGLE_BASELINE_OFFSET_PT: f64 = 1.5;
const SQUIGGLE_STROKE_WIDTH_PT: f64 = 0.85;
const MAX_SQUIGGLE_HALF_PERIODS: f64 = 16_384.0;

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
            DisplayCommand::FillRect { .. }
            | DisplayCommand::StrokeRect { .. }
            | DisplayCommand::FillPath { .. }
            | DisplayCommand::StrokePath { .. }
            | DisplayCommand::StrokePathStyled { .. }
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PdfPushKind {
    Clip,
    Transform,
    Opacity,
}

pub(crate) struct PdfPageWriter<'a, 'b, 'f, 'c, 'e, 's> {
    pub(crate) surface: &'a mut Surface<'b>,
    pub(crate) fonts: &'f FontRegistry,
    pub(crate) page_width_pt: f64,
    pub(crate) page_height_pt: f64,
    pub(crate) page_width_f32: f32,
    pub(crate) page_height_f32: f32,
    push_stack: Vec<PdfPushKind>,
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
            image_cache,
            cid_ctx,
            semantics,
            diagnostics: FidelityDiagnostics::new(),
            active_surface_tag: false,
        }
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

    #[cfg(test)]
    pub(crate) fn replay_command(&mut self, cmd: &DisplayCommand) -> Result<(), IoError> {
        self.replay_command_at(0, cmd)
    }

    fn replay_command_at(&mut self, cmd_idx: usize, cmd: &DisplayCommand) -> Result<(), IoError> {
        match cmd {
            DisplayCommand::FillRect { rect, color } => self.draw_fill_rect(*rect, *color),
            DisplayCommand::StrokeRect {
                rect,
                color,
                width_pt,
            } => self.draw_stroke_rect(*rect, *color, *width_pt),
            DisplayCommand::FillPath { path, color } => self.draw_fill_path(path, *color),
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
            DisplayCommand::PushClip(rect) => self.push_clip(*rect),
            DisplayCommand::PopClip => self.pop_kind(PdfPushKind::Clip),
            DisplayCommand::PushTransform(affine) => self.push_transform(*affine),
            DisplayCommand::PopTransform => self.pop_kind(PdfPushKind::Transform),
            DisplayCommand::PushOpacity(opacity) => self.push_opacity(*opacity),
            DisplayCommand::PopOpacity => self.pop_kind(PdfPushKind::Opacity),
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

    fn draw_fill_rect(&mut self, rect: kurbo::Rect, color: Rgba8) {
        if let Some(path) = self.build_rect_path(rect) {
            self.fill_path(&path, color);
        }
    }

    fn draw_stroke_rect(&mut self, rect: kurbo::Rect, color: Rgba8, width_pt: f64) {
        let Some(width) = sanitize_stroke_width(width_pt) else {
            return;
        };
        if let Some(path) = self.build_rect_path(rect) {
            self.stroke_path(&path, color, width);
        }
    }

    fn draw_fill_path(&mut self, path: &kurbo::BezPath, color: Rgba8) {
        if let Some(kr_path) = self.build_bez_path(path) {
            self.fill_path(&kr_path, color);
        }
    }

    fn draw_stroke_path(&mut self, path: &kurbo::BezPath, color: Rgba8, width_pt: f64) {
        let Some(width) = sanitize_stroke_width(width_pt) else {
            return;
        };
        if let Some(kr_path) = self.build_bez_path(path) {
            self.stroke_path(&kr_path, color, width);
        }
    }

    fn draw_stroke_path_styled(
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

    fn draw_glyph_run(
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

    fn draw_glyph_run_variable(&mut self, cmd_idx: usize, run: &VariableGlyphRun) {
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

    fn draw_glyph_run_outlined(
        &mut self,
        font_key: u64,
        size_pt: f32,
        color: Rgba8,
        synthesis_flags: u8,
        glyphs: &[PositionedGlyph],
    ) {
        if self.cid_ctx.is_some() {
            self.diagnostics.record(
                FidelityDiagnosticKind::FontOutlineFallbackVariable,
                "variable_font",
            );
        }
        self.draw_glyph_run_outlined_inner(font_key, size_pt, color, synthesis_flags, &[], glyphs);
    }

    fn draw_glyph_run_outlined_inner(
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

    fn draw_image(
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

    fn cached_krilla_image(&mut self, image: &RasterImageData) -> Result<KrillaImage, IoError> {
        validate_raster_payload(image)?;
        if let Some(existing) = self.image_cache.get(&image.id) {
            return Ok(existing.clone());
        }
        let kr_img = KrillaImage::from_rgba8(image.rgba8.to_vec(), image.width_px, image.height_px);
        if self.image_cache.len() < MAX_PDF_CACHED_IMAGES {
            self.image_cache.insert(image.id, kr_img.clone());
        }
        Ok(kr_img)
    }

    fn push_clip(&mut self, rect: kurbo::Rect) {
        if self.push_stack.len() >= MAX_PDF_STATE_DEPTH {
            return;
        }
        let clip_path = self.build_rect_path(rect).unwrap_or_else(empty_clip_path);
        self.surface.push_clip_path(&clip_path, &FillRule::NonZero);
        self.push_stack.push(PdfPushKind::Clip);
    }

    fn push_transform(&mut self, affine: kurbo::Affine) {
        if self.push_stack.len() >= MAX_PDF_STATE_DEPTH {
            return;
        }
        let c = affine.as_coeffs();
        let kr = if let (Some(a), Some(b), Some(cc), Some(d), Some(e), Some(f)) = (
            narrow_finite_f32(c[0]),
            narrow_finite_f32(c[1]),
            narrow_finite_f32(c[2]),
            narrow_finite_f32(c[3]),
            narrow_finite_f32(c[4]),
            narrow_finite_f32(c[5]),
        ) {
            Transform::from_row(a, b, cc, d, e, f)
        } else {
            Transform::identity()
        };
        self.surface.push_transform(&kr);
        self.push_stack.push(PdfPushKind::Transform);
    }

    fn push_opacity(&mut self, opacity: f32) {
        if self.push_stack.len() >= MAX_PDF_STATE_DEPTH {
            return;
        }
        let clamped = if opacity.is_finite() {
            opacity.clamp(0.0, 1.0)
        } else {
            1.0
        };
        self.surface
            .push_opacity(NormalizedF32::new(clamped).unwrap_or(NormalizedF32::ONE));
        self.push_stack.push(PdfPushKind::Opacity);
    }

    fn pop_kind(&mut self, expected: PdfPushKind) {
        if self.push_stack.last().copied() == Some(expected) {
            self.push_stack.pop();
            self.surface.pop();
        }
    }

    fn pop_all_state(&mut self) {
        while self.push_stack.pop().is_some() {
            self.surface.pop();
        }
    }

    fn draw_spell_squiggle(&mut self, start_x: f64, end_x: f64, baseline_y: f64, color: Rgba8) {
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

    fn fill_path(&mut self, path: &Path, color: Rgba8) {
        if color.a == 0 {
            return;
        }
        self.surface.set_stroke(None);
        self.surface.set_fill(Some(make_fill(color)));
        self.surface.draw_path(path);
    }

    fn stroke_path(&mut self, path: &Path, color: Rgba8, width: f32) {
        if color.a == 0 {
            return;
        }
        self.surface.set_fill(None);
        self.surface.set_stroke(Some(make_stroke(color, width)));
        self.surface.draw_path(path);
    }

    fn build_rect_path(&self, rect: kurbo::Rect) -> Option<Path> {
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

    fn build_bez_path(&self, path: &kurbo::BezPath) -> Option<Path> {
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

    fn build_squiggle_path(&self, start_x: f64, end_x: f64, baseline_y: f64) -> Option<Path> {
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

    fn to_f32_point(&self, point: kurbo::Point) -> Option<(f32, f32)> {
        self.to_f32_coords(point.x, point.y)
    }

    fn to_f32_coords(&self, x: f64, y: f64) -> Option<(f32, f32)> {
        let xf = narrow_finite_f32(x)?;
        let yf = narrow_finite_f32(y)?;
        if !(self.page_height_f32 - yf).is_finite() || !(self.page_width_f32 - xf).is_finite() {
            return None;
        }
        Some((xf, yf))
    }
}

fn validate_raster_payload(image: &RasterImageData) -> Result<usize, IoError> {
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

fn empty_clip_path() -> Path {
    let mut pb = PathBuilder::new();
    let zero = Rect::from_ltrb(0.0, 0.0, 0.0, 0.0).expect("zero rect is valid");
    pb.push_rect(zero);
    pb.finish().expect("zero rect path is valid")
}

fn is_finite_f32(value: f64) -> bool {
    value.is_finite() && (value as f32).is_finite()
}

pub(crate) fn narrow_finite_f32(value: f64) -> Option<f32> {
    if !value.is_finite() {
        return None;
    }
    let narrowed = value as f32;
    narrowed.is_finite().then_some(narrowed)
}

fn rect_is_finite_f32(rect: kurbo::Rect) -> bool {
    is_finite_f32(rect.x0)
        && is_finite_f32(rect.y0)
        && is_finite_f32(rect.x1)
        && is_finite_f32(rect.y1)
}

fn sanitize_stroke_width(width_pt: f64) -> Option<f32> {
    if !width_pt.is_finite() || width_pt <= 0.0 || width_pt > MAX_PDF_EXPORT_STROKE_WIDTH_PT {
        return None;
    }
    let width_f32 = narrow_finite_f32(width_pt)?;
    (width_f32 > 0.0).then_some(width_f32)
}

fn squiggle_y_at(step_index: u64, y_mid: f64) -> f64 {
    if step_index == 0 {
        y_mid
    } else if step_index.is_multiple_of(2) {
        y_mid + SQUIGGLE_AMPLITUDE_PT
    } else {
        y_mid - SQUIGGLE_AMPLITUDE_PT
    }
}

fn alpha_to_normalized(alpha: u8) -> NormalizedF32 {
    NormalizedF32::new(f32::from(alpha) / 255.0).unwrap_or(NormalizedF32::ONE)
}

fn make_fill(color: Rgba8) -> Fill {
    Fill {
        paint: rgb::Color::new(color.r, color.g, color.b).into(),
        opacity: alpha_to_normalized(color.a),
        rule: FillRule::NonZero,
    }
}

fn make_stroke(color: Rgba8, width: f32) -> Stroke {
    Stroke {
        paint: rgb::Color::new(color.r, color.g, color.b).into(),
        width,
        opacity: alpha_to_normalized(color.a),
        ..Stroke::default()
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::sync::Arc;

    use rocx_fonts::{DiscoveryMode, FontRegistry};
    use rocx_paint_ir::{
        DisplayCommand, MAX_IMAGE_DIMENSION_PX, PageDisplayList, PositionedGlyph, RasterImageData,
        Rgba8, kurbo,
    };

    use super::{PdfPageWriter, panic_message};
    use crate::{IoError, export_display_lists_to_pdf};

    fn render_with_bundled(pages: &[PageDisplayList]) -> Result<Vec<u8>, IoError> {
        let fonts = FontRegistry::new(DiscoveryMode::BundledOnly);
        export_display_lists_to_pdf(pages, &fonts)
    }

    #[test]
    fn renders_display_list_to_valid_pdf_bytes() {
        let blank_page = PageDisplayList::new(0, 612.0, 792.0).unwrap();
        let blank_bytes = render_with_bundled(&[blank_page]).expect("build blank pdf");

        let mut page = PageDisplayList::new(0, 612.0, 792.0).unwrap();
        page.push(DisplayCommand::FillRect {
            rect: kurbo::Rect::new(72.0, 72.0, 540.0, 144.0),
            color: Rgba8::rgb(30, 64, 175),
        });
        let bytes = render_with_bundled(&[page.clone()]).expect("build pdf");
        assert!(bytes.starts_with(b"%PDF-1."));
        assert!(bytes.windows(5).any(|w| w == b"%%EOF"));
        assert_ne!(bytes, blank_bytes);

        let page2 = PageDisplayList::new(1, 595.3, 841.9).unwrap();
        let multi_bytes = render_with_bundled(&[page, page2]).expect("build multipage pdf");
        assert!(multi_bytes.starts_with(b"%PDF-1."));
        assert!(multi_bytes.windows(5).any(|w| w == b"%%EOF"));
        assert!(multi_bytes.len() > bytes.len());
    }

    #[test]
    fn renders_all_vector_commands_clips_and_squiggles_to_pdf() {
        let mut page = PageDisplayList::new(0, 612.0, 792.0).unwrap();
        page.push(DisplayCommand::StrokeRect {
            rect: kurbo::Rect::new(36.0, 36.0, 576.0, 756.0),
            color: Rgba8::rgba(20, 120, 40, 200),
            width_pt: 2.0,
        });

        let mut path = kurbo::BezPath::new();
        path.move_to((72.0, 200.0));
        path.line_to((200.0, 200.0));
        path.quad_to((240.0, 240.0), (200.0, 280.0));
        path.curve_to((160.0, 300.0), (120.0, 300.0), (72.0, 280.0));
        path.close_path();

        page.push(DisplayCommand::PushClip(kurbo::Rect::new(
            50.0, 150.0, 400.0, 400.0,
        )));
        page.push(DisplayCommand::FillPath {
            path: path.clone(),
            color: Rgba8::rgb(180, 40, 140),
        });
        page.push(DisplayCommand::StrokePath {
            path,
            color: Rgba8::rgb(10, 20, 30),
            width_pt: 1.5,
        });
        page.push(DisplayCommand::SpellSquiggle {
            start_x: 72.0,
            end_x: 180.0,
            baseline_y: 350.0,
            color: Rgba8::rgb(220, 38, 38),
        });
        page.push(DisplayCommand::DrawGlyphRun {
            font_key: 1,
            size_pt: 12.0,
            color: Rgba8::rgb(0, 0, 0),
            glyphs: vec![PositionedGlyph {
                glyph_id: 42,
                x: 72.0,
                y: 340.0,
            }],
        });
        page.push(DisplayCommand::PopClip);

        let bytes = render_with_bundled(&[page]).expect("build vector pdf");
        assert!(bytes.starts_with(b"%PDF-1."));
        assert!(bytes.windows(5).any(|w| w == b"%%EOF"));
    }

    #[test]
    fn skips_malformed_paths_clips_and_rejects_empty_or_invalid_pages() {
        assert!(matches!(
            render_with_bundled(&[]),
            Err(IoError::PdfExport(_))
        ));

        let mut invalid_page = PageDisplayList::new(0, 612.0, 792.0).unwrap();
        invalid_page.width_pt = f64::NAN;
        assert!(matches!(
            render_with_bundled(&[invalid_page]),
            Err(IoError::PdfExport(_))
        ));

        let mut huge_page = PageDisplayList::new(0, 612.0, 792.0).unwrap();
        huge_page.width_pt = f64::MAX;
        assert!(matches!(
            render_with_bundled(&[huge_page]),
            Err(IoError::PdfExport(_))
        ));

        let mut leading_line_to = kurbo::BezPath::new();
        leading_line_to.move_to((0.0, 0.0));
        leading_line_to.line_to((10.0, 10.0));
        leading_line_to.elements_mut()[0] = kurbo::PathEl::LineTo(kurbo::Point::new(5.0, 5.0));

        let mut nan_path = kurbo::BezPath::new();
        nan_path.move_to((0.0, f64::NAN));
        nan_path.line_to((10.0, 10.0));

        let mut page = PageDisplayList::new(0, 200.0, 200.0).unwrap();
        page.push(DisplayCommand::PopClip);
        page.push(DisplayCommand::PushClip(kurbo::Rect::new(
            f64::NAN,
            0.0,
            50.0,
            50.0,
        )));
        page.push(DisplayCommand::FillRect {
            rect: kurbo::Rect::new(f64::INFINITY, 0.0, 10.0, 10.0),
            color: Rgba8::rgb(0, 0, 0),
        });
        page.push(DisplayCommand::StrokeRect {
            rect: kurbo::Rect::new(10.0, 10.0, 50.0, 50.0),
            color: Rgba8::rgb(0, 0, 0),
            width_pt: 0.0,
        });
        page.push(DisplayCommand::StrokeRect {
            rect: kurbo::Rect::new(10.0, 10.0, 50.0, 50.0),
            color: Rgba8::rgb(0, 0, 0),
            width_pt: f64::NAN,
        });
        page.push(DisplayCommand::FillPath {
            path: leading_line_to,
            color: Rgba8::rgb(200, 0, 0),
        });
        page.push(DisplayCommand::StrokePath {
            path: nan_path,
            color: Rgba8::rgb(0, 200, 0),
            width_pt: 1.0,
        });
        page.push(DisplayCommand::SpellSquiggle {
            start_x: -1e20,
            end_x: 1e20,
            baseline_y: 100.0,
            color: Rgba8::rgb(220, 38, 38),
        });

        let bytes = render_with_bundled(&[page]).expect("safely build pdf");
        assert!(bytes.starts_with(b"%PDF-1."));
        assert!(bytes.windows(5).any(|w| w == b"%%EOF"));

        let mut wide_page = PageDisplayList::new(0, 100_000.0, 200.0).unwrap();
        wide_page.push(DisplayCommand::PushClip(kurbo::Rect::new(
            0.0, 0.0, 100_000.0, 200.0,
        )));
        wide_page.push(DisplayCommand::PushClip(kurbo::Rect::new(
            f64::NAN,
            0.0,
            10.0,
            10.0,
        )));
        wide_page.push(DisplayCommand::PopClip);
        wide_page.push(DisplayCommand::SpellSquiggle {
            start_x: 0.0,
            end_x: 100_000.0,
            baseline_y: 100.0,
            color: Rgba8::rgb(220, 38, 38),
        });
        wide_page.push(DisplayCommand::FillRect {
            rect: kurbo::Rect::new(0.0, 0.0, 1e39, 10.0),
            color: Rgba8::rgb(0, 0, 0),
        });
        wide_page.push(DisplayCommand::PopClip);

        let wide_bytes = render_with_bundled(&[wide_page]).expect("safely build wide pdf");
        assert!(wide_bytes.starts_with(b"%PDF-1."));
        assert!(wide_bytes.windows(5).any(|w| w == b"%%EOF"));
    }

    #[test]
    fn skips_f32_overflowing_1e40_coordinates_without_panicking_or_inf() {
        let mut overflow_page = PageDisplayList::new(0, 612.0, 792.0).unwrap();
        overflow_page.width_pt = 1e40;
        assert!(matches!(
            render_with_bundled(&[overflow_page]),
            Err(IoError::PdfExport(_))
        ));

        let blank_page = PageDisplayList::new(0, 612.0, 792.0).unwrap();
        let blank_bytes = render_with_bundled(&[blank_page]).expect("blank pdf");

        let mut page = PageDisplayList::new(0, 612.0, 792.0).unwrap();
        page.push(DisplayCommand::FillRect {
            rect: kurbo::Rect::new(0.0, 0.0, 1e40, 100.0),
            color: Rgba8::rgb(255, 0, 0),
        });
        page.push(DisplayCommand::StrokeRect {
            rect: kurbo::Rect::new(10.0, 10.0, 100.0, 100.0),
            color: Rgba8::rgb(0, 255, 0),
            width_pt: 1e40,
        });

        let mut overflow_path = kurbo::BezPath::new();
        overflow_path.move_to((0.0, 0.0));
        overflow_path.line_to((1e40, 50.0));
        overflow_path.line_to((50.0, -1e40));
        overflow_path.close_path();
        page.push(DisplayCommand::FillPath {
            path: overflow_path.clone(),
            color: Rgba8::rgb(0, 0, 255),
        });
        page.push(DisplayCommand::StrokePath {
            path: overflow_path,
            color: Rgba8::rgb(0, 0, 255),
            width_pt: 2.0,
        });
        page.push(DisplayCommand::SpellSquiggle {
            start_x: 10.0,
            end_x: 1e40,
            baseline_y: 120.0,
            color: Rgba8::rgb(220, 38, 38),
        });
        page.push(DisplayCommand::SpellSquiggle {
            start_x: -1e40,
            end_x: 200.0,
            baseline_y: 140.0,
            color: Rgba8::rgb(220, 38, 38),
        });
        page.push(DisplayCommand::SpellSquiggle {
            start_x: 10.0,
            end_x: 200.0,
            baseline_y: 1e40,
            color: Rgba8::rgb(220, 38, 38),
        });

        let bytes = render_with_bundled(&[page]).expect("1e40 commands safely skipped");
        assert!(bytes.starts_with(b"%PDF-1."));
        assert!(bytes.windows(5).any(|w| w == b"%%EOF"));
        assert_eq!(bytes, blank_bytes);
        assert!(!bytes.windows(3).any(|w| w == b"inf" || w == b"NaN"));
    }

    #[test]
    fn unwinds_active_clips_and_tags_on_panic_before_surface_drop() {
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let mut doc = krilla::Document::new();
            let settings = krilla::page::PageSettings::from_wh(612.0, 792.0).unwrap();
            let mut pdf_page = doc.start_page_with(settings);
            let mut surface = pdf_page.surface();
            let fonts = FontRegistry::new(DiscoveryMode::BundledOnly);
            let mut image_cache = BTreeMap::new();
            let page = PageDisplayList::new(0, 612.0, 792.0).unwrap();
            let mut writer = PdfPageWriter::new(
                &mut surface,
                &fonts,
                &page,
                (612.0, 792.0),
                &mut image_cache,
                None,
                None,
            );
            writer
                .replay_command(&DisplayCommand::PushClip(kurbo::Rect::new(
                    10.0, 10.0, 100.0, 100.0,
                )))
                .expect("push outer clip");
            writer
                .replay_command(&DisplayCommand::PushClip(kurbo::Rect::new(
                    20.0, 20.0, 80.0, 80.0,
                )))
                .expect("push inner clip");
            assert_eq!(writer.push_stack.len(), 2);
            writer
                .surface
                .start_tagged(krilla::tagging::ContentTag::Other);
            writer.active_surface_tag = true;
            panic!("simulated krilla panic while clips and tags are active");
        }));

        let payload = result.expect_err("catch_unwind must catch simulated panic without aborting");
        assert_eq!(
            panic_message(payload.as_ref()),
            "simulated krilla panic while clips and tags are active"
        );
    }

    #[test]
    fn rejects_synthetic_draw_image_exceeding_limits_and_bounds_cache() {
        let rect = kurbo::Rect::new(72.0, 72.0, 144.0, 144.0);

        let mut over_pixels = PageDisplayList::new(0, 612.0, 792.0).unwrap();
        over_pixels.push(DisplayCommand::DrawImage {
            rect,
            image: Arc::new(RasterImageData {
                id: 2001,
                width_px: 4097,
                height_px: 4096,
                rgba8: Arc::from([255_u8; 4]),
            }),
            opacity: 1.0,
        });
        assert!(matches!(
            render_with_bundled(&[over_pixels]),
            Err(IoError::PdfExport(_))
        ));

        let mut over_dim = PageDisplayList::new(0, 612.0, 792.0).unwrap();
        over_dim.push(DisplayCommand::DrawImage {
            rect,
            image: Arc::new(RasterImageData {
                id: 2002,
                width_px: MAX_IMAGE_DIMENSION_PX + 1,
                height_px: 1,
                rgba8: Arc::from([255_u8; 4]),
            }),
            opacity: 1.0,
        });
        assert!(matches!(
            render_with_bundled(&[over_dim]),
            Err(IoError::PdfExport(_))
        ));

        let mut zero_dim = PageDisplayList::new(0, 612.0, 792.0).unwrap();
        zero_dim.push(DisplayCommand::DrawImage {
            rect,
            image: Arc::new(RasterImageData {
                id: 2003,
                width_px: 0,
                height_px: 4,
                rgba8: Arc::from([]),
            }),
            opacity: 1.0,
        });
        assert!(matches!(
            render_with_bundled(&[zero_dim]),
            Err(IoError::PdfExport(_))
        ));

        let mut bad_len = PageDisplayList::new(0, 612.0, 792.0).unwrap();
        bad_len.push(DisplayCommand::DrawImage {
            rect,
            image: Arc::new(RasterImageData {
                id: 2004,
                width_px: 2,
                height_px: 2,
                rgba8: Arc::from([255_u8; 4]),
            }),
            opacity: 1.0,
        });
        assert!(matches!(
            render_with_bundled(&[bad_len]),
            Err(IoError::PdfExport(_))
        ));

        let mut many_page = PageDisplayList::new(0, 612.0, 792.0).unwrap();
        for idx in 1_u64..=600 {
            many_page.push(DisplayCommand::DrawImage {
                rect,
                image: Arc::new(RasterImageData {
                    id: idx,
                    width_px: 1,
                    height_px: 1,
                    rgba8: Arc::from([10, 20, 30, 255]),
                }),
                opacity: 1.0,
            });
        }
        let pdf_bytes = render_with_bundled(&[many_page])
            .expect("many distinct images render cleanly under cache cap");
        assert!(pdf_bytes.starts_with(b"%PDF-1."));
        assert!(pdf_bytes.windows(5).any(|w| w == b"%%EOF"));
    }

    fn build_var_sfnt_for_pdf_test() -> Vec<u8> {
        let p16 = |b: &mut Vec<u8>, v: i16| b.extend_from_slice(&v.to_be_bytes());
        let u16b = |b: &mut Vec<u8>, v: u16| b.extend_from_slice(&v.to_be_bytes());
        let u32b = |b: &mut Vec<u8>, v: u32| b.extend_from_slice(&v.to_be_bytes());

        let mut head = Vec::new();
        u32b(&mut head, 0x0001_0000);
        u32b(&mut head, 0x0001_0000);
        u32b(&mut head, 0);
        u32b(&mut head, 0x5F0F_3CF5);
        u16b(&mut head, 0x000B);
        u16b(&mut head, 1000);
        head.resize(44, 0);
        p16(&mut head, 700);
        p16(&mut head, 700);
        head.resize(54, 0);

        let mut hhea = Vec::new();
        u32b(&mut hhea, 0x0001_0000);
        p16(&mut hhea, 800);
        p16(&mut hhea, -200);
        hhea.resize(34, 0);
        u16b(&mut hhea, 2);

        let mut hmtx = Vec::new();
        u16b(&mut hmtx, 500);
        p16(&mut hmtx, 0);
        u16b(&mut hmtx, 600);
        p16(&mut hmtx, 100);

        let mut maxp = Vec::new();
        u32b(&mut maxp, 0x0001_0000);
        u16b(&mut maxp, 2);
        u16b(&mut maxp, 4);
        u16b(&mut maxp, 1);
        maxp.resize(32, 0);

        let mut fvar = Vec::new();
        u32b(&mut fvar, 0x0001_0000);
        u16b(&mut fvar, 16);
        u16b(&mut fvar, 2);
        u16b(&mut fvar, 1);
        u16b(&mut fvar, 20);
        u16b(&mut fvar, 0);
        u16b(&mut fvar, 4);
        fvar.extend_from_slice(b"wght");
        u32b(&mut fvar, 100 << 16);
        u32b(&mut fvar, 400 << 16);
        u32b(&mut fvar, 900 << 16);
        u16b(&mut fvar, 0);
        u16b(&mut fvar, 256);

        let mut glyf = Vec::new();
        p16(&mut glyf, 1);
        p16(&mut glyf, 100);
        p16(&mut glyf, 0);
        p16(&mut glyf, 500);
        p16(&mut glyf, 700);
        u16b(&mut glyf, 3);
        u16b(&mut glyf, 0);
        glyf.extend_from_slice(&[0x01; 4]);
        for dx in [100i16, 0, 400, 0] {
            p16(&mut glyf, dx);
        }
        for dy in [0i16, 700, 0, -700] {
            p16(&mut glyf, dy);
        }

        let mut loca = Vec::new();
        u16b(&mut loca, 0);
        u16b(&mut loca, 0);
        u16b(&mut loca, (glyf.len() / 2) as u16);

        let mut ser = vec![0x00, 0x47];
        for dx in [0i16, 0, 200, 200, 0, 200, 0, 0] {
            p16(&mut ser, dx);
        }
        ser.push(0x87);
        let mut g1 = Vec::new();
        u16b(&mut g1, 1);
        u16b(&mut g1, 10);
        u16b(&mut g1, ser.len() as u16);
        u16b(&mut g1, 0xA000);
        u16b(&mut g1, 0x4000);
        g1.extend_from_slice(&ser);
        if g1.len() % 2 != 0 {
            g1.push(0);
        }
        let mut gvar = Vec::new();
        u32b(&mut gvar, 0x0001_0000);
        u16b(&mut gvar, 1);
        u16b(&mut gvar, 0);
        u32b(&mut gvar, 0);
        u16b(&mut gvar, 2);
        u16b(&mut gvar, 0);
        u32b(&mut gvar, 26);
        u16b(&mut gvar, 0);
        u16b(&mut gvar, 0);
        u16b(&mut gvar, (g1.len() / 2) as u16);
        gvar.extend_from_slice(&g1);

        let mut cmap = Vec::new();
        u16b(&mut cmap, 0);
        u16b(&mut cmap, 1);
        u16b(&mut cmap, 3);
        u16b(&mut cmap, 1);
        u32b(&mut cmap, 12);
        u16b(&mut cmap, 4);
        u16b(&mut cmap, 32);
        u16b(&mut cmap, 0);
        u16b(&mut cmap, 4);
        u16b(&mut cmap, 4);
        u16b(&mut cmap, 1);
        u16b(&mut cmap, 0);
        u16b(&mut cmap, 0x41);
        u16b(&mut cmap, 0xFFFF);
        u16b(&mut cmap, 0);
        u16b(&mut cmap, 0x41);
        u16b(&mut cmap, 0xFFFF);
        p16(&mut cmap, -64);
        u16b(&mut cmap, 1);
        u32b(&mut cmap, 0);

        let mut name = Vec::new();
        let fam: Vec<u16> = "VarPdfTest".encode_utf16().collect();
        u16b(&mut name, 0);
        u16b(&mut name, 1);
        u16b(&mut name, 18);
        u16b(&mut name, 3);
        u16b(&mut name, 1);
        u16b(&mut name, 0x0409);
        u16b(&mut name, 1);
        u16b(&mut name, (fam.len() * 2) as u16);
        u16b(&mut name, 0);
        for u in fam {
            u16b(&mut name, u);
        }

        let mut os2 = Vec::new();
        u16b(&mut os2, 4);
        os2.resize(96, 0);
        let mut post = Vec::new();
        u32b(&mut post, 0x0003_0000);
        post.resize(32, 0);

        let tables: Vec<(&[u8; 4], Vec<u8>)> = vec![
            (b"OS/2", os2),
            (b"cmap", cmap),
            (b"fvar", fvar),
            (b"glyf", glyf),
            (b"gvar", gvar),
            (b"head", head),
            (b"hhea", hhea),
            (b"hmtx", hmtx),
            (b"loca", loca),
            (b"maxp", maxp),
            (b"name", name),
            (b"post", post),
        ];
        let mut out = Vec::new();
        u32b(&mut out, 0x0001_0000);
        u16b(&mut out, tables.len() as u16);
        u16b(&mut out, 128);
        u16b(&mut out, 3);
        u16b(&mut out, 64);
        let mut off = 12 + tables.len() * 16;
        let mut payload = Vec::new();
        for (tag, mut data) in tables {
            let len = data.len() as u32;
            while data.len() % 4 != 0 {
                data.push(0);
            }
            out.extend_from_slice(tag);
            u32b(&mut out, 0);
            u32b(&mut out, off as u32);
            u32b(&mut out, len);
            off += data.len();
            payload.extend_from_slice(&data);
        }
        out.extend_from_slice(&payload);
        out
    }

    #[test]
    fn variable_glyph_run_exports_to_pdf_deterministically() {
        use rocx_fonts::DiscoveryMode;
        use rocx_paint_ir::VariableGlyphRun;

        use super::validate_page_complexity;
        use crate::limits::MAX_PDF_GLYPHS_PER_PAGE;
        use crate::pdf_export::export_display_lists_to_pdf;

        let mut fonts = FontRegistry::new(DiscoveryMode::BundledOnly);
        let key = fonts
            .register_font_bytes(None, build_var_sfnt_for_pdf_test(), 0)
            .expect("register var font");
        let wght = u32::from_be_bytes(*b"wght");

        let make_page = |weight_val: f32, glyph_count: usize| {
            let mut page = PageDisplayList::new(0, 300.0, 300.0).expect("page");
            page.push(DisplayCommand::DrawGlyphRunVariable(Box::new(
                VariableGlyphRun {
                    font_key: key.0,
                    size_pt: 24.0,
                    color: Rgba8::BLACK,
                    synthesis_flags: 0,
                    variations: vec![(wght, weight_val)],
                    glyphs: vec![
                        PositionedGlyph {
                            glyph_id: 1,
                            x: 36.0,
                            y: 120.0,
                        };
                        glyph_count
                    ],
                },
            )));
            page
        };

        let over_cap = make_page(400.0, MAX_PDF_GLYPHS_PER_PAGE + 1);
        assert!(matches!(
            validate_page_complexity(&over_cap),
            Err(IoError::LimitExceeded(_))
        ));

        let p400 = make_page(400.0, 1);
        let p700 = make_page(700.0, 1);
        validate_page_complexity(&p400).expect("within complexity cap");

        let pdf_400_a =
            export_display_lists_to_pdf(std::slice::from_ref(&p400), &fonts).expect("pdf 400 a");
        let pdf_400_b = export_display_lists_to_pdf(&[p400], &fonts).expect("pdf 400 b");
        let pdf_700 = export_display_lists_to_pdf(&[p700], &fonts).expect("pdf 700");

        assert!(pdf_400_a.starts_with(b"%PDF-1."));
        assert_eq!(pdf_400_a, pdf_400_b);
        assert_ne!(pdf_400_a, pdf_700);

        let mut edge_page = PageDisplayList::new(0, 300.0, 300.0).expect("page");
        edge_page.push(DisplayCommand::DrawGlyphRunVariable(Box::new(
            VariableGlyphRun {
                font_key: key.0,
                size_pt: 24.0,
                color: Rgba8::BLACK,
                synthesis_flags: 0b11,
                variations: vec![(wght, 700.0)],
                glyphs: vec![PositionedGlyph {
                    glyph_id: 1,
                    x: 36.0,
                    y: 120.0,
                }],
            },
        )));
        edge_page.push(DisplayCommand::DrawGlyphRunVariable(Box::new(
            VariableGlyphRun {
                font_key: key.0,
                size_pt: 0.0,
                color: Rgba8::BLACK,
                synthesis_flags: 0,
                variations: vec![(wght, 700.0)],
                glyphs: vec![PositionedGlyph {
                    glyph_id: 1,
                    x: 36.0,
                    y: 120.0,
                }],
            },
        )));
        edge_page.push(DisplayCommand::DrawGlyphRunVariable(Box::new(
            VariableGlyphRun {
                font_key: key.0,
                size_pt: 24.0,
                color: Rgba8::TRANSPARENT,
                synthesis_flags: 0,
                variations: vec![(wght, 700.0)],
                glyphs: vec![PositionedGlyph {
                    glyph_id: 1,
                    x: 36.0,
                    y: 120.0,
                }],
            },
        )));
        let pdf_edge = export_display_lists_to_pdf(&[edge_page], &fonts).expect("edge pdf");
        assert!(pdf_edge.starts_with(b"%PDF-1."));
        assert_ne!(pdf_edge, pdf_700);
    }
}
