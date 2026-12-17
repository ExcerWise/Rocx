use super::{
    Affine, AnchorPlacement, AnchorResolveCtx, Angle60k, Arc, BlockBox, CommonDrawingSpec,
    CompatibilityProfile, CompatibilityRule, CompositeCtx, CompositeTransform, DiagramShapeBox,
    DrawingAnchorRelV, DrawingBox, DrawingResolveOptions, DrawingStyleExtras, DrawingWrapKind,
    DrawingWrapText, EMU_PER_PT, InkStroke, MAX_DRAWING_EXTENT_PT, NodeId, OoxmlElement,
    OoxmlPackage, ParsedAnchoredDrawing, PartId, Point, Rect, ShapeAppearance, SmartArtResolveCtx,
    ThemeCatalog, WrapObstacle, attr_bool, attr_opt_i64, find_chart_element_mce, find_child_local,
    find_descendant_named, parse_blip_effects, parse_blip_opacity, parse_effect_extent,
    parse_prst_tx_warp, parse_shape_spec, parse_src_rect, resolve_anchor_effective_size,
    resolve_blip_and_media, resolve_composite_vector_shapes, resolve_coord_h, resolve_coord_v,
    resolve_dml_txbody_blocks_expanded, resolve_drawing_attachment_card, resolve_extent_dimensions,
    resolve_ink_strokes_for_container, resolve_linked_textbox_meta, resolve_shape_appearance,
    resolve_smartart_diagram_shapes, resolve_textbox_blocks_expanded, rotated_aabb,
    shift_diagram_shapes,
};

/// Resolves a [`ParsedAnchoredDrawing`] against concrete page/margin/column/line rects.
pub(crate) fn resolve_anchor_placement(
    parsed: &ParsedAnchoredDrawing,
    ctx: AnchorResolveCtx,
    compat: &CompatibilityProfile,
) -> (AnchorPlacement, Option<WrapObstacle>) {
    let (eff_unrot_w, eff_unrot_h) = resolve_anchor_effective_size(parsed, &ctx);
    let size_changed = (eff_unrot_w - parsed.unrotated_w_pt).abs() > 1e-3
        || (eff_unrot_h - parsed.unrotated_h_pt).abs() > 1e-3;
    let (eff_rot_w, eff_rot_h) = if size_changed {
        let (rw, rh) = rotated_aabb(eff_unrot_w, eff_unrot_h, parsed.drawing.rotation_deg);
        (rw.min(MAX_DRAWING_EXTENT_PT), rh.min(MAX_DRAWING_EXTENT_PT))
    } else {
        (parsed.rot_w_pt, parsed.rot_h_pt)
    };

    let x0 = resolve_coord_h(parsed, eff_rot_w, &ctx);
    let mut y0 = resolve_coord_v(parsed, eff_rot_h, &ctx);

    let clamp_to_body_margins = !ctx.in_header_footer
        && matches!(
            parsed.rel_v,
            DrawingAnchorRelV::Paragraph | DrawingAnchorRelV::Line
        );
    if parsed.wrap_kind != DrawingWrapKind::None && clamp_to_body_margins {
        if compat.applies(CompatibilityRule::WrappedAnchorsStayBelowTopMargin) {
            y0 = y0.max(ctx.margin_rect.y0);
        }
        if compat.applies(CompatibilityRule::WrappedAnchorsEndAtBottomMargin) {
            let max_y0 = (ctx.margin_rect.y1 - eff_rot_h - parsed.effect_extent.bottom)
                .max(ctx.margin_rect.y0);
            y0 = y0.min(max_y0);
        }
    }

    let rot_rect = Rect::new(x0, y0, x0 + eff_rot_w, y0 + eff_rot_h);
    let aabb_rect = Rect::new(
        rot_rect.x0 - parsed.effect_extent.left,
        rot_rect.y0 - parsed.effect_extent.top,
        rot_rect.x1 + parsed.effect_extent.right,
        rot_rect.y1 + parsed.effect_extent.bottom,
    );
    let center = rot_rect.center();
    let box_rect = Rect::new(
        center.x - 0.5 * eff_unrot_w,
        center.y - 0.5 * eff_unrot_h,
        center.x + 0.5 * eff_unrot_w,
        center.y + 0.5 * eff_unrot_h,
    );

    let mut drawing = parsed.drawing.clone();
    if size_changed && parsed.unrotated_w_pt > 1e-3 && parsed.unrotated_h_pt > 1e-3 {
        let sx = eff_unrot_w / parsed.unrotated_w_pt;
        let sy = eff_unrot_h / parsed.unrotated_h_pt;
        scale_drawing_geometry_for_resize(&mut drawing, sx, sy);
    }
    let dx = box_rect.x0 - drawing.rect.x0;
    let dy = box_rect.y0 - drawing.rect.y0;
    drawing.rect = box_rect;
    if let Some(vp) = &mut drawing.vector_path {
        vp.apply_affine(Affine::translate((dx, dy)));
    }
    if !drawing.textbox_blocks.is_empty() {
        let mut tbx: Vec<BlockBox> = drawing.textbox_blocks.iter().cloned().collect();
        crate::section::shift_blocks_xy(&mut tbx, dx, dy);
        drawing.textbox_blocks = Arc::from(tbx);
    }
    if !drawing.diagram_shapes.is_empty() {
        let mut shapes: Vec<DiagramShapeBox> = drawing.diagram_shapes.to_vec();
        shift_diagram_shapes(&mut shapes, dx, dy);
        drawing.diagram_shapes = Arc::from(shapes);
    }
    if let Some(ex) = &mut drawing.style_extras {
        crate::model::shift_drawing_style_extras(Arc::make_mut(ex), dx, dy);
    }

    let polygon_pt: Vec<Point> = parsed
        .norm_polygon
        .iter()
        .map(|p| {
            Point::new(
                aabb_rect.x0 + p.x * aabb_rect.width(),
                aabb_rect.y0 + p.y * aabb_rect.height(),
            )
        })
        .collect();
    let poly_arc: Arc<[Point]> = Arc::from(polygon_pt);

    let obstacle = if parsed.wrap_kind != DrawingWrapKind::None {
        Some(WrapObstacle {
            outer_rect: Rect::new(
                aabb_rect.x0 - parsed.wrap_dist.left,
                aabb_rect.y0 - parsed.wrap_dist.top,
                aabb_rect.x1 + parsed.wrap_dist.right,
                aabb_rect.y1 + parsed.wrap_dist.bottom,
            ),
            wrap_kind: parsed.wrap_kind,
            wrap_text: parsed.wrap_text,
            dist: parsed.wrap_dist,
            polygon_pt: Arc::clone(&poly_arc),
        })
    } else {
        None
    };

    let placement = AnchorPlacement {
        node_id: parsed.node_id,
        rect: aabb_rect,
        behind_doc: parsed.behind_doc,
        allow_overlap: parsed.allow_overlap,
        wrap_polygon_pt: poly_arc,
        drawing: Some(Arc::new(drawing)),
    };
    (placement, obstacle)
}

pub(super) fn scale_drawing_style_extras(
    ex_mut: &mut crate::model::DrawingStyleExtras,
    scale_aff: Affine,
    sx: f64,
    sy: f64,
) {
    for sub in &mut ex_mut.subpaths {
        sub.path.apply_affine(scale_aff);
    }
    for ah in &mut ex_mut.arrowheads {
        ah.rect = Rect::new(
            ah.rect.x0 * sx,
            ah.rect.y0 * sy,
            ah.rect.x1 * sx,
            ah.rect.y1 * sy,
        );
        if let Some(vp) = &mut ah.vector_path {
            vp.apply_affine(scale_aff);
        }
    }
    if let Some(coeffs) = ex_mut.composite_textbox_transform.as_mut() {
        *coeffs = (scale_aff * Affine::new(*coeffs)).as_coeffs();
    } else if !ex_mut.composite_textbox_blocks.is_empty() {
        ex_mut.composite_textbox_transform = Some(scale_aff.as_coeffs());
    }
    if !ex_mut.ink_strokes.is_empty() {
        let mut strokes: Vec<InkStroke> = ex_mut.ink_strokes.to_vec();
        for stroke in &mut strokes {
            stroke.width_pt = (stroke.width_pt * sx.min(sy).abs()).clamp(0.25, 72.0);
            for pt in &mut stroke.points_pt {
                pt.0 *= sx;
                pt.1 *= sy;
            }
        }
        ex_mut.ink_strokes = Arc::from(strokes);
    }
}

pub(super) fn attach_ink_strokes_to_extras(
    style_extras: &mut Option<Arc<DrawingStyleExtras>>,
    ink_strokes: Arc<[InkStroke]>,
) {
    if ink_strokes.is_empty() {
        return;
    }
    let mut extras = style_extras.as_deref().cloned().unwrap_or_default();
    extras.ink_strokes = ink_strokes;
    *style_extras = Some(Arc::new(extras));
}

pub(super) fn scale_drawing_geometry_for_resize(drawing: &mut DrawingBox, sx: f64, sy: f64) {
    let scale_aff = Affine::scale_non_uniform(sx, sy);
    if let Some(vp) = &mut drawing.vector_path {
        vp.apply_affine(scale_aff);
    }
    if let Some(ex) = &mut drawing.style_extras {
        scale_drawing_style_extras(Arc::make_mut(ex), scale_aff, sx, sy);
    }
    if !drawing.diagram_shapes.is_empty() {
        let mut shapes: Vec<DiagramShapeBox> = drawing.diagram_shapes.to_vec();
        for ds in &mut shapes {
            ds.rect = Rect::new(
                ds.rect.x0 * sx,
                ds.rect.y0 * sy,
                ds.rect.x1 * sx,
                ds.rect.y1 * sy,
            );
            if let Some(vp) = &mut ds.vector_path {
                vp.apply_affine(scale_aff);
            }
            if let Some(img) = &mut ds.image
                && let Some(ir) = &mut img.unrotated_image_rect
            {
                *ir = Rect::new(ir.x0 * sx, ir.y0 * sy, ir.x1 * sx, ir.y1 * sy);
            }
            if let Some(ex) = &mut ds.style_extras {
                scale_drawing_style_extras(Arc::make_mut(ex), scale_aff, sx, sy);
            }
        }
        drawing.diagram_shapes = Arc::from(shapes);
    }
}

/// Computes available horizontal `[seg_x0, seg_x1]` line intervals in `col_x0..col_x1` at `[y0, y1]`.
pub(crate) fn available_segments_for_band(
    col_x0: f64,
    col_x1: f64,
    y0: f64,
    y1: f64,
    obstacles: &[WrapObstacle],
    compat: &CompatibilityProfile,
) -> Vec<(f64, f64)> {
    let mut blocked: Vec<(f64, f64)> = Vec::new();
    for obs in obstacles {
        if obs.wrap_kind == DrawingWrapKind::None {
            continue;
        }
        if y1 <= obs.outer_rect.y0 + 1e-4 || y0 >= obs.outer_rect.y1 - 1e-4 {
            continue;
        }
        collect_blocked_for_obstacle(col_x0, col_x1, y0, y1, obs, compat, &mut blocked);
    }
    if blocked.is_empty() {
        return vec![(col_x0, col_x1)];
    }
    blocked.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.total_cmp(&b.1)));

    let mut available = vec![(col_x0, col_x1)];
    for (bx0, bx1) in merge_intervals(blocked) {
        let mut next = Vec::with_capacity(available.len() + 1);
        for (sx0, sx1) in available {
            if bx1 <= sx0 + 1e-4 || bx0 >= sx1 - 1e-4 {
                next.push((sx0, sx1));
            } else {
                if bx0 > sx0 + 1.0 {
                    next.push((sx0, bx0));
                }
                if bx1 < sx1 - 1.0 {
                    next.push((bx1, sx1));
                }
            }
        }
        available = next;
    }
    available
}

/// Returns the nearest bottom Y strictly below `y0` among active overlapping obstacles.
pub(crate) fn next_obstacle_clear_y(y0: f64, y1: f64, obstacles: &[WrapObstacle]) -> Option<f64> {
    let mut min_next: Option<f64> = None;
    for obs in obstacles {
        if obs.wrap_kind == DrawingWrapKind::None {
            continue;
        }
        if y1 > obs.outer_rect.y0 + 1e-4 && y0 < obs.outer_rect.y1 - 1e-4 {
            let clear = obs.outer_rect.y1;
            if clear > y0 + 0.1 {
                min_next = Some(min_next.map_or(clear, |prev| prev.min(clear)));
            }
        }
    }
    min_next
}

pub(super) fn collect_blocked_for_obstacle(
    col_x0: f64,
    col_x1: f64,
    y0: f64,
    y1: f64,
    obs: &WrapObstacle,
    compat: &CompatibilityProfile,
    out: &mut Vec<(f64, f64)>,
) {
    let raw_spans: Vec<(f64, f64)> = match obs.wrap_kind {
        DrawingWrapKind::None => return,
        DrawingWrapKind::TopAndBottom => {
            out.push((col_x0, col_x1));
            return;
        }
        DrawingWrapKind::Square => vec![(obs.outer_rect.x0, obs.outer_rect.x1)],
        DrawingWrapKind::Tight => {
            if obs.polygon_pt.len() >= 3 {
                let mut spans = polygon_band_intervals(&obs.polygon_pt, y0, y1);
                if spans.is_empty() {
                    vec![(obs.outer_rect.x0, obs.outer_rect.x1)]
                } else {
                    let min_x = spans.iter().map(|s| s.0).fold(f64::INFINITY, f64::min);
                    let max_x = spans.iter().map(|s| s.1).fold(f64::NEG_INFINITY, f64::max);
                    spans.clear();
                    spans.push((min_x - obs.dist.left, max_x + obs.dist.right));
                    spans
                }
            } else {
                vec![(obs.outer_rect.x0, obs.outer_rect.x1)]
            }
        }
        DrawingWrapKind::Through => {
            if obs.polygon_pt.len() >= 3 {
                let spans = polygon_band_intervals(&obs.polygon_pt, y0, y1);
                if spans.is_empty() {
                    vec![(obs.outer_rect.x0, obs.outer_rect.x1)]
                } else {
                    merge_intervals(
                        spans
                            .into_iter()
                            .map(|(a, b)| (a - obs.dist.left, b + obs.dist.right))
                            .collect(),
                    )
                }
            } else {
                vec![(obs.outer_rect.x0, obs.outer_rect.x1)]
            }
        }
    };

    if raw_spans.is_empty() {
        return;
    }
    let min_l = raw_spans.iter().map(|s| s.0).fold(f64::INFINITY, f64::min);
    let max_r = raw_spans
        .iter()
        .map(|s| s.1)
        .fold(f64::NEG_INFINITY, f64::max);

    match obs.wrap_text {
        DrawingWrapText::BothSides => out.extend(raw_spans),
        DrawingWrapText::Left => out.push((min_l, col_x1)),
        DrawingWrapText::Right => out.push((col_x0, max_r)),
        DrawingWrapText::Largest => {
            let left_w = (min_l - col_x0).max(0.0);
            let right_w = (col_x1 - max_r).max(0.0);
            let pick_left = if (left_w - right_w).abs() < 0.01 {
                compat.applies(CompatibilityRule::LargestWrapTieLeft)
            } else {
                left_w > right_w
            };
            if pick_left {
                out.push((min_l, col_x1));
            } else {
                out.push((col_x0, max_r));
            }
        }
    }
}

pub(super) fn polygon_band_intervals(poly: &[Point], y0: f64, y1: f64) -> Vec<(f64, f64)> {
    let band_h = (y1 - y0).max(0.5);
    let eps = (band_h * 0.05).min(0.25);
    let ys = [y0 + eps, y0 + 0.5 * band_h, y1 - eps];
    let mut intervals = Vec::new();
    for y in ys {
        let mut xs = Vec::new();
        for idx in 0..poly.len() {
            let p0 = poly[idx];
            let p1 = poly[(idx + 1) % poly.len()];
            let crosses = (p0.y <= y && p1.y > y) || (p1.y <= y && p0.y > y);
            if crosses && (p1.y - p0.y).abs() > 1e-9 {
                let x = p0.x + (y - p0.y) * (p1.x - p0.x) / (p1.y - p0.y);
                xs.push(x);
            }
        }
        xs.sort_by(f64::total_cmp);
        for pair in xs.as_chunks::<2>().0 {
            if pair[1] > pair[0] + 1e-4 {
                intervals.push((pair[0], pair[1]));
            }
        }
    }
    merge_intervals(intervals)
}

pub(super) fn merge_intervals(mut intervals: Vec<(f64, f64)>) -> Vec<(f64, f64)> {
    if intervals.is_empty() {
        return intervals;
    }
    intervals.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.total_cmp(&b.1)));
    let mut merged = Vec::with_capacity(intervals.len());
    let mut cur = intervals[0];
    for &(a, b) in &intervals[1..] {
        if a <= cur.1 + 1e-4 {
            cur.1 = cur.1.max(b);
        } else {
            merged.push(cur);
            cur = (a, b);
        }
    }
    merged.push(cur);
    merged
}

pub(super) fn resolve_common_drawing<'a, 'b>(
    drawing_id: NodeId,
    container: &'a OoxmlElement,
    part_id: &PartId,
    pkg: Option<&OoxmlPackage>,
    theme: &ThemeCatalog,
    mut opts: DrawingResolveOptions<'a, 'b>,
) -> Option<CommonDrawingSpec<'a>> {
    let mut cx_emu = attr_opt_i64(find_child_local(container, "extent"), "cx");
    let mut cy_emu = attr_opt_i64(find_child_local(container, "extent"), "cy");

    let (eff_left, eff_top, eff_right, eff_bottom) =
        parse_effect_extent(find_child_local(container, "effectExtent"));

    let wpc_el = find_descendant_named(container, "wpc");
    let wgp_el = if wpc_el.is_none() {
        find_descendant_named(container, "wgp")
    } else {
        None
    };
    let is_composite = wpc_el.is_some() || wgp_el.is_some();

    let sp_pr = if is_composite {
        None
    } else {
        find_descendant_named(container, "spPr")
    };
    let xfrm = sp_pr.and_then(|sp| find_child_local(sp, "xfrm"));
    if cx_emu.is_none() || cy_emu.is_none() {
        let ext = xfrm.and_then(|x| find_child_local(x, "ext")).or_else(|| {
            wgp_el
                .and_then(|g| find_child_local(g, "grpSpPr"))
                .and_then(|gp| find_child_local(gp, "xfrm"))
                .and_then(|x| find_child_local(x, "ext"))
        });
        if cx_emu.is_none() {
            cx_emu = attr_opt_i64(ext, "cx");
        }
        if cy_emu.is_none() {
            cy_emu = attr_opt_i64(ext, "cy");
        }
    }

    let rotation_deg = xfrm
        .and_then(|x| attr_opt_i64(Some(x), "rot"))
        .map_or(0.0, |v| {
            let deg = Angle60k(v as i32).to_degrees();
            if deg.is_finite() { deg } else { 0.0 }
        });
    let flip_h = xfrm.is_some_and(|x| attr_bool(x, "flipH"));
    let flip_v = xfrm.is_some_and(|x| attr_bool(x, "flipV"));

    let blip_fill = if is_composite {
        None
    } else {
        find_descendant_named(container, "blipFill")
    };
    let blip = blip_fill.and_then(|bf| find_child_local(bf, "blip"));
    let src_rect = blip_fill.and_then(|bf| find_child_local(bf, "srcRect"));
    let crop = parse_src_rect(src_rect);
    let opacity = parse_blip_opacity(blip);
    let image_effects = blip.and_then(|b| {
        let parsed = parse_blip_effects(b, theme);
        (!parsed.is_identity()).then(|| Box::new(parsed))
    });

    let (embed_rel_id, natural_media_pt) = resolve_blip_and_media(
        blip,
        part_id,
        pkg,
        opts.preprobed_media,
        opts.strict_sandbox_media,
    );
    let explicit_extent_pt = cx_emu.zip(cy_emu).and_then(|(cx, cy)| {
        let w = cx as f64 / EMU_PER_PT;
        let h = cy as f64 / EMU_PER_PT;
        (w > 0.0 && h > 0.0).then_some((w, h))
    });
    let ink_resolved =
        resolve_ink_strokes_for_container(container, part_id, pkg, explicit_extent_pt);
    let ink_natural_pt = ink_resolved.as_ref().map(|p| (p.width_pt, p.height_pt));
    let (mut unrotated_w, mut unrotated_h) =
        resolve_extent_dimensions(cx_emu, cy_emu, natural_media_pt.or(ink_natural_pt), crop);
    if let Some(w) = opts.anchor_extent_override.0 {
        unrotated_w = w;
    }
    if let Some(h) = opts.anchor_extent_override.1 {
        unrotated_h = h;
    }

    let shape_node = if is_composite {
        None
    } else {
        find_descendant_named(container, "wsp")
            .or_else(|| find_descendant_named(container, "cxnSp"))
    };
    let style_el = shape_node.and_then(|s| find_child_local(s, "style"));
    let appearance = sp_pr.map_or_else(ShapeAppearance::default, |sp| {
        resolve_shape_appearance(sp, style_el, part_id, theme, None)
    });

    let shape_spec = sp_pr.and_then(parse_shape_spec);
    let (linked_txbx_id, linked_txbx_seq) = resolve_linked_textbox_meta(container, part_id, pkg);

    let body_pr_for_warp = if is_composite {
        None
    } else {
        shape_node
            .and_then(|wsp| find_child_local(wsp, "bodyPr"))
            .or_else(|| find_descendant_named(container, "bodyPr"))
    };
    let text_warp = body_pr_for_warp.and_then(parse_prst_tx_warp).map(Arc::new);

    let (textbox_blocks, has_overflow) = if is_composite {
        (Arc::from([]), false)
    } else {
        let (blocks, overflow, exp_w, exp_h) = resolve_textbox_blocks_expanded(
            container,
            unrotated_w,
            unrotated_h,
            opts.textbox_depth,
            &mut opts.layout_tbx,
        );
        unrotated_w = exp_w;
        unrotated_h = exp_h;
        if blocks.is_empty() {
            let (d_blocks, d_overflow, d_w, d_h) = resolve_dml_txbody_blocks_expanded(
                container,
                part_id,
                drawing_id,
                unrotated_w,
                unrotated_h,
                theme,
                opts.measurer,
            );
            unrotated_w = d_w;
            unrotated_h = d_h;
            (d_blocks, d_overflow)
        } else {
            (blocks, overflow)
        }
    };
    let diagram_shapes = if is_composite {
        resolve_composite_vector_shapes(
            wpc_el,
            wgp_el,
            &mut CompositeCtx {
                part_id,
                theme,
                measurer: opts.measurer,
                textbox_depth: opts.textbox_depth,
                layout_tbx: opts.layout_tbx,
            },
            unrotated_w,
            unrotated_h,
        )
    } else if let Some(pkg_ref) = pkg
        && let Some(chart_el) = find_chart_element_mce(container, pkg_ref, part_id)
    {
        crate::chart::resolve_chart_diagram_shapes(
            pkg_ref,
            part_id,
            drawing_id,
            chart_el,
            Rect::new(0.0, 0.0, unrotated_w, unrotated_h),
            theme,
            opts.measurer,
        )
    } else {
        resolve_smartart_diagram_shapes(SmartArtResolveCtx {
            pkg,
            part_id,
            drawing_id,
            local_rect: Rect::new(0.0, 0.0, unrotated_w, unrotated_h),
            theme,
            measurer: opts.measurer,
            textbox_depth: opts.textbox_depth,
            layout_tbx: opts.layout_tbx,
        })
    };
    let attachment_card = resolve_drawing_attachment_card(
        pkg,
        part_id,
        drawing_id,
        Rect::new(0.0, 0.0, unrotated_w, unrotated_h),
        opts.measurer,
    );

    Some(CommonDrawingSpec {
        unrotated_w,
        unrotated_h,
        eff_left,
        eff_top,
        eff_right,
        eff_bottom,
        rotation_deg,
        flip_h,
        flip_v,
        opacity,
        crop,
        embed_rel_id,
        shape_spec,
        appearance,
        textbox_blocks,
        linked_txbx_id,
        linked_txbx_seq,
        has_overflow,
        image_effects,
        diagram_shapes,
        attachment_card,
        text_warp,
        ink_strokes: ink_resolved.map_or_else(|| Arc::from([]), |p| Arc::from(p.strokes)),
    })
}

pub(super) fn compute_sp_tree_root_transform(
    sp_tree: &OoxmlElement,
    canvas_w_pt: f64,
    canvas_h_pt: f64,
) -> (CompositeTransform, bool) {
    let xfrm = find_child_local(sp_tree, "grpSpPr").and_then(|gp| find_child_local(gp, "xfrm"));
    let ext = xfrm.and_then(|x| find_child_local(x, "ext"));
    let ch_ext = xfrm.and_then(|x| find_child_local(x, "chExt"));
    let cx = attr_opt_i64(ext, "cx").unwrap_or(0) as f64;
    let cy = attr_opt_i64(ext, "cy").unwrap_or(0) as f64;
    let chcx = attr_opt_i64(ch_ext, "cx").unwrap_or(0) as f64;
    let chcy = attr_opt_i64(ch_ext, "cy").unwrap_or(0) as f64;

    if canvas_w_pt > 0.0 && canvas_h_pt > 0.0 {
        let src_w = if cx > 0.0 { cx } else { chcx };
        let src_h = if cy > 0.0 { cy } else { chcy };
        if src_w > 0.0 && src_h > 0.0 {
            return (
                CompositeTransform {
                    emu_to_pt: Affine::scale_non_uniform(canvas_w_pt / src_w, canvas_h_pt / src_h),
                    ..CompositeTransform::default()
                },
                true,
            );
        }
    }
    (CompositeTransform::default(), false)
}
