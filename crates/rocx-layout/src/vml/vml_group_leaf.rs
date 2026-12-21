use super::{
    Affine, Arc, CompositeTextboxOutput, CropRectFraction, DiagramShapeBox, DrawingBox,
    DrawingResolveOptions, MAX_DRAWING_EXTENT_PT, MAX_VML_GROUP_CHILDREN, MAX_VML_GROUP_DEPTH,
    OoxmlElement, OoxmlPackage, PartId, Rect, ResolvedVmlElements, ShapeStrokeDash, TextboxVAlign,
    VmlGroupCtx, VmlGroupTransform, VmlLeafSizeCtx, VmlResolvedShape, VmlShapetypeCatalog,
    VmlTextpathCtx, apply_arrowheads_with_specs, apply_shape_rect_transform, attr_ci, attr_str,
    build_style_extras_if_needed, build_vml_leaf_geometry, build_vml_textpath_blocks,
    find_primary_vml_element, is_vml_drawable_tag, is_vml_true, is_vml_watermark_shape,
    parse_css_length_pt, parse_css_props, parse_len_in_unit_space, parse_vml_anchors_with_fallback,
    parse_vml_arrows, parse_vml_coord_space, parse_vml_frac, parse_vml_rotation_and_flip,
    parse_vml_textbox, parse_vml_wrap_kind, resolve_vml_fill, resolve_vml_imagedata,
    resolve_vml_stroke,
};

pub(super) fn shape_rect_affine(rect: Rect, rot_deg: f64, flip_h: bool, flip_v: bool) -> Affine {
    if rot_deg.abs() <= 1e-6 && !flip_h && !flip_v {
        return Affine::IDENTITY;
    }
    let c = rect.center();
    let sx = if flip_h { -1.0 } else { 1.0 };
    let sy = if flip_v { -1.0 } else { 1.0 };
    Affine::translate((c.x, c.y))
        * Affine::rotate(rot_deg.to_radians())
        * Affine::scale_non_uniform(sx, sy)
        * Affine::translate((-c.x, -c.y))
}

pub(super) fn resolve_vml_group_root<'a, 'b>(
    pict: &'a OoxmlElement,
    group: &'a OoxmlElement,
    part_id: &'a PartId,
    pkg: Option<&'a OoxmlPackage>,
    opts: &mut DrawingResolveOptions<'a, 'b>,
    catalog: &mut VmlShapetypeCatalog<'a>,
) -> Option<VmlResolvedShape> {
    let props = parse_css_props(attr_str(group, "style").unwrap_or(""));
    let width_pt = props
        .get("width")
        .and_then(|v| parse_css_length_pt(v))
        .unwrap_or(144.0)
        .clamp(1.0, MAX_DRAWING_EXTENT_PT);
    let height_pt = props
        .get("height")
        .and_then(|v| parse_css_length_pt(v))
        .unwrap_or(72.0)
        .clamp(1.0, MAX_DRAWING_EXTENT_PT);
    let (rot_deg, flip_h, flip_v) = parse_vml_rotation_and_flip(&props);
    let local_rect = Rect::new(0.0, 0.0, width_pt, height_pt);
    let (origin, size) = parse_vml_coord_space(group, None)?;
    let root_xf = shape_rect_affine(local_rect, rot_deg, flip_h, flip_v);
    let coord_to_local = Affine::scale_non_uniform(width_pt / size.0, height_pt / size.1)
        * Affine::translate((-origin.0, -origin.1));
    let tx = VmlGroupTransform {
        coord_to_root: root_xf * coord_to_local,
        ux_to_pt: width_pt / size.0,
        uy_to_pt: height_pt / size.1,
        net_rot_deg: rot_deg,
        net_flip_h: flip_h,
        net_flip_v: flip_v,
    };
    let mut gctx = VmlGroupCtx {
        part_id,
        pkg,
        opts,
        catalog,
    };
    let mut diagram_shapes = Vec::new();
    collect_vml_group_children(group, tx, 0, &mut gctx, &mut diagram_shapes);
    if diagram_shapes.is_empty() {
        return None;
    }

    let behind_doc = props
        .get("z-index")
        .and_then(|z| z.trim().parse::<i64>().ok())
        .is_some_and(|z| z < 0);
    let (rel_h, coord_h, rel_v, coord_v) = parse_vml_anchors_with_fallback(group, &props, 0.0, 0.0);
    let wrap_kind = parse_vml_wrap_kind(group);
    let layout_in_cell = attr_ci(group, "allowincell").is_none_or(|v| {
        !matches!(v.trim().to_ascii_lowercase().as_str(), "f" | "false" | "0")
    });

    Some(VmlResolvedShape {
        unrotated_w: width_pt,
        unrotated_h: height_pt,
        behind_doc,
        layout_in_cell,
        rel_h,
        coord_h,
        rel_v,
        coord_v,
        wrap_kind,
        drawing: DrawingBox {
            node_id: pict.id,
            part_id: part_id.clone(),
            embed_rel_id: None,
            rect: local_rect,
            rotation_deg: rot_deg,
            flip_h,
            flip_v,
            opacity: 1.0,
            crop: CropRectFraction::default(),
            vector_path: None,
            fill_color: None,
            stroke_color: None,
            stroke_width_pt: 0.0,
            textbox_blocks: Arc::from([]),
            image_effects: None,
            stroke_dash: ShapeStrokeDash::Solid,
            linked_txbx_id: None,
            linked_txbx_seq: None,
            has_overflow: false,
            diagram_shapes: Arc::from(diagram_shapes),
            attachment_card: None,
            shape_fill: None,
            text_warp: None,
            style_extras: None,
        },
    })
}

pub(super) fn collect_vml_group_children<'a, 'b, 'c>(
    group: &'a OoxmlElement,
    tx: VmlGroupTransform,
    depth: usize,
    gctx: &mut VmlGroupCtx<'a, 'b, 'c>,
    out: &mut Vec<DiagramShapeBox>,
) {
    if depth >= MAX_VML_GROUP_DEPTH || out.len() >= MAX_VML_GROUP_CHILDREN {
        return;
    }
    for child in &group.children {
        if out.len() >= MAX_VML_GROUP_CHILDREN {
            break;
        }
        let Some(ce) = child.as_element() else {
            continue;
        };
        let tag = ce.local_name.as_ref();
        if tag == "group" {
            let props = parse_css_props(attr_str(ce, "style").unwrap_or(""));
            let cx = props
                .get("left")
                .or_else(|| props.get("margin-left"))
                .and_then(|v| parse_len_in_unit_space(v, tx.ux_to_pt))
                .unwrap_or(0.0);
            let cy = props
                .get("top")
                .or_else(|| props.get("margin-top"))
                .and_then(|v| parse_len_in_unit_space(v, tx.uy_to_pt))
                .unwrap_or(0.0);
            let cw = props
                .get("width")
                .and_then(|v| parse_len_in_unit_space(v, tx.ux_to_pt))
                .unwrap_or(0.0);
            let ch = props
                .get("height")
                .and_then(|v| parse_len_in_unit_space(v, tx.uy_to_pt))
                .unwrap_or(0.0);
            if cw.abs() < 1e-6 || ch.abs() < 1e-6 {
                continue;
            }
            let Some((origin, size)) = parse_vml_coord_space(ce, None) else {
                continue;
            };
            let (rot_deg, flip_h, flip_v) = parse_vml_rotation_and_flip(&props);
            let local_r = Rect::new(0.0, 0.0, cw, ch);
            let child_xf = shape_rect_affine(local_r, rot_deg, flip_h, flip_v);
            let c_to_local = Affine::scale_non_uniform(cw / size.0, ch / size.1)
                * Affine::translate((-origin.0, -origin.1));
            let c_to_parent = Affine::translate((cx, cy)) * child_xf * c_to_local;
            let eff_rot = if tx.net_flip_h ^ tx.net_flip_v {
                tx.net_rot_deg - rot_deg
            } else {
                tx.net_rot_deg + rot_deg
            };
            let sub_tx = VmlGroupTransform {
                coord_to_root: tx.coord_to_root * c_to_parent,
                ux_to_pt: tx.ux_to_pt * (cw / size.0),
                uy_to_pt: tx.uy_to_pt * (ch / size.1),
                net_rot_deg: eff_rot,
                net_flip_h: tx.net_flip_h ^ flip_h,
                net_flip_v: tx.net_flip_v ^ flip_v,
            };
            gctx.catalog.collect_subtree(ce, depth + 1);
            collect_vml_group_children(ce, sub_tx, depth + 1, gctx, out);
        } else if is_vml_drawable_tag(tag) {
            emit_vml_group_leaf(ce, tx, gctx, out);
        }
    }
}

pub(super) fn emit_vml_group_leaf<'a, 'b, 'c>(
    shape: &'a OoxmlElement,
    tx: VmlGroupTransform,
    gctx: &mut VmlGroupCtx<'a, 'b, 'c>,
    out: &mut Vec<DiagramShapeBox>,
) {
    let st = attr_ci(shape, "type").and_then(|t| gctx.catalog.resolve(t, gctx.pkg, gctx.part_id));
    let inh = ResolvedVmlElements::new(shape, st);
    let props = inh.merged_style_props(shape);
    let tag = shape.local_name.as_ref();

    let is_line_like = matches!(tag, "line" | "polyline" | "curve" | "arc");
    let has_img = crate::drawing::find_descendant_named(shape, "imagedata").is_some();
    let has_tp = inh.textpath.is_some();
    let default_filled = !is_line_like && !has_img && !has_tp;
    let default_stroked = is_line_like || (!has_img && !has_tp);

    let (fill_color, fill_alpha, shape_fill) =
        resolve_vml_fill(shape, &inh, default_filled, gctx.part_id, gctx.pkg);
    let mut app = resolve_vml_stroke(shape, &inh, default_stroked);
    app.fill_color = fill_color;
    app.fill_alpha = fill_alpha;
    app.shape_fill = shape_fill;

    let (rot_deg, flip_h, flip_v) = parse_vml_rotation_and_flip(&props);
    let Some(geom) = build_vml_leaf_geometry(&VmlLeafSizeCtx {
        shape,
        inh: &inh,
        props: &props,
        in_group: true,
        ux_to_pt: tx.ux_to_pt,
        uy_to_pt: tx.uy_to_pt,
        def_w: 72.0,
        def_h: 72.0,
        stroke_weight_pt: app.stroke_width_pt,
    }) else {
        return;
    };

    let cx = props
        .get("left")
        .or_else(|| props.get("margin-left"))
        .and_then(|v| parse_len_in_unit_space(v, tx.ux_to_pt))
        .unwrap_or(geom.default_left);
    let cy = props
        .get("top")
        .or_else(|| props.get("margin-top"))
        .and_then(|v| parse_len_in_unit_space(v, tx.uy_to_pt))
        .unwrap_or(geom.default_top);
    let cw_pt = geom.rect.width();
    let ch_pt = geom.rect.height();
    let leaf_to_root = tx.coord_to_root
        * Affine::translate((cx, cy))
        * Affine::scale_non_uniform(1.0 / tx.ux_to_pt, 1.0 / tx.uy_to_pt);

    let (mut vector_path, mut subpaths, arrowheads) = if has_tp {
        (None, Vec::new(), Vec::new())
    } else {
        let mut vp = geom.vector_path;
        let mut subs = geom.subpaths;
        if let Some(p) = &mut vp {
            apply_shape_rect_transform(p, geom.rect, rot_deg, flip_h, flip_v);
            p.apply_affine(leaf_to_root);
        }
        for sub in &mut subs {
            apply_shape_rect_transform(&mut sub.path, geom.rect, rot_deg, flip_h, flip_v);
            sub.path.apply_affine(leaf_to_root);
        }
        let (head, tail) = parse_vml_arrows(&inh);
        let heads = apply_arrowheads_with_specs(
            &mut vp,
            &mut subs,
            head,
            tail,
            app.stroke_color,
            app.stroke_width_pt,
        );
        (vp, subs, heads)
    };

    let (embed_rel_id, _) = resolve_vml_imagedata(shape, gctx.part_id, gctx.pkg, gctx.opts);
    let mut tbx_out = CompositeTextboxOutput::default();
    let mut text_warp = None;

    if has_tp {
        let fill_tup = (fill_color, fill_alpha, app.shape_fill.clone());
        let (blks, warp) = build_vml_textpath_blocks(
            shape,
            &inh,
            VmlTextpathCtx {
                part_id: gctx.part_id,
                width_pt: cw_pt,
                height_pt: ch_pt,
                fill: &fill_tup,
                stroke: &app,
                measurer: gctx.opts.measurer,
            },
        );
        tbx_out.blocks = blks;
        text_warp = warp;
        app.fill_color = None;
        app.shape_fill = None;
        app.stroke_color = None;
        app.stroke_width_pt = 0.0;
    } else {
        let valign = match props
            .get("v-text-anchor")
            .map(|s| s.to_ascii_lowercase())
            .as_deref()
        {
            Some("middle") => TextboxVAlign::Center,
            Some("bottom") => TextboxVAlign::Bottom,
            _ => TextboxVAlign::Top,
        };
        let (blks, _) = parse_vml_textbox(shape, cw_pt, ch_pt, valign, gctx.opts);
        tbx_out.blocks = blks;
    }

    let c_local = geom.rect.center();
    let c_world = leaf_to_root * c_local;
    let eff_rot = if tx.net_flip_h ^ tx.net_flip_v {
        tx.net_rot_deg - rot_deg
    } else {
        tx.net_rot_deg + rot_deg
    };
    if !tbx_out.blocks.is_empty() {
        tbx_out.local_rect = Some(geom.rect);
        let t_aff = Affine::translate((c_world.x, c_world.y))
            * Affine::rotate(eff_rot.to_radians())
            * Affine::translate((-c_local.x, -c_local.y));
        tbx_out.transform = Some(t_aff.as_coeffs());
    }

    let unrot_image_rect = Rect::new(
        c_world.x - cw_pt * 0.5,
        c_world.y - ch_pt * 0.5,
        c_world.x + cw_pt * 0.5,
        c_world.y + ch_pt * 0.5,
    );
    let world_rect = vector_path
        .as_ref()
        .map_or(unrot_image_rect, kurbo::Shape::bounding_box);

    let image = embed_rel_id.map(|rel_id| {
        Box::new(crate::smartart::DiagramShapeImage {
            embed_rel_id: rel_id,
            source_part_id: None,
            crop: parse_vml_imagedata_crop(shape),
            opacity: 1.0,
            rotation_deg: eff_rot,
            flip_h: tx.net_flip_h ^ flip_h,
            flip_v: tx.net_flip_v ^ flip_v,
            image_effects: None,
            unrotated_image_rect: Some(unrot_image_rect),
        })
    });

    if vector_path.is_none()
        && image.is_none()
        && tbx_out.blocks.is_empty()
        && arrowheads.is_empty()
    {
        return;
    }

    let has_paint =
        app.fill_color.is_some() || app.shape_fill.is_some() || app.stroke_color.is_some();
    if !has_paint {
        vector_path = None;
        subpaths.clear();
    }

    let style_extras = build_style_extras_if_needed(&app, subpaths, Vec::new(), tbx_out);
    out.push(DiagramShapeBox {
        rect: world_rect,
        vector_path,
        fill_color: app.fill_color,
        stroke_color: app.stroke_color,
        stroke_width_pt: app.stroke_width_pt,
        stroke_dash: app.stroke_dash,
        runs: Vec::new(),
        image,
        shape_fill: app.shape_fill,
        text_warp,
        style_extras,
    });
    for head in arrowheads {
        if out.len() >= MAX_VML_GROUP_CHILDREN {
            break;
        }
        out.push(head);
    }
}

pub(super) fn parse_vml_imagedata_crop(shape: &OoxmlElement) -> CropRectFraction {
    let Some(img) = crate::drawing::find_descendant_named(shape, "imagedata") else {
        return CropRectFraction::default();
    };
    let read = |attr: &str| {
        attr_ci(img, attr)
            .and_then(parse_vml_frac)
            .map_or(0.0, |v| v.clamp(0.0, 0.99))
    };
    CropRectFraction {
        left: read("cropleft"),
        top: read("croptop"),
        right: read("cropright"),
        bottom: read("cropbottom"),
    }
}

pub(crate) fn resolve_vml_pict_shape<'a, 'b>(
    pict: &'a OoxmlElement,
    part_id: &'a PartId,
    pkg: Option<&'a OoxmlPackage>,
    mut opts: DrawingResolveOptions<'a, 'b>,
) -> Option<VmlResolvedShape> {
    let mut catalog = VmlShapetypeCatalog::from_root(pict);
    let shape = find_primary_vml_element(pict)?;
    if shape.local_name.as_ref() == "group" {
        return resolve_vml_group_root(pict, shape, part_id, pkg, &mut opts, &mut catalog);
    }

    let shapetype = attr_ci(shape, "type").and_then(|t| catalog.resolve(t, pkg, part_id));
    let inh = ResolvedVmlElements::new(shape, shapetype);
    let props = inh.merged_style_props(shape);
    if is_vml_watermark_shape(shape, &props, part_id, &inh) {
        return None;
    }

    let (embed_rel_id, probed_pt) = resolve_vml_imagedata(shape, part_id, pkg, &opts);
    let (def_w, def_h) = probed_pt.unwrap_or((144.0, 72.0));
    let tag = shape.local_name.as_ref();
    let is_line_like = matches!(tag, "line" | "polyline" | "curve" | "arc");
    let has_tp = inh.textpath.is_some();
    let has_img = embed_rel_id.is_some()
        || crate::drawing::find_descendant_named(shape, "imagedata").is_some();

    let default_filled = !is_line_like
        && !has_img
        && !has_tp
        && (inh.fill_attr("color").is_some()
            || inh.attr(shape, "fillcolor").is_some()
            || is_vml_true(attr_ci(shape, "filled")));
    let default_stroked = is_line_like
        || (!has_img
            && !has_tp
            && (inh.attr(shape, "strokecolor").is_some()
                || inh.stroke.is_some()
                || inh.attr(shape, "strokeweight").is_some()
                || is_vml_true(attr_ci(shape, "stroked"))));

    let (fill_color, fill_alpha, shape_fill) =
        resolve_vml_fill(shape, &inh, default_filled, part_id, pkg);
    let mut app = resolve_vml_stroke(shape, &inh, default_stroked);
    app.fill_color = fill_color;
    app.fill_alpha = fill_alpha;
    app.shape_fill = shape_fill;

    let geom = build_vml_leaf_geometry(&VmlLeafSizeCtx {
        shape,
        inh: &inh,
        props: &props,
        in_group: false,
        ux_to_pt: 1.0,
        uy_to_pt: 1.0,
        def_w,
        def_h,
        stroke_weight_pt: app.stroke_width_pt,
    })?;
    let local_rect = geom.rect;
    let width_pt = local_rect.width();
    let height_pt = local_rect.height();
    let (rotation_deg, flip_h, flip_v) = parse_vml_rotation_and_flip(&props);

    let (textbox_blocks, has_overflow, text_warp) = if has_tp {
        let fill_tup = (fill_color, fill_alpha, app.shape_fill.clone());
        let (blks, warp) = build_vml_textpath_blocks(
            shape,
            &inh,
            VmlTextpathCtx {
                part_id,
                width_pt,
                height_pt,
                fill: &fill_tup,
                stroke: &app,
                measurer: opts.measurer,
            },
        );
        app.fill_color = None;
        app.shape_fill = None;
        app.stroke_color = None;
        app.stroke_width_pt = 0.0;
        (blks, false, warp)
    } else {
        let valign = match props
            .get("v-text-anchor")
            .map(|s| s.to_ascii_lowercase())
            .as_deref()
        {
            Some("middle") => TextboxVAlign::Center,
            Some("bottom") => TextboxVAlign::Bottom,
            _ => TextboxVAlign::Top,
        };
        let (blks, ovf) = parse_vml_textbox(shape, width_pt, height_pt, valign, &mut opts);
        (blks, ovf, None)
    };

    let has_paint =
        app.fill_color.is_some() || app.shape_fill.is_some() || app.stroke_color.is_some();

    if textbox_blocks.is_empty() && embed_rel_id.is_none() && !has_paint {
        return None;
    }

    let (vector_path, style_extras) = if has_paint && !has_tp {
        let mut vp = geom.vector_path;
        let mut subs = geom.subpaths;
        if let Some(p) = &mut vp {
            apply_shape_rect_transform(p, local_rect, rotation_deg, flip_h, flip_v);
        }
        for sub in &mut subs {
            apply_shape_rect_transform(&mut sub.path, local_rect, rotation_deg, flip_h, flip_v);
        }
        let (head, tail) = parse_vml_arrows(&inh);
        let arrowheads = apply_arrowheads_with_specs(
            &mut vp,
            &mut subs,
            head,
            tail,
            app.stroke_color,
            app.stroke_width_pt,
        );
        let extras =
            build_style_extras_if_needed(&app, subs, arrowheads, CompositeTextboxOutput::default());
        (vp, extras)
    } else {
        (None, None)
    };

    let behind_doc = props
        .get("z-index")
        .and_then(|z| z.trim().parse::<i64>().ok())
        .is_some_and(|z| z < 0);
    let (rel_h, coord_h, rel_v, coord_v) =
        parse_vml_anchors_with_fallback(shape, &props, geom.default_left, geom.default_top);
    let wrap_kind = parse_vml_wrap_kind(shape);
    let layout_in_cell = attr_ci(shape, "allowincell").is_none_or(|v| {
        !matches!(v.trim().to_ascii_lowercase().as_str(), "f" | "false" | "0")
    });

    Some(VmlResolvedShape {
        unrotated_w: width_pt,
        unrotated_h: height_pt,
        behind_doc,
        layout_in_cell,
        rel_h,
        coord_h,
        rel_v,
        coord_v,
        wrap_kind,
        drawing: DrawingBox {
            node_id: pict.id,
            part_id: part_id.clone(),
            embed_rel_id,
            rect: local_rect,
            rotation_deg,
            flip_h,
            flip_v,
            opacity: 1.0,
            crop: parse_vml_imagedata_crop(shape),
            vector_path,
            fill_color: app.fill_color,
            stroke_color: app.stroke_color,
            stroke_width_pt: app.stroke_width_pt,
            textbox_blocks,
            image_effects: None,
            stroke_dash: app.stroke_dash,
            linked_txbx_id: None,
            linked_txbx_seq: None,
            has_overflow,
            diagram_shapes: Arc::from([]),
            attachment_card: None,
            shape_fill: app.shape_fill,
            text_warp,
            style_extras,
        },
    })
}
