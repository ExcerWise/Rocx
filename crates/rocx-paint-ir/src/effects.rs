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

/// Paints a glyph run with all legacy and `w14:*` effects, returning the index of the
/// primary semantic command (foreground fill, or foreground outline when fill is suppressed).
pub(crate) fn paint_styled_glyph_run(
    input: &RunEffectPaintInput<'_>,
    list: &mut PageDisplayList,
) -> Option<usize> {
    if input.glyphs.is_empty() {
        return None;
    }
    let fx = input.run.text_effects();
    let has_complex = fx.is_some() || !input.run.legacy_effects.is_empty();
    if !has_complex {
        let cmd_idx = list.commands.len();
        push_glyph_run(
            input.run.font_key.0,
            input.run.font_size_pt,
            input.base_color,
            pack_synthesis_flags(input.run.synthesis),
            input.run.variation_coords(),
            input.glyphs.to_vec(),
            list,
        );
        return (list.commands.len() > cmd_idx).then_some(cmd_idx);
    }

    let needs_outline_path = fx.is_some_and(|f| {
        f.reflection.is_some()
            || matches!(
                f.text_fill,
                Some(TextFillEffect::LinearGradient { .. } | TextFillEffect::RadialGradient { .. })
            )
            || matches!(
                f.text_outline.as_ref().map(|o| &o.fill),
                Some(
                    TextOutlineFill::LinearGradient { .. }
                        | TextOutlineFill::RadialGradient { .. }
                )
            )
    });
    let outline_path = needs_outline_path
        .then(|| extract_run_outline_path(input.fonts, input.run, input.glyphs))
        .filter(|p| !p.elements().is_empty());

    if let Some(refl) = fx.and_then(|f| f.reflection)
        && let Some(path) = outline_path.as_ref()
    {
        let refl_color = resolve_reflection_base_color(fx, input.base_color, input.dark_canvas);
        paint_reflection_path(path, refl, refl_color, list);
    }

    if let Some(glow) = fx.and_then(|f| f.glow) {
        paint_w14_glow_glyphs(input, glow.radius_pt, glow.color, glow.alpha, list);
    }

    if let Some(shadow) = fx.and_then(|f| f.shadow) {
        paint_w14_shadow_glyphs(input, shadow, list);
    } else if input.run.legacy_effects.is_shadow() {
        paint_legacy_shadow_glyphs(input, list);
    }

    if input.run.legacy_effects.is_emboss() {
        paint_relief_glyphs(input, true, list);
    } else if input.run.legacy_effects.is_imprint() {
        paint_relief_glyphs(input, false, list);
    }

    if let Some(props_3d) = fx.and_then(|f| f.props_3d) {
        paint_3d_glyphs(input, fx.and_then(|f| f.scene_3d), props_3d, list);
    }

    let primary_fill = paint_foreground_fill(input, fx, outline_path.as_ref(), list);
    let primary_outline = paint_foreground_outline(input, fx, outline_path.as_ref(), list);
    primary_fill.or(primary_outline)
}

/// Paints a pre-warped WordArt `BezPath` with all legacy and `w14:*` effects, returning
/// the index of the primary semantic command for PDF `ActualText`.
pub(crate) fn paint_styled_warped_path(
    path: &BezPath,
    run: &PositionedRun,
    base_color: Rgba8,
    dark_canvas: bool,
    list: &mut PageDisplayList,
) -> Option<usize> {
    if path.elements().is_empty() {
        return None;
    }
    let fx = run.text_effects();
    let bounds = path.bounding_box();

    if let Some(refl) = fx.and_then(|f| f.reflection) {
        let refl_color = resolve_reflection_base_color(fx, base_color, dark_canvas);
        paint_reflection_path(path, refl, refl_color, list);
    }
    if let Some(glow) = fx.and_then(|f| f.glow) {
        paint_w14_glow_path(path, glow.radius_pt, glow.color, glow.alpha, dark_canvas, list);
    }
    if let Some(shadow) = fx.and_then(|f| f.shadow) {
        paint_w14_shadow_path(path, bounds, shadow, dark_canvas, list);
    } else if run.legacy_effects.is_shadow() {
        let d = (f64::from(run.font_size_pt) * 0.06).clamp(0.5, 2.5);
        let shifted = Affine::translate((d, d)) * path;
        list.push(DisplayCommand::FillPath {
            path: shifted,
            color: Rgba8::rgba(0, 0, 0, 96),
        });
    }
    if run.legacy_effects.is_emboss() {
        paint_relief_path(path, run.font_size_pt, true, list);
    } else if run.legacy_effects.is_imprint() {
        paint_relief_path(path, run.font_size_pt, false, list);
    }
    if let Some(props_3d) = fx.and_then(|f| f.props_3d) {
        paint_3d_path(path, base_color, fx.and_then(|f| f.scene_3d), props_3d, dark_canvas, list);
    }

    let has_w14_fill = fx.and_then(|f| f.text_fill.as_ref()).is_some();
    let skip_fill = matches!(fx.and_then(|f| f.text_fill.as_ref()), Some(TextFillEffect::NoFill))
        || (run.legacy_effects.is_outline() && !has_w14_fill);
    let mut primary_cmd = None;

    if !skip_fill {
        let cmd_idx = list.commands.len();
        match fx.and_then(|f| f.text_fill.as_ref()) {
            Some(TextFillEffect::Solid { color, alpha }) => {
                let c = adapt_effect_rgba(*color, *alpha, dark_canvas);
                list.push(DisplayCommand::FillPath {
                    path: path.clone(),
                    color: c,
                });
            }
            Some(TextFillEffect::LinearGradient { angle_deg, stops }) => {
                if let Some(brush) = build_linear_gradient_brush(bounds, *angle_deg, false, stops) {
                    list.push(DisplayCommand::FillPathBrush(Box::new(BrushFillPath {
                        path: path.clone(),
                        fill_rule: PaintFillRule::NonZero,
                        brush,
                    })));
                }
            }
            Some(TextFillEffect::RadialGradient {
                center_x,
                center_y,
                stops,
            }) => {
                if let Some(brush) =
                    build_radial_gradient_brush(bounds, *center_x, *center_y, stops)
                {
                    list.push(DisplayCommand::FillPathBrush(Box::new(BrushFillPath {
                        path: path.clone(),
                        fill_rule: PaintFillRule::NonZero,
                        brush,
                    })));
                }
            }
            Some(TextFillEffect::NoFill) | None => {
                list.push(DisplayCommand::FillPath {
                    path: path.clone(),
                    color: base_color,
                });
            }
        }
        if list.commands.len() > cmd_idx {
            primary_cmd = Some(cmd_idx);
        }
    }

    if let Some(style) = build_active_outline_style(run, fx, base_color, bounds, dark_canvas) {
        let cmd_idx = list.commands.len();
        list.push(DisplayCommand::StrokePathBrush(Box::new(BrushStrokePath {
            path: path.clone(),
            style,
        })));
        if primary_cmd.is_none() && list.commands.len() > cmd_idx {
            primary_cmd = Some(cmd_idx);
        }
    }
    primary_cmd
}

/// Extracts and concatenates glyph outline paths in current user-space coordinates.
pub(crate) fn extract_run_outline_path(
    fonts: &FontRegistry,
    run: &PositionedRun,
    glyphs: &[PositionedGlyph],
) -> BezPath {
    let mut combined = BezPath::new();
    let coords = run.variation_coords();
    for g in glyphs {
        if !g.x.is_finite() || !g.y.is_finite() {
            continue;
        }
        let Some(mut outline) = fonts.glyph_outline_styled_with_variations(
            run.font_key,
            g.glyph_id,
            run.font_size_pt,
            run.synthesis,
            coords,
        ) else {
            continue;
        };
        outline.apply_affine(Affine::translate((f64::from(g.x), f64::from(g.y))));
        combined.extend(outline.elements().iter().copied());
    }
    combined
}

fn paint_w14_glow_glyphs(
    input: &RunEffectPaintInput<'_>,
    radius_pt: f32,
    color: RgbColor,
    alpha: f32,
    list: &mut PageDisplayList,
) {
    let a = alpha.clamp(0.0, 1.0);
    if radius_pt <= 0.25 || a <= 0.0 {
        return;
    }
    let blur = (radius_pt * 0.5).clamp(0.5, MAX_LAYER_BLUR_RADIUS_PT);
    let glow_rgb = adapt_color_for_dark_canvas(rgb_to_rgba8(color), input.dark_canvas);
    let opaque_glow = Rgba8::rgb(glow_rgb.r, glow_rgb.g, glow_rgb.b);
    let stroke_w = (radius_pt * 0.85).clamp(0.5, 24.0);
    list.push(DisplayCommand::PushLayer {
        blend_mode: LayerBlendMode::Normal,
        opacity: a,
        blur_radius_pt: blur,
    });
    push_stroked_run(
        input.run,
        input.glyphs,
        BrushStrokeStyle {
            brush: PaintBrush::Solid(opaque_glow),
            width_pt: stroke_w,
            miter_limit: 4.0,
            cap: StrokeCap::Round,
            join: StrokeJoin::Round,
            dash: StrokeDash::Solid,
            custom_dash: None,
        },
        list,
    );
    push_glyph_run(
        input.run.font_key.0,
        input.run.font_size_pt,
        opaque_glow,
        pack_synthesis_flags(input.run.synthesis),
        input.run.variation_coords(),
        input.glyphs.to_vec(),
        list,
    );
    list.push(DisplayCommand::PopLayer);
}

pub(crate) fn paint_w14_glow_path(
    path: &BezPath,
    radius_pt: f32,
    color: RgbColor,
    alpha: f32,
    dark_canvas: bool,
    list: &mut PageDisplayList,
) {
    let a = alpha.clamp(0.0, 1.0);
    if radius_pt <= 0.25 || a <= 0.0 {
        return;
    }
    let blur = (radius_pt * 0.5).clamp(0.5, MAX_LAYER_BLUR_RADIUS_PT);
    let glow_rgb = adapt_color_for_dark_canvas(rgb_to_rgba8(color), dark_canvas);
    let opaque_glow = Rgba8::rgb(glow_rgb.r, glow_rgb.g, glow_rgb.b);
    list.push(DisplayCommand::PushLayer {
        blend_mode: LayerBlendMode::Normal,
        opacity: a,
        blur_radius_pt: blur,
    });
    list.push(DisplayCommand::StrokePathBrush(Box::new(BrushStrokePath {
        path: path.clone(),
        style: BrushStrokeStyle {
            brush: PaintBrush::Solid(opaque_glow),
            width_pt: (radius_pt * 0.85).clamp(0.5, 24.0),
            miter_limit: 4.0,
            cap: StrokeCap::Round,
            join: StrokeJoin::Round,
            dash: StrokeDash::Solid,
            custom_dash: None,
        },
    })));
    list.push(DisplayCommand::FillPath {
        path: path.clone(),
        color: opaque_glow,
    });
    list.push(DisplayCommand::PopLayer);
}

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

fn compute_shadow_transform(bounds: Rect, spec: EffectTransformSpec) -> Affine {
    let rad = f64::from(spec.dir_deg).to_radians();
    let dx = f64::from(spec.dist_pt) * rad.cos();
    let dy = f64::from(spec.dist_pt) * rad.sin();
    let (fx, fy) = spec.align.anchor_fractions();
    let ax = bounds.x0 + bounds.width() * fx;
    let ay = bounds.y0 + bounds.height() * fy;
    let tan_kx = f64::from(spec.kx_deg.clamp(-75.0, 75.0)).to_radians().tan();
    let tan_ky = f64::from(spec.ky_deg.clamp(-75.0, 75.0)).to_radians().tan();
    Affine::translate((ax + dx, ay + dy))
        * Affine::skew(tan_kx, tan_ky)
        * Affine::scale_non_uniform(f64::from(spec.sx), f64::from(spec.sy))
        * Affine::translate((-ax, -ay))
}

fn glyphs_approx_bounds(glyphs: &[PositionedGlyph], size_pt: f32) -> Rect {
    let Some(first) = glyphs.first() else {
        return Rect::ZERO;
    };
    let s = f64::from(size_pt.max(1.0));
    let mut x0 = f64::from(first.x);
    let mut x1 = x0 + s * 0.5;
    let mut y0 = f64::from(first.y) - s * 0.8;
    let mut y1 = f64::from(first.y) + s * 0.2;
    for g in glyphs.iter().skip(1) {
        let gx = f64::from(g.x);
        let gy = f64::from(g.y);
        x0 = x0.min(gx);
        x1 = x1.max(gx + s * 0.5);
        y0 = y0.min(gy - s * 0.8);
        y1 = y1.max(gy + s * 0.2);
    }
    Rect::new(x0, y0, x1, y1)
}

fn paint_w14_shadow_glyphs(
    input: &RunEffectPaintInput<'_>,
    shadow: TextShadowEffect,
    list: &mut PageDisplayList,
) {
    let alpha = shadow.alpha.clamp(0.0, 1.0);
    if alpha <= 0.0 {
        return;
    }
    let bounds = glyphs_approx_bounds(input.glyphs, input.run.font_size_pt);
    let xf = compute_shadow_transform(bounds, EffectTransformSpec::from(shadow));
    let has_blur = shadow.blur_radius_pt > 0.25;
    let rgb = rgb_to_rgba8(shadow.color);
    let draw_color = if has_blur {
        Rgba8::rgb(rgb.r, rgb.g, rgb.b)
    } else {
        Rgba8::rgba(rgb.r, rgb.g, rgb.b, (alpha * 255.0).round() as u8)
    };
    let only_translate = (shadow.sx - 1.0).abs() < 1e-4
        && (shadow.sy - 1.0).abs() < 1e-4
        && shadow.kx_deg.abs() < 1e-4
        && shadow.ky_deg.abs() < 1e-4;
    if has_blur {
        list.push(DisplayCommand::PushLayer {
            blend_mode: LayerBlendMode::Normal,
            opacity: alpha,
            blur_radius_pt: shadow.blur_radius_pt.min(MAX_LAYER_BLUR_RADIUS_PT),
        });
    }
    if only_translate {
        let rad = f64::from(shadow.dir_deg).to_radians();
        let dx = (f64::from(shadow.dist_pt) * rad.cos()) as f32;
        let dy = (f64::from(shadow.dist_pt) * rad.sin()) as f32;
        let shifted = offset_glyphs(input.glyphs, dx, dy);
        push_glyph_run(
            input.run.font_key.0,
            input.run.font_size_pt,
            draw_color,
            pack_synthesis_flags(input.run.synthesis),
            input.run.variation_coords(),
            shifted,
            list,
        );
    } else {
        list.push(DisplayCommand::PushTransform(xf));
        push_glyph_run(
            input.run.font_key.0,
            input.run.font_size_pt,
            draw_color,
            pack_synthesis_flags(input.run.synthesis),
            input.run.variation_coords(),
            input.glyphs.to_vec(),
            list,
        );
        list.push(DisplayCommand::PopTransform);
    }
    if has_blur {
        list.push(DisplayCommand::PopLayer);
    }
}

pub(crate) fn paint_w14_shadow_path(
    path: &BezPath,
    bounds: Rect,
    shadow: TextShadowEffect,
    _dark_canvas: bool,
    list: &mut PageDisplayList,
) {
    let alpha = shadow.alpha.clamp(0.0, 1.0);
    if alpha <= 0.0 {
        return;
    }
    let xf = compute_shadow_transform(bounds, EffectTransformSpec::from(shadow));
    let warped_shadow = xf * path;
    let has_blur = shadow.blur_radius_pt > 0.25;
    let rgb = rgb_to_rgba8(shadow.color);
    if has_blur {
        list.push(DisplayCommand::PushLayer {
            blend_mode: LayerBlendMode::Normal,
            opacity: alpha,
            blur_radius_pt: shadow.blur_radius_pt.min(MAX_LAYER_BLUR_RADIUS_PT),
        });
        list.push(DisplayCommand::FillPath {
            path: warped_shadow,
            color: Rgba8::rgb(rgb.r, rgb.g, rgb.b),
        });
        list.push(DisplayCommand::PopLayer);
    } else {
        list.push(DisplayCommand::FillPath {
            path: warped_shadow,
            color: Rgba8::rgba(rgb.r, rgb.g, rgb.b, (alpha * 255.0).round() as u8),
        });
    }
}

fn paint_legacy_shadow_glyphs(input: &RunEffectPaintInput<'_>, list: &mut PageDisplayList) {
    let d = (f64::from(input.run.font_size_pt) * 0.06).clamp(0.5, 2.5) as f32;
    let shifted = offset_glyphs(input.glyphs, d, d);
    push_glyph_run(
        input.run.font_key.0,
        input.run.font_size_pt,
        Rgba8::rgba(0, 0, 0, 96),
        pack_synthesis_flags(input.run.synthesis),
        input.run.variation_coords(),
        shifted,
        list,
    );
}

fn paint_relief_glyphs(
    input: &RunEffectPaintInput<'_>,
    emboss: bool,
    list: &mut PageDisplayList,
) {
    let d = (f64::from(input.run.font_size_pt) * 0.04).clamp(0.4, 1.5) as f32;
    let (tl_color, br_color) = if emboss {
        (Rgba8::rgba(255, 255, 255, 190), Rgba8::rgba(0, 0, 0, 145))
    } else {
        (Rgba8::rgba(0, 0, 0, 145), Rgba8::rgba(255, 255, 255, 190))
    };
    let flags = pack_synthesis_flags(input.run.synthesis);
    let vars = input.run.variation_coords();
    push_glyph_run(
        input.run.font_key.0,
        input.run.font_size_pt,
        tl_color,
        flags,
        vars,
        offset_glyphs(input.glyphs, -d, -d),
        list,
    );
    push_glyph_run(
        input.run.font_key.0,
        input.run.font_size_pt,
        br_color,
        flags,
        vars,
        offset_glyphs(input.glyphs, d, d),
        list,
    );
}

fn paint_relief_path(path: &BezPath, size_pt: f32, emboss: bool, list: &mut PageDisplayList) {
    let d = (f64::from(size_pt) * 0.04).clamp(0.4, 1.5);
    let (tl_color, br_color) = if emboss {
        (Rgba8::rgba(255, 255, 255, 190), Rgba8::rgba(0, 0, 0, 145))
    } else {
        (Rgba8::rgba(0, 0, 0, 145), Rgba8::rgba(255, 255, 255, 190))
    };
    list.push(DisplayCommand::FillPath {
        path: Affine::translate((-d, -d)) * path,
        color: tl_color,
    });
    list.push(DisplayCommand::FillPath {
        path: Affine::translate((d, d)) * path,
        color: br_color,
    });
}

fn resolve_reflection_base_color(
    fx: Option<&TextEffectsSpec>,
    base_color: Rgba8,
    dark_canvas: bool,
) -> Rgba8 {
    match fx.and_then(|f| f.text_fill.as_ref()) {
        Some(TextFillEffect::Solid { color, alpha }) => {
            adapt_effect_rgba(*color, *alpha, dark_canvas)
        }
        Some(
            TextFillEffect::LinearGradient { stops, .. }
            | TextFillEffect::RadialGradient { stops, .. },
        ) => stops
            .first()
            .map_or(base_color, |s| adapt_effect_rgba(s.color, s.alpha, dark_canvas)),
        Some(TextFillEffect::NoFill) | None => base_color,
    }
}

pub(crate) fn paint_reflection_path(
    path: &BezPath,
    refl: TextReflectionEffect,
    base_color: Rgba8,
    list: &mut PageDisplayList,
) {
    let bounds = path.bounding_box();
    if bounds.width() <= 0.0 || bounds.height() <= 0.0 {
        return;
    }
    let xf = compute_shadow_transform(bounds, EffectTransformSpec::from(refl));
    let refl_path = xf * path;
    let refl_bounds = refl_path.bounding_box();
    let (p0, p1) = (
        refl.start_pos.min(refl.end_pos).clamp(0.0, 1.0),
        refl.start_pos.max(refl.end_pos).clamp(0.0, 1.0),
    );
    let (a0, a1) = if refl.start_pos <= refl.end_pos {
        (refl.start_alpha.clamp(0.0, 1.0), refl.end_alpha.clamp(0.0, 1.0))
    } else {
        (refl.end_alpha.clamp(0.0, 1.0), refl.start_alpha.clamp(0.0, 1.0))
    };
    let stops = [
        GradientStop {
            pos: f64::from(p0),
            color: RgbColor::new(base_color.r, base_color.g, base_color.b),
            alpha: a0,
        },
        GradientStop {
            pos: f64::from(p1.max(p0 + 1e-4)),
            color: RgbColor::new(base_color.r, base_color.g, base_color.b),
            alpha: a1,
        },
    ];
    let Some(brush) =
        build_linear_gradient_brush(refl_bounds, f64::from(refl.fade_dir_deg), false, &stops)
    else {
        return;
    };
    let has_blur = refl.blur_radius_pt > 0.25;
    if has_blur {
        list.push(DisplayCommand::PushLayer {
            blend_mode: LayerBlendMode::Normal,
            opacity: 1.0,
            blur_radius_pt: refl.blur_radius_pt.min(MAX_LAYER_BLUR_RADIUS_PT),
        });
    }
    list.push(DisplayCommand::FillPathBrush(Box::new(BrushFillPath {
        path: refl_path,
        fill_rule: PaintFillRule::NonZero,
        brush,
    })));
    if has_blur {
        list.push(DisplayCommand::PopLayer);
    }
}

fn extrusion_vector(scene: Option<TextScene3dEffect>) -> (f32, f32) {
    let Some(sc) = scene else {
        return (0.65, 0.75);
    };
    let (bx, by) = sc.camera_preset.extrusion_dir();
    let lon_shift = (sc.lon_deg.clamp(-60.0, 60.0) / 60.0) * 0.4;
    let lat_shift = (sc.lat_deg.clamp(-60.0, 60.0) / 60.0) * 0.4;
    ((bx + lon_shift).clamp(-1.0, 1.0), (by + lat_shift).clamp(-1.0, 1.0))
}

pub(crate) fn shade_color(c: Rgba8, factor: f32) -> Rgba8 {
    let scale = factor.clamp(0.0, 2.0);
    Rgba8::rgba(
        ((f32::from(c.r) * scale).round()).clamp(0.0, 255.0) as u8,
        ((f32::from(c.g) * scale).round()).clamp(0.0, 255.0) as u8,
        ((f32::from(c.b) * scale).round()).clamp(0.0, 255.0) as u8,
        c.a,
    )
}

fn paint_3d_glyphs(
    input: &RunEffectPaintInput<'_>,
    scene: Option<TextScene3dEffect>,
    props: TextProps3dEffect,
    list: &mut PageDisplayList,
) {
    let flags = pack_synthesis_flags(input.run.synthesis);
    let vars = input.run.variation_coords();
    if props.extrusion_h_pt > 0.2 {
        let (ex, ey) = extrusion_vector(scene);
        let depth = (props.extrusion_h_pt * 0.35).clamp(0.5, 18.0);
        let steps = (depth.ceil() as usize).clamp(2, MAX_EXTRUSION_STEPS);
        let ext_base = props.extrusion_color.map_or(
            shade_color(input.base_color, 0.55),
            |(c, a)| adapt_effect_rgba(c, a, input.dark_canvas),
        );
        for i in (1..=steps).rev() {
            let t = (i as f32) / (steps as f32);
            let col = shade_color(ext_base, 0.65 + 0.3 * (1.0 - t));
            let glyphs = offset_glyphs(input.glyphs, ex * depth * t, ey * depth * t);
            push_glyph_run(
                input.run.font_key.0,
                input.run.font_size_pt,
                col,
                flags,
                vars,
                glyphs,
                list,
            );
        }
    }
    if props.bevel_top.is_some() || props.bevel_bottom.is_some() {
        let bev_d = props
            .bevel_top
            .or(props.bevel_bottom)
            .map_or(0.6, |b| (b.height_pt * 0.12).clamp(0.35, 1.5));
        push_glyph_run(
            input.run.font_key.0,
            input.run.font_size_pt,
            Rgba8::rgba(255, 255, 255, 130),
            flags,
            vars,
            offset_glyphs(input.glyphs, -bev_d, -bev_d),
            list,
        );
        push_glyph_run(
            input.run.font_key.0,
            input.run.font_size_pt,
            shade_color(input.base_color, 0.45),
            flags,
            vars,
            offset_glyphs(input.glyphs, bev_d, bev_d),
            list,
        );
    }
    if props.contour_w_pt > 0.05 {
        let contour_rgba = props.contour_color.map_or(input.base_color, |(c, a)| {
            adapt_effect_rgba(c, a, input.dark_canvas)
        });
        push_stroked_run(
            input.run,
            input.glyphs,
            BrushStrokeStyle {
                brush: PaintBrush::Solid(contour_rgba),
                width_pt: props.contour_w_pt.clamp(0.1, 36.0),
                miter_limit: 4.0,
                cap: StrokeCap::Round,
                join: StrokeJoin::Round,
                dash: StrokeDash::Solid,
                custom_dash: None,
            },
            list,
        );
    }
}

pub(crate) fn paint_3d_path(
    path: &BezPath,
    base_color: Rgba8,
    scene: Option<TextScene3dEffect>,
    props: TextProps3dEffect,
    dark_canvas: bool,
    list: &mut PageDisplayList,
) {
    if props.extrusion_h_pt > 0.2 {
        let (ex, ey) = extrusion_vector(scene);
        let depth = (props.extrusion_h_pt * 0.35).clamp(0.5, 18.0);
        let steps = (depth.ceil() as usize).clamp(2, MAX_EXTRUSION_STEPS);
        let ext_base = props.extrusion_color.map_or(
            shade_color(base_color, 0.55),
            |(c, a)| adapt_effect_rgba(c, a, dark_canvas),
        );
        for i in (1..=steps).rev() {
            let t = (i as f32) / (steps as f32);
            let dx = f64::from(ex * depth * t);
            let dy = f64::from(ey * depth * t);
            list.push(DisplayCommand::FillPath {
                path: Affine::translate((dx, dy)) * path,
                color: shade_color(ext_base, 0.65 + 0.3 * (1.0 - t)),
            });
        }
    }
    if props.bevel_top.is_some() || props.bevel_bottom.is_some() {
        let bev_d = props
            .bevel_top
            .or(props.bevel_bottom)
            .map_or(0.6, |b| f64::from((b.height_pt * 0.12).clamp(0.35, 1.5)));
        list.push(DisplayCommand::FillPath {
            path: Affine::translate((-bev_d, -bev_d)) * path,
            color: Rgba8::rgba(255, 255, 255, 130),
        });
        list.push(DisplayCommand::FillPath {
            path: Affine::translate((bev_d, bev_d)) * path,
            color: shade_color(base_color, 0.45),
        });
    }
    if props.contour_w_pt > 0.05 {
        let contour_rgba = props.contour_color.map_or(base_color, |(c, a)| {
            adapt_effect_rgba(c, a, dark_canvas)
        });
        list.push(DisplayCommand::StrokePathBrush(Box::new(BrushStrokePath {
            path: path.clone(),
            style: BrushStrokeStyle {
                brush: PaintBrush::Solid(contour_rgba),
                width_pt: props.contour_w_pt.clamp(0.1, 36.0),
                miter_limit: 4.0,
                cap: StrokeCap::Round,
                join: StrokeJoin::Round,
                dash: StrokeDash::Solid,
                custom_dash: None,
            },
        })));
    }
}

fn paint_foreground_fill(
    input: &RunEffectPaintInput<'_>,
    fx: Option<&TextEffectsSpec>,
    outline_path: Option<&BezPath>,
    list: &mut PageDisplayList,
) -> Option<usize> {
    let has_w14_fill = fx.and_then(|f| f.text_fill.as_ref()).is_some();
    if matches!(
        fx.and_then(|f| f.text_fill.as_ref()),
        Some(TextFillEffect::NoFill)
    ) || (input.run.legacy_effects.is_outline() && !has_w14_fill)
    {
        return None;
    }

    let cmd_idx = list.commands.len();
    match fx.and_then(|f| f.text_fill.as_ref()) {
        Some(TextFillEffect::Solid { color, alpha }) => {
            let c = adapt_effect_rgba(*color, *alpha, input.dark_canvas);
            push_glyph_run(
                input.run.font_key.0,
                input.run.font_size_pt,
                c,
                pack_synthesis_flags(input.run.synthesis),
                input.run.variation_coords(),
                input.glyphs.to_vec(),
                list,
            );
        }
        Some(TextFillEffect::LinearGradient { angle_deg, stops }) => {
            if let Some(path) = outline_path
                && let Some(brush) =
                    build_linear_gradient_brush(path.bounding_box(), *angle_deg, false, stops)
            {
                list.push(DisplayCommand::FillPathBrush(Box::new(BrushFillPath {
                    path: path.clone(),
                    fill_rule: PaintFillRule::NonZero,
                    brush,
                })));
            }
        }
        Some(TextFillEffect::RadialGradient {
            center_x,
            center_y,
            stops,
        }) => {
            if let Some(path) = outline_path
                && let Some(brush) = build_radial_gradient_brush(
                    path.bounding_box(),
                    *center_x,
                    *center_y,
                    stops,
                )
            {
                list.push(DisplayCommand::FillPathBrush(Box::new(BrushFillPath {
                    path: path.clone(),
                    fill_rule: PaintFillRule::NonZero,
                    brush,
                })));
            }
        }
        Some(TextFillEffect::NoFill) | None => {
            push_glyph_run(
                input.run.font_key.0,
                input.run.font_size_pt,
                input.base_color,
                pack_synthesis_flags(input.run.synthesis),
                input.run.variation_coords(),
                input.glyphs.to_vec(),
                list,
            );
        }
    }
    (list.commands.len() > cmd_idx).then_some(cmd_idx)
}

fn paint_foreground_outline(
    input: &RunEffectPaintInput<'_>,
    fx: Option<&TextEffectsSpec>,
    outline_path: Option<&BezPath>,
    list: &mut PageDisplayList,
) -> Option<usize> {
    let bounds = outline_path
        .map(BezPath::bounding_box)
        .unwrap_or_else(|| glyphs_approx_bounds(input.glyphs, input.run.font_size_pt));
    let style = build_active_outline_style(input.run, fx, input.base_color, bounds, input.dark_canvas)?;
    let cmd_idx = list.commands.len();
    push_stroked_run(input.run, input.glyphs, style, list);
    (list.commands.len() > cmd_idx).then_some(cmd_idx)
}

fn build_active_outline_style(
    run: &PositionedRun,
    fx: Option<&TextEffectsSpec>,
    base_color: Rgba8,
    bounds: Rect,
    dark_canvas: bool,
) -> Option<BrushStrokeStyle> {
    if let Some(outline) = fx.and_then(|f| f.text_outline.as_ref()) {
        return text_outline_to_brush_style(outline, bounds, dark_canvas);
    }
    if run.legacy_effects.is_outline() {
        let width_pt = (run.font_size_pt * 0.04).clamp(0.4, 1.5);
        return Some(BrushStrokeStyle {
            brush: PaintBrush::Solid(base_color),
            width_pt,
            miter_limit: 4.0,
            cap: StrokeCap::Round,
            join: StrokeJoin::Round,
            dash: StrokeDash::Solid,
            custom_dash: None,
        });
    }
    None
}

fn text_outline_to_brush_style(
    outline: &TextOutlineEffect,
    bounds: Rect,
    dark_canvas: bool,
) -> Option<BrushStrokeStyle> {
    if outline.width_pt <= 0.0 || !outline.width_pt.is_finite() {
        return None;
    }
    let brush = match &outline.fill {
        TextOutlineFill::None => return None,
        TextOutlineFill::Solid { color, alpha } => {
            PaintBrush::Solid(adapt_effect_rgba(*color, *alpha, dark_canvas))
        }
        TextOutlineFill::LinearGradient { angle_deg, stops } => {
            build_linear_gradient_brush(bounds, *angle_deg, false, stops)?
        }
        TextOutlineFill::RadialGradient {
            center_x,
            center_y,
            stops,
        } => build_radial_gradient_brush(bounds, *center_x, *center_y, stops)?,
    };
    let cap = match outline.cap {
        TextOutlineCap::Butt => StrokeCap::Butt,
        TextOutlineCap::Round => StrokeCap::Round,
        TextOutlineCap::Square => StrokeCap::Square,
    };
    let (join, miter_limit) = match outline.join {
        TextOutlineJoin::Round => (StrokeJoin::Round, 4.0),
        TextOutlineJoin::Bevel => (StrokeJoin::Bevel, 4.0),
        TextOutlineJoin::Miter { limit } => (StrokeJoin::Miter, limit.clamp(1.0, 20.0)),
    };
    let (dash, custom_dash) = map_outline_dash(outline.dash, outline.compound, outline.width_pt);
    Some(BrushStrokeStyle {
        brush,
        width_pt: outline.width_pt,
        miter_limit,
        cap,
        join,
        dash,
        custom_dash,
    })
}

pub(crate) fn map_outline_dash(
    dash: TextOutlineDash,
    compound: TextOutlineCompound,
    width_pt: f32,
) -> (StrokeDash, Option<(Vec<f32>, f32)>) {
    let w = width_pt.max(0.5);
    match dash {
        TextOutlineDash::Solid => {
            let d = if compound == TextOutlineCompound::Double {
                StrokeDash::Double
            } else {
                StrokeDash::Solid
            };
            (d, None)
        }
        TextOutlineDash::Dot | TextOutlineDash::SysDot => (StrokeDash::Dotted, None),
        TextOutlineDash::Dash | TextOutlineDash::SysDash => (StrokeDash::Dashed, None),
        TextOutlineDash::LgDash => (StrokeDash::Solid, Some((vec![6.0 * w, 3.0 * w], 0.0))),
        TextOutlineDash::DashDot | TextOutlineDash::SysDashDot => (StrokeDash::DashDot, None),
        TextOutlineDash::LgDashDot => (
            StrokeDash::Solid,
            Some((vec![6.0 * w, 2.5 * w, 1.5 * w, 2.5 * w], 0.0)),
        ),
        TextOutlineDash::LgDashDotDot | TextOutlineDash::SysDashDotDot => (
            StrokeDash::Solid,
            Some((vec![6.0 * w, 2.0 * w, 1.5 * w, 2.0 * w, 1.5 * w, 2.0 * w], 0.0)),
        ),
    }
}

fn push_stroked_run(
    run: &PositionedRun,
    glyphs: &[PositionedGlyph],
    stroke: BrushStrokeStyle,
    list: &mut PageDisplayList,
) {
    let encoded_vars = run
        .variation_coords()
        .iter()
        .map(|c| (u32::from_be_bytes(c.tag), c.value))
        .collect();
    list.push(DisplayCommand::StrokeGlyphRun(Box::new(StrokedGlyphRun {
        font_key: run.font_key.0,
        size_pt: run.font_size_pt,
        synthesis_flags: pack_synthesis_flags(run.synthesis),
        variations: encoded_vars,
        glyphs: glyphs.to_vec(),
        stroke,
    })));
}

fn offset_glyphs(glyphs: &[PositionedGlyph], dx: f32, dy: f32) -> Vec<PositionedGlyph> {
    glyphs
        .iter()
        .map(|g| PositionedGlyph {
            glyph_id: g.glyph_id,
            x: g.x + dx,
            y: g.y + dy,
        })
        .collect()
}

pub(crate) fn adapt_effect_rgba(color: RgbColor, alpha: f32, dark_canvas: bool) -> Rgba8 {
    let adapted = adapt_color_for_dark_canvas(rgb_to_rgba8(color), dark_canvas);
    let a = (alpha.clamp(0.0, 1.0) * 255.0).round() as u8;
    Rgba8::rgba(adapted.r, adapted.g, adapted.b, a)
}

#[cfg(test)]
mod tests;
