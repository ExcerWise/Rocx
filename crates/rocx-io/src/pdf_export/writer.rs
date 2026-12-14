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

    #[test]
    fn emits_clip_path_brush_layers_and_stroked_glyphs_into_pdf() {
        use rocx_paint_ir::{
            BrushFillPath, BrushSpread, BrushStrokePath, BrushStrokeStyle, ClipPathCommand,
            LayerBlendMode, PaintBrush, PaintFillRule, PaintGradientStop, StrokeCap, StrokeDash,
            StrokeJoin, StrokedGlyphRun,
        };

        let mut fonts = FontRegistry::new(DiscoveryMode::BundledOnly);
        let key = fonts
            .register_font_bytes(None, build_var_sfnt_for_pdf_test(), 0)
            .expect("register var font");
        let mut page = PageDisplayList::new(0, 400.0, 400.0).expect("page");

        let mut clip_path = kurbo::BezPath::new();
        clip_path.move_to((20.0, 20.0));
        clip_path.line_to((300.0, 20.0));
        clip_path.line_to((300.0, 300.0));
        clip_path.line_to((20.0, 300.0));
        clip_path.close_path();

        page.push(DisplayCommand::PushClipPath(Box::new(ClipPathCommand {
            path: clip_path.clone(),
            fill_rule: PaintFillRule::EvenOdd,
        })));
        page.push(DisplayCommand::PushLayer {
            blend_mode: LayerBlendMode::Multiply,
            opacity: 0.75,
            blur_radius_pt: 4.0,
        });
        page.push(DisplayCommand::FillPathBrush(Box::new(BrushFillPath {
            path: clip_path.clone(),
            fill_rule: PaintFillRule::NonZero,
            brush: PaintBrush::LinearGradient {
                start: kurbo::Point::new(20.0, 20.0),
                end: kurbo::Point::new(300.0, 20.0),
                spread: BrushSpread::Repeat,
                stops: vec![
                    PaintGradientStop {
                        offset: 0.0,
                        color: Rgba8::rgb(220, 38, 38),
                    },
                    PaintGradientStop {
                        offset: 1.0,
                        color: Rgba8::rgb(37, 99, 235),
                    },
                ],
                transform: kurbo::Affine::IDENTITY,
            },
        })));
        page.push(DisplayCommand::FillPathBrush(Box::new(BrushFillPath {
            path: clip_path.clone(),
            fill_rule: PaintFillRule::EvenOdd,
            brush: PaintBrush::RadialGradient {
                center0: kurbo::Point::new(100.0, 100.0),
                radius0: 5.0,
                center1: kurbo::Point::new(100.0, 100.0),
                radius1: 80.0,
                spread: BrushSpread::Reflect,
                stops: vec![
                    PaintGradientStop {
                        offset: 0.0,
                        color: Rgba8::rgba(255, 255, 0, 200),
                    },
                    PaintGradientStop {
                        offset: 1.0,
                        color: Rgba8::rgb(0, 128, 0),
                    },
                ],
                transform: kurbo::Affine::IDENTITY,
            },
        })));
        let tile_img = Arc::new(RasterImageData {
            id: 77,
            width_px: 2,
            height_px: 2,
            rgba8: Arc::from(vec![
                255, 0, 0, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 0, 0, 255,
            ]),
        });
        page.push(DisplayCommand::StrokePathBrush(Box::new(BrushStrokePath {
            path: clip_path,
            style: BrushStrokeStyle {
                brush: PaintBrush::Pattern {
                    image: tile_img,
                    tile_width_pt: 8.0,
                    tile_height_pt: 8.0,
                    opacity: 0.5,
                    transform: kurbo::Affine::IDENTITY,
                },
                width_pt: 3.0,
                miter_limit: 4.0,
                cap: StrokeCap::Round,
                join: StrokeJoin::Round,
                dash: StrokeDash::Solid,
                custom_dash: Some((vec![4.0, 2.0], 1.0)),
            },
        })));
        page.push(DisplayCommand::StrokeGlyphRun(Box::new(StrokedGlyphRun {
            font_key: key.0,
            size_pt: 24.0,
            synthesis_flags: 0,
            variations: Vec::new(),
            glyphs: vec![PositionedGlyph {
                glyph_id: 1,
                x: 40.0,
                y: 80.0,
            }],
            stroke: BrushStrokeStyle {
                brush: PaintBrush::Solid(Rgba8::rgb(10, 20, 30)),
                width_pt: 1.5,
                miter_limit: 4.0,
                cap: StrokeCap::Butt,
                join: StrokeJoin::Miter,
                dash: StrokeDash::Solid,
                custom_dash: None,
            },
        })));
        page.push(DisplayCommand::PopLayer);
        page.push(DisplayCommand::PopClip);

        let bytes = export_display_lists_to_pdf(&[page], &fonts).expect("export complex pdf");
        assert!(bytes.starts_with(b"%PDF-1."));
        assert!(bytes.windows(5).any(|w| w == b"%%EOF"));
        assert!(bytes.windows(8).any(|w| w == b"/Shading"));
        assert!(bytes.windows(8).any(|w| w == b"/Pattern"));
    }

    #[test]
    fn hostile_pdf_brush_and_nesting_inputs_stay_bounded_and_unbalanced_pops_clean_up() {
        use rocx_paint_ir::{
            BrushFillPath, BrushSpread, BrushStrokePath, BrushStrokeStyle, ClipPathCommand,
            LayerBlendMode, PaintBrush, PaintFillRule, PaintGradientStop, StrokeCap, StrokeDash,
            StrokeJoin,
        };

        let fonts = FontRegistry::new(DiscoveryMode::BundledOnly);
        let mut page = PageDisplayList::new(0, 200.0, 200.0).expect("page");
        let mut rect_path = kurbo::BezPath::new();
        rect_path.move_to((10.0, 10.0));
        rect_path.line_to((80.0, 10.0));
        rect_path.line_to((80.0, 80.0));
        rect_path.line_to((10.0, 80.0));
        rect_path.close_path();

        // Deeply nested clips + layers + hostile singular gradient + extreme coords
        for _ in 0..35 {
            page.push(DisplayCommand::PushClipPath(Box::new(ClipPathCommand {
                path: rect_path.clone(),
                fill_rule: PaintFillRule::NonZero,
            })));
            page.push(DisplayCommand::PushLayer {
                blend_mode: LayerBlendMode::Overlay,
                opacity: f32::NAN,
                blur_radius_pt: 1e8,
            });
        }
        page.push(DisplayCommand::FillPathBrush(Box::new(BrushFillPath {
            path: rect_path.clone(),
            fill_rule: PaintFillRule::EvenOdd,
            brush: PaintBrush::LinearGradient {
                start: kurbo::Point::new(0.0, 0.0),
                end: kurbo::Point::new(100.0, 0.0),
                spread: BrushSpread::Repeat,
                stops: vec![
                    PaintGradientStop {
                        offset: 0.0,
                        color: Rgba8::BLACK,
                    },
                    PaintGradientStop {
                        offset: 1.0,
                        color: Rgba8::WHITE,
                    },
                ],
                transform: kurbo::Affine::scale_non_uniform(0.0, 1.0),
            },
        })));
        let tiny_img = Arc::new(RasterImageData {
            id: 91,
            width_px: 1,
            height_px: 1,
            rgba8: Arc::from(vec![0, 0, 0, 255]),
        });
        page.push(DisplayCommand::StrokePathBrush(Box::new(BrushStrokePath {
            path: rect_path,
            style: BrushStrokeStyle {
                brush: PaintBrush::Pattern {
                    image: tiny_img,
                    tile_width_pt: 1e9,
                    tile_height_pt: 1e9,
                    opacity: 1.0,
                    transform: kurbo::Affine::IDENTITY,
                },
                width_pt: 2.0,
                miter_limit: 4.0,
                cap: StrokeCap::Butt,
                join: StrokeJoin::Miter,
                dash: StrokeDash::Solid,
                custom_dash: Some((vec![0.0; 128], f32::NAN)),
            },
        })));
        // Leave clips/layers unpopped to verify Drop/pop_all_state prevents krilla finish panics.
        let bytes = export_display_lists_to_pdf(&[page], &fonts).expect("bounded pdf export");
        assert!(bytes.starts_with(b"%PDF-1."));
    }

    #[test]
    fn pdfa2b_clamps_repeat_spread_bounds_q_nesting_and_cleans_up_tags_on_error() {
        use std::collections::BTreeSet;

        use krilla::Document;
        use krilla::SerializeSettings;
        use krilla::configure::{Archival, ConfigurationBuilder};
        use krilla::tagging::TagTree;
        use rocx_contracts::FidelityDiagnosticKind;
        use rocx_paint_ir::{
            BrushFillPath, BrushSpread, BrushStrokeStyle, ClipPathCommand, GlyphRunSemantics,
            LayerBlendMode, PagePdfSemantics, PaintBrush, PaintFillRule, PaintGradientStop,
            PdfBlockRole, PdfSemanticNode, StrokeCap, StrokeDash, StrokeJoin, StrokedGlyphRun,
        };

        use crate::pdf_export::PdfComplianceProfile;
        use crate::pdf_export::fonts::{CidEmbedContext, PdfFontCache};
        use crate::pdf_export::semantic::PageTagSession;

        let mut fonts = FontRegistry::new(DiscoveryMode::BundledOnly);
        let key = fonts
            .register_font_bytes(None, build_var_sfnt_for_pdf_test(), 0)
            .expect("register test font");

        let config = ConfigurationBuilder::new()
            .with_archival_validator(Archival::A2_B)
            .finish()
            .expect("pdfa2b config");
        let settings = SerializeSettings {
            compress_content_streams: false,
            no_device_cs: true,
            xmp_metadata: true,
            enable_tagging: true,
            configuration: config,
            ..SerializeSettings::default()
        };

        let mut page = PageDisplayList::new(0, 400.0, 400.0).expect("page");
        let mut rect_path = kurbo::BezPath::new();
        rect_path.move_to((10.0, 10.0));
        rect_path.line_to((200.0, 10.0));
        rect_path.line_to((200.0, 200.0));
        rect_path.line_to((10.0, 200.0));
        rect_path.close_path();

        // Push 30 nested clips (> 28 PDF/A-2b q/Q limit) to verify MAX_PDFA2B_STATE_DEPTH clamping.
        for _ in 0..30 {
            page.push(DisplayCommand::PushClipPath(Box::new(ClipPathCommand {
                path: rect_path.clone(),
                fill_rule: PaintFillRule::EvenOdd,
            })));
        }
        // Repeat spread gradient must clamp to Pad so PDF/A-2b rejects zero PostScript code.
        page.push(DisplayCommand::FillPathBrush(Box::new(BrushFillPath {
            path: rect_path.clone(),
            fill_rule: PaintFillRule::NonZero,
            brush: PaintBrush::LinearGradient {
                start: kurbo::Point::new(10.0, 10.0),
                end: kurbo::Point::new(200.0, 10.0),
                spread: BrushSpread::Repeat,
                stops: vec![
                    PaintGradientStop {
                        offset: 0.0,
                        color: Rgba8::rgb(200, 0, 0),
                    },
                    PaintGradientStop {
                        offset: 1.0,
                        color: Rgba8::rgb(0, 0, 200),
                    },
                ],
                transform: kurbo::Affine::IDENTITY,
            },
        })));
        let tile_img = Arc::new(RasterImageData {
            id: 77,
            width_px: 2,
            height_px: 2,
            rgba8: Arc::from(vec![
                255, 0, 0, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 0, 0, 255,
            ]),
        });
        page.push(DisplayCommand::FillPathBrush(Box::new(BrushFillPath {
            path: rect_path.clone(),
            fill_rule: PaintFillRule::NonZero,
            brush: PaintBrush::RadialGradient {
                center0: kurbo::Point::new(100.0, 100.0),
                radius0: 5.0,
                center1: kurbo::Point::new(100.0, 100.0),
                radius1: 75.0,
                spread: BrushSpread::Reflect,
                stops: vec![
                    PaintGradientStop {
                        offset: 0.0,
                        color: Rgba8::rgb(255, 200, 0),
                    },
                    PaintGradientStop {
                        offset: 1.0,
                        color: Rgba8::rgb(0, 128, 64),
                    },
                ],
                transform: kurbo::Affine::IDENTITY,
            },
        })));
        page.push(DisplayCommand::FillPathBrush(Box::new(BrushFillPath {
            path: rect_path.clone(),
            fill_rule: PaintFillRule::NonZero,
            brush: PaintBrush::Pattern {
                image: tile_img,
                tile_width_pt: 8.0,
                tile_height_pt: 8.0,
                opacity: 0.5,
                transform: kurbo::Affine::IDENTITY,
            },
        })));
        // Closed triangle double border must preserve triangular geometry.
        let mut tri = kurbo::BezPath::new();
        tri.move_to((20.0, 180.0));
        tri.line_to((80.0, 120.0));
        tri.line_to((140.0, 180.0));
        tri.close_path();
        page.push(DisplayCommand::StrokePathBrush(Box::new(
            rocx_paint_ir::BrushStrokePath {
                path: tri,
                style: BrushStrokeStyle {
                    brush: PaintBrush::Solid(Rgba8::rgb(40, 40, 40)),
                    width_pt: 3.0,
                    miter_limit: 4.0,
                    cap: StrokeCap::Butt,
                    join: StrokeJoin::Miter,
                    dash: StrokeDash::Double,
                    custom_dash: None,
                },
            },
        )));
        page.push(DisplayCommand::PushLayer {
            blend_mode: LayerBlendMode::Multiply,
            opacity: 0.8,
            blur_radius_pt: 2.0,
        });
        let stroke_cmd_idx = page.commands.len();
        page.push(DisplayCommand::StrokeGlyphRun(Box::new(StrokedGlyphRun {
            font_key: key.0,
            size_pt: 20.0,
            synthesis_flags: 0,
            variations: Vec::new(),
            glyphs: vec![PositionedGlyph {
                glyph_id: 1,
                x: 40.0,
                y: 80.0,
            }],
            stroke: BrushStrokeStyle {
                brush: PaintBrush::LinearGradient {
                    start: kurbo::Point::new(40.0, 80.0),
                    end: kurbo::Point::new(80.0, 80.0),
                    spread: BrushSpread::Repeat,
                    stops: vec![
                        PaintGradientStop {
                            offset: 0.0,
                            color: Rgba8::BLACK,
                        },
                        PaintGradientStop {
                            offset: 1.0,
                            color: Rgba8::rgb(20, 40, 180),
                        },
                    ],
                    transform: kurbo::Affine::IDENTITY,
                },
                width_pt: 1.2,
                miter_limit: 4.0,
                cap: StrokeCap::Butt,
                join: StrokeJoin::Miter,
                dash: StrokeDash::Solid,
                custom_dash: None,
            },
        })));
        let double_glyph_idx = page.commands.len();
        page.push(DisplayCommand::StrokeGlyphRun(Box::new(StrokedGlyphRun {
            font_key: key.0,
            size_pt: 20.0,
            synthesis_flags: 0,
            variations: Vec::new(),
            glyphs: vec![PositionedGlyph {
                glyph_id: 1,
                x: 120.0,
                y: 80.0,
            }],
            stroke: BrushStrokeStyle {
                brush: PaintBrush::Solid(Rgba8::BLACK),
                width_pt: 3.0,
                miter_limit: 4.0,
                cap: StrokeCap::Butt,
                join: StrokeJoin::Miter,
                dash: StrokeDash::Double,
                custom_dash: None,
            },
        })));
        page.push(DisplayCommand::PopLayer);
        for _ in 0..30 {
            page.push(DisplayCommand::PopClip);
        }

        let mut run_texts = BTreeMap::new();
        run_texts.insert(
            stroke_cmd_idx,
            GlyphRunSemantics {
                command_index: stroke_cmd_idx,
                text: Arc::from("A"),
                glyph_byte_ranges: std::iter::once(0..1).collect(),
                paragraph_id: None,
            },
        );
        run_texts.insert(
            double_glyph_idx,
            GlyphRunSemantics {
                command_index: double_glyph_idx,
                text: Arc::from("B"),
                glyph_byte_ranges: std::iter::once(0..1).collect(),
                paragraph_id: None,
            },
        );
        let page_sem = PagePdfSemantics {
            blocks: vec![PdfSemanticNode {
                role: PdfBlockRole::Paragraph,
                start_cmd: stroke_cmd_idx,
                end_cmd: double_glyph_idx + 1,
                alt_text: None,
                children: Vec::new(),
            }],
            run_texts,
            ..PagePdfSemantics::default()
        };

        let mut doc = Document::new_with(settings);
        let mut pdf_page = doc.start_page_with(super::validate_page_settings(&page).expect("dims").2);
        let mut image_cache = BTreeMap::new();
        let mut font_cache = PdfFontCache::default();
        let outlined = BTreeSet::new();
        let mut tag_session = PageTagSession::new_with_outlined_fonts(&page_sem, Vec::new(), &outlined);
        let diagnostics = {
            let mut surface = pdf_page.surface();
            let mut writer = PdfPageWriter::new(
                &mut surface,
                &fonts,
                &page,
                (400.0, 400.0),
                &mut image_cache,
                Some(CidEmbedContext {
                    font_cache: &mut font_cache,
                    outlined_fonts: &outlined,
                    embed_subset_fonts: true,
                }),
                Some(&page_sem),
            )
            .with_compliance_profile(PdfComplianceProfile::PdfA2b);
            writer
                .replay_page(&page.commands, Some(&mut tag_session))
                .expect("replay pdfa2b");
            let diags = writer.take_diagnostics();
            drop(writer);
            surface.finish();
            diags
        };
        pdf_page.finish();
        let mut tag_tree = TagTree::new();
        tag_session.finish_into(&mut tag_tree);
        doc.set_tag_tree(tag_tree);
        let bytes = doc.finish().expect("krilla PDF/A-2b validation must succeed");
        assert!(bytes.starts_with(b"%PDF-1."));
        assert!(
            diagnostics
                .entries()
                .iter()
                .any(|entry| entry.kind == FidelityDiagnosticKind::UnsupportedFillPattern
                    && entry.code == "layer_blur_fallback")
        );
        assert!(
            diagnostics.entries().iter().any(|entry| {
                entry.kind == FidelityDiagnosticKind::FontOutlineFallbackUnsubsettable
                    && entry.code == "double_stroke_outline"
            })
        );

        // Verify unwind / early Err cleanup with active open tag + clip state does not panic.
        let mut err_page = PageDisplayList::new(0, 200.0, 200.0).expect("page");
        err_page.push(DisplayCommand::PushClip(kurbo::Rect::new(0.0, 0.0, 50.0, 50.0)));
        err_page.push(DisplayCommand::DrawImage {
            rect: kurbo::Rect::new(0.0, 0.0, 10.0, 10.0),
            image: Arc::new(RasterImageData {
                id: 505,
                width_px: 2,
                height_px: 2,
                rgba8: Arc::from(vec![0; 4]), // malformed length triggers Err
            }),
            opacity: 1.0,
        });
        let mut doc_err = Document::new();
        let mut page_err = doc_err.start_page_with(super::validate_page_settings(&err_page).expect("dims").2);
        let err_sem = PagePdfSemantics {
            blocks: vec![PdfSemanticNode {
                role: PdfBlockRole::Figure,
                start_cmd: 1,
                end_cmd: 2,
                alt_text: Some(Arc::from("bad")),
                children: Vec::new(),
            }],
            ..PagePdfSemantics::default()
        };
        let mut tag_err = PageTagSession::new(&err_sem, Vec::new());
        {
            let mut surface = page_err.surface();
            let mut writer = PdfPageWriter::new(
                &mut surface,
                &fonts,
                &err_page,
                (200.0, 200.0),
                &mut image_cache,
                None,
                Some(&err_sem),
            );
            let res = writer.replay_page(&err_page.commands, Some(&mut tag_err));
            assert!(res.is_err());
            drop(writer);
            // Surface drops without finish panic because PdfPageWriter::drop balanced push/tag state.
        }
        drop(tag_err);
        drop(page_err);
    }
}
