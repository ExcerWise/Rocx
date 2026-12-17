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
    Paint as KrillaPaint, Pattern as KrillaPattern, RadialGradient, SpreadMethod, Stop as KrillaStop,
    Stroke, StrokeDash as KrillaStrokeDash,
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

    fn push_budget_available(&self, needed_q: usize) -> bool {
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

    fn draw_fill_path_brush(&mut self, fill: &BrushFillPath) -> Result<(), IoError> {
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

    fn draw_stroke_path_brush(&mut self, stroke_cmd: &BrushStrokePath) -> Result<(), IoError> {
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
        if stroke_cmd.style.custom_dash.is_none()
            && stroke_cmd.style.dash == StrokeDash::Double
        {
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

    fn draw_stroke_glyph_run(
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
            let kr_stroke = build_krilla_stroke(
                paint.clone(),
                opacity,
                width,
                &run.stroke,
                false,
            );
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

    fn record_stroked_glyph_fallback_diagnostic(&mut self, run: &StrokedGlyphRun) {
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

    fn draw_stroke_glyph_run_outlined(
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
        if !self.push_budget_available(1) {
            self.push_stack.push(PdfPushKind::Clip { active: false });
            return;
        }
        let clip_path = self.build_rect_path(rect).unwrap_or_else(empty_clip_path);
        self.surface.push_clip_path(&clip_path, &FillRule::NonZero);
        self.active_q_depth += 1;
        self.push_stack.push(PdfPushKind::Clip { active: true });
    }

    fn push_clip_path(&mut self, clip: &ClipPathCommand) {
        if self.push_stack.len() >= MAX_PDF_STATE_DEPTH {
            return;
        }
        if !self.push_budget_available(1) {
            self.push_stack.push(PdfPushKind::Clip { active: false });
            return;
        }
        let clip_path = self.build_bez_path(&clip.path).unwrap_or_else(empty_clip_path);
        self.surface
            .push_clip_path(&clip_path, &krilla_fill_rule(clip.fill_rule));
        self.active_q_depth += 1;
        self.push_stack.push(PdfPushKind::Clip { active: true });
    }

    fn pop_clip(&mut self) {
        if let Some(PdfPushKind::Clip { active }) = self.push_stack.last().copied() {
            self.push_stack.pop();
            if active {
                self.surface.pop();
                self.active_q_depth = self.active_q_depth.saturating_sub(1);
            }
        }
    }

    fn push_transform(&mut self, affine: kurbo::Affine) {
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

    fn pop_transform(&mut self) {
        if let Some(PdfPushKind::Transform { active }) = self.push_stack.last().copied() {
            self.push_stack.pop();
            if active {
                self.surface.pop();
                self.active_q_depth = self.active_q_depth.saturating_sub(1);
            }
        }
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

    fn pop_opacity(&mut self) {
        if let Some(PdfPushKind::Opacity { active, q_delta }) = self.push_stack.last().copied() {
            self.push_stack.pop();
            if active {
                self.surface.pop();
                self.active_q_depth = self.active_q_depth.saturating_sub(usize::from(q_delta));
            }
        }
    }

    fn push_layer(&mut self, blend_mode: LayerBlendMode, opacity: f32, blur_radius_pt: f32) {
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
            self.push_stack
                .push(PdfPushKind::Layer { pops: 0, q_delta: 0 });
            return;
        }
        let q_delta = u8::from(has_blend) + u8::from(has_opacity || has_blend);
        if !self.push_budget_available(usize::from(q_delta)) {
            self.push_stack
                .push(PdfPushKind::Layer { pops: 0, q_delta: 0 });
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

    fn pop_layer(&mut self) {
        if let Some(PdfPushKind::Layer { pops, q_delta }) = self.push_stack.last().copied() {
            self.push_stack.pop();
            for _ in 0..pops {
                self.surface.pop();
            }
            self.active_q_depth = self.active_q_depth.saturating_sub(usize::from(q_delta));
        }
    }

    fn pop_all_state(&mut self) {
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

    fn build_krilla_paint(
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

    fn build_linear_gradient_paint(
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

    fn build_radial_gradient_paint(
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

    fn build_pattern_paint(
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

fn load_glyph_outline_for_pdf(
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

struct RadialBrushSpec<'a> {
    center0: kurbo::Point,
    radius0: f32,
    center1: kurbo::Point,
    radius1: f32,
    spread: BrushSpread,
    stops: &'a [PaintGradientStop],
    transform: kurbo::Affine,
}

const fn krilla_fill_rule(rule: PaintFillRule) -> FillRule {
    match rule {
        PaintFillRule::NonZero => FillRule::NonZero,
        PaintFillRule::EvenOdd => FillRule::EvenOdd,
    }
}

const fn krilla_spread(spread: BrushSpread) -> SpreadMethod {
    match spread {
        BrushSpread::Pad => SpreadMethod::Pad,
        BrushSpread::Repeat => SpreadMethod::Repeat,
        BrushSpread::Reflect => SpreadMethod::Reflect,
    }
}

const fn krilla_blend_mode(mode: LayerBlendMode) -> KrillaBlendMode {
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

const fn krilla_cap(cap: StrokeCap) -> KrillaLineCap {
    match cap {
        StrokeCap::Butt => KrillaLineCap::Butt,
        StrokeCap::Round => KrillaLineCap::Round,
        StrokeCap::Square => KrillaLineCap::Square,
    }
}

const fn krilla_join(join: StrokeJoin) -> KrillaLineJoin {
    match join {
        StrokeJoin::Miter => KrillaLineJoin::Miter,
        StrokeJoin::Round => KrillaLineJoin::Round,
        StrokeJoin::Bevel => KrillaLineJoin::Bevel,
    }
}

fn to_krilla_transform(affine: kurbo::Affine) -> Option<Transform> {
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

fn to_invertible_krilla_transform(affine: kurbo::Affine) -> Option<Transform> {
    let kr = to_krilla_transform(affine)?;
    let det = kr.sx() * kr.sy() - kr.kx() * kr.ky();
    if !det.is_finite() || det.abs() <= 1e-9 || kr.invert().is_none() {
        return None;
    }
    Some(kr)
}

fn normalize_krilla_stops(stops: &[PaintGradientStop]) -> Option<Vec<KrillaStop>> {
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

fn build_krilla_stroke(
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

#[cfg(test)]
mod tests;
