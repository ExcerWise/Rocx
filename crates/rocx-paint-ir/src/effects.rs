#![forbid(unsafe_code)]

//! Legacy Word run effects (`w:shadow`, `w:emboss`, `w:imprint`, `w:outline`) and
//! Word 2010 `w14:*` rich text effects (`glow`, `shadow`, `reflection`, `textFill`,
//! `textOutline`, `scene3d`, `props3d`).

use kurbo::{Affine, BezPath, Rect, Shape as _};
use rocx_fonts::FontRegistry;
use rocx_layout::{
    EffectRectAlign, GradientStop, PositionedRun, RgbColor, TextEffectsSpec, TextFillEffect,
    TextOutlineCap, TextOutlineCompound, TextOutlineDash, TextOutlineEffect, TextOutlineFill,
    TextOutlineJoin, TextProps3dEffect, TextReflectionEffect, TextScene3dEffect, TextShadowEffect,
};

use crate::fills::{build_linear_gradient_brush, build_radial_gradient_brush};
use crate::painter::{adapt_color_for_dark_canvas, push_glyph_run, rgb_to_rgba8};
use crate::{
    BrushFillPath, BrushStrokePath, BrushStrokeStyle, DisplayCommand, LayerBlendMode,
    MAX_LAYER_BLUR_RADIUS_PT, PageDisplayList, PaintBrush, PaintFillRule, PositionedGlyph, Rgba8,
    StrokeCap, StrokeDash, StrokeJoin, StrokedGlyphRun, pack_synthesis_flags,
};

const MAX_EXTRUSION_STEPS: usize = 16;

/// Shared parameters for painting a glyph run with legacy and `w14:*` effects.
pub(crate) struct RunEffectPaintInput<'a> {
    pub run: &'a PositionedRun,
    pub glyphs: &'a [PositionedGlyph],
    pub base_color: Rgba8,
    pub fonts: &'a FontRegistry,
    pub dark_canvas: bool,
}

mod paint;
pub(crate) use self::paint::{
    adapt_effect_rgba, map_outline_dash, paint_3d_path, paint_reflection_path,
    paint_styled_glyph_run, paint_styled_warped_path, paint_w14_glow_path, paint_w14_shadow_path,
    shade_color,
};

#[derive(Clone, Copy)]
struct EffectTransformSpec {
    dist_pt: f32,
    dir_deg: f32,
    sx: f32,
    sy: f32,
    kx_deg: f32,
    ky_deg: f32,
    align: EffectRectAlign,
}

impl From<TextShadowEffect> for EffectTransformSpec {
    fn from(s: TextShadowEffect) -> Self {
        Self {
            dist_pt: s.dist_pt,
            dir_deg: s.dir_deg,
            sx: s.sx,
            sy: s.sy,
            kx_deg: s.kx_deg,
            ky_deg: s.ky_deg,
            align: s.align,
        }
    }
}

impl From<TextReflectionEffect> for EffectTransformSpec {
    fn from(r: TextReflectionEffect) -> Self {
        Self {
            dist_pt: r.dist_pt,
            dir_deg: r.dir_deg,
            sx: r.sx,
            sy: r.sy,
            kx_deg: r.kx_deg,
            ky_deg: r.ky_deg,
            align: r.align,
        }
    }
}

#[cfg(test)]
mod tests;
