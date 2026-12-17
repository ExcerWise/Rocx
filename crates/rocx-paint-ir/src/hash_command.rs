use super::*;

/// Packs font glyph synthesis flags into the compact bitmask carried by `DisplayCommand::DrawGlyphRunStyled`.
#[must_use]
pub const fn pack_synthesis_flags(synthesis: rocx_fonts::GlyphSynthesis) -> u8 {
    let mut flags = 0_u8;
    if synthesis.faux_bold {
        flags |= SYNTHESIS_FAUX_BOLD;
    }
    if synthesis.faux_italic {
        flags |= SYNTHESIS_FAUX_ITALIC;
    }
    flags
}

/// Unpacks a compact `DisplayCommand::DrawGlyphRunStyled` bitmask back into [`rocx_fonts::GlyphSynthesis`].
#[must_use]
pub const fn unpack_synthesis_flags(flags: u8) -> rocx_fonts::GlyphSynthesis {
    rocx_fonts::GlyphSynthesis {
        faux_bold: (flags & SYNTHESIS_FAUX_BOLD) != 0,
        faux_italic: (flags & SYNTHESIS_FAUX_ITALIC) != 0,
    }
}

/// Returns deterministic dash-on/dash-off lengths in points for non-double patterned strokes.
#[must_use]
pub fn stroke_dash_intervals(dash: StrokeDash, width_pt: f64) -> Option<Vec<f64>> {
    let w = width_pt.abs().max(0.5);
    match dash {
        StrokeDash::Solid | StrokeDash::Double => None,
        StrokeDash::Dotted => Some(vec![w, (w * 2.0).max(1.5)]),
        StrokeDash::Dashed => Some(vec![(w * 4.0).max(3.0), (w * 2.5).max(2.0)]),
        StrokeDash::DashDot => Some(vec![
            (w * 4.0).max(3.0),
            (w * 2.0).max(1.5),
            w.max(0.75),
            (w * 2.0).max(1.5),
        ]),
    }
}

/// Splits a path stroked with [`StrokeDash::Double`] into sub-stroke width and two parallel paths.
#[must_use]
pub fn double_border_subpaths(path: &kurbo::BezPath, width_pt: f64) -> (f64, [kurbo::BezPath; 2]) {
    let w = width_pt.abs().max(0.5);
    let sub_w = (w / 3.0).max(0.35);
    let offset = w / 3.0;
    let els = path.elements();

    if let [kurbo::PathEl::MoveTo(p0), kurbo::PathEl::LineTo(p1)] = els {
        let dx = p1.x - p0.x;
        let dy = p1.y - p0.y;
        let len = dx.hypot(dy);
        if len > 1e-6 {
            let nx = -dy / len;
            let ny = dx / len;
            let a = kurbo::Affine::translate((nx * offset, ny * offset)) * path.clone();
            let b = kurbo::Affine::translate((-nx * offset, -ny * offset)) * path.clone();
            return (sub_w, [a, b]);
        }
    }

    if let Some(rect) = is_axis_aligned_rect_path(els)
        && rect.width() > offset * 2.0
        && rect.height() > offset * 2.0
    {
        let outer = rect.inset(offset).to_path(0.1);
        let inner = rect.inset(-offset).to_path(0.1);
        return (sub_w, [outer, inner]);
    }

    let bbox = path.bounding_box();
    let subpaths = extract_flattened_subpaths(path, bbox);
    if !subpaths.is_empty() {
        let mut pos_out = kurbo::BezPath::new();
        let mut neg_out = kurbo::BezPath::new();
        for (pts, closed) in subpaths {
            append_offset_subpaths(&pts, closed, offset, &mut pos_out, &mut neg_out);
        }
        if !pos_out.elements().is_empty() && !neg_out.elements().is_empty() {
            return (sub_w, [pos_out, neg_out]);
        }
    }

    let a = kurbo::Affine::translate((0.0, -offset)) * path.clone();
    let b = kurbo::Affine::translate((0.0, offset)) * path.clone();
    (sub_w, [a, b])
}

pub(super) fn is_axis_aligned_rect_path(els: &[kurbo::PathEl]) -> Option<kurbo::Rect> {
    let corners = match els {
        [
            kurbo::PathEl::MoveTo(p0),
            kurbo::PathEl::LineTo(p1),
            kurbo::PathEl::LineTo(p2),
            kurbo::PathEl::LineTo(p3),
            kurbo::PathEl::ClosePath,
        ] => [*p0, *p1, *p2, *p3],
        [
            kurbo::PathEl::MoveTo(p0),
            kurbo::PathEl::LineTo(p1),
            kurbo::PathEl::LineTo(p2),
            kurbo::PathEl::LineTo(p3),
            kurbo::PathEl::LineTo(p4),
            kurbo::PathEl::ClosePath,
        ] if p4.distance(*p0) <= 1e-5 => [*p0, *p1, *p2, *p3],
        _ => return None,
    };
    let mut min_x = f64::INFINITY;
    let mut min_y = f64::INFINITY;
    let mut max_x = f64::NEG_INFINITY;
    let mut max_y = f64::NEG_INFINITY;
    for i in 0..4 {
        let a = corners[i];
        let b = corners[(i + 1) % 4];
        let horiz = (a.y - b.y).abs() <= 1e-5 && (a.x - b.x).abs() > 1e-5;
        let vert = (a.x - b.x).abs() <= 1e-5 && (a.y - b.y).abs() > 1e-5;
        if !(horiz ^ vert) {
            return None;
        }
        min_x = min_x.min(a.x);
        min_y = min_y.min(a.y);
        max_x = max_x.max(a.x);
        max_y = max_y.max(a.y);
    }
    Some(kurbo::Rect::new(min_x, min_y, max_x, max_y))
}

pub(super) fn extract_flattened_subpaths(
    path: &kurbo::BezPath,
    bbox: kurbo::Rect,
) -> Vec<(Vec<kurbo::Point>, bool)> {
    let extent = bbox.width().max(bbox.height()).max(1.0);
    let tol = (extent / 512.0).max(0.25);
    let mut subpaths: Vec<(Vec<kurbo::Point>, bool)> = Vec::new();
    let mut cur: Vec<kurbo::Point> = Vec::new();
    let mut total_verts = 0_usize;

    kurbo::flatten(path.elements().iter().copied(), tol, |el| match el {
        kurbo::PathEl::MoveTo(p) => {
            if cur.len() >= 2 {
                subpaths.push((std::mem::take(&mut cur), false));
            } else {
                cur.clear();
            }
            if total_verts < MAX_DOUBLE_SUBPATH_VERTICES {
                cur.push(p);
                total_verts += 1;
            }
        }
        kurbo::PathEl::LineTo(p) => {
            if total_verts < MAX_DOUBLE_SUBPATH_VERTICES
                && cur.last().is_none_or(|prev| prev.distance(p) > 1e-5)
            {
                cur.push(p);
                total_verts += 1;
            }
        }
        kurbo::PathEl::ClosePath => {
            if cur.len() >= 2
                && cur
                    .first()
                    .zip(cur.last())
                    .is_some_and(|(a, b)| a.distance(*b) <= 1e-5)
            {
                cur.pop();
            }
            if cur.len() >= 2 {
                subpaths.push((std::mem::take(&mut cur), true));
            } else {
                cur.clear();
            }
        }
        kurbo::PathEl::QuadTo(..) | kurbo::PathEl::CurveTo(..) => {}
    });
    if cur.len() >= 2 {
        subpaths.push((cur, false));
    }
    subpaths
}

pub(super) fn seg_right_normal(a: kurbo::Point, b: kurbo::Point) -> kurbo::Vec2 {
    let dx = b.x - a.x;
    let dy = b.y - a.y;
    let len = dx.hypot(dy);
    if len > 1e-7 {
        kurbo::Vec2::new(-dy / len, dx / len)
    } else {
        kurbo::Vec2::ZERO
    }
}

pub(super) fn miter_offset_vector(
    prev: kurbo::Point,
    curr: kurbo::Point,
    next: kurbo::Point,
    offset: f64,
) -> kurbo::Vec2 {
    let n_prev = seg_right_normal(prev, curr);
    let n_next = seg_right_normal(curr, next);
    let sum = n_prev + n_next;
    let sum_len = sum.hypot();
    if sum_len > 1e-4 {
        let bisect = sum / sum_len;
        let denom = bisect.dot(n_next).max(0.4);
        bisect * (offset / denom)
    } else if n_next.hypot() > 1e-6 {
        n_next * offset
    } else {
        n_prev * offset
    }
}

pub(super) fn append_offset_subpaths(
    pts: &[kurbo::Point],
    closed: bool,
    offset: f64,
    pos_out: &mut kurbo::BezPath,
    neg_out: &mut kurbo::BezPath,
) {
    let n = pts.len();
    if n < 2 {
        return;
    }
    for i in 0..n {
        let v_off = if closed {
            miter_offset_vector(pts[(i + n - 1) % n], pts[i], pts[(i + 1) % n], offset)
        } else if i == 0 {
            seg_right_normal(pts[0], pts[1]) * offset
        } else if i + 1 == n {
            seg_right_normal(pts[n - 2], pts[n - 1]) * offset
        } else {
            miter_offset_vector(pts[i - 1], pts[i], pts[i + 1], offset)
        };
        let p_pos = pts[i] + v_off;
        let p_neg = pts[i] - v_off;
        if i == 0 {
            pos_out.move_to(p_pos);
            neg_out.move_to(p_neg);
        } else {
            pos_out.line_to(p_pos);
            neg_out.line_to(p_neg);
        }
    }
    if closed {
        pos_out.close_path();
        neg_out.close_path();
    }
}

pub(super) fn rect_overlap_intersection(a: kurbo::Rect, b: kurbo::Rect) -> Option<kurbo::Rect> {
    let x0 = a.x0.max(b.x0);
    let y0 = a.y0.max(b.y0);
    let x1 = a.x1.min(b.x1);
    let y1 = a.y1.min(b.y1);
    (x0 <= x1 && y0 <= y1).then(|| kurbo::Rect::new(x0, y0, x1, y1))
}

pub(super) fn active_layer_blur_pad_pt(layers: &[(LayerBlendMode, f32, f32)]) -> f64 {
    let mut sum = 0.0_f64;
    for &(_, _, blur_pt) in layers {
        if blur_pt.is_finite() && blur_pt > 0.0 {
            sum += f64::from(blur_pt.min(MAX_LAYER_BLUR_RADIUS_PT)) * 3.0;
        }
    }
    sum
}

pub(super) fn compute_clip_path_contour_hash(xf: kurbo::Affine, clip: &ClipPathCommand) -> u64 {
    let mut h = DeterministicHasher::new();
    h.write_u8(clip.fill_rule as u8);
    h.write_affine(xf);
    h.write_bez_path(&clip.path);
    h.finish()
}

pub(super) fn push_mapped_clip_entry(
    transforms: &[kurbo::Affine],
    layers: &[(LayerBlendMode, f32, f32)],
    clips: &mut Vec<ClipHashEntry>,
    local_rect: kurbo::Rect,
    kind: ClipHashKind,
) {
    let xf = transforms
        .last()
        .copied()
        .unwrap_or(kurbo::Affine::IDENTITY);
    let mapped = transform_rect_bbox(xf, local_rect.abs());
    let enclosing_blur_pad = active_layer_blur_pad_pt(layers);
    let unblurred_bbox = match clips.last() {
        Some(prev) if (prev.enclosing_blur_pad - enclosing_blur_pad).abs() <= 1e-9 => prev
            .unblurred_bbox
            .and_then(|prev_rect| rect_overlap_intersection(prev_rect, mapped)),
        _ => Some(mapped),
    };
    let inflated = unblurred_bbox.map(|r| r.inflate(enclosing_blur_pad, enclosing_blur_pad));
    let effective_world_bbox = match clips.last() {
        Some(prev) => prev
            .effective_world_bbox
            .zip(inflated)
            .and_then(|(prev_eff, cur_eff)| rect_overlap_intersection(prev_eff, cur_eff)),
        None => inflated,
    };
    clips.push(ClipHashEntry {
        enclosing_blur_pad,
        unblurred_bbox,
        effective_world_bbox,
        kind,
    });
}

pub(super) fn update_tile_hash_state(
    cmd: &DisplayCommand,
    transforms: &mut Vec<kurbo::Affine>,
    clips: &mut Vec<ClipHashEntry>,
    opacities: &mut Vec<f32>,
    layers: &mut Vec<(LayerBlendMode, f32, f32)>,
) -> bool {
    match cmd {
        DisplayCommand::PushTransform(a) => {
            let next = transforms
                .last()
                .copied()
                .unwrap_or(kurbo::Affine::IDENTITY)
                * *a;
            transforms.push(next);
            true
        }
        DisplayCommand::PopTransform => {
            let _ = transforms.pop();
            true
        }
        DisplayCommand::PushClip(r) => {
            let xf = transforms
                .last()
                .copied()
                .unwrap_or(kurbo::Affine::IDENTITY);
            let mapped = transform_rect_bbox(xf, r.abs());
            push_mapped_clip_entry(transforms, layers, clips, *r, ClipHashKind::Rect(mapped));
            true
        }
        DisplayCommand::PushClipPath(clip) => {
            let xf = transforms
                .last()
                .copied()
                .unwrap_or(kurbo::Affine::IDENTITY);
            let contour_hash = compute_clip_path_contour_hash(xf, clip);
            push_mapped_clip_entry(
                transforms,
                layers,
                clips,
                clip.path.bounding_box(),
                ClipHashKind::Path { contour_hash },
            );
            true
        }
        DisplayCommand::PopClip => {
            let _ = clips.pop();
            true
        }
        DisplayCommand::PushOpacity(alpha) => {
            opacities.push(*alpha);
            true
        }
        DisplayCommand::PopOpacity => {
            let _ = opacities.pop();
            true
        }
        DisplayCommand::PushLayer {
            blend_mode,
            opacity,
            blur_radius_pt,
        } => {
            layers.push((*blend_mode, *opacity, *blur_radius_pt));
            true
        }
        DisplayCommand::PopLayer => {
            let _ = layers.pop();
            true
        }
        _ => false,
    }
}

pub(super) fn active_clip_excludes_tile(clips: &[ClipHashEntry], tile_rect: kurbo::Rect) -> bool {
    clips.last().is_some_and(|entry| {
        entry
            .effective_world_bbox
            .is_none_or(|b| !rects_overlap(b, tile_rect))
    })
}

pub(super) fn rects_overlap(a: kurbo::Rect, b: kurbo::Rect) -> bool {
    a.x0 <= b.x1 && a.x1 >= b.x0 && a.y0 <= b.y1 && a.y1 >= b.y0
}

pub(super) fn transform_rect_bbox(xf: kurbo::Affine, rect: kurbo::Rect) -> kurbo::Rect {
    if xf == kurbo::Affine::IDENTITY {
        return rect;
    }
    let pts = [
        xf * kurbo::Point::new(rect.x0, rect.y0),
        xf * kurbo::Point::new(rect.x1, rect.y0),
        xf * kurbo::Point::new(rect.x1, rect.y1),
        xf * kurbo::Point::new(rect.x0, rect.y1),
    ];
    let mut x0 = f64::INFINITY;
    let mut y0 = f64::INFINITY;
    let mut x1 = f64::NEG_INFINITY;
    let mut y1 = f64::NEG_INFINITY;
    for p in pts {
        x0 = x0.min(p.x);
        y0 = y0.min(p.y);
        x1 = x1.max(p.x);
        y1 = y1.max(p.y);
    }
    kurbo::Rect::new(x0, y0, x1, y1)
}

pub(super) fn glyph_run_bbox(glyphs: &[PositionedGlyph], size_pt: f32) -> Option<kurbo::Rect> {
    let first = glyphs.first()?;
    let pad = f64::from(size_pt.abs().max(1.0)) * 1.5;
    let mut min_x = f64::from(first.x);
    let mut max_x = min_x;
    let mut min_y = f64::from(first.y);
    let mut max_y = min_y;
    for g in glyphs.iter().skip(1) {
        let gx = f64::from(g.x);
        let gy = f64::from(g.y);
        min_x = min_x.min(gx);
        max_x = max_x.max(gx);
        min_y = min_y.min(gy);
        max_y = max_y.max(gy);
    }
    Some(kurbo::Rect::new(
        min_x - pad,
        min_y - pad,
        max_x + pad,
        max_y + pad,
    ))
}

pub(super) fn display_command_local_bbox(cmd: &DisplayCommand) -> Option<kurbo::Rect> {
    match cmd {
        DisplayCommand::FillRect { rect, .. } | DisplayCommand::DrawImage { rect, .. } => {
            Some(*rect)
        }
        DisplayCommand::StrokeRect { rect, width_pt, .. } => {
            let p = width_pt.abs().max(0.5);
            Some(rect.inflate(p, p))
        }
        DisplayCommand::FillPath { path, .. } => Some(path.bounding_box()),
        DisplayCommand::FillPathBrush(cmd) => Some(cmd.path.bounding_box()),
        DisplayCommand::StrokePath { path, width_pt, .. } => {
            let p = width_pt.abs().max(0.5);
            Some(path.bounding_box().inflate(p, p))
        }
        DisplayCommand::StrokePathStyled { path, width_pt, .. } => {
            let p = f64::from(width_pt.abs()).max(0.5);
            Some(path.bounding_box().inflate(p, p))
        }
        DisplayCommand::StrokePathBrush(cmd) => {
            let p = f64::from(cmd.style.width_pt.abs()).max(0.5);
            Some(cmd.path.bounding_box().inflate(p, p))
        }
        DisplayCommand::DrawGlyphRun {
            size_pt, glyphs, ..
        }
        | DisplayCommand::DrawGlyphRunStyled {
            size_pt, glyphs, ..
        } => glyph_run_bbox(glyphs, *size_pt),
        DisplayCommand::DrawGlyphRunVariable(run) => glyph_run_bbox(&run.glyphs, run.size_pt),
        DisplayCommand::StrokeGlyphRun(run) => {
            let p = f64::from(run.stroke.width_pt.abs()).max(0.5);
            glyph_run_bbox(&run.glyphs, run.size_pt).map(|b| b.inflate(p, p))
        }
        DisplayCommand::SpellSquiggle {
            start_x,
            end_x,
            baseline_y,
            ..
        } => Some(kurbo::Rect::new(
            start_x.min(*end_x),
            *baseline_y - 4.0,
            start_x.max(*end_x),
            *baseline_y + 6.0,
        )),
        DisplayCommand::PushClip(_)
        | DisplayCommand::PushClipPath(_)
        | DisplayCommand::PopClip
        | DisplayCommand::PushTransform(_)
        | DisplayCommand::PopTransform
        | DisplayCommand::PushOpacity(_)
        | DisplayCommand::PopOpacity
        | DisplayCommand::PushLayer { .. }
        | DisplayCommand::PopLayer => None,
    }
}

pub(super) fn hash_active_state(
    hasher: &mut DeterministicHasher,
    transforms: &[kurbo::Affine],
    clips: &[ClipHashEntry],
    opacities: &[f32],
    layers: &[(LayerBlendMode, f32, f32)],
) {
    if let Some(xf) = transforms.last() {
        hasher.write_u8(0xA1);
        for coeff in xf.as_coeffs() {
            hasher.write_f64(coeff);
        }
    }
    if !clips.is_empty() {
        hasher.write_u8(0xA2);
        hasher.write_u64(clips.len() as u64);
        for clip in clips {
            match clip.effective_world_bbox {
                Some(b) => {
                    hasher.write_u8(1);
                    hasher.write_rect(b);
                }
                None => hasher.write_u8(0),
            }
            match clip.kind {
                ClipHashKind::Rect(r) => {
                    hasher.write_u8(0);
                    hasher.write_rect(r);
                }
                ClipHashKind::Path { contour_hash } => {
                    hasher.write_u8(1);
                    hasher.write_u64(contour_hash);
                }
            }
        }
    }
    if !opacities.is_empty() {
        hasher.write_u8(0xA3);
        hasher.write_u64(opacities.len() as u64);
        for &alpha in opacities {
            hasher.write_f32(alpha);
        }
    }
    if !layers.is_empty() {
        hasher.write_u8(0xA4);
        hasher.write_u64(layers.len() as u64);
        for &(bm, alpha, blur) in layers {
            hasher.write_u8(bm as u8);
            hasher.write_f32(alpha);
            hasher.write_f32(blur);
        }
    }
}

pub(super) fn hash_command(hasher: &mut DeterministicHasher, cmd: &DisplayCommand) {
    match cmd {
        DisplayCommand::FillRect { rect, color } => {
            hasher.write_u8(0);
            hasher.write_rect(*rect);
            hasher.write_rgba8(*color);
        }
        DisplayCommand::StrokeRect {
            rect,
            color,
            width_pt,
        } => {
            hasher.write_u8(1);
            hasher.write_rect(*rect);
            hasher.write_rgba8(*color);
            hasher.write_f64(*width_pt);
        }
        DisplayCommand::FillPath { path, color } => {
            hasher.write_u8(2);
            hasher.write_bez_path(path);
            hasher.write_rgba8(*color);
        }
        DisplayCommand::StrokePath {
            path,
            color,
            width_pt,
        } => {
            hasher.write_u8(3);
            hasher.write_bez_path(path);
            hasher.write_rgba8(*color);
            hasher.write_f64(*width_pt);
        }
        DisplayCommand::DrawGlyphRun {
            font_key,
            size_pt,
            color,
            glyphs,
        } => {
            hasher.write_u8(4);
            hasher.write_u64(*font_key);
            hasher.write_f32(*size_pt);
            hasher.write_rgba8(*color);
            hasher.write_glyph_run(glyphs);
        }
        DisplayCommand::PushClip(rect) => {
            hasher.write_u8(5);
            hasher.write_rect(*rect);
        }
        DisplayCommand::PopClip => {
            hasher.write_u8(6);
        }
        DisplayCommand::SpellSquiggle {
            start_x,
            end_x,
            baseline_y,
            color,
        } => {
            hasher.write_u8(7);
            hasher.write_f64(*start_x);
            hasher.write_f64(*end_x);
            hasher.write_f64(*baseline_y);
            hasher.write_rgba8(*color);
        }
        DisplayCommand::StrokePathStyled {
            path,
            color,
            width_pt,
            dash,
        } => {
            hasher.write_u8(8);
            hasher.write_bez_path(path);
            hasher.write_rgba8(*color);
            hasher.write_f32(*width_pt);
            hasher.write_u8(*dash as u8);
        }
        DisplayCommand::DrawGlyphRunStyled {
            font_key,
            size_pt,
            color,
            synthesis_flags,
            glyphs,
        } => {
            hasher.write_u8(9);
            hasher.write_u64(*font_key);
            hasher.write_f32(*size_pt);
            hasher.write_rgba8(*color);
            hasher.write_u8(*synthesis_flags);
            hasher.write_glyph_run(glyphs);
        }
        DisplayCommand::PushTransform(affine) => {
            hasher.write_u8(10);
            for coeff in affine.as_coeffs() {
                hasher.write_f64(coeff);
            }
        }
        DisplayCommand::PopTransform => {
            hasher.write_u8(11);
        }
        DisplayCommand::PushOpacity(opacity) => {
            hasher.write_u8(12);
            hasher.write_f32(*opacity);
        }
        DisplayCommand::PopOpacity => {
            hasher.write_u8(13);
        }
        DisplayCommand::DrawImage {
            rect,
            image,
            opacity,
        } => {
            hasher.write_u8(14);
            hasher.write_rect(*rect);
            hasher.write_raster_image(image);
            hasher.write_f32(*opacity);
        }
        DisplayCommand::DrawGlyphRunVariable(run) => {
            hasher.write_u8(15);
            hasher.write_u64(run.font_key);
            hasher.write_f32(run.size_pt);
            hasher.write_rgba8(run.color);
            hasher.write_u8(run.synthesis_flags);
            hasher.write_u64(run.variations.len() as u64);
            for &(tag, value) in &run.variations {
                hasher.write_u32(tag);
                hasher.write_f32(value);
            }
            hasher.write_glyph_run(&run.glyphs);
        }
        DisplayCommand::PushClipPath(clip) => {
            hasher.write_u8(16);
            hasher.write_bez_path(&clip.path);
            hasher.write_u8(clip.fill_rule as u8);
        }
        DisplayCommand::FillPathBrush(cmd) => {
            hasher.write_u8(17);
            hasher.write_bez_path(&cmd.path);
            hasher.write_u8(cmd.fill_rule as u8);
            hasher.write_paint_brush(&cmd.brush);
        }
        DisplayCommand::StrokePathBrush(cmd) => {
            hasher.write_u8(18);
            hasher.write_bez_path(&cmd.path);
            hasher.write_brush_stroke_style(&cmd.style);
        }
        DisplayCommand::PushLayer {
            blend_mode,
            opacity,
            blur_radius_pt,
        } => {
            hasher.write_u8(19);
            hasher.write_u8(*blend_mode as u8);
            hasher.write_f32(*opacity);
            hasher.write_f32(*blur_radius_pt);
        }
        DisplayCommand::PopLayer => {
            hasher.write_u8(20);
        }
        DisplayCommand::StrokeGlyphRun(run) => {
            hasher.write_u8(21);
            hasher.write_u64(run.font_key);
            hasher.write_f32(run.size_pt);
            hasher.write_u8(run.synthesis_flags);
            hasher.write_u64(run.variations.len() as u64);
            for &(tag, value) in &run.variations {
                hasher.write_u32(tag);
                hasher.write_f32(value);
            }
            hasher.write_glyph_run(&run.glyphs);
            hasher.write_brush_stroke_style(&run.stroke);
        }
    }
}
