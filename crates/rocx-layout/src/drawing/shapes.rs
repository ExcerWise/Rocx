use super::{
    Affine, Angle60k, Arc, CompositeCtx, CompositeTextboxOutput, CompositeTransform,
    DiagramShapeBox, DiagramShapeImage, DmlTextStyleDefaults, DmlTxBodyArgs, DspDrawingResolveCtx,
    GroupResolvedFill, MAX_COMPOSITE_DEPTH, MAX_COMPOSITE_SHAPES, OoxmlElement, OoxmlNode, PartId,
    Rect, ShapeStrokeDash, ThemeCatalog, apply_arrowheads_to_geom, attr_bool, attr_opt_i64,
    attr_str, build_shape_geometry_paths, build_style_extras_if_needed,
    compute_sp_tree_root_transform, extract_wsp_txbx_runs, find_child_local, find_svg_blip_rel_id,
    first_color_of_shape_fill, parse_blip_effects, parse_blip_opacity, parse_prst_tx_warp,
    parse_shape_spec, parse_sp_blip_fill, parse_src_rect, resolve_color_rgba_ex,
    resolve_dml_txbody_blocks_with_defaults, resolve_drawingml_color, resolve_fill_and_stroke_full,
    resolve_group_fill_only, resolve_shape_appearance, resolve_textbox_blocks_for_wsp,
};

pub(super) fn diagram_shapes_union_bounds(shapes: &[DiagramShapeBox]) -> Option<Rect> {
    let mut union: Option<Rect> = None;
    for s in shapes {
        if !s.rect.x0.is_finite()
            || !s.rect.y0.is_finite()
            || !s.rect.x1.is_finite()
            || !s.rect.y1.is_finite()
        {
            continue;
        }
        union = Some(match union {
            Some(acc) => acc.union(s.rect),
            None => s.rect,
        });
    }
    union
}

pub(crate) fn resolve_dsp_drawing_shapes<'a, 'b>(
    drawing_root: &OoxmlElement,
    ctx_in: DspDrawingResolveCtx<'a, 'b>,
) -> Arc<[DiagramShapeBox]> {
    let sp_tree = find_child_local(drawing_root, "spTree").unwrap_or(drawing_root);
    let (root_tx, has_explicit_ext) =
        compute_sp_tree_root_transform(sp_tree, ctx_in.canvas_w_pt, ctx_in.canvas_h_pt);
    let mut ctx = CompositeCtx {
        part_id: ctx_in.part_id,
        theme: ctx_in.theme,
        measurer: ctx_in.measurer,
        textbox_depth: ctx_in.textbox_depth,
        layout_tbx: ctx_in.layout_tbx,
    };
    let mut out = Vec::new();
    collect_wgp_shapes(sp_tree, root_tx, true, 0, None, &mut ctx, &mut out);
    if !has_explicit_ext
        && ctx_in.canvas_w_pt > 1.0
        && ctx_in.canvas_h_pt > 1.0
        && let Some(bounds) = diagram_shapes_union_bounds(&out)
        && bounds.width() > 1.0
        && bounds.height() > 1.0
        && (bounds.x0 < -1.0
            || bounds.y0 < -1.0
            || bounds.x1 > ctx_in.canvas_w_pt + 1.0
            || bounds.y1 > ctx_in.canvas_h_pt + 1.0)
    {
        let sx = ctx_in.canvas_w_pt / bounds.width();
        let sy = ctx_in.canvas_h_pt / bounds.height();
        let scaled_tx = CompositeTransform {
            emu_to_pt: Affine::scale_non_uniform(sx, sy)
                * Affine::translate((-bounds.x0, -bounds.y0))
                * root_tx.emu_to_pt,
            ..root_tx
        };
        out.clear();
        collect_wgp_shapes(sp_tree, scaled_tx, true, 0, None, &mut ctx, &mut out);
    }
    Arc::from(out)
}

pub(super) fn resolve_composite_vector_shapes<'a, 'b>(
    wpc_el: Option<&OoxmlElement>,
    wgp_el: Option<&OoxmlElement>,
    ctx: &mut CompositeCtx<'a, 'b>,
    canvas_w_pt: f64,
    canvas_h_pt: f64,
) -> Arc<[DiagramShapeBox]> {
    let mut out = Vec::new();
    let root_tx = CompositeTransform::default();

    if let Some(wpc) = wpc_el {
        let bg_fill = find_child_local(wpc, "bg").and_then(|bg| {
            if find_child_local(bg, "noFill").is_some() {
                None
            } else {
                find_child_local(bg, "solidFill")
                    .and_then(|sf| resolve_drawingml_color(sf, ctx.theme))
            }
        });
        let (_, _, whole_stroke, whole_stroke_w, whole_dash) = find_child_local(wpc, "whole")
            .map_or((None, None, None, 0.0, ShapeStrokeDash::Solid), |whole| {
                resolve_fill_and_stroke_full(whole, ctx.part_id, ctx.theme)
            });
        if bg_fill.is_some() || (whole_stroke.is_some() && whole_stroke_w > 0.0) {
            out.push(DiagramShapeBox {
                rect: Rect::new(0.0, 0.0, canvas_w_pt.max(0.0), canvas_h_pt.max(0.0)),
                vector_path: None,
                fill_color: bg_fill,
                stroke_color: whole_stroke,
                stroke_width_pt: whole_stroke_w,
                stroke_dash: whole_dash,
                runs: Vec::new(),
                image: None,
                shape_fill: None,
                text_warp: None,
                style_extras: None,
            });
        }
        collect_composite_child_shapes(wpc, root_tx, 0, None, ctx, &mut out);
    } else if let Some(wgp) = wgp_el {
        collect_wgp_shapes(wgp, root_tx, true, 0, None, ctx, &mut out);
    }

    Arc::from(out)
}

pub(super) fn collect_composite_child_shapes<'a, 'b>(
    parent: &OoxmlElement,
    tx: CompositeTransform,
    depth: usize,
    grp_fill: Option<&GroupResolvedFill>,
    ctx: &mut CompositeCtx<'a, 'b>,
    out: &mut Vec<DiagramShapeBox>,
) {
    if depth >= MAX_COMPOSITE_DEPTH || out.len() >= MAX_COMPOSITE_SHAPES {
        return;
    }
    for child in &parent.children {
        if out.len() >= MAX_COMPOSITE_SHAPES {
            break;
        }
        let OoxmlNode::Element(ce) = child else {
            continue;
        };
        match ce.local_name.as_ref() {
            "wsp" | "sp" | "cxnSp" => {
                resolve_composite_wsp_into(ce, tx, grp_fill, ctx, out);
            }
            "pic" => {
                if let Some(pic_shape) = resolve_composite_pic(ce, ctx.part_id, tx, ctx.theme) {
                    out.push(pic_shape);
                }
            }
            "wgp" | "grpSp" => {
                collect_wgp_shapes(ce, tx, false, depth + 1, grp_fill, ctx, out);
            }
            _ => {}
        }
    }
}

pub(super) fn collect_wgp_shapes<'a, 'b>(
    wgp: &OoxmlElement,
    parent: CompositeTransform,
    is_root_group: bool,
    depth: usize,
    parent_fill: Option<&GroupResolvedFill>,
    ctx: &mut CompositeCtx<'a, 'b>,
    out: &mut Vec<DiagramShapeBox>,
) {
    if depth >= MAX_COMPOSITE_DEPTH || out.len() >= MAX_COMPOSITE_SHAPES {
        return;
    }
    let grp_sp_pr = find_child_local(wgp, "grpSpPr");
    let xfrm = grp_sp_pr.and_then(|gp| find_child_local(gp, "xfrm"));
    let off = xfrm.and_then(|x| find_child_local(x, "off"));
    let ext = xfrm.and_then(|x| find_child_local(x, "ext"));
    let ch_off = xfrm.and_then(|x| find_child_local(x, "chOff"));
    let ch_ext = xfrm.and_then(|x| find_child_local(x, "chExt"));

    let gx = if is_root_group {
        0.0
    } else {
        attr_opt_i64(off, "x").unwrap_or(0) as f64
    };
    let gy = if is_root_group {
        0.0
    } else {
        attr_opt_i64(off, "y").unwrap_or(0) as f64
    };
    let cx = attr_opt_i64(ext, "cx").unwrap_or(0) as f64;
    let cy = attr_opt_i64(ext, "cy").unwrap_or(0) as f64;
    let chx = attr_opt_i64(ch_off, "x").unwrap_or(0) as f64;
    let chy = attr_opt_i64(ch_off, "y").unwrap_or(0) as f64;
    let chcx = attr_opt_i64(ch_ext, "cx").unwrap_or(0) as f64;
    let chcy = attr_opt_i64(ch_ext, "cy").unwrap_or(0) as f64;

    let gsx = if cx > 0.0 && chcx > 0.0 {
        cx / chcx
    } else {
        1.0
    };
    let gsy = if cy > 0.0 && chcy > 0.0 {
        cy / chcy
    } else {
        1.0
    };
    let map_children = Affine::translate((gx, gy))
        * Affine::scale_non_uniform(gsx, gsy)
        * Affine::translate((-chx, -chy));

    let rot_deg = xfrm
        .and_then(|x| attr_opt_i64(Some(x), "rot"))
        .map_or(0.0, |v| {
            let deg = Angle60k(v as i32).to_degrees();
            if deg.is_finite() { deg } else { 0.0 }
        });
    let flip_h = xfrm.is_some_and(|x| attr_bool(x, "flipH"));
    let flip_v = xfrm.is_some_and(|x| attr_bool(x, "flipV"));
    let box_w = if cx > 0.0 { cx } else { chcx.max(0.0) };
    let box_h = if cy > 0.0 { cy } else { chcy.max(0.0) };
    let local_group = if rot_deg.abs() > 1e-6 || flip_h || flip_v {
        let gcx = gx + 0.5 * box_w;
        let gcy = gy + 0.5 * box_h;
        Affine::translate((gcx, gcy))
            * Affine::rotate(rot_deg.to_radians())
            * Affine::scale_non_uniform(
                if flip_h { -1.0 } else { 1.0 },
                if flip_v { -1.0 } else { 1.0 },
            )
            * Affine::translate((-gcx, -gcy))
            * map_children
    } else {
        map_children
    };

    let child_tx = CompositeTransform {
        emu_to_pt: parent.emu_to_pt * local_group,
        net_rot_deg: parent.net_rot_deg + rot_deg,
        net_flip_h: parent.net_flip_h ^ flip_h,
        net_flip_v: parent.net_flip_v ^ flip_v,
    };

    let resolved_grp_fill =
        grp_sp_pr.and_then(|gp| resolve_group_fill_only(gp, ctx.part_id, ctx.theme, parent_fill));
    let next_fill = resolved_grp_fill.as_ref().or(parent_fill);
    collect_composite_child_shapes(wgp, child_tx, depth, next_fill, ctx, out);
}

pub(super) fn resolve_composite_pic(
    pic: &OoxmlElement,
    part_id: &PartId,
    tx: CompositeTransform,
    theme: &ThemeCatalog,
) -> Option<DiagramShapeBox> {
    let sp_pr = find_child_local(pic, "spPr")?;
    let xfrm = find_child_local(sp_pr, "xfrm")?;
    let off = find_child_local(xfrm, "off")?;
    let ext = find_child_local(xfrm, "ext")?;

    let x = attr_opt_i64(Some(off), "x")? as f64;
    let y = attr_opt_i64(Some(off), "y")? as f64;
    let cx = attr_opt_i64(Some(ext), "cx")?.max(0) as f64;
    let cy = attr_opt_i64(Some(ext), "cy")?.max(0) as f64;

    let rect = tx.map_rect_aabb(x, y, cx, cy);
    if !rect.x0.is_finite() || !rect.y0.is_finite() || rect.width() <= 0.0 || rect.height() <= 0.0 {
        return None;
    }

    let blip_fill = find_child_local(pic, "blipFill")?;
    let blip = find_child_local(blip_fill, "blip")?;
    let embed_rel_id = find_svg_blip_rel_id(blip)
        .map(Arc::<str>::from)
        .or_else(|| attr_str(blip, "embed").map(Arc::<str>::from))?;
    let crop = parse_src_rect(find_child_local(blip_fill, "srcRect"));
    let opacity = parse_blip_opacity(Some(blip));
    let image_effects = {
        let parsed = parse_blip_effects(blip, theme);
        (!parsed.is_identity()).then_some(parsed)
    };

    let rotation_deg = tx.net_rot_deg
        + attr_opt_i64(Some(xfrm), "rot").map_or(0.0, |v| {
            let deg = Angle60k(v as i32).to_degrees();
            if deg.is_finite() { deg } else { 0.0 }
        });
    let flip_h = tx.net_flip_h ^ attr_bool(xfrm, "flipH");
    let flip_v = tx.net_flip_v ^ attr_bool(xfrm, "flipV");
    let app = resolve_shape_appearance(sp_pr, find_child_local(pic, "style"), part_id, theme, None);
    let style_extras = build_style_extras_if_needed(
        &app,
        Vec::new(),
        Vec::new(),
        CompositeTextboxOutput::default(),
    );

    Some(DiagramShapeBox {
        rect,
        vector_path: None,
        fill_color: app.fill_color,
        stroke_color: app.stroke_color,
        stroke_width_pt: app.stroke_width_pt,
        stroke_dash: app.stroke_dash,
        runs: Vec::new(),
        image: Some(Box::new(DiagramShapeImage {
            embed_rel_id,
            source_part_id: Some(part_id.clone()),
            crop,
            opacity,
            rotation_deg,
            flip_h,
            flip_v,
            image_effects,
            unrotated_image_rect: None,
        })),
        shape_fill: app.shape_fill,
        text_warp: None,
        style_extras,
    })
}

pub(super) fn compute_textbox_affine(
    local_rect: Rect,
    map_affine: Affine,
    tx: CompositeTransform,
    rot_deg: f64,
) -> [f64; 6] {
    let c_local = local_rect.center();
    let c_world = map_affine * c_local;
    let eff_rot_deg = if tx.net_flip_h ^ tx.net_flip_v {
        tx.net_rot_deg - rot_deg
    } else {
        tx.net_rot_deg + rot_deg
    };
    let text_affine = Affine::translate((c_world.x, c_world.y))
        * Affine::rotate(eff_rot_deg.to_radians())
        * Affine::translate((-c_local.x, -c_local.y));
    text_affine.as_coeffs()
}

pub(super) fn resolve_tx_xfrm_or_shape(
    tx_xfrm: Option<&OoxmlElement>,
    tx: CompositeTransform,
    fallback_local: Rect,
    fallback_map: Affine,
    fallback_rot: f64,
) -> (Rect, Affine, f64) {
    let Some(xfrm) = tx_xfrm else {
        return (fallback_local, fallback_map, fallback_rot);
    };
    let Some(off) = find_child_local(xfrm, "off") else {
        return (fallback_local, fallback_map, fallback_rot);
    };
    let Some(ext) = find_child_local(xfrm, "ext") else {
        return (fallback_local, fallback_map, fallback_rot);
    };
    let (Some(x), Some(y), Some(cx), Some(cy)) = (
        attr_opt_i64(Some(off), "x").map(|v| v as f64),
        attr_opt_i64(Some(off), "y").map(|v| v as f64),
        attr_opt_i64(Some(ext), "cx").map(|v| v.max(0) as f64),
        attr_opt_i64(Some(ext), "cy").map(|v| v.max(0) as f64),
    ) else {
        return (fallback_local, fallback_map, fallback_rot);
    };
    let (eff_sx, eff_sy) = tx.axis_scales_pt();
    let tw = cx * eff_sx;
    let th = cy * eff_sy;
    if tw <= 0.0 || th <= 0.0 {
        return (fallback_local, fallback_map, fallback_rot);
    }
    let tx_rot = attr_opt_i64(Some(xfrm), "rot").map_or(0.0, |v| {
        let deg = Angle60k(v as i32).to_degrees();
        if deg.is_finite() { deg } else { 0.0 }
    });
    let tx_local = Rect::new(0.0, 0.0, tw, th);
    let tx_map = tx.transform_pt_delta_scale(x, y, cx, cy, tw, th);
    (tx_local, tx_map, tx_rot)
}

pub(super) fn resolve_style_text_defaults(
    style_el: Option<&OoxmlElement>,
    theme: &ThemeCatalog,
) -> DmlTextStyleDefaults {
    let Some(font_ref) = style_el.and_then(|st| find_child_local(st, "fontRef")) else {
        return DmlTextStyleDefaults::default();
    };
    let color = resolve_color_rgba_ex(font_ref, theme, None).map(|(c, _)| c);
    let font_family = match attr_str(font_ref, "idx") {
        Some("major") => theme.resolve_font("+mj-lt").map(str::to_owned),
        Some("minor") => theme.resolve_font("+mn-lt").map(str::to_owned),
        _ => None,
    };
    DmlTextStyleDefaults { color, font_family }
}

pub(super) fn resolve_composite_wsp_into<'a, 'b>(
    wsp: &OoxmlElement,
    tx: CompositeTransform,
    grp_fill: Option<&GroupResolvedFill>,
    ctx: &mut CompositeCtx<'a, 'b>,
    out: &mut Vec<DiagramShapeBox>,
) {
    let Some(sp_pr) = find_child_local(wsp, "spPr") else {
        return;
    };
    let Some(xfrm) = find_child_local(sp_pr, "xfrm") else {
        return;
    };
    let Some(off) = find_child_local(xfrm, "off") else {
        return;
    };
    let Some(ext) = find_child_local(xfrm, "ext") else {
        return;
    };

    let (Some(x), Some(y), Some(cx), Some(cy)) = (
        attr_opt_i64(Some(off), "x").map(|v| v as f64),
        attr_opt_i64(Some(off), "y").map(|v| v as f64),
        attr_opt_i64(Some(ext), "cx").map(|v| v.max(0) as f64),
        attr_opt_i64(Some(ext), "cy").map(|v| v.max(0) as f64),
    ) else {
        return;
    };

    let (eff_sx, eff_sy) = tx.axis_scales_pt();
    let w_pt = cx * eff_sx;
    let h_pt = cy * eff_sy;
    let child_rect = tx.map_rect_aabb(x, y, cx, cy);
    if !child_rect.x0.is_finite()
        || !child_rect.y0.is_finite()
        || !child_rect.x1.is_finite()
        || !child_rect.y1.is_finite()
        || w_pt < 0.0
        || h_pt < 0.0
        || (w_pt <= 0.0 && h_pt <= 0.0)
    {
        return;
    }

    let rot_deg = attr_opt_i64(Some(xfrm), "rot").map_or(0.0, |v| {
        let deg = Angle60k(v as i32).to_degrees();
        if deg.is_finite() { deg } else { 0.0 }
    });
    let flip_h = attr_bool(xfrm, "flipH");
    let flip_v = attr_bool(xfrm, "flipV");

    let style_el = find_child_local(wsp, "style");
    let mut app = resolve_shape_appearance(sp_pr, style_el, ctx.part_id, ctx.theme, grp_fill);
    if app.shape_fill.is_none()
        && let Some(bf) = find_child_local(wsp, "blipFill")
    {
        app.shape_fill = parse_sp_blip_fill(bf, ctx.part_id).map(Box::new);
    }
    let has_stroke =
        (app.stroke_color.is_some() || app.stroke_fill.is_some()) && app.stroke_width_pt > 0.0;
    if (w_pt <= 0.0 || h_pt <= 0.0) && !has_stroke {
        return;
    }
    let txbx_content =
        find_child_local(wsp, "txbx").and_then(|t| find_child_local(t, "txbxContent"));
    if app.fill_color.is_none()
        && app.shape_fill.is_none()
        && !has_stroke
        && txbx_content.is_none()
        && find_child_local(wsp, "txBody").is_none()
    {
        return;
    }

    let shape_spec = parse_shape_spec(sp_pr);
    let local_rect = Rect::new(0.0, 0.0, w_pt, h_pt);
    let map_affine = tx.transform_pt_delta_scale(x, y, cx, cy, w_pt, h_pt);
    let (mut vector_path, mut subpaths) = shape_spec.as_ref().map_or((None, Vec::new()), |spec| {
        let (vp, mut subs) = build_shape_geometry_paths(spec, local_rect, rot_deg, flip_h, flip_v);
        let mapped_vp = vp.map(|mut p| {
            p.apply_affine(map_affine);
            p
        });
        for sub in &mut subs {
            sub.path.apply_affine(map_affine);
        }
        (mapped_vp, subs)
    });

    let eff_stroke_rgb = app
        .stroke_color
        .or_else(|| first_color_of_shape_fill(app.stroke_fill.as_ref()));
    let arrow_heads = apply_arrowheads_to_geom(
        &mut vector_path,
        &mut subpaths,
        app.ln_el,
        eff_stroke_rgb,
        app.stroke_width_pt,
    );

    let dml_tx_body = find_child_local(wsp, "txBody");
    let mut tbx_out = CompositeTextboxOutput::default();
    if txbx_content.is_some() && ctx.layout_tbx.is_some() {
        let (blks, _, eff_w, eff_h) =
            resolve_textbox_blocks_for_wsp(wsp, w_pt, h_pt, ctx.textbox_depth, &mut ctx.layout_tbx);
        if !blks.is_empty() {
            tbx_out.blocks = blks;
            tbx_out.local_rect = Some(Rect::new(0.0, 0.0, eff_w, eff_h));
            tbx_out.transform = Some(compute_textbox_affine(local_rect, map_affine, tx, rot_deg));
        }
    } else if txbx_content.is_none()
        && let Some(tx_b) = dml_tx_body
    {
        let (tx_local_rect, tx_map_affine, tx_rot_deg) = resolve_tx_xfrm_or_shape(
            find_child_local(wsp, "txXfrm"),
            tx,
            local_rect,
            map_affine,
            rot_deg,
        );
        let defaults = resolve_style_text_defaults(style_el, ctx.theme);
        let (blks, _, eff_w, eff_h) = resolve_dml_txbody_blocks_with_defaults(DmlTxBodyArgs {
            tx_body: tx_b,
            part_id: ctx.part_id,
            drawing_id: wsp.id,
            shape_w: tx_local_rect.width(),
            shape_h: tx_local_rect.height(),
            theme: ctx.theme,
            measurer: ctx.measurer,
            defaults,
        });
        if !blks.is_empty() {
            tbx_out.blocks = blks;
            tbx_out.local_rect = Some(Rect::new(0.0, 0.0, eff_w, eff_h));
            tbx_out.transform = Some(compute_textbox_affine(
                tx_local_rect,
                tx_map_affine,
                tx,
                tx_rot_deg,
            ));
        }
    }

    let runs = if !tbx_out.blocks.is_empty() {
        Vec::new()
    } else if let (Some(content), Some(measurer)) = (txbx_content, ctx.measurer) {
        extract_wsp_txbx_runs(wsp, content, child_rect, ctx.part_id, measurer)
    } else {
        Vec::new()
    };

    let text_warp = find_child_local(wsp, "bodyPr")
        .and_then(parse_prst_tx_warp)
        .or_else(|| {
            dml_tx_body
                .and_then(|tb| find_child_local(tb, "bodyPr"))
                .and_then(parse_prst_tx_warp)
        })
        .map(Arc::new);
    let style_extras = build_style_extras_if_needed(&app, subpaths, Vec::new(), tbx_out);

    out.push(DiagramShapeBox {
        rect: child_rect,
        vector_path,
        fill_color: app.fill_color,
        stroke_color: app.stroke_color,
        stroke_width_pt: app.stroke_width_pt,
        stroke_dash: app.stroke_dash,
        runs,
        image: None,
        shape_fill: app.shape_fill,
        text_warp,
        style_extras,
    });
    for head in arrow_heads {
        if out.len() >= MAX_COMPOSITE_SHAPES {
            break;
        }
        out.push(head);
    }
}

pub(super) fn parse_twips_f64_opt(el: &OoxmlElement, attr: &str) -> Option<f64> {
    attr_str(el, attr)
        .and_then(crate::cascade::parse_twips_measure)
        .map(|tw| f64::from(tw) / 20.0)
}
