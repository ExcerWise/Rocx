use super::{
    Arc, BrushFillPath, BrushSpread, BrushStrokePath, BrushStrokeStyle, ClipChildEntry,
    ClipLeafList, ClipPathCommand, DisplayCommand, MAX_BRUSH_STOPS, MAX_CUSTOM_DASH_ELEMENTS,
    MAX_PAINT_COORD_PT, MAX_PAINT_STROKE_WIDTH_PT, MAX_PATTERN_TILE_DIM_PT, MAX_SVG_WALK_DEPTH,
    PaintBrush, PaintFillRule, PaintGradientStop, RasterImageData, Rgba8, StrokeCap, StrokeDash,
    StrokeJoin, compute_raster_id, decode_raster_image, emit_svg_tree_fitted,
};

pub(super) fn emit_usvg_group(group: &usvg::Group, depth: usize, out: &mut Vec<DisplayCommand>) {
    if depth >= MAX_SVG_WALK_DEPTH {
        return;
    }
    if let Some(mask) = group.mask()
        && mask.root().children().is_empty()
    {
        return;
    }
    let mut clip_paths = Vec::new();
    if let Some(cp) = group.clip_path()
        && !collect_svg_clip_paths(cp, 0, &mut clip_paths)
    {
        return;
    }

    let has_transform = group.transform() != usvg::Transform::default();
    let mask_rect = group.mask().map(|m| tiny_rect_to_kurbo(m.rect().to_rect()));
    let opacity = group.opacity().get();
    let has_opacity = opacity < 1.0 - f32::EPSILON;

    if has_transform {
        out.push(DisplayCommand::PushTransform(usvg_transform_to_kurbo(
            group.transform(),
        )));
    }
    let clip_count = clip_paths.len();
    for clip_cmd in clip_paths {
        out.push(DisplayCommand::PushClipPath(Box::new(clip_cmd)));
    }
    if let Some(rect) = mask_rect {
        out.push(DisplayCommand::PushClip(rect));
    }
    if has_opacity {
        out.push(DisplayCommand::PushOpacity(opacity.clamp(0.0, 1.0)));
    }

    for child in group.children() {
        emit_usvg_node(child, depth + 1, out);
    }

    if has_opacity {
        out.push(DisplayCommand::PopOpacity);
    }
    if mask_rect.is_some() {
        out.push(DisplayCommand::PopClip);
    }
    for _ in 0..clip_count {
        out.push(DisplayCommand::PopClip);
    }
    if has_transform {
        out.push(DisplayCommand::PopTransform);
    }
}

pub(super) fn emit_usvg_node(node: &usvg::Node, depth: usize, out: &mut Vec<DisplayCommand>) {
    match node {
        usvg::Node::Group(group) => emit_usvg_group(group, depth, out),
        usvg::Node::Path(path) => emit_usvg_path(path, out),
        usvg::Node::Image(image) => emit_usvg_image(image, depth, out),
        usvg::Node::Text(text) => emit_usvg_group(text.flattened(), depth, out),
    }
}

pub(super) fn emit_usvg_path(path: &usvg::Path, out: &mut Vec<DisplayCommand>) {
    if !path.is_visible() {
        return;
    }
    let bez = tiny_path_to_kurbo(path.data());
    if bez.elements().is_empty() {
        return;
    }

    match path.paint_order() {
        usvg::PaintOrder::FillAndStroke => {
            emit_svg_fill(path.fill(), &bez, 0, out);
            emit_svg_stroke(path.stroke(), &bez, 0, out);
        }
        usvg::PaintOrder::StrokeAndFill => {
            emit_svg_stroke(path.stroke(), &bez, 0, out);
            emit_svg_fill(path.fill(), &bez, 0, out);
        }
    }
}

pub(super) fn emit_svg_fill(
    fill: Option<&usvg::Fill>,
    bez: &kurbo::BezPath,
    depth: usize,
    out: &mut Vec<DisplayCommand>,
) {
    let Some(fill) = fill else {
        return;
    };
    let fill_rule = match fill.rule() {
        usvg::FillRule::NonZero => PaintFillRule::NonZero,
        usvg::FillRule::EvenOdd => PaintFillRule::EvenOdd,
    };
    if let usvg::Paint::Color(c) = fill.paint() {
        let alpha = (fill.opacity().get().clamp(0.0, 1.0) * 255.0).round() as u8;
        if alpha == 0 {
            return;
        }
        let color = Rgba8::rgba(c.red, c.green, c.blue, alpha);
        if fill_rule == PaintFillRule::NonZero {
            out.push(DisplayCommand::FillPath {
                path: bez.clone(),
                color,
            });
        } else {
            out.push(DisplayCommand::FillPathBrush(Box::new(BrushFillPath {
                path: bez.clone(),
                fill_rule,
                brush: PaintBrush::Solid(color),
            })));
        }
        return;
    }
    let Some(brush) = usvg_paint_to_brush(fill.paint(), fill.opacity().get(), depth) else {
        return;
    };
    out.push(DisplayCommand::FillPathBrush(Box::new(BrushFillPath {
        path: bez.clone(),
        fill_rule,
        brush,
    })));
}

pub(super) fn emit_svg_stroke(
    stroke: Option<&usvg::Stroke>,
    bez: &kurbo::BezPath,
    depth: usize,
    out: &mut Vec<DisplayCommand>,
) {
    let Some(stroke) = stroke else {
        return;
    };
    let width_pt = stroke.width().get();
    if width_pt <= 0.0 || !width_pt.is_finite() || f64::from(width_pt) > MAX_PAINT_STROKE_WIDTH_PT {
        return;
    }
    if let usvg::Paint::Color(c) = stroke.paint() {
        let alpha = (stroke.opacity().get().clamp(0.0, 1.0) * 255.0).round() as u8;
        if alpha == 0 {
            return;
        }
        let color = Rgba8::rgba(c.red, c.green, c.blue, alpha);
        match stroke.dasharray() {
            Some(dashes) if !dashes.is_empty() => {
                out.push(DisplayCommand::StrokePathStyled {
                    path: bez.clone(),
                    color,
                    width_pt,
                    dash: classify_svg_dasharray(dashes, width_pt),
                });
            }
            _ => {
                out.push(DisplayCommand::StrokePath {
                    path: bez.clone(),
                    color,
                    width_pt: f64::from(width_pt),
                });
            }
        }
        return;
    }

    let Some(brush) = usvg_paint_to_brush(stroke.paint(), stroke.opacity().get(), depth) else {
        return;
    };
    let cap = match stroke.linecap() {
        usvg::LineCap::Butt => StrokeCap::Butt,
        usvg::LineCap::Round => StrokeCap::Round,
        usvg::LineCap::Square => StrokeCap::Square,
    };
    let join = match stroke.linejoin() {
        usvg::LineJoin::Miter | usvg::LineJoin::MiterClip => StrokeJoin::Miter,
        usvg::LineJoin::Round => StrokeJoin::Round,
        usvg::LineJoin::Bevel => StrokeJoin::Bevel,
    };
    let (dash, custom_dash) = match stroke.dasharray() {
        Some(dashes) if !dashes.is_empty() => {
            let capped: Vec<f32> = dashes
                .iter()
                .copied()
                .filter(|v| {
                    v.is_finite() && *v >= 0.0 && f64::from(*v) <= MAX_PAINT_STROKE_WIDTH_PT
                })
                .take(MAX_CUSTOM_DASH_ELEMENTS)
                .collect();
            let offset = if stroke.dashoffset().is_finite()
                && f64::from(stroke.dashoffset().abs()) <= MAX_PAINT_COORD_PT
            {
                stroke.dashoffset()
            } else {
                0.0
            };
            let preset = classify_svg_dasharray(dashes, width_pt);
            if capped.is_empty() {
                (preset, None)
            } else {
                (preset, Some((capped, offset)))
            }
        }
        _ => (StrokeDash::Solid, None),
    };
    let miter = stroke.miterlimit().get();
    let miter_limit = if miter.is_finite() && miter >= 0.0 && f64::from(miter) <= MAX_PAINT_COORD_PT
    {
        miter
    } else {
        4.0
    };
    out.push(DisplayCommand::StrokePathBrush(Box::new(BrushStrokePath {
        path: bez.clone(),
        style: BrushStrokeStyle {
            brush,
            width_pt,
            miter_limit,
            cap,
            join,
            dash,
            custom_dash,
        },
    })));
}

pub(super) fn emit_usvg_image(image: &usvg::Image, depth: usize, out: &mut Vec<DisplayCommand>) {
    if !image.is_visible() || depth >= MAX_SVG_WALK_DEPTH {
        return;
    }
    let rect = tiny_rect_to_kurbo(image.bounding_box());
    if rect.width() <= 0.0 || rect.height() <= 0.0 {
        return;
    }
    let raw_bytes: &[u8] = match image.kind() {
        usvg::ImageKind::PNG(data)
        | usvg::ImageKind::JPEG(data)
        | usvg::ImageKind::GIF(data)
        | usvg::ImageKind::WEBP(data) => data.as_slice(),
        usvg::ImageKind::SVG(sub_tree) => {
            emit_svg_tree_fitted(sub_tree, rect, 0.0, false, false, depth + 1, out);
            return;
        }
    };
    if let Ok(decoded) = decode_raster_image(raw_bytes) {
        out.push(DisplayCommand::DrawImage {
            rect,
            image: Arc::new(decoded),
            opacity: 1.0,
        });
    }
}

pub(super) fn collect_svg_clip_paths(
    clip: &usvg::ClipPath,
    depth: usize,
    out: &mut Vec<ClipPathCommand>,
) -> bool {
    if depth >= MAX_SVG_WALK_DEPTH {
        return false;
    }
    let mut local_out: Vec<ClipPathCommand> = Vec::new();
    if let Some(parent_clip) = clip.clip_path()
        && !collect_svg_clip_paths(parent_clip, depth + 1, &mut local_out)
    {
        return false;
    }
    let mut leaves: Vec<(kurbo::BezPath, PaintFillRule)> = Vec::new();
    let base_xf = usvg_transform_to_kurbo(clip.transform());
    collect_clip_group_paths(clip.root(), base_xf, depth, &mut leaves, &mut local_out);
    if leaves.is_empty() {
        return false;
    }
    if leaves.len() == 1 {
        let (path, fill_rule) = leaves.into_iter().next().unwrap_or_default();
        if path.elements().is_empty() {
            return false;
        }
        local_out.push(ClipPathCommand { path, fill_rule });
        out.extend(local_out);
        return true;
    }
    let mut combined = kurbo::BezPath::new();
    for (leaf_path, leaf_rule) in leaves {
        let oriented = orient_clip_leaf_for_nonzero(&leaf_path, leaf_rule);
        combined.extend(oriented.elements().iter().copied());
    }
    if combined.elements().is_empty() {
        return false;
    }
    local_out.push(ClipPathCommand {
        path: combined,
        fill_rule: PaintFillRule::NonZero,
    });
    out.extend(local_out);
    true
}

pub(super) fn split_bez_subpaths(path: &kurbo::BezPath) -> Vec<kurbo::BezPath> {
    let mut subs = Vec::new();
    let mut cur = kurbo::BezPath::new();
    for &el in path.elements() {
        if matches!(el, kurbo::PathEl::MoveTo(_)) && !cur.elements().is_empty() {
            subs.push(std::mem::take(&mut cur));
        }
        cur.push(el);
    }
    if !cur.elements().is_empty() {
        subs.push(cur);
    }
    subs
}

pub(super) fn interior_sample_point(sub: &kurbo::BezPath) -> kurbo::Point {
    use kurbo::{ParamCurve as _, Shape as _};

    let bb = sub.bounding_box();
    let center = bb.center();
    if sub.winding(center) != 0 {
        return center;
    }
    for frac in [0.5_f64, 0.25, 0.75] {
        let y = bb.y0 + bb.height() * frac;
        let mut xs = Vec::new();
        for seg in sub.segments() {
            let mut prev = seg.eval(0.0);
            for step in 1..=8 {
                let cur = seg.eval(f64::from(step) / 8.0);
                let crosses = (prev.y <= y && cur.y > y) || (cur.y <= y && prev.y > y);
                if crosses && (cur.y - prev.y).abs() > 1e-12 {
                    let t = (y - prev.y) / (cur.y - prev.y);
                    xs.push(prev.x + t * (cur.x - prev.x));
                }
                prev = cur;
            }
        }
        xs.sort_by(f64::total_cmp);
        for pair in xs.as_chunks::<2>().0 {
            let candidate = kurbo::Point::new((pair[0] + pair[1]) * 0.5, y);
            if sub.winding(candidate) != 0 {
                return candidate;
            }
        }
    }
    center
}

pub(super) fn orient_clip_leaf_for_nonzero(
    path: &kurbo::BezPath,
    fill_rule: PaintFillRule,
) -> kurbo::BezPath {
    use kurbo::Shape as _;

    let subs = split_bez_subpaths(path);
    if subs.len() <= 1 || fill_rule == PaintFillRule::NonZero {
        return if path.area() < 0.0 {
            path.reverse_subpaths()
        } else {
            path.clone()
        };
    }

    // Convert EvenOdd compound subpaths (e.g. same-direction outer + hole) into NonZero winding.
    let areas: Vec<f64> = subs.iter().map(|s| s.area()).collect();
    let mut out = kurbo::BezPath::new();
    for (i, sub) in subs.iter().enumerate() {
        let pt = interior_sample_point(sub);
        let sub_abs_area = areas[i].abs();
        let nesting_depth = subs
            .iter()
            .enumerate()
            .filter(|&(j, other)| j != i && areas[j].abs() > sub_abs_area && other.winding(pt) != 0)
            .count();
        let want_positive = nesting_depth.is_multiple_of(2);
        let area = areas[i];
        let oriented = if (area < 0.0 && want_positive) || (area > 0.0 && !want_positive) {
            sub.reverse_subpaths()
        } else {
            sub.clone()
        };
        out.extend(oriented.elements().iter().copied());
    }
    out
}

pub(super) fn collect_clip_group_paths(
    group: &usvg::Group,
    parent_xf: kurbo::Affine,
    depth: usize,
    leaves: &mut ClipLeafList,
    nested_clips: &mut Vec<ClipPathCommand>,
) {
    if depth >= MAX_SVG_WALK_DEPTH {
        return;
    }
    let xf = parent_xf * usvg_transform_to_kurbo(group.transform());
    let mut per_child: Vec<ClipChildEntry> = Vec::new();
    for child in group.children() {
        let mut c_leaves = Vec::new();
        let mut c_clips = Vec::new();
        match child {
            usvg::Node::Group(sub) => {
                collect_clip_group_paths(sub, xf, depth + 1, &mut c_leaves, &mut c_clips);
                if c_leaves.is_empty() {
                    continue;
                }
                if let Some(sub_cp) = sub.clip_path() {
                    let mut cp_scratch = Vec::new();
                    if !collect_svg_clip_paths(sub_cp, depth + 1, &mut cp_scratch) {
                        continue;
                    }
                    cp_scratch.extend(c_clips);
                    c_clips = cp_scratch;
                }
            }
            usvg::Node::Text(text) => {
                collect_clip_group_paths(
                    text.flattened(),
                    xf,
                    depth + 1,
                    &mut c_leaves,
                    &mut c_clips,
                );
                if c_leaves.is_empty() {
                    continue;
                }
            }
            usvg::Node::Path(path) => {
                if !path.is_visible() {
                    continue;
                }
                let rule = match path.fill().map(usvg::Fill::rule) {
                    Some(usvg::FillRule::EvenOdd) => PaintFillRule::EvenOdd,
                    _ => PaintFillRule::NonZero,
                };
                let mut bez = tiny_path_to_kurbo(path.data());
                if xf != kurbo::Affine::IDENTITY {
                    bez.apply_affine(xf);
                }
                if !bez.elements().is_empty() {
                    c_leaves.push((bez, rule));
                }
            }
            usvg::Node::Image(_) => {}
        }
        if !c_leaves.is_empty() {
            per_child.push((c_leaves, c_clips));
        }
    }
    let single_child = per_child.len() == 1;
    for (c_leaves, c_clips) in per_child {
        leaves.extend(c_leaves);
        if single_child {
            nested_clips.extend(c_clips);
        }
    }
}

pub(super) fn usvg_transform_to_kurbo(ts: usvg::Transform) -> kurbo::Affine {
    kurbo::Affine::new([
        f64::from(ts.sx),
        f64::from(ts.ky),
        f64::from(ts.kx),
        f64::from(ts.sy),
        f64::from(ts.tx),
        f64::from(ts.ty),
    ])
}

pub(super) fn tiny_rect_to_kurbo(r: usvg::tiny_skia_path::Rect) -> kurbo::Rect {
    kurbo::Rect::new(
        f64::from(r.left()),
        f64::from(r.top()),
        f64::from(r.right()),
        f64::from(r.bottom()),
    )
}

pub(super) fn tiny_path_to_kurbo(src: &usvg::tiny_skia_path::Path) -> kurbo::BezPath {
    let mut bez = kurbo::BezPath::new();
    for seg in src.segments() {
        match seg {
            usvg::tiny_skia_path::PathSegment::MoveTo(pt) => {
                bez.move_to((f64::from(pt.x), f64::from(pt.y)));
            }
            usvg::tiny_skia_path::PathSegment::LineTo(pt) => {
                bez.line_to((f64::from(pt.x), f64::from(pt.y)));
            }
            usvg::tiny_skia_path::PathSegment::QuadTo(ctrl, end) => {
                bez.quad_to(
                    (f64::from(ctrl.x), f64::from(ctrl.y)),
                    (f64::from(end.x), f64::from(end.y)),
                );
            }
            usvg::tiny_skia_path::PathSegment::CubicTo(c1, c2, end) => {
                bez.curve_to(
                    (f64::from(c1.x), f64::from(c1.y)),
                    (f64::from(c2.x), f64::from(c2.y)),
                    (f64::from(end.x), f64::from(end.y)),
                );
            }
            usvg::tiny_skia_path::PathSegment::Close => bez.close_path(),
        }
    }
    bez
}

pub(super) fn usvg_spread_to_brush(spread: usvg::SpreadMethod) -> BrushSpread {
    match spread {
        usvg::SpreadMethod::Pad => BrushSpread::Pad,
        usvg::SpreadMethod::Repeat => BrushSpread::Repeat,
        usvg::SpreadMethod::Reflect => BrushSpread::Reflect,
    }
}

pub(super) fn convert_usvg_stops(
    stops: &[usvg::Stop],
    layer_opacity: f32,
) -> Vec<PaintGradientStop> {
    stops
        .iter()
        .take(MAX_BRUSH_STOPS)
        .map(|stop| PaintGradientStop {
            offset: stop.offset().get().clamp(0.0, 1.0),
            color: scale_stop_color(stop.color(), stop.opacity().get(), layer_opacity),
        })
        .collect()
}

pub(super) fn point_in_paint_bounds(p: kurbo::Point) -> bool {
    p.x.is_finite()
        && p.y.is_finite()
        && p.x.abs() <= MAX_PAINT_COORD_PT
        && p.y.abs() <= MAX_PAINT_COORD_PT
}

pub(super) fn affine_in_paint_bounds(xf: kurbo::Affine) -> bool {
    xf.as_coeffs()
        .iter()
        .all(|c| c.is_finite() && c.abs() <= MAX_PAINT_COORD_PT)
}

pub(super) fn usvg_paint_to_brush(
    paint: &usvg::Paint,
    opacity: f32,
    depth: usize,
) -> Option<PaintBrush> {
    let alpha = (opacity.clamp(0.0, 1.0) * 255.0).round() as u8;
    match paint {
        usvg::Paint::Color(c) => {
            if alpha == 0 {
                None
            } else {
                Some(PaintBrush::Solid(Rgba8::rgba(
                    c.red, c.green, c.blue, alpha,
                )))
            }
        }
        usvg::Paint::LinearGradient(lg) => {
            let stops = convert_usvg_stops(lg.stops(), opacity);
            if stops.is_empty() {
                return None;
            }
            let start = kurbo::Point::new(f64::from(lg.x1()), f64::from(lg.y1()));
            let end = kurbo::Point::new(f64::from(lg.x2()), f64::from(lg.y2()));
            let transform = usvg_transform_to_kurbo(lg.transform());
            if !point_in_paint_bounds(start)
                || !point_in_paint_bounds(end)
                || !affine_in_paint_bounds(transform)
            {
                return None;
            }
            Some(PaintBrush::LinearGradient {
                start,
                end,
                spread: usvg_spread_to_brush(lg.spread_method()),
                stops,
                transform,
            })
        }
        usvg::Paint::RadialGradient(rg) => {
            let stops = convert_usvg_stops(rg.stops(), opacity);
            if stops.is_empty() {
                return None;
            }
            let center0 = kurbo::Point::new(f64::from(rg.fx()), f64::from(rg.fy()));
            let center1 = kurbo::Point::new(f64::from(rg.cx()), f64::from(rg.cy()));
            let radius1 = rg.r().get();
            let transform = usvg_transform_to_kurbo(rg.transform());
            if !point_in_paint_bounds(center0)
                || !point_in_paint_bounds(center1)
                || !radius1.is_finite()
                || radius1 < 0.0
                || f64::from(radius1) > MAX_PAINT_COORD_PT
                || !affine_in_paint_bounds(transform)
            {
                return None;
            }
            Some(PaintBrush::RadialGradient {
                center0,
                radius0: 0.0,
                center1,
                radius1,
                spread: usvg_spread_to_brush(rg.spread_method()),
                stops,
                transform,
            })
        }
        usvg::Paint::Pattern(patt) => rasterize_svg_pattern_brush(patt, opacity, depth),
    }
}

pub(super) fn rasterize_svg_pattern_brush(
    patt: &usvg::Pattern,
    opacity: f32,
    depth: usize,
) -> Option<PaintBrush> {
    if depth >= MAX_SVG_WALK_DEPTH {
        return None;
    }
    let rect = patt.rect();
    let tile_w = f64::from(rect.width());
    let tile_h = f64::from(rect.height());
    if !tile_w.is_finite()
        || !tile_h.is_finite()
        || tile_w <= 0.0
        || tile_h <= 0.0
        || tile_w > MAX_PATTERN_TILE_DIM_PT
        || tile_h > MAX_PATTERN_TILE_DIM_PT
    {
        return None;
    }
    let min_dim = tile_w.min(tile_h);
    let desired_scale = if min_dim < 8.0 {
        (16.0 / min_dim).clamp(1.0, 8.0)
    } else {
        2.0
    };
    let max_px = 512.0_f64;
    let scale = desired_scale.min(max_px / tile_w).min(max_px / tile_h);
    let px_w = (tile_w * scale).round().clamp(1.0, max_px) as u32;
    let px_h = (tile_h * scale).round().clamp(1.0, max_px) as u32;
    let mut canvas = crate::metafile::Canvas::new(px_w, px_h);
    let tile_xf =
        kurbo::Affine::scale_non_uniform(f64::from(px_w) / tile_w, f64::from(px_h) / tile_h);
    rasterize_usvg_group_to_canvas(patt.root(), tile_xf, depth + 1, &mut canvas);

    let id = compute_raster_id(px_w, px_h, &canvas.rgba);
    let image = Arc::new(RasterImageData {
        id,
        width_px: px_w,
        height_px: px_h,
        rgba8: Arc::from(canvas.rgba),
    });
    let transform = usvg_transform_to_kurbo(patt.transform())
        * kurbo::Affine::translate((f64::from(rect.x()), f64::from(rect.y())));
    if !affine_in_paint_bounds(transform) {
        return None;
    }
    Some(PaintBrush::Pattern {
        image,
        tile_width_pt: tile_w,
        tile_height_pt: tile_h,
        opacity: opacity.clamp(0.0, 1.0),
        transform,
    })
}

pub(super) fn rasterize_usvg_group_to_canvas(
    group: &usvg::Group,
    parent_xf: kurbo::Affine,
    depth: usize,
    canvas: &mut crate::metafile::Canvas,
) {
    if depth >= MAX_SVG_WALK_DEPTH {
        return;
    }
    let xf = parent_xf * usvg_transform_to_kurbo(group.transform());
    let group_alpha = group.opacity().get().clamp(0.0, 1.0);
    for child in group.children() {
        match child {
            usvg::Node::Group(sub) => rasterize_usvg_group_to_canvas(sub, xf, depth + 1, canvas),
            usvg::Node::Text(text) => {
                rasterize_usvg_group_to_canvas(text.flattened(), xf, depth + 1, canvas);
            }
            usvg::Node::Path(path) => {
                if !path.is_visible() {
                    continue;
                }
                let mut bez = tiny_path_to_kurbo(path.data());
                bez.apply_affine(xf);
                let polys = flatten_bez_polys(&bez);
                if let Some(fill) = path.fill()
                    && let Some(c) =
                        usvg_paint_fallback_rgba8(fill.paint(), fill.opacity().get() * group_alpha)
                {
                    canvas.fill_polypolygon(&polys, fill.rule() == usvg::FillRule::NonZero, c);
                }
                if let Some(stroke) = path.stroke()
                    && let Some(c) = usvg_paint_fallback_rgba8(
                        stroke.paint(),
                        stroke.opacity().get() * group_alpha,
                    )
                {
                    let [a, b, _, _, _, _] = xf.as_coeffs();
                    let w = (f64::from(stroke.width().get()) * a.hypot(b)).clamp(0.5, 64.0);
                    for poly in &polys {
                        canvas.stroke_polyline(poly, false, w, c, stroke.dasharray().is_some());
                    }
                }
            }
            usvg::Node::Image(img) => {
                if !img.is_visible() {
                    continue;
                }
                let rect = tiny_rect_to_kurbo(img.bounding_box());
                let raw: Option<&[u8]> = match img.kind() {
                    usvg::ImageKind::PNG(d)
                    | usvg::ImageKind::JPEG(d)
                    | usvg::ImageKind::GIF(d)
                    | usvg::ImageKind::WEBP(d) => Some(d.as_slice()),
                    usvg::ImageKind::SVG(_) => None,
                };
                if let Some(bytes) = raw
                    && let Ok(dec) = decode_raster_image(bytes)
                {
                    let p0 = xf * kurbo::Point::new(rect.x0, rect.y0);
                    let p1 = xf * kurbo::Point::new(rect.x1, rect.y1);
                    canvas.blit_rgba_scaled(
                        &dec.rgba8,
                        (dec.width_px, dec.height_px),
                        [p0.x, p0.y, p1.x - p0.x, p1.y - p0.y],
                        [0, 0, dec.width_px as i32, dec.height_px as i32],
                        crate::metafile::BlitOptions::default(),
                    );
                }
            }
        }
    }
}

pub(super) fn flatten_bez_polys(bez: &kurbo::BezPath) -> Vec<Vec<(f64, f64)>> {
    let mut polys = Vec::new();
    let mut cur = Vec::new();
    kurbo::flatten(bez, 0.25, |el| match el {
        kurbo::PathEl::MoveTo(p) => {
            if cur.len() >= 2 {
                polys.push(std::mem::take(&mut cur));
            } else {
                cur.clear();
            }
            cur.push((p.x, p.y));
        }
        kurbo::PathEl::LineTo(p) => cur.push((p.x, p.y)),
        kurbo::PathEl::ClosePath => {
            if cur.len() >= 2 {
                polys.push(std::mem::take(&mut cur));
            } else {
                cur.clear();
            }
        }
        _ => {}
    });
    if cur.len() >= 2 {
        polys.push(cur);
    }
    polys
}

pub(super) fn usvg_paint_fallback_rgba8(paint: &usvg::Paint, opacity: f32) -> Option<[u8; 4]> {
    let c = match paint {
        usvg::Paint::Color(c) => {
            let a = (opacity.clamp(0.0, 1.0) * 255.0).round() as u8;
            Rgba8::rgba(c.red, c.green, c.blue, a)
        }
        usvg::Paint::LinearGradient(lg) => lg
            .stops()
            .first()
            .map(|stop| scale_stop_color(stop.color(), stop.opacity().get(), opacity))?,
        usvg::Paint::RadialGradient(rg) => rg
            .stops()
            .first()
            .map(|stop| scale_stop_color(stop.color(), stop.opacity().get(), opacity))?,
        usvg::Paint::Pattern(_) => return None,
    };
    Some([c.r, c.g, c.b, c.a])
}

pub(super) fn scale_stop_color(c: usvg::Color, stop_opacity: f32, layer_opacity: f32) -> Rgba8 {
    let alpha = ((stop_opacity * layer_opacity).clamp(0.0, 1.0) * 255.0).round() as u8;
    Rgba8::rgba(c.red, c.green, c.blue, alpha)
}

pub(super) fn classify_svg_dasharray(dashes: &[f32], width_pt: f32) -> StrokeDash {
    if dashes.len() >= 4 {
        return StrokeDash::DashDot;
    }
    let first = dashes[0].abs();
    if first <= (width_pt * 1.5).max(1.5) {
        StrokeDash::Dotted
    } else {
        StrokeDash::Dashed
    }
}
