#![forbid(unsafe_code)]

//! DrawingML extended shape painting: rich strokes (`custDash`, `cmpd`, `cap`, `join`,
//! gradient/pattern strokes), multi-subpath `custGeom` shading modes, arrowheads, and
//! shape-level `a:effectLst` / `a:scene3d` / `a:sp3d` reusing `effects.rs` path primitives.

use kurbo::{BezPath, Point, Rect, Shape as _};
use rocx_contracts::ShapeStrokeDash;
use rocx_layout::{
    DiagramShapeBox, DrawingStyleExtras, RgbColor, ShapeEffectsSpec, ShapeFill,
    ShapePathFillMode, TextOutlineCap, TextOutlineCompound, TextOutlineJoin,
};

use crate::effects::{
    adapt_effect_rgba, map_outline_dash, paint_3d_path, paint_reflection_path,
    paint_w14_glow_path, paint_w14_shadow_path, shade_color,
};
use crate::fills::{
    build_linear_gradient_brush, build_ooxml_pattern_brush, build_radial_gradient_brush,
};
use crate::painter::{
    adapt_color_for_dark_canvas, adapt_shading_for_dark_canvas, fill_positive_rect, rgb_to_rgba8,
    shape_stroke_dash_to_ir,
};
use crate::{
    BrushFillPath, BrushStrokePath, BrushStrokeStyle, ClipPathCommand, DisplayCommand,
    LayerBlendMode, MAX_LAYER_BLUR_RADIUS_PT, PageDisplayList, PaintBrush, PaintFillRule, Rgba8,
    StrokeCap, StrokeDash, StrokeJoin, double_border_subpaths,
};

#[derive(Clone, Copy)]
pub(crate) struct ShapePaintArgs<'a> {
    pub rect: Rect,
    pub vpath: Option<&'a BezPath>,
    pub fill_color: Option<RgbColor>,
    pub shape_fill: Option<&'a ShapeFill>,
    pub stroke_color: Option<RgbColor>,
    pub stroke_width_pt: f64,
    pub stroke_dash: ShapeStrokeDash,
    pub extras: &'a DrawingStyleExtras,
    pub dark_canvas: bool,
}

/// Paints extended DrawingML shape effects, multi-subpath `custGeom` fill/stroke,
/// gradient/pattern/compound/`custDash`/cap/join strokes, and arrowheads.
pub(crate) fn paint_shape_with_extras(args: ShapePaintArgs<'_>, list: &mut PageDisplayList) {
    let resolved_path = args.vpath.cloned().unwrap_or_else(|| rect_path(args.rect));
    let base_rgba = resolve_base_effect_rgba(
        args.fill_color,
        args.shape_fill,
        args.stroke_color,
        args.dark_canvas,
    );

    if let Some(fx) = args.extras.effects {
        paint_shape_pre_effects(&resolved_path, args.rect, base_rgba, fx, args.dark_canvas, list);
    }

    let (has_body_blur, clip_blur) = push_shape_body_blur_layer(&resolved_path, args.extras, list);
    paint_shape_fills_only(&resolved_path, &args, list);
    paint_shape_strokes_only(&resolved_path, &args, list);
    paint_shape_inner_shadow_and_pop(&resolved_path, &args, has_body_blur, clip_blur, list);
    for head in &args.extras.arrowheads {
        paint_arrowhead_box(head, args.dark_canvas, list);
    }
}

/// Paints pre-media outer effects and fills so embedded raster/SVG media draws on top.
pub(crate) fn paint_shape_pre_media(args: ShapePaintArgs<'_>, list: &mut PageDisplayList) {
    let resolved_path = args.vpath.cloned().unwrap_or_else(|| rect_path(args.rect));
    let base_rgba = resolve_base_effect_rgba(
        args.fill_color,
        args.shape_fill,
        args.stroke_color,
        args.dark_canvas,
    );
    if let Some(fx) = args.extras.effects {
        paint_shape_pre_effects(&resolved_path, args.rect, base_rgba, fx, args.dark_canvas, list);
    }
    paint_shape_fills_only(&resolved_path, &args, list);
}

/// Paints post-media borders/strokes, inner shadow, and arrowheads over embedded media.
pub(crate) fn paint_shape_post_media(args: ShapePaintArgs<'_>, list: &mut PageDisplayList) {
    let resolved_path = args.vpath.cloned().unwrap_or_else(|| rect_path(args.rect));
    let (has_body_blur, clip_blur) = push_shape_body_blur_layer(&resolved_path, args.extras, list);
    paint_shape_strokes_only(&resolved_path, &args, list);
    paint_shape_inner_shadow_and_pop(&resolved_path, &args, has_body_blur, clip_blur, list);
    for head in &args.extras.arrowheads {
        paint_arrowhead_box(head, args.dark_canvas, list);
    }
}

fn push_shape_body_blur_layer(
    resolved_path: &BezPath,
    extras: &DrawingStyleExtras,
    list: &mut PageDisplayList,
) -> (bool, bool) {
    let blur_r = extras
        .effects
        .map_or(0.0, |fx| fx.soft_edge_pt.max(fx.blur_pt));
    let has_body_blur = blur_r > 0.25;
    let clip_blur = extras.effects.is_some_and(|fx| fx.blur_pt > 0.25 && !fx.blur_grow);
    if has_body_blur {
        if clip_blur {
            list.push(DisplayCommand::PushClipPath(Box::new(ClipPathCommand {
                path: resolved_path.clone(),
                fill_rule: PaintFillRule::NonZero,
            })));
        }
        list.push(DisplayCommand::PushLayer {
            blend_mode: LayerBlendMode::Normal,
            opacity: 1.0,
            blur_radius_pt: blur_r.min(MAX_LAYER_BLUR_RADIUS_PT),
        });
    }
    (has_body_blur, clip_blur)
}

fn paint_shape_fills_only(
    resolved_path: &BezPath,
    args: &ShapePaintArgs<'_>,
    list: &mut PageDisplayList,
) {
    if !args.extras.subpaths.is_empty() {
        for sub in &args.extras.subpaths {
            if sub.fill_mode != ShapePathFillMode::None {
                paint_subpath_fill(
                    &sub.path,
                    sub.fill_mode,
                    args.fill_color,
                    args.shape_fill,
                    args.extras.fill_alpha,
                    args.dark_canvas,
                    list,
                );
            }
        }
    } else {
        paint_subpath_fill(
            resolved_path,
            ShapePathFillMode::Norm,
            args.fill_color,
            args.shape_fill,
            args.extras.fill_alpha,
            args.dark_canvas,
            list,
        );
    }
}

fn paint_shape_strokes_only(
    resolved_path: &BezPath,
    args: &ShapePaintArgs<'_>,
    list: &mut PageDisplayList,
) {
    if !args.extras.subpaths.is_empty() {
        for sub in &args.extras.subpaths {
            if sub.stroke {
                paint_styled_shape_stroke(
                    &sub.path,
                    args.stroke_color,
                    args.stroke_width_pt,
                    args.stroke_dash,
                    args.extras,
                    args.dark_canvas,
                    list,
                );
            }
        }
    } else {
        paint_styled_shape_stroke(
            resolved_path,
            args.stroke_color,
            args.stroke_width_pt,
            args.stroke_dash,
            args.extras,
            args.dark_canvas,
            list,
        );
    }
}

fn paint_shape_inner_shadow_and_pop(
    resolved_path: &BezPath,
    args: &ShapePaintArgs<'_>,
    has_body_blur: bool,
    clip_blur: bool,
    list: &mut PageDisplayList,
) {
    if let Some(fx) = args.extras.effects
        && let Some(inner_sh) = fx.inner_shadow
    {
        list.push(DisplayCommand::PushClipPath(Box::new(ClipPathCommand {
            path: resolved_path.clone(),
            fill_rule: PaintFillRule::NonZero,
        })));
        paint_w14_shadow_path(resolved_path, args.rect, inner_sh, args.dark_canvas, list);
        list.push(DisplayCommand::PopClip);
    }
    if has_body_blur {
        list.push(DisplayCommand::PopLayer);
        if clip_blur {
            list.push(DisplayCommand::PopClip);
        }
    }
}

/// Paints pre-body shape effects (`glow`, `outerShdw`, `reflection`, `scene3d`/`sp3d`).
pub(crate) fn paint_shape_pre_effects(
    path: &BezPath,
    bounds: Rect,
    base_rgba: Rgba8,
    fx: ShapeEffectsSpec,
    dark_canvas: bool,
    list: &mut PageDisplayList,
) {
    if let Some(refl) = fx.reflection {
        paint_reflection_path(path, refl, base_rgba, list);
    }
    if let Some(glow) = fx.glow {
        paint_w14_glow_path(path, glow.radius_pt, glow.color, glow.alpha, dark_canvas, list);
    }
    if let Some(outer_sh) = fx.outer_shadow {
        paint_w14_shadow_path(path, bounds, outer_sh, dark_canvas, list);
    }
    if let Some(props_3d) = fx.props_3d {
        paint_3d_path(path, base_rgba, fx.scene_3d, props_3d, dark_canvas, list);
    }
}

fn paint_subpath_fill(
    path: &BezPath,
    mode: ShapePathFillMode,
    fill_color: Option<RgbColor>,
    shape_fill: Option<&ShapeFill>,
    fill_alpha: f32,
    dark_canvas: bool,
    list: &mut PageDisplayList,
) {
    if let Some(sf) = shape_fill {
        let bounds = path.bounding_box();
        if let Some(brush) = shape_fill_to_brush(sf, bounds, mode) {
            list.push(DisplayCommand::FillPathBrush(Box::new(BrushFillPath {
                path: path.clone(),
                fill_rule: PaintFillRule::NonZero,
                brush,
            })));
        }
        return;
    }
    let Some(rgb) = fill_color else {
        return;
    };
    let alpha = fill_alpha.clamp(0.0, 1.0);
    if alpha <= 0.0 {
        return;
    }
    let mut rgba = adapt_shading_for_dark_canvas(
        Rgba8::rgba(rgb.r, rgb.g, rgb.b, (alpha * 255.0).round() as u8),
        dark_canvas,
    );
    rgba = apply_subpath_fill_shade(rgba, mode);
    list.push(DisplayCommand::FillPath {
        path: path.clone(),
        color: rgba,
    });
}

fn paint_styled_shape_stroke(
    path: &BezPath,
    stroke_color: Option<RgbColor>,
    stroke_width_pt: f64,
    stroke_dash: ShapeStrokeDash,
    extras: &DrawingStyleExtras,
    dark_canvas: bool,
    list: &mut PageDisplayList,
) {
    if stroke_width_pt <= 0.0 || !stroke_width_pt.is_finite() {
        return;
    }
    let bounds = stroke_brush_bounds(path, stroke_width_pt);
    let brush = if let Some(sf) = &extras.stroke_fill {
        let Some(b) = shape_fill_to_brush(sf, bounds, ShapePathFillMode::Norm) else {
            return;
        };
        b
    } else if let Some(rgb) = stroke_color {
        PaintBrush::Solid(adapt_effect_rgba(rgb, extras.stroke_alpha, dark_canvas))
    } else {
        return;
    };

    let cap = match extras.stroke_cap {
        TextOutlineCap::Butt => StrokeCap::Butt,
        TextOutlineCap::Round => StrokeCap::Round,
        TextOutlineCap::Square => StrokeCap::Square,
    };
    let (join, miter_limit) = match extras.stroke_join {
        TextOutlineJoin::Round => (StrokeJoin::Round, 4.0),
        TextOutlineJoin::Bevel => (StrokeJoin::Bevel, 4.0),
        TextOutlineJoin::Miter { limit } => (StrokeJoin::Miter, limit.clamp(1.0, 20.0)),
    };
    let (dash, custom_dash) = if let Some(cd) = &extras.stroke_custom_dash {
        (StrokeDash::Solid, Some(cd.clone()))
    } else if let Some(prst_d) = extras.stroke_prst_dash {
        map_outline_dash(prst_d, extras.stroke_compound, stroke_width_pt as f32)
    } else {
        (shape_stroke_dash_to_ir(stroke_dash), None)
    };

    emit_compound_brush_strokes(
        path,
        BrushStrokeStyle {
            brush,
            width_pt: stroke_width_pt as f32,
            miter_limit,
            cap,
            join,
            dash,
            custom_dash,
        },
        extras.stroke_compound,
        list,
    );
}

fn emit_compound_brush_strokes(
    path: &BezPath,
    mut style: BrushStrokeStyle,
    compound: TextOutlineCompound,
    list: &mut PageDisplayList,
) {
    let w = f64::from(style.width_pt).max(0.5);
    match compound {
        TextOutlineCompound::Single => {
            list.push(DisplayCommand::StrokePathBrush(Box::new(BrushStrokePath {
                path: path.clone(),
                style,
            })));
        }
        TextOutlineCompound::Double => {
            let (sub_w, [outer, inner]) = double_border_subpaths(path, w);
            style.width_pt = sub_w as f32;
            for p in [outer, inner] {
                list.push(DisplayCommand::StrokePathBrush(Box::new(BrushStrokePath {
                    path: p,
                    style: style.clone(),
                })));
            }
        }
        TextOutlineCompound::ThickThin | TextOutlineCompound::ThinThick => {
            let (_, [outer, inner]) = double_border_subpaths(path, w);
            let w_thick = (w * 0.52).max(0.5) as f32;
            let w_thin = (w * 0.24).max(0.3) as f32;
            let (w0, w1) = if compound == TextOutlineCompound::ThickThin {
                (w_thick, w_thin)
            } else {
                (w_thin, w_thick)
            };
            style.width_pt = w0;
            list.push(DisplayCommand::StrokePathBrush(Box::new(BrushStrokePath {
                path: outer,
                style: style.clone(),
            })));
            style.width_pt = w1;
            list.push(DisplayCommand::StrokePathBrush(Box::new(BrushStrokePath {
                path: inner,
                style,
            })));
        }
        TextOutlineCompound::Triple => {
            let (_, [outer, inner]) = double_border_subpaths(path, w);
            let sub_w = (w * 0.22).max(0.3) as f32;
            style.width_pt = sub_w;
            for p in [outer, path.clone(), inner] {
                list.push(DisplayCommand::StrokePathBrush(Box::new(BrushStrokePath {
                    path: p,
                    style: style.clone(),
                })));
            }
        }
    }
}

fn shape_fill_to_brush(
    fill: &ShapeFill,
    bounds: Rect,
    mode: ShapePathFillMode,
) -> Option<PaintBrush> {
    match fill {
        ShapeFill::LinearGradient { angle_deg, stops } => {
            let adjusted = shade_stops(stops, mode);
            build_linear_gradient_brush(bounds, *angle_deg, false, &adjusted)
        }
        ShapeFill::RadialGradient {
            center_x,
            center_y,
            stops,
        } => {
            let adjusted = shade_stops(stops, mode);
            build_radial_gradient_brush(bounds, *center_x, *center_y, &adjusted)
        }
        ShapeFill::Pattern {
            preset,
            fg_color,
            fg_alpha,
            bg_color,
            bg_alpha,
        } => {
            let fg = apply_subpath_fill_shade(
                Rgba8::rgba(
                    fg_color.r,
                    fg_color.g,
                    fg_color.b,
                    (fg_alpha.clamp(0.0, 1.0) * 255.0).round() as u8,
                ),
                mode,
            );
            let bg = apply_subpath_fill_shade(
                Rgba8::rgba(
                    bg_color.r,
                    bg_color.g,
                    bg_color.b,
                    (bg_alpha.clamp(0.0, 1.0) * 255.0).round() as u8,
                ),
                mode,
            );
            Some(build_ooxml_pattern_brush(
                preset,
                fg,
                bg,
                Point::new(bounds.x0, bounds.y0),
            ))
        }
        ShapeFill::Blip { .. } | ShapeFill::VmlPatternImage { .. } => None,
    }
}

fn shade_stops(
    stops: &[rocx_layout::GradientStop],
    mode: ShapePathFillMode,
) -> Vec<rocx_layout::GradientStop> {
    stops
        .iter()
        .map(|s| {
            let shaded = apply_subpath_fill_shade(
                Rgba8::rgba(s.color.r, s.color.g, s.color.b, 255),
                mode,
            );
            rocx_layout::GradientStop {
                pos: s.pos,
                color: RgbColor::new(shaded.r, shaded.g, shaded.b),
                alpha: s.alpha,
            }
        })
        .collect()
}

fn apply_subpath_fill_shade(c: Rgba8, mode: ShapePathFillMode) -> Rgba8 {
    let mix_white = |t: f32| {
        Rgba8::rgba(
            c.r.saturating_add(((255 - c.r) as f32 * t).round() as u8),
            c.g.saturating_add(((255 - c.g) as f32 * t).round() as u8),
            c.b.saturating_add(((255 - c.b) as f32 * t).round() as u8),
            c.a,
        )
    };
    match mode {
        ShapePathFillMode::Norm | ShapePathFillMode::None => c,
        ShapePathFillMode::Lighten => mix_white(0.4),
        ShapePathFillMode::LightenLess => mix_white(0.2),
        ShapePathFillMode::Darken => shade_color(c, 0.6),
        ShapePathFillMode::DarkenLess => shade_color(c, 0.8),
    }
}

fn paint_arrowhead_box(head: &DiagramShapeBox, dark_canvas: bool, list: &mut PageDisplayList) {
    if let Some(vp) = &head.vector_path {
        if let Some(fc) = head.fill_color {
            list.push(DisplayCommand::FillPath {
                path: vp.clone(),
                color: adapt_color_for_dark_canvas(rgb_to_rgba8(fc), dark_canvas),
            });
        }
        if let Some(sc) = head.stroke_color
            && head.stroke_width_pt > 0.0
        {
            list.push(DisplayCommand::StrokePath {
                path: vp.clone(),
                color: adapt_color_for_dark_canvas(rgb_to_rgba8(sc), dark_canvas),
                width_pt: head.stroke_width_pt,
            });
        }
    } else if let Some(fc) = head.fill_color {
        fill_positive_rect(
            head.rect,
            adapt_color_for_dark_canvas(rgb_to_rgba8(fc), dark_canvas),
            list,
        );
    }
}

fn resolve_base_effect_rgba(
    fill_color: Option<RgbColor>,
    shape_fill: Option<&ShapeFill>,
    stroke_color: Option<RgbColor>,
    dark_canvas: bool,
) -> Rgba8 {
    let rgb = fill_color
        .or_else(|| match shape_fill? {
            ShapeFill::LinearGradient { stops, .. } | ShapeFill::RadialGradient { stops, .. } => {
                stops.first().map(|s| s.color)
            }
            ShapeFill::Pattern { fg_color, .. }
            | ShapeFill::VmlPatternImage { fg_color, .. } => Some(*fg_color),
            ShapeFill::Blip { .. } => None,
        })
        .or(stroke_color)
        .unwrap_or_else(|| RgbColor::new(0x44, 0x72, 0xC4));
    adapt_shading_for_dark_canvas(rgb_to_rgba8(rgb), dark_canvas)
}

fn stroke_brush_bounds(path: &BezPath, stroke_width_pt: f64) -> Rect {
    let b = path.bounding_box();
    let pad = stroke_width_pt.max(1.0);
    let (x0, x1) = if b.width() < 1.0 {
        (b.x0 - pad, b.x1 + pad)
    } else {
        (b.x0, b.x1)
    };
    let (y0, y1) = if b.height() < 1.0 {
        (b.y0 - pad, b.y1 + pad)
    } else {
        (b.y0, b.y1)
    };
    Rect::new(x0, y0, x1, y1)
}

fn rect_path(r: Rect) -> BezPath {
    r.to_path(0.1)
}

#[cfg(test)]
mod tests {
    use kurbo::{Rect, Shape as _};
    use rocx_contracts::ShapeStrokeDash;
    use rocx_layout::{
        DrawingStyleExtras, GradientStop, RgbColor, ShapeEffectsSpec, ShapeFill,
        ShapePathFillMode, ShapeSubpath, TextGlowEffect, TextOutlineCap, TextOutlineCompound,
        TextOutlineDash, TextOutlineJoin, TextProps3dEffect, TextReflectionEffect,
        TextScene3dEffect, TextShadowEffect,
    };

    use super::{ShapePaintArgs, paint_shape_with_extras};
    use crate::{DisplayCommand, PageDisplayList};

    #[test]
    fn shape_paint_renders_effects_subpaths_compound_and_gradient_strokes() {
        let rect = Rect::new(20.0, 20.0, 140.0, 100.0);
        let p0 = rect.to_path(0.1);
        let p1 = Rect::new(30.0, 30.0, 80.0, 70.0).to_path(0.1);
        let extras = DrawingStyleExtras {
            fill_alpha: 0.8,
            stroke_alpha: 0.9,
            stroke_fill: Some(ShapeFill::LinearGradient {
                angle_deg: 45.0,
                stops: vec![
                    GradientStop {
                        pos: 0.0,
                        color: RgbColor::new(0xFF, 0x00, 0x00),
                        alpha: 1.0,
                    },
                    GradientStop {
                        pos: 1.0,
                        color: RgbColor::new(0x00, 0x00, 0xFF),
                        alpha: 1.0,
                    },
                ]
                .into(),
            }),
            stroke_cap: TextOutlineCap::Round,
            stroke_join: TextOutlineJoin::Bevel,
            stroke_compound: TextOutlineCompound::ThickThin,
            stroke_prst_dash: Some(TextOutlineDash::LgDash),
            stroke_custom_dash: Some((vec![6.0, 2.0], 0.0)),
            subpaths: vec![
                ShapeSubpath {
                    path: p0.clone(),
                    fill_mode: ShapePathFillMode::Lighten,
                    stroke: true,
                },
                ShapeSubpath {
                    path: p1,
                    fill_mode: ShapePathFillMode::Darken,
                    stroke: false,
                },
            ],
            arrowheads: Vec::new(),
            effects: Some(ShapeEffectsSpec {
                outer_shadow: Some(TextShadowEffect {
                    blur_radius_pt: 3.0,
                    dist_pt: 4.0,
                    dir_deg: 45.0,
                    sx: 1.0,
                    sy: 1.0,
                    kx_deg: 0.0,
                    ky_deg: 0.0,
                    align: rocx_layout::EffectRectAlign::Bottom,
                    color: RgbColor::new(0, 0, 0),
                    alpha: 0.5,
                }),
                inner_shadow: Some(TextShadowEffect {
                    blur_radius_pt: 2.0,
                    dist_pt: 2.0,
                    dir_deg: 45.0,
                    sx: 1.0,
                    sy: 1.0,
                    kx_deg: 0.0,
                    ky_deg: 0.0,
                    align: rocx_layout::EffectRectAlign::Center,
                    color: RgbColor::new(0, 0, 0),
                    alpha: 0.4,
                }),
                glow: Some(TextGlowEffect {
                    radius_pt: 4.0,
                    color: RgbColor::new(0xFF, 0xC0, 0x00),
                    alpha: 0.7,
                }),
                reflection: Some(TextReflectionEffect {
                    blur_radius_pt: 1.0,
                    start_alpha: 0.5,
                    start_pos: 0.0,
                    end_alpha: 0.0,
                    end_pos: 1.0,
                    dist_pt: 2.0,
                    dir_deg: 90.0,
                    fade_dir_deg: 90.0,
                    sx: 1.0,
                    sy: -1.0,
                    kx_deg: 0.0,
                    ky_deg: 0.0,
                    align: rocx_layout::EffectRectAlign::BottomLeft,
                }),
                soft_edge_pt: 2.0,
                blur_pt: 0.0,
                blur_grow: true,
                scene_3d: Some(TextScene3dEffect {
                    camera_preset: rocx_layout::CameraPreset3d::IsometricTopUp,
                    lat_deg: 10.0,
                    lon_deg: 15.0,
                    rev_deg: 0.0,
                    light_rig: rocx_layout::LightRig3d::ThreePt,
                    light_dir: rocx_layout::EffectRectAlign::TopLeft,
                }),
                props_3d: Some(TextProps3dEffect {
                    extrusion_h_pt: 6.0,
                    contour_w_pt: 1.0,
                    z_pt: 0.0,
                    material: rocx_layout::MaterialPreset3d::WarmMatte,
                    bevel_top: None,
                    bevel_bottom: None,
                    extrusion_color: None,
                    contour_color: None,
                }),
            }),
            composite_textbox_blocks: Vec::new().into(),
            composite_textbox_rect: None,
            composite_textbox_transform: None,
            ink_strokes: Vec::new().into(),
        };
        let mut list = PageDisplayList::new(0, 400.0, 400.0).unwrap();
        paint_shape_with_extras(
            ShapePaintArgs {
                rect,
                vpath: Some(&p0),
                fill_color: Some(RgbColor::new(0x44, 0x72, 0xC4)),
                shape_fill: None,
                stroke_color: None,
                stroke_width_pt: 4.0,
                stroke_dash: ShapeStrokeDash::Solid,
                extras: &extras,
                dark_canvas: false,
            },
            &mut list,
        );
        assert!(list.commands.iter().any(|c| matches!(c, DisplayCommand::PushLayer { .. })));
        assert!(list.commands.iter().any(|c| matches!(c, DisplayCommand::PushClipPath(_))));
        assert!(list.commands.iter().any(|c| matches!(c, DisplayCommand::StrokePathBrush(_))));
        assert!(list.commands.iter().any(|c| matches!(c, DisplayCommand::FillPathBrush(_))));
        assert!(list.commands.iter().any(|c| matches!(c, DisplayCommand::FillPath { .. })));
    }
}
