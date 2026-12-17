use super::{
    BorderBox, BorderEdgeKind, BrushStrokePath, BrushStrokeStyle, DisplayCommand, DrawingBox,
    FontRegistry, MAX_BLOCK_DEPTH, MAX_INK_POINTS, MAX_INK_STROKES, PageDisplayList, PaintBrush,
    PaintCtx, PaintError, PdfBlockRole, PositionedGlyph, PositionedRun, PositionedRunKind,
    RgbColor, Rgba8, SemanticCollector, ShapeFill, ShapeStrokeDash, StrokeCap, StrokeDash,
    StrokeJoin, VerticalRunOrientation, WordArtWarpContext, adapt_color_for_dark_canvas,
    adapt_shading_for_dark_canvas, drawing_placement_transform, linear_segment_endpoints,
    offset_segment_path, pack_synthesis_flags, paint_attachment_card, paint_blocks,
    paint_diagram_shapes_for_drawing, paint_embedded_drawing_media, paint_shape_fill,
    paint_shape_fill_with_extras, paint_warped_run, push_glyph_run, record_pattern_fallback_diag,
    relative_luma, rgb_to_rgba8, rotated_local_xy,
};

pub(super) fn tint_border_color(c: Rgba8, lighten: bool) -> Rgba8 {
    if lighten {
        Rgba8::rgba(
            c.r.saturating_add(((255 - c.r) as f32 * 0.55) as u8),
            c.g.saturating_add(((255 - c.g) as f32 * 0.55) as u8),
            c.b.saturating_add(((255 - c.b) as f32 * 0.55) as u8),
            c.a,
        )
    } else {
        Rgba8::rgba(
            (c.r as f32 * 0.55) as u8,
            (c.g as f32 * 0.55) as u8,
            (c.b as f32 * 0.55) as u8,
            c.a,
        )
    }
}

pub(super) fn build_wave_segment_path(
    p0: kurbo::Point,
    p1: kurbo::Point,
    nx: f64,
    ny: f64,
    amp: f64,
    half_period: f64,
    offset: f64,
) -> kurbo::BezPath {
    let dx = p1.x - p0.x;
    let dy = p1.y - p0.y;
    let len = dx.hypot(dy);
    let mut bp = kurbo::BezPath::new();
    if len <= 1e-3 || half_period <= 1e-3 {
        bp.move_to((p0.x + nx * offset, p0.y + ny * offset));
        bp.line_to((p1.x + nx * offset, p1.y + ny * offset));
        return bp;
    }
    let ux = dx / len;
    let uy = dy / len;
    let steps = ((len / half_period).ceil() as usize).clamp(2, 512);
    let step = len / steps as f64;
    bp.move_to((p0.x + nx * offset, p0.y + ny * offset));
    for i in 1..=steps {
        let t = i as f64 * step;
        let peak = if i == steps {
            0.0
        } else if i % 2 == 1 {
            amp
        } else {
            -amp
        };
        let off = offset + peak;
        bp.line_to((p0.x + ux * t + nx * off, p0.y + uy * t + ny * off));
    }
    bp
}

pub(super) fn emit_styled_border_geometry(
    val: &str,
    path: &kurbo::BezPath,
    color: Rgba8,
    w: f64,
    list: &mut PageDisplayList,
) {
    let style_lc = val.to_ascii_lowercase();
    if let Some((p0, p1)) = linear_segment_endpoints(path) {
        let dx = p1.x - p0.x;
        let dy = p1.y - p0.y;
        let len = dx.hypot(dy);
        let (nx, ny) = if len > 1e-6 {
            if dy.abs() < 1e-6 {
                (0.0, 1.0)
            } else if dx.abs() < 1e-6 {
                (1.0, 0.0)
            } else {
                (-dy / len, dx / len)
            }
        } else {
            (0.0, 1.0)
        };
        match style_lc.as_str() {
            "triple" => {
                let sw = (w * 0.45).max(0.45);
                let step = (w * 0.9).max(sw * 1.6);
                for off in [-step, 0.0, step] {
                    let seg = offset_segment_path(p0, p1, nx, ny, off);
                    emit_border_stroke(seg, color, sw, StrokeDash::Solid, list);
                }
                return;
            }
            "thinthicksmallgap" | "thinthickmediumgap" | "thinthicklargegap" => {
                let w_thin = (w * 0.35).max(0.45);
                let w_thick = w.max(0.9);
                let gap_mult = if style_lc.contains("large") {
                    2.4
                } else if style_lc.contains("medium") {
                    1.5
                } else {
                    0.8
                };
                let sep = 0.5 * (w_thin + w_thick) + gap_mult * w_thin;
                emit_border_stroke(
                    offset_segment_path(p0, p1, nx, ny, -0.5 * sep),
                    color,
                    w_thin,
                    StrokeDash::Solid,
                    list,
                );
                emit_border_stroke(
                    offset_segment_path(p0, p1, nx, ny, 0.5 * sep),
                    color,
                    w_thick,
                    StrokeDash::Solid,
                    list,
                );
                return;
            }
            "thickthinsmallgap" | "thickthinmediumgap" | "thickthinlargegap" => {
                let w_thin = (w * 0.35).max(0.45);
                let w_thick = w.max(0.9);
                let gap_mult = if style_lc.contains("large") {
                    2.4
                } else if style_lc.contains("medium") {
                    1.5
                } else {
                    0.8
                };
                let sep = 0.5 * (w_thin + w_thick) + gap_mult * w_thin;
                emit_border_stroke(
                    offset_segment_path(p0, p1, nx, ny, -0.5 * sep),
                    color,
                    w_thick,
                    StrokeDash::Solid,
                    list,
                );
                emit_border_stroke(
                    offset_segment_path(p0, p1, nx, ny, 0.5 * sep),
                    color,
                    w_thin,
                    StrokeDash::Solid,
                    list,
                );
                return;
            }
            "thinthickthinsmallgap" | "thinthickthinmediumgap" | "thinthickthinlargegap" => {
                let w_thin = (w * 0.3).max(0.4);
                let w_thick = (w * 0.85).max(0.8);
                let gap_mult = if style_lc.contains("large") {
                    1.8
                } else if style_lc.contains("medium") {
                    1.2
                } else {
                    0.7
                };
                let sep = 0.5 * (w_thin + w_thick) + gap_mult * w_thin;
                emit_border_stroke(
                    offset_segment_path(p0, p1, nx, ny, -sep),
                    color,
                    w_thin,
                    StrokeDash::Solid,
                    list,
                );
                emit_border_stroke(
                    offset_segment_path(p0, p1, nx, ny, 0.0),
                    color,
                    w_thick,
                    StrokeDash::Solid,
                    list,
                );
                emit_border_stroke(
                    offset_segment_path(p0, p1, nx, ny, sep),
                    color,
                    w_thin,
                    StrokeDash::Solid,
                    list,
                );
                return;
            }
            "inset" | "outset" => {
                let sw = (w * 0.55).max(0.5);
                let (c0, c1) = if style_lc == "inset" {
                    (
                        tint_border_color(color, false),
                        tint_border_color(color, true),
                    )
                } else {
                    (
                        tint_border_color(color, true),
                        tint_border_color(color, false),
                    )
                };
                emit_border_stroke(
                    offset_segment_path(p0, p1, nx, ny, -0.5 * sw),
                    c0,
                    sw,
                    StrokeDash::Solid,
                    list,
                );
                emit_border_stroke(
                    offset_segment_path(p0, p1, nx, ny, 0.5 * sw),
                    c1,
                    sw,
                    StrokeDash::Solid,
                    list,
                );
                return;
            }
            "wave" => {
                let amp = (w * 0.6).clamp(0.75, 2.2);
                let half_p = (w * 1.5).clamp(1.8, 4.5);
                let sw = (w * 0.55).max(0.5);
                let wp = build_wave_segment_path(p0, p1, nx, ny, amp, half_p, 0.0);
                emit_border_stroke(wp, color, sw, StrokeDash::Solid, list);
                return;
            }
            "doublewave" => {
                let amp = (w * 0.45).clamp(0.6, 1.8);
                let half_p = (w * 1.4).clamp(1.6, 4.0);
                let sw = (w * 0.45).max(0.45);
                for off in [-amp * 1.1, amp * 1.1] {
                    let wp = build_wave_segment_path(p0, p1, nx, ny, amp, half_p, off);
                    emit_border_stroke(wp, color, sw, StrokeDash::Solid, list);
                }
                return;
            }
            _ => {}
        }
    }
    let dash = border_style_to_dash(val);
    emit_border_stroke(path.clone(), color, w, dash, list);
}

pub(super) fn emit_border_stroke(
    path: kurbo::BezPath,
    color: Rgba8,
    width_pt: f64,
    dash: StrokeDash,
    list: &mut PageDisplayList,
) {
    if dash == StrokeDash::Solid {
        list.push(DisplayCommand::StrokePath {
            path,
            color,
            width_pt,
        });
    } else {
        list.push(DisplayCommand::StrokePathStyled {
            path,
            color,
            width_pt: width_pt as f32,
            dash,
        });
    }
}

pub(super) fn border_rect_to_path(border: &BorderBox) -> kurbo::BezPath {
    let r = border.rect;
    let mut path = kurbo::BezPath::new();
    match border.edge {
        BorderEdgeKind::InlineRun => {
            path.move_to((r.x0, r.y0));
            path.line_to((r.x1, r.y0));
            path.line_to((r.x1, r.y1));
            path.line_to((r.x0, r.y1));
            path.close_path();
        }
        BorderEdgeKind::Top
        | BorderEdgeKind::Bottom
        | BorderEdgeKind::Between
        | BorderEdgeKind::NoteSeparator => {
            let mid_y = (r.y0 + r.y1) * 0.5;
            path.move_to((r.x0, mid_y));
            path.line_to((r.x1, mid_y));
        }
        BorderEdgeKind::Left
        | BorderEdgeKind::Right
        | BorderEdgeKind::Bar
        | BorderEdgeKind::ColumnSeparator => {
            let mid_x = (r.x0 + r.x1) * 0.5;
            path.move_to((mid_x, r.y0));
            path.line_to((mid_x, r.y1));
        }
        BorderEdgeKind::TableCellTl2Br => {
            path.move_to((r.x0, r.y0));
            path.line_to((r.x1, r.y1));
        }
        BorderEdgeKind::TableCellTr2Bl => {
            path.move_to((r.x1, r.y0));
            path.line_to((r.x0, r.y1));
        }
        BorderEdgeKind::PageBorder | BorderEdgeKind::TableCell => {
            let is_horizontal = if (r.width() - r.height()).abs() > 1e-6 && border.width_pt > 0.0 {
                let h_err = (r.height() - border.width_pt).abs();
                let v_err = (r.width() - border.width_pt).abs();
                if (h_err - v_err).abs() > 1e-6 {
                    h_err < v_err
                } else {
                    r.width() >= r.height()
                }
            } else {
                r.width() >= r.height()
            };
            if is_horizontal {
                let mid_y = (r.y0 + r.y1) * 0.5;
                path.move_to((r.x0, mid_y));
                path.line_to((r.x1, mid_y));
            } else {
                let mid_x = (r.x0 + r.x1) * 0.5;
                path.move_to((mid_x, r.y0));
                path.line_to((mid_x, r.y1));
            }
        }
    }
    path
}

pub(super) fn border_style_to_dash(style: &str) -> StrokeDash {
    match style.to_ascii_lowercase().as_str() {
        "dotted" => StrokeDash::Dotted,
        "dashed" | "dashsmallgap" => StrokeDash::Dashed,
        "dotdash" | "dashdotstroked" | "dotdotdash" => StrokeDash::DashDot,
        "double" | "triple" | "thinthicksmallgap" | "thickthinsmallgap" => StrokeDash::Double,
        _ => StrokeDash::Solid,
    }
}

pub(super) fn paint_drawing_box(
    ctx: &mut PaintCtx<'_>,
    drawing: &DrawingBox,
    depth: usize,
    list: &mut PageDisplayList,
) -> Result<(), PaintError> {
    if depth >= MAX_BLOCK_DEPTH {
        return Ok(());
    }
    let fig_start = list.commands.len();
    let (drawing_role, alt_text) = ctx
        .semantics
        .as_ref()
        .map_or((PdfBlockRole::Figure, None), |sem| {
            sem.drawing_semantics(&drawing.part_id, drawing.node_id)
        });
    if let Some(sem) = ctx.semantics.as_mut() {
        sem.begin_scope(drawing_role, fig_start, alt_text);
    }
    let blip_handled_by_fill =
        matches!(drawing.shape_fill.as_deref(), Some(ShapeFill::Blip { .. }));
    let media_rel = (!blip_handled_by_fill)
        .then_some(drawing.embed_rel_id.as_deref())
        .flatten();

    // `DrawingBox::vector_path` already includes `rotation_deg`, `flip_h`, and `flip_v`
    // applied by `rocx-layout`; do not double-transform or emit empty transform wrappers.
    let dark_canvas = ctx.options.dark_canvas;
    if let Some(extras) = drawing.style_extras.as_deref() {
        if let Some(fill) = drawing.shape_fill.as_deref()
            && matches!(
                fill,
                ShapeFill::Blip { .. } | ShapeFill::VmlPatternImage { .. }
            )
        {
            paint_shape_fill_with_extras(
                ctx,
                drawing.rect,
                drawing.vector_path.as_ref(),
                extras,
                fill,
                list,
            )?;
        }
        record_pattern_fallback_diag(
            ctx,
            drawing.shape_fill.as_deref(),
            extras.stroke_fill.as_ref(),
        );
        let args = crate::shape_paint::ShapePaintArgs {
            rect: drawing.rect,
            vpath: drawing.vector_path.as_ref(),
            fill_color: drawing.fill_color,
            shape_fill: drawing.shape_fill.as_deref(),
            stroke_color: drawing.stroke_color,
            stroke_width_pt: drawing.stroke_width_pt,
            stroke_dash: drawing.stroke_dash,
            extras,
            dark_canvas,
        };
        if let Some(rel_id) = media_rel {
            crate::shape_paint::paint_shape_pre_media(args, list);
            paint_embedded_drawing_media(ctx, drawing, rel_id, list)?;
            crate::shape_paint::paint_shape_post_media(args, list);
        } else {
            crate::shape_paint::paint_shape_with_extras(args, list);
        }
    } else {
        if let Some(fill) = drawing.shape_fill.as_deref() {
            paint_shape_fill(ctx, drawing.rect, drawing.vector_path.as_ref(), fill, list)?;
        }
        if let Some(vpath) = &drawing.vector_path
            && drawing.shape_fill.is_none()
            && let Some(fill) = drawing.fill_color
        {
            list.push(DisplayCommand::FillPath {
                path: vpath.clone(),
                color: adapt_shading_for_dark_canvas(rgb_to_rgba8(fill), dark_canvas),
            });
        }
        if let Some(rel_id) = media_rel {
            paint_embedded_drawing_media(ctx, drawing, rel_id, list)?;
        }
        if let Some(vpath) = &drawing.vector_path
            && let Some(stroke) = drawing.stroke_color
            && drawing.stroke_width_pt > 0.0
            && drawing.stroke_width_pt.is_finite()
        {
            let color = adapt_color_for_dark_canvas(rgb_to_rgba8(stroke), dark_canvas);
            let cmd = match drawing.stroke_dash {
                ShapeStrokeDash::Solid => DisplayCommand::StrokePath {
                    path: vpath.clone(),
                    color,
                    width_pt: drawing.stroke_width_pt,
                },
                ShapeStrokeDash::Dash => DisplayCommand::StrokePathStyled {
                    path: vpath.clone(),
                    color,
                    width_pt: drawing.stroke_width_pt as f32,
                    dash: StrokeDash::Dashed,
                },
                ShapeStrokeDash::Dot => DisplayCommand::StrokePathStyled {
                    path: vpath.clone(),
                    color,
                    width_pt: drawing.stroke_width_pt as f32,
                    dash: StrokeDash::Dotted,
                },
                ShapeStrokeDash::DashDot => DisplayCommand::StrokePathStyled {
                    path: vpath.clone(),
                    color,
                    width_pt: drawing.stroke_width_pt as f32,
                    dash: StrokeDash::DashDot,
                },
            };
            list.push(cmd);
        }
    }

    if !drawing.diagram_shapes.is_empty() {
        paint_diagram_shapes_for_drawing(ctx, drawing, list)?;
    }

    if let Some(extras) = drawing.style_extras.as_deref()
        && !extras.ink_strokes.is_empty()
    {
        paint_ink_strokes_for_drawing(drawing, &extras.ink_strokes, dark_canvas, list);
    }

    if let Some(card) = &drawing.attachment_card {
        paint_attachment_card(card, true, dark_canvas, list);
    }

    if !drawing.textbox_blocks.is_empty() {
        let rotated = drawing.rotation_deg.abs() > 1e-6 && drawing.rotation_deg.is_finite();
        if rotated {
            let c = drawing.rect.center();
            let xf = kurbo::Affine::translate((c.x, c.y))
                * kurbo::Affine::rotate(drawing.rotation_deg.to_radians())
                * kurbo::Affine::translate((-c.x, -c.y));
            list.push(DisplayCommand::PushTransform(xf));
        }
        let prev_warp = ctx.active_text_warp.take();
        if let Some(warp) = drawing.text_warp.as_deref() {
            ctx.active_text_warp =
                WordArtWarpContext::from_blocks(warp, drawing.rect, &drawing.textbox_blocks);
        }
        let res = paint_blocks(ctx, &drawing.textbox_blocks, depth + 1, list);
        ctx.active_text_warp = prev_warp;
        if rotated {
            list.push(DisplayCommand::PopTransform);
        }
        res?;
    }
    if let Some(sem) = ctx.semantics.as_mut() {
        sem.end_scope(drawing_role, list.commands.len());
    }
    Ok(())
}

pub(super) fn build_smoothed_ink_path(points: &[(f64, f64)]) -> kurbo::BezPath {
    let mut path = kurbo::BezPath::new();
    let Some(&first) = points.first() else {
        return path;
    };
    path.move_to(first);
    if points.len() == 1 {
        path.line_to((first.0 + 0.01, first.1));
        return path;
    }
    if points.len() == 2 {
        path.line_to(points[1]);
        return path;
    }
    for i in 1..points.len() - 1 {
        let p = points[i];
        let next = points[i + 1];
        let mid = ((p.0 + next.0) * 0.5, (p.1 + next.1) * 0.5);
        path.quad_to(p, mid);
    }
    if let Some(&last) = points.last() {
        path.line_to(last);
    }
    path
}

pub(super) fn paint_ink_strokes_for_drawing(
    drawing: &DrawingBox,
    ink_strokes: &[rocx_layout::InkStroke],
    dark_canvas: bool,
    list: &mut PageDisplayList,
) {
    let mut total_pts = 0usize;
    let xf = drawing_placement_transform(
        drawing.rect,
        drawing.rotation_deg,
        drawing.flip_h,
        drawing.flip_v,
    ) * kurbo::Affine::translate((drawing.rect.x0, drawing.rect.y0));
    let layer_alpha = drawing.opacity.clamp(0.0, 1.0);
    if layer_alpha <= 0.0 {
        return;
    }
    for stroke in ink_strokes.iter().take(MAX_INK_STROKES) {
        if total_pts >= MAX_INK_POINTS || stroke.points_pt.is_empty() {
            break;
        }
        let rem = MAX_INK_POINTS.saturating_sub(total_pts);
        let take = stroke.points_pt.len().min(rem);
        total_pts = total_pts.saturating_add(take);

        let mut path = build_smoothed_ink_path(&stroke.points_pt[..take]);
        path.apply_affine(xf);

        let eff_alpha = (stroke.alpha.clamp(0.0, 1.0) * layer_alpha * 255.0).round() as u8;
        if eff_alpha == 0 {
            continue;
        }
        let base = adapt_color_for_dark_canvas(
            Rgba8::rgba(stroke.color.r, stroke.color.g, stroke.color.b, eff_alpha),
            dark_canvas,
        );
        let width_pt = if stroke.width_pt.is_finite() && stroke.width_pt > 0.0 {
            stroke.width_pt.clamp(0.25, 72.0) as f32
        } else {
            1.5
        };
        list.push(DisplayCommand::StrokePathBrush(Box::new(BrushStrokePath {
            path,
            style: BrushStrokeStyle {
                brush: PaintBrush::Solid(base),
                width_pt,
                miter_limit: 4.0,
                cap: StrokeCap::Round,
                join: StrokeJoin::Round,
                dash: StrokeDash::Solid,
                custom_dash: None,
            },
        })));
    }
}

pub(super) fn smartart_run_color_for_fill(
    run_color: RgbColor,
    effective_fill: Option<Rgba8>,
    dark_canvas: bool,
) -> Rgba8 {
    let base = rgb_to_rgba8(run_color);
    let Some(bg) = effective_fill else {
        return adapt_color_for_dark_canvas(base, dark_canvas);
    };
    if !dark_canvas {
        return base;
    }
    let bg_lum = relative_luma(bg);
    if (bg_lum - relative_luma(base)).abs() >= 0.42 {
        return base;
    }
    let dark_ink = Rgba8::rgba(0x11, 0x18, 0x27, base.a);
    let light_ink = Rgba8::rgba(0xFF, 0xFF, 0xFF, base.a);
    if (bg_lum - relative_luma(dark_ink)).abs() >= (bg_lum - relative_luma(light_ink)).abs() {
        dark_ink
    } else {
        light_ink
    }
}

pub(super) fn paint_diagram_run(
    run: &PositionedRun,
    effective_fill: Option<Rgba8>,
    dark_canvas: bool,
    warp: Option<(&FontRegistry, &mut WordArtWarpContext)>,
    semantics: Option<&mut SemanticCollector<'_>>,
    list: &mut PageDisplayList,
) {
    if run.kind == PositionedRunKind::Hidden || run.glyphs.is_empty() {
        return;
    }
    let color = smartart_run_color_for_fill(run.color, effective_fill, dark_canvas);
    let flags = pack_synthesis_flags(run.synthesis);
    let is_rotated = matches!(
        run.vertical_orientation,
        VerticalRunOrientation::RotatedCcw90 | VerticalRunOrientation::RotatedCw90
    ) && run.x_pt.is_finite()
        && run.baseline_y_pt.is_finite();
    let is_cw = run.vertical_orientation == VerticalRunOrientation::RotatedCw90;
    let glyphs: Vec<PositionedGlyph> = run
        .glyphs
        .iter()
        .map(|g| {
            if is_rotated && warp.is_none() {
                let (lx, ly) = rotated_local_xy(run.x_pt, run.baseline_y_pt, is_cw, g.x_pt, g.y_pt);
                PositionedGlyph {
                    glyph_id: g.glyph_id,
                    x: lx as f32,
                    y: ly as f32,
                }
            } else {
                PositionedGlyph {
                    glyph_id: g.glyph_id,
                    x: g.x_pt,
                    y: g.y_pt,
                }
            }
        })
        .collect();
    if let Some((freg, wctx)) = warp {
        if let Some(cmd_idx) = paint_warped_run(wctx, freg, run, &glyphs, color, dark_canvas, list)
            && let Some(sem) = semantics
        {
            sem.record_glyph_run(run, cmd_idx);
        }
        return;
    }
    if is_rotated {
        let angle = if is_cw {
            std::f64::consts::FRAC_PI_2
        } else {
            -std::f64::consts::FRAC_PI_2
        };
        let run_xf =
            kurbo::Affine::translate((run.x_pt, run.baseline_y_pt)) * kurbo::Affine::rotate(angle);
        list.push(DisplayCommand::PushTransform(run_xf));
    }
    let glyph_cmd_idx = list.commands.len();
    push_glyph_run(
        run.font_key.0,
        run.font_size_pt,
        color,
        flags,
        run.variation_coords(),
        glyphs,
        list,
    );
    if is_rotated {
        list.push(DisplayCommand::PopTransform);
    }
    if list.commands.len() > glyph_cmd_idx
        && let Some(sem) = semantics
    {
        sem.record_glyph_run(run, glyph_cmd_idx);
    }
}

pub(crate) fn shape_stroke_dash_to_ir(dash: ShapeStrokeDash) -> StrokeDash {
    match dash {
        ShapeStrokeDash::Solid => StrokeDash::Solid,
        ShapeStrokeDash::Dash => StrokeDash::Dashed,
        ShapeStrokeDash::Dot => StrokeDash::Dotted,
        ShapeStrokeDash::DashDot => StrokeDash::DashDot,
    }
}

pub(super) fn rect_to_closed_path(r: kurbo::Rect) -> kurbo::BezPath {
    let mut bp = kurbo::BezPath::new();
    bp.move_to((r.x0, r.y0));
    bp.line_to((r.x1, r.y0));
    bp.line_to((r.x1, r.y1));
    bp.line_to((r.x0, r.y1));
    bp.close_path();
    bp
}
