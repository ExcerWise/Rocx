use super::{
    Arc, CachedMedia, ClipPathCommand, CropRectFraction, DisplayCommand, DrawingBox,
    FidelityDiagnosticKind, FidelityDiagnostics, ListMarkerImage, MAX_PAINT_MEDIA_CACHE_ENTRIES,
    NodeId, PageBackground, PageDisplayList, PaintCtx, PaintError, PaintFillRule, RasterImageData,
    RgbColor, Rgba8, RubyLayoutBox, RunPaintEnv, SemanticCollector, ShadingPatternSpec, ShapeFill,
    ShapeStrokeDash, VmlBackgroundFill, adapt_shading_for_dark_canvas, apply_image_effects,
    drawing_placement_transform, emit_brush_fill, fill_positive_rect, hash_image_effects,
    load_cached_media_part_rel, paint_run_inner, rgb_to_rgba8, translate_svg_tree_to_commands,
};

pub(super) fn paint_shading_box(
    rect: kurbo::Rect,
    color: RgbColor,
    pattern: Option<ShadingPatternSpec>,
    dark_canvas: bool,
    _diagnostics: Option<&mut FidelityDiagnostics>,
    list: &mut PageDisplayList,
) {
    if rect.width() <= 0.0 || rect.height() <= 0.0 {
        return;
    }
    if let Some(pat) = pattern
        && !dark_canvas
    {
        let brush = crate::fills::build_wml_shading_pattern_brush(
            pat,
            rgb_to_rgba8(pat.fg_color),
            rgb_to_rgba8(color),
            kurbo::Point::new(rect.x0, rect.y0),
        );
        emit_brush_fill(rect, None, brush, list);
        return;
    }
    fill_positive_rect(
        rect,
        adapt_shading_for_dark_canvas(rgb_to_rgba8(color), dark_canvas),
        list,
    );
}

pub(super) fn paint_page_background(
    ctx: &mut PaintCtx<'_>,
    page_rect: kurbo::Rect,
    bg: &PageBackground,
    list: &mut PageDisplayList,
) -> Result<(), PaintError> {
    fill_positive_rect(page_rect, rgb_to_rgba8(bg.base_color), list);
    let Some(fill) = &bg.fill else {
        return Ok(());
    };
    let origin = kurbo::Point::new(page_rect.x0, page_rect.y0);
    match fill {
        VmlBackgroundFill::PatternImage {
            part_id,
            rel_id,
            fg_color,
            bg_color,
        } => {
            if let Some(CachedMedia::Raster(tile)) =
                load_cached_media_part_rel(ctx, part_id, rel_id)?
                && let Some(brush) = crate::fills::build_vml_pattern_brush(
                    &tile,
                    rgb_to_rgba8(*fg_color),
                    rgb_to_rgba8(*bg_color),
                    origin,
                )
            {
                emit_brush_fill(page_rect, None, brush, list);
            }
        }
        VmlBackgroundFill::FrameImage { part_id, rel_id } => {
            if let Some(CachedMedia::Raster(image)) =
                load_cached_media_part_rel(ctx, part_id, rel_id)?
            {
                list.push(DisplayCommand::DrawImage {
                    rect: page_rect,
                    image,
                    opacity: 1.0,
                });
            }
        }
        VmlBackgroundFill::TileImage { part_id, rel_id } => {
            if let Some(CachedMedia::Raster(tile)) =
                load_cached_media_part_rel(ctx, part_id, rel_id)?
                && let Some(brush) = crate::fills::build_tile_image_brush(&tile, 1.0, origin)
            {
                emit_brush_fill(page_rect, None, brush, list);
            }
        }
        VmlBackgroundFill::LinearGradient {
            angle_deg, stops, ..
        } => {
            if let Some(brush) =
                crate::fills::build_linear_gradient_brush(page_rect, *angle_deg, true, stops)
            {
                emit_brush_fill(page_rect, None, brush, list);
            }
        }
        VmlBackgroundFill::RadialGradient {
            center_x,
            center_y,
            stops,
        } => {
            if let Some(brush) =
                crate::fills::build_radial_gradient_brush(page_rect, *center_x, *center_y, stops)
            {
                emit_brush_fill(page_rect, None, brush, list);
            }
        }
    }
    Ok(())
}

pub(super) fn paint_procedural_shape_fill(
    rect: kurbo::Rect,
    vector_path: Option<&kurbo::BezPath>,
    fill: &ShapeFill,
    list: &mut PageDisplayList,
) {
    if rect.width() <= 0.0 || rect.height() <= 0.0 {
        return;
    }
    match fill {
        ShapeFill::LinearGradient { angle_deg, stops } => {
            if let Some(brush) =
                crate::fills::build_linear_gradient_brush(rect, *angle_deg, false, stops)
            {
                emit_brush_fill(rect, vector_path, brush, list);
            }
        }
        ShapeFill::RadialGradient {
            center_x,
            center_y,
            stops,
        } => {
            if let Some(brush) =
                crate::fills::build_radial_gradient_brush(rect, *center_x, *center_y, stops)
            {
                emit_brush_fill(rect, vector_path, brush, list);
            }
        }
        ShapeFill::Pattern {
            preset,
            fg_color,
            fg_alpha,
            bg_color,
            bg_alpha,
        } => {
            let fg = Rgba8::rgba(
                fg_color.r,
                fg_color.g,
                fg_color.b,
                (fg_alpha.clamp(0.0, 1.0) * 255.0).round() as u8,
            );
            let bg = Rgba8::rgba(
                bg_color.r,
                bg_color.g,
                bg_color.b,
                (bg_alpha.clamp(0.0, 1.0) * 255.0).round() as u8,
            );
            let brush = crate::fills::build_ooxml_pattern_brush(
                preset,
                fg,
                bg,
                kurbo::Point::new(rect.x0, rect.y0),
            );
            emit_brush_fill(rect, vector_path, brush, list);
        }
        ShapeFill::Blip { .. } | ShapeFill::VmlPatternImage { .. } => {}
    }
}

pub(super) fn paint_shape_fill_with_extras(
    ctx: &mut PaintCtx<'_>,
    rect: kurbo::Rect,
    vector_path: Option<&kurbo::BezPath>,
    extras: &rocx_layout::DrawingStyleExtras,
    fill: &ShapeFill,
    list: &mut PageDisplayList,
) -> Result<(), PaintError> {
    if !extras.subpaths.is_empty() {
        for sub in &extras.subpaths {
            if sub.fill_mode != rocx_layout::ShapePathFillMode::None {
                paint_shape_fill(ctx, rect, Some(&sub.path), fill, list)?;
            }
        }
        Ok(())
    } else {
        paint_shape_fill(ctx, rect, vector_path, fill, list)
    }
}

pub(super) fn paint_shape_fill(
    ctx: &mut PaintCtx<'_>,
    rect: kurbo::Rect,
    vector_path: Option<&kurbo::BezPath>,
    fill: &ShapeFill,
    list: &mut PageDisplayList,
) -> Result<(), PaintError> {
    if rect.width() <= 0.0 || rect.height() <= 0.0 {
        return Ok(());
    }
    match fill {
        ShapeFill::LinearGradient { .. } | ShapeFill::RadialGradient { .. } => {
            paint_procedural_shape_fill(rect, vector_path, fill, list);
        }
        ShapeFill::Pattern { preset, .. } => {
            if !crate::fills::is_supported_preset_pattern(preset) {
                ctx.record_diag(
                    FidelityDiagnosticKind::UnsupportedFillPattern,
                    "pattern_fallback_pct",
                );
            }
            paint_procedural_shape_fill(rect, vector_path, fill, list);
        }
        ShapeFill::Blip {
            part_id,
            rel_id,
            stretch_fill_rect,
            crop,
            opacity,
            tile,
        } => {
            let alpha = opacity.clamp(0.0, 1.0);
            if alpha <= 0.0 {
                return Ok(());
            }
            let Some(media) = load_cached_media_part_rel(ctx, part_id, rel_id)? else {
                return Ok(());
            };
            if *tile {
                if let CachedMedia::Raster(tile_img) = media
                    && let Some(brush) = crate::fills::build_tile_image_brush(
                        &tile_img,
                        alpha,
                        kurbo::Point::new(rect.x0, rect.y0),
                    )
                {
                    emit_brush_fill(rect, vector_path, brush, list);
                }
                return Ok(());
            }
            let target_rect = match stretch_fill_rect {
                Some([l, t, r, b]) => {
                    let x0 = rect.x0 + rect.width() * *l;
                    let y0 = rect.y0 + rect.height() * *t;
                    let x1 = rect.x1 - rect.width() * *r;
                    let y1 = rect.y1 - rect.height() * *b;
                    kurbo::Rect::new(x0.min(x1), y0.min(y1), x0.max(x1), y0.max(y1))
                }
                None => rect,
            };
            let has_crop =
                crop.left > 1e-6 || crop.top > 1e-6 || crop.right > 1e-6 || crop.bottom > 1e-6;
            let paint_rect = if has_crop {
                expanded_cropped_rect(target_rect, *crop)
            } else {
                target_rect
            };
            let needs_clip = has_crop || stretch_fill_rect.is_some();
            if needs_clip {
                if let Some(vp) = vector_path {
                    list.push(DisplayCommand::PushClipPath(Box::new(ClipPathCommand {
                        path: vp.clone(),
                        fill_rule: PaintFillRule::NonZero,
                    })));
                } else {
                    list.push(DisplayCommand::PushClip(rect));
                }
            }
            if let CachedMedia::Raster(image) = media {
                list.push(DisplayCommand::DrawImage {
                    rect: paint_rect,
                    image,
                    opacity: alpha,
                });
            } else {
                ctx.record_diag(
                    FidelityDiagnosticKind::UnsupportedFillPattern,
                    "non_raster_blip_fill",
                );
            }
            if needs_clip {
                list.push(DisplayCommand::PopClip);
            }
        }
        ShapeFill::VmlPatternImage {
            part_id,
            rel_id,
            fg_color,
            fg_alpha,
            bg_color,
            bg_alpha,
        } => {
            if let Some(CachedMedia::Raster(tile)) =
                load_cached_media_part_rel(ctx, part_id, rel_id)?
            {
                let fg = Rgba8::rgba(
                    fg_color.r,
                    fg_color.g,
                    fg_color.b,
                    (fg_alpha.clamp(0.0, 1.0) * 255.0).round() as u8,
                );
                let bg = Rgba8::rgba(
                    bg_color.r,
                    bg_color.g,
                    bg_color.b,
                    (bg_alpha.clamp(0.0, 1.0) * 255.0).round() as u8,
                );
                if let Some(brush) = crate::fills::build_vml_pattern_brush(
                    &tile,
                    fg,
                    bg,
                    kurbo::Point::new(rect.x0, rect.y0),
                ) {
                    emit_brush_fill(rect, vector_path, brush, list);
                }
            }
        }
    }
    Ok(())
}

pub(super) fn paint_list_bullet_image(
    ctx: &mut PaintCtx<'_>,
    bullet_img: &ListMarkerImage,
    list: &mut PageDisplayList,
) -> Result<(), PaintError> {
    if bullet_img.rect.width() <= 0.0 || bullet_img.rect.height() <= 0.0 {
        return Ok(());
    }
    let bullet_drawing = DrawingBox {
        node_id: NodeId(0),
        part_id: bullet_img.numbering_part_id.clone(),
        embed_rel_id: Some(Arc::clone(&bullet_img.rel_id)),
        rect: bullet_img.rect,
        rotation_deg: 0.0,
        flip_h: false,
        flip_v: false,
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
        diagram_shapes: Arc::from([]),
        attachment_card: None,
        shape_fill: None,
        text_warp: None,
        style_extras: None,
    };
    paint_embedded_drawing_media(ctx, &bullet_drawing, &bullet_img.rel_id, list)
}

pub(super) fn paint_embedded_drawing_media(
    ctx: &mut PaintCtx<'_>,
    drawing: &DrawingBox,
    rel_id: &str,
    list: &mut PageDisplayList,
) -> Result<(), PaintError> {
    let Some(cached) = load_cached_media_part_rel(ctx, &drawing.part_id, rel_id)? else {
        return Ok(());
    };
    let opacity = if drawing.opacity.is_finite() {
        drawing.opacity.clamp(0.0, 1.0)
    } else {
        1.0
    };
    if opacity <= 0.0 {
        return Ok(());
    }
    let has_crop = drawing.crop.left > 1e-6
        || drawing.crop.top > 1e-6
        || drawing.crop.right > 1e-6
        || drawing.crop.bottom > 1e-6;
    let paint_rect = if has_crop {
        expanded_cropped_rect(drawing.rect, drawing.crop)
    } else {
        drawing.rect
    };

    match &cached {
        CachedMedia::Svg(tree) => {
            emit_cached_svg_drawing(tree, drawing, paint_rect, has_crop, opacity, list);
        }
        CachedMedia::PretranslatedSvg {
            width_px,
            height_px,
            commands,
        } => {
            emit_pretranslated_svg_drawing(
                (*width_px, *height_px),
                commands,
                drawing,
                paint_rect,
                has_crop,
                opacity,
                list,
            );
        }
        CachedMedia::Raster(base_image) => {
            let effective_image = match drawing
                .image_effects
                .as_deref()
                .filter(|fx| !fx.is_identity())
            {
                None => Arc::clone(base_image),
                Some(effects) => {
                    let fx_key = (
                        drawing.part_id.as_str().to_owned(),
                        rel_id.to_owned(),
                        hash_image_effects(effects),
                    );
                    if let Some(cached_fx) = ctx.filtered_raster_cache.get(&fx_key) {
                        Arc::clone(cached_fx)
                    } else {
                        let processed = Arc::new(apply_image_effects(base_image, effects));
                        if ctx.filtered_raster_cache.len() >= MAX_PAINT_MEDIA_CACHE_ENTRIES {
                            ctx.filtered_raster_cache.pop_first();
                        }
                        ctx.filtered_raster_cache
                            .insert(fx_key, Arc::clone(&processed));
                        processed
                    }
                }
            };
            emit_cached_raster_drawing(
                &effective_image,
                drawing,
                paint_rect,
                has_crop,
                opacity,
                list,
            );
        }
    }
    Ok(())
}

pub(super) fn expanded_cropped_rect(rect: kurbo::Rect, crop: CropRectFraction) -> kurbo::Rect {
    let vis_w = (1.0 - crop.left - crop.right).clamp(0.001, 1.0);
    let vis_h = (1.0 - crop.top - crop.bottom).clamp(0.001, 1.0);
    let full_w = rect.width() / vis_w;
    let full_h = rect.height() / vis_h;
    let x0 = rect.x0 - crop.left * full_w;
    let y0 = rect.y0 - crop.top * full_h;
    kurbo::Rect::new(x0, y0, x0 + full_w, y0 + full_h)
}

pub(super) fn emit_cached_svg_drawing(
    tree: &usvg::Tree,
    drawing: &DrawingBox,
    paint_rect: kurbo::Rect,
    has_crop: bool,
    opacity: f32,
    list: &mut PageDisplayList,
) {
    let has_opacity = opacity < 1.0 - f32::EPSILON;
    if has_opacity {
        list.push(DisplayCommand::PushOpacity(opacity));
    }
    if has_crop {
        let has_xform = drawing.rotation_deg.abs() > 1e-6 || drawing.flip_h || drawing.flip_v;
        if has_xform {
            list.push(DisplayCommand::PushTransform(drawing_placement_transform(
                drawing.rect,
                drawing.rotation_deg,
                drawing.flip_h,
                drawing.flip_v,
            )));
        }
        list.push(DisplayCommand::PushClip(drawing.rect));
        for cmd in translate_svg_tree_to_commands(tree, paint_rect, 0.0, false, false) {
            list.push(cmd);
        }
        list.push(DisplayCommand::PopClip);
        if has_xform {
            list.push(DisplayCommand::PopTransform);
        }
    } else {
        let cmds = translate_svg_tree_to_commands(
            tree,
            drawing.rect,
            drawing.rotation_deg,
            drawing.flip_h,
            drawing.flip_v,
        );
        for cmd in cmds {
            list.push(cmd);
        }
    }
    if has_opacity {
        list.push(DisplayCommand::PopOpacity);
    }
}

pub(super) fn emit_pretranslated_svg_drawing(
    intrinsic_px: (f64, f64),
    commands: &[DisplayCommand],
    drawing: &DrawingBox,
    paint_rect: kurbo::Rect,
    has_crop: bool,
    opacity: f32,
    list: &mut PageDisplayList,
) {
    let (svg_w, svg_h) = intrinsic_px;
    let target_rect = if has_crop { paint_rect } else { drawing.rect };
    let target_w = target_rect.width();
    let target_h = target_rect.height();
    if svg_w <= 0.0 || svg_h <= 0.0 || target_w <= 0.0 || target_h <= 0.0 {
        return;
    }

    let has_opacity = opacity < 1.0 - f32::EPSILON;
    if has_opacity {
        list.push(DisplayCommand::PushOpacity(opacity));
    }
    let svg_to_target = kurbo::Affine::translate((target_rect.x0, target_rect.y0))
        * kurbo::Affine::scale_non_uniform(target_w / svg_w, target_h / svg_h);

    if has_crop {
        let has_xform = drawing.rotation_deg.abs() > 1e-6 || drawing.flip_h || drawing.flip_v;
        if has_xform {
            list.push(DisplayCommand::PushTransform(drawing_placement_transform(
                drawing.rect,
                drawing.rotation_deg,
                drawing.flip_h,
                drawing.flip_v,
            )));
        }
        list.push(DisplayCommand::PushClip(drawing.rect));
        list.push(DisplayCommand::PushTransform(svg_to_target));
        list.push(DisplayCommand::PushClip(kurbo::Rect::new(
            0.0, 0.0, svg_w, svg_h,
        )));
        for cmd in commands {
            list.push(cmd.clone());
        }
        list.push(DisplayCommand::PopClip);
        list.push(DisplayCommand::PopTransform);
        list.push(DisplayCommand::PopClip);
        if has_xform {
            list.push(DisplayCommand::PopTransform);
        }
    } else {
        let placement = drawing_placement_transform(
            drawing.rect,
            drawing.rotation_deg,
            drawing.flip_h,
            drawing.flip_v,
        );
        list.push(DisplayCommand::PushTransform(placement * svg_to_target));
        list.push(DisplayCommand::PushClip(kurbo::Rect::new(
            0.0, 0.0, svg_w, svg_h,
        )));
        for cmd in commands {
            list.push(cmd.clone());
        }
        list.push(DisplayCommand::PopClip);
        list.push(DisplayCommand::PopTransform);
    }

    if has_opacity {
        list.push(DisplayCommand::PopOpacity);
    }
}

pub(super) fn emit_cached_raster_drawing(
    image: &Arc<RasterImageData>,
    drawing: &DrawingBox,
    paint_rect: kurbo::Rect,
    has_crop: bool,
    opacity: f32,
    list: &mut PageDisplayList,
) {
    let has_xform = drawing.rotation_deg.abs() > 1e-6 || drawing.flip_h || drawing.flip_v;
    if has_xform {
        list.push(DisplayCommand::PushTransform(drawing_placement_transform(
            drawing.rect,
            drawing.rotation_deg,
            drawing.flip_h,
            drawing.flip_v,
        )));
    }
    if has_crop {
        list.push(DisplayCommand::PushClip(drawing.rect));
    }
    list.push(DisplayCommand::DrawImage {
        rect: paint_rect,
        image: Arc::clone(image),
        opacity,
    });
    if has_crop {
        list.push(DisplayCommand::PopClip);
    }
    if has_xform {
        list.push(DisplayCommand::PopTransform);
    }
}

pub(super) fn looks_like_svg(target: &str, bytes: &[u8]) -> bool {
    if target.to_ascii_lowercase().ends_with(".svg") {
        return true;
    }
    let slice = &bytes[..bytes.len().min(4096)];
    let text = match std::str::from_utf8(slice) {
        Ok(s) => s,
        Err(err) if err.error_len().is_none() && bytes.len() > slice.len() => {
            std::str::from_utf8(&slice[..err.valid_up_to()]).unwrap_or("")
        }
        Err(_) => return false,
    };
    let mut rest = text.trim_start_matches(['\u{FEFF}', ' ', '\t', '\r', '\n']);
    for _ in 0..16 {
        if let Some(after_decl) = rest.strip_prefix("<?")
            && let Some(end) = after_decl.find("?>")
        {
            rest = after_decl[end + 2..].trim_start();
        } else if let Some(after_comment) = rest.strip_prefix("<!--")
            && let Some(end) = after_comment.find("-->")
        {
            rest = after_comment[end + 3..].trim_start();
        } else {
            break;
        }
    }
    if let Some(after_svg) = rest.strip_prefix("<svg") {
        return after_svg.is_empty()
            || matches!(
                after_svg.as_bytes()[0],
                b'>' | b' ' | b'\t' | b'\r' | b'\n' | b'/'
            );
    }
    rest.starts_with("<svg:svg")
}

pub(super) fn paint_ruby_box(
    ctx: &mut PaintCtx<'_>,
    ruby: &RubyLayoutBox,
    list: &mut PageDisplayList,
) {
    let mut env = RunPaintEnv {
        options: ctx.options,
        fonts: Some(ctx.fonts),
        semantics: ctx.semantics.as_mut(),
        active_warp: None,
    };
    let ruby_link_floor = env
        .semantics
        .as_deref()
        .map_or(0, SemanticCollector::link_count);
    for run in ruby.base_runs.iter() {
        paint_run_inner(
            &mut env,
            run,
            ruby.vertical_mode,
            ruby_link_floor,
            false,
            list,
        );
    }
    for run in ruby.rt_runs.iter() {
        paint_run_inner(
            &mut env,
            run,
            ruby.vertical_mode,
            ruby_link_floor,
            false,
            list,
        );
    }
}
