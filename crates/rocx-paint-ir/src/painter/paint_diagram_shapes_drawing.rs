use super::{
    Arc, AttachmentCardKind, BrushFillPath, CachedMedia, DARK_CANVAS_PAPER_RGBA, DiagramShapeBox,
    DisplayCommand, DrawingBox, FidelityDiagnosticKind, FontRegistry, InlineAttachmentCard,
    MAX_PAINT_MEDIA_CACHE_ENTRIES, OoxmlPackage, PageDisplayList, PaintBrush, PaintCtx, PaintError,
    PaintFillRule, PaintOptions, PartId, PredecodedMediaCache, PredecodedMediaEntry, Rgba8,
    SemanticCollector, ShapeFill, ShapeStrokeDash, TargetMode, WordArtWarpContext,
    adapt_color_for_dark_canvas, adapt_shading_for_dark_canvas, decode_raster_image,
    fill_positive_rect, looks_like_svg, paint_blocks, paint_diagram_run,
    paint_embedded_drawing_media, paint_procedural_shape_fill, paint_shape_fill,
    paint_shape_fill_with_extras, parse_svg_tree, part_name_key, rect_to_closed_path, rgb_to_rgba8,
    shape_stroke_dash_to_ir,
};

pub(super) fn paint_diagram_shape_plain_fill(
    shape: &DiagramShapeBox,
    dark_canvas: bool,
    list: &mut PageDisplayList,
) {
    let Some(fill_color) = shape
        .fill_color
        .map(|c| adapt_shading_for_dark_canvas(rgb_to_rgba8(c), dark_canvas))
    else {
        return;
    };
    if let Some(vpath) = &shape.vector_path {
        list.push(DisplayCommand::FillPath {
            path: vpath.clone(),
            color: fill_color,
        });
    } else {
        fill_positive_rect(shape.rect, fill_color, list);
    }
}

pub(super) fn paint_diagram_shape_plain_stroke(
    shape: &DiagramShapeBox,
    dark_canvas: bool,
    list: &mut PageDisplayList,
) {
    let Some(stroke) = shape.stroke_color else {
        return;
    };
    if !(shape.stroke_width_pt > 0.0 && shape.stroke_width_pt.is_finite()) {
        return;
    }
    let color = adapt_color_for_dark_canvas(rgb_to_rgba8(stroke), dark_canvas);
    if let Some(vpath) = &shape.vector_path {
        if shape.stroke_dash == ShapeStrokeDash::Solid {
            list.push(DisplayCommand::StrokePath {
                path: vpath.clone(),
                color,
                width_pt: shape.stroke_width_pt,
            });
        } else {
            list.push(DisplayCommand::StrokePathStyled {
                path: vpath.clone(),
                color,
                width_pt: shape.stroke_width_pt as f32,
                dash: shape_stroke_dash_to_ir(shape.stroke_dash),
            });
        }
    } else if shape.rect.width() > 0.0 && shape.rect.height() > 0.0 {
        if shape.stroke_dash == ShapeStrokeDash::Solid {
            list.push(DisplayCommand::StrokeRect {
                rect: shape.rect,
                color,
                width_pt: shape.stroke_width_pt,
            });
        } else {
            list.push(DisplayCommand::StrokePathStyled {
                path: rect_to_closed_path(shape.rect),
                color,
                width_pt: shape.stroke_width_pt as f32,
                dash: shape_stroke_dash_to_ir(shape.stroke_dash),
            });
        }
    }
}

pub(super) fn paint_diagram_shape_runs(
    shape: &DiagramShapeBox,
    dark_canvas: bool,
    fonts: Option<&FontRegistry>,
    mut semantics: Option<&mut SemanticCollector<'_>>,
    list: &mut PageDisplayList,
) {
    let effective_fill = shape
        .fill_color
        .map(|c| adapt_shading_for_dark_canvas(rgb_to_rgba8(c), dark_canvas));
    let mut shape_warp = shape
        .text_warp
        .as_deref()
        .and_then(|w| WordArtWarpContext::from_runs(w, shape.rect, &shape.runs));
    for run in &shape.runs {
        let warp = fonts.zip(shape_warp.as_mut());
        paint_diagram_run(
            run,
            effective_fill,
            dark_canvas,
            warp,
            semantics.as_deref_mut(),
            list,
        );
    }
}

pub(super) fn paint_single_diagram_shape(
    shape: &DiagramShapeBox,
    dark_canvas: bool,
    fonts: Option<&FontRegistry>,
    semantics: Option<&mut SemanticCollector<'_>>,
    list: &mut PageDisplayList,
) {
    if let Some(extras) = shape.style_extras.as_deref() {
        crate::shape_paint::paint_shape_with_extras(
            crate::shape_paint::ShapePaintArgs {
                rect: shape.rect,
                vpath: shape.vector_path.as_ref(),
                fill_color: shape.fill_color,
                shape_fill: shape.shape_fill.as_deref(),
                stroke_color: shape.stroke_color,
                stroke_width_pt: shape.stroke_width_pt,
                stroke_dash: shape.stroke_dash,
                extras,
                dark_canvas,
            },
            list,
        );
    } else {
        paint_diagram_shape_plain_fill(shape, dark_canvas, list);
        paint_diagram_shape_plain_stroke(shape, dark_canvas, list);
    }
    paint_diagram_shape_runs(shape, dark_canvas, fonts, semantics, list);
}

pub(super) fn record_pattern_fallback_diag(
    ctx: &mut PaintCtx<'_>,
    shape_fill: Option<&ShapeFill>,
    stroke_fill: Option<&ShapeFill>,
) {
    for sf in [shape_fill, stroke_fill].into_iter().flatten() {
        if let ShapeFill::Pattern { preset, .. } = sf
            && !crate::fills::is_supported_preset_pattern(preset)
        {
            ctx.record_diag(
                FidelityDiagnosticKind::UnsupportedFillPattern,
                "pattern_fallback_pct",
            );
        }
    }
}

pub(super) fn paint_diagram_shapes_for_drawing(
    ctx: &mut PaintCtx<'_>,
    drawing: &DrawingBox,
    list: &mut PageDisplayList,
) -> Result<(), PaintError> {
    let dark_canvas = ctx.options.dark_canvas;
    for shape in drawing.diagram_shapes.iter() {
        record_pattern_fallback_diag(
            ctx,
            shape.shape_fill.as_deref(),
            shape
                .style_extras
                .as_deref()
                .and_then(|e| e.stroke_fill.as_ref()),
        );
        if let Some(shape_fill) = shape.shape_fill.as_deref() {
            if let Some(extras) = shape.style_extras.as_deref() {
                if matches!(
                    shape_fill,
                    ShapeFill::Blip { .. } | ShapeFill::VmlPatternImage { .. }
                ) {
                    paint_shape_fill_with_extras(
                        ctx,
                        shape.rect,
                        shape.vector_path.as_ref(),
                        extras,
                        shape_fill,
                        list,
                    )?;
                }
            } else {
                paint_shape_fill(
                    ctx,
                    shape.rect,
                    shape.vector_path.as_ref(),
                    shape_fill,
                    list,
                )?;
            }
        }
        if let Some(img) = &shape.image {
            let pic_drawing = DrawingBox {
                node_id: drawing.node_id,
                part_id: img
                    .source_part_id
                    .clone()
                    .unwrap_or_else(|| drawing.part_id.clone()),
                embed_rel_id: Some(img.embed_rel_id.clone()),
                rect: img.unrotated_image_rect.unwrap_or(shape.rect),
                rotation_deg: img.rotation_deg,
                flip_h: img.flip_h,
                flip_v: img.flip_v,
                opacity: img.opacity,
                crop: img.crop,
                vector_path: None,
                fill_color: None,
                stroke_color: None,
                stroke_width_pt: 0.0,
                textbox_blocks: Arc::from([]),
                image_effects: img.image_effects.map(Box::new),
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
            if let Some(extras) = shape.style_extras.as_deref() {
                let args = crate::shape_paint::ShapePaintArgs {
                    rect: shape.rect,
                    vpath: shape.vector_path.as_ref(),
                    fill_color: shape.fill_color,
                    shape_fill: shape.shape_fill.as_deref(),
                    stroke_color: shape.stroke_color,
                    stroke_width_pt: shape.stroke_width_pt,
                    stroke_dash: shape.stroke_dash,
                    extras,
                    dark_canvas,
                };
                crate::shape_paint::paint_shape_pre_media(args, list);
                paint_embedded_drawing_media(ctx, &pic_drawing, &img.embed_rel_id, list)?;
                crate::shape_paint::paint_shape_post_media(args, list);
            } else {
                paint_diagram_shape_plain_fill(shape, dark_canvas, list);
                paint_embedded_drawing_media(ctx, &pic_drawing, &img.embed_rel_id, list)?;
                paint_diagram_shape_plain_stroke(shape, dark_canvas, list);
                paint_diagram_shape_runs(
                    shape,
                    dark_canvas,
                    Some(ctx.fonts),
                    ctx.semantics.as_mut(),
                    list,
                );
            }
        } else {
            paint_single_diagram_shape(
                shape,
                dark_canvas,
                Some(ctx.fonts),
                ctx.semantics.as_mut(),
                list,
            );
        }
        if let Some(extras) = shape.style_extras.as_deref()
            && !extras.composite_textbox_blocks.is_empty()
        {
            let pushed_xf = extras.composite_textbox_transform.map(kurbo::Affine::new);
            if let Some(xf) = pushed_xf {
                list.push(DisplayCommand::PushTransform(xf));
            }
            let prev_warp = ctx.active_text_warp.take();
            if let Some(warp) = shape.text_warp.as_deref() {
                let warp_rect = extras.composite_textbox_rect.unwrap_or(shape.rect);
                ctx.active_text_warp = WordArtWarpContext::from_blocks(
                    warp,
                    warp_rect,
                    &extras.composite_textbox_blocks,
                );
            }
            let res = paint_blocks(ctx, &extras.composite_textbox_blocks, 1, list);
            ctx.active_text_warp = prev_warp;
            if pushed_xf.is_some() {
                list.push(DisplayCommand::PopTransform);
            }
            res?;
        }
    }
    Ok(())
}

pub(super) fn paint_diagram_shape_slice(
    shapes: &[DiagramShapeBox],
    dark_canvas: bool,
    list: &mut PageDisplayList,
) {
    for shape in shapes {
        if let Some(shape_fill) = shape.shape_fill.as_deref()
            && shape.style_extras.is_none()
        {
            paint_procedural_shape_fill(shape.rect, shape.vector_path.as_ref(), shape_fill, list);
        }
        paint_single_diagram_shape(shape, dark_canvas, None, None, list);
    }
}

/// Paints synthesized SmartArt [`DiagramShapeBox`]es into an isolated preview [`PageDisplayList`]
/// for live UI rasterization via `rocx-render` (`vello_cpu`).
pub fn paint_diagram_shapes_preview(
    shapes: &[DiagramShapeBox],
    width_pt: f64,
    height_pt: f64,
    dark_canvas: bool,
) -> Result<PageDisplayList, PaintError> {
    let mut list = PageDisplayList::new(0, width_pt.max(1.0), height_pt.max(1.0))?;
    if dark_canvas {
        fill_positive_rect(
            kurbo::Rect::new(0.0, 0.0, list.width_pt, list.height_pt),
            DARK_CANVAS_PAPER_RGBA,
            &mut list,
        );
    }
    paint_diagram_shape_slice(shapes, dark_canvas, &mut list);
    Ok(list)
}

pub(super) fn card_accent_color(card: &InlineAttachmentCard) -> Rgba8 {
    match card.kind {
        AttachmentCardKind::Video => Rgba8::rgb(0x25, 0x63, 0xEB),
        AttachmentCardKind::Audio => Rgba8::rgb(0x0D, 0x94, 0x88),
        AttachmentCardKind::OnlineMedia => Rgba8::rgb(0x4F, 0x46, 0xE5),
        AttachmentCardKind::OleObject => match card.kind_badge.as_ref() {
            "PDF" => Rgba8::rgb(0xDC, 0x26, 0x26),
            "XLSX" => Rgba8::rgb(0x15, 0x80, 0x3D),
            "PPTX" => Rgba8::rgb(0xC2, 0x41, 0x0C),
            "DOCX" => Rgba8::rgb(0x1D, 0x4E, 0xD8),
            _ => Rgba8::rgb(0x33, 0x41, 0x55),
        },
    }
}

pub(super) fn rounded_card_path(rect: kurbo::Rect, radius: f64) -> kurbo::BezPath {
    kurbo::Shape::to_path(&kurbo::RoundedRect::from_rect(rect, radius), 0.25)
}

pub(super) fn paint_ole_file_emblem(
    rect: kurbo::Rect,
    accent: Rgba8,
    dark_canvas: bool,
    list: &mut PageDisplayList,
) {
    let bx0 = rect.x0 + 10.0;
    let by0 = rect.y0 + 9.0;
    let bx1 = (bx0 + 26.0).min(rect.x1 - 8.0);
    let by1 = (by0 + 30.0).min(rect.y1 - 8.0);
    if bx1 <= bx0 + 8.0 || by1 <= by0 + 8.0 {
        return;
    }
    let fold = 7.0;
    let mut page = kurbo::BezPath::new();
    page.move_to((bx0, by0));
    page.line_to((bx1 - fold, by0));
    page.line_to((bx1, by0 + fold));
    page.line_to((bx1, by1));
    page.line_to((bx0, by1));
    page.close_path();
    let tint = Rgba8::rgba(
        accent.r,
        accent.g,
        accent.b,
        if dark_canvas { 56 } else { 28 },
    );
    list.push(DisplayCommand::FillPath {
        path: page.clone(),
        color: tint,
    });
    list.push(DisplayCommand::StrokePath {
        path: page,
        color: adapt_color_for_dark_canvas(accent, dark_canvas),
        width_pt: 1.2,
    });
    let mut corner = kurbo::BezPath::new();
    corner.move_to((bx1 - fold, by0));
    corner.line_to((bx1 - fold, by0 + fold));
    corner.line_to((bx1, by0 + fold));
    list.push(DisplayCommand::StrokePath {
        path: corner,
        color: adapt_color_for_dark_canvas(accent, dark_canvas),
        width_pt: 1.0,
    });
}

pub(super) fn paint_media_center_emblem(
    rect: kurbo::Rect,
    kind: AttachmentCardKind,
    accent: Rgba8,
    list: &mut PageDisplayList,
) {
    let strip_h = 26.0_f64.min(rect.height() * 0.48).max(20.0);
    let stage_h = rect.height() - strip_h;
    if stage_h < 38.0 || rect.width() < 64.0 {
        return;
    }
    let cx = rect.x0 + rect.width() * 0.5;
    let cy = rect.y0 + stage_h * 0.5;
    let r = 16.0_f64.min(stage_h * 0.32);
    let badge_rect = kurbo::Rect::new(cx - r, cy - r, cx + r, cy + r);
    let circle_path = rounded_card_path(badge_rect, r);
    list.push(DisplayCommand::FillPath {
        path: circle_path.clone(),
        color: Rgba8::rgba(0x0F, 0x17, 0x2A, 200),
    });
    list.push(DisplayCommand::StrokePath {
        path: circle_path,
        color: accent,
        width_pt: 1.4,
    });
    let mut glyph = kurbo::BezPath::new();
    match kind {
        AttachmentCardKind::Video => {
            let tri = r * 0.45;
            glyph.move_to((cx - tri * 0.6, cy - tri));
            glyph.line_to((cx + tri * 1.0, cy));
            glyph.line_to((cx - tri * 0.6, cy + tri));
            glyph.close_path();
            list.push(DisplayCommand::FillPath {
                path: glyph,
                color: Rgba8::WHITE,
            });
        }
        AttachmentCardKind::OnlineMedia => {
            let d = r * 0.48;
            glyph.move_to((cx, cy - d));
            glyph.line_to((cx + d, cy));
            glyph.line_to((cx, cy + d));
            glyph.line_to((cx - d, cy));
            glyph.close_path();
            list.push(DisplayCommand::StrokePath {
                path: glyph,
                color: Rgba8::WHITE,
                width_pt: 1.5,
            });
        }
        AttachmentCardKind::Audio | AttachmentCardKind::OleObject => {
            let bar = r * 0.45;
            glyph.move_to((cx - bar, cy + bar * 0.35));
            glyph.line_to((cx - bar, cy - bar * 0.35));
            glyph.move_to((cx, cy + bar * 0.7));
            glyph.line_to((cx, cy - bar * 0.7));
            glyph.move_to((cx + bar, cy + bar * 0.45));
            glyph.line_to((cx + bar, cy - bar * 0.45));
            list.push(DisplayCommand::StrokePath {
                path: glyph,
                color: Rgba8::WHITE,
                width_pt: 1.8,
            });
        }
    }
}

pub(super) fn paint_attachment_card(
    card: &InlineAttachmentCard,
    is_poster_overlay: bool,
    dark_canvas: bool,
    list: &mut PageDisplayList,
) {
    if card.rect.width() <= 1.0 || card.rect.height() <= 1.0 {
        return;
    }
    let accent = card_accent_color(card);
    let (run_bg, effective_dark) = if !is_poster_overlay {
        let card_bg = adapt_shading_for_dark_canvas(Rgba8::rgb(0xF8, 0xFA, 0xFC), dark_canvas);
        let card_path = rounded_card_path(card.rect, 6.0);
        list.push(DisplayCommand::FillPath {
            path: card_path.clone(),
            color: card_bg,
        });
        list.push(DisplayCommand::StrokePath {
            path: card_path,
            color: adapt_color_for_dark_canvas(Rgba8::rgb(0xCB, 0xD5, 0xE1), dark_canvas),
            width_pt: 1.0,
        });
        paint_ole_file_emblem(card.rect, accent, dark_canvas, list);
        (card_bg, dark_canvas)
    } else {
        let strip_h = 26.0_f64.min(card.rect.height() * 0.48).max(20.0);
        let strip_rect = kurbo::Rect::new(
            card.rect.x0 + 1.0,
            (card.rect.y1 - strip_h).max(card.rect.y0 + 1.0),
            (card.rect.x1 - 1.0).max(card.rect.x0 + 2.0),
            (card.rect.y1 - 1.0).max(card.rect.y0 + 2.0),
        );
        let strip_bg = Rgba8::rgba(0x0F, 0x17, 0x2A, 224);
        fill_positive_rect(strip_rect, strip_bg, list);
        paint_media_center_emblem(card.rect, card.kind, accent, list);
        (Rgba8::rgb(0x0F, 0x17, 0x2A), false)
    };

    for (idx, run) in card.runs.iter().enumerate() {
        if idx == 0 && !card.kind_badge.is_empty() && run.width_pt > 0.0 {
            let pill_rect = kurbo::Rect::new(
                run.x_pt - 4.0,
                run.baseline_y_pt - run.ascent_pt - 1.5,
                run.x_pt + run.width_pt + 4.0,
                run.baseline_y_pt + run.descent_pt + 1.0,
            );
            list.push(DisplayCommand::FillPath {
                path: rounded_card_path(pill_rect, 3.0),
                color: accent,
            });
            paint_diagram_run(run, Some(accent), false, None, None, list);
        } else {
            paint_diagram_run(run, Some(run_bg), effective_dark, None, None, list);
        }
    }
}

pub(super) fn lookup_predecoded_media<'a>(
    cache: &'a PredecodedMediaCache,
    target: &PartId,
) -> Option<&'a PredecodedMediaEntry> {
    if let Some(entry) = cache.get(target) {
        return Some(entry);
    }
    let key = part_name_key(target.as_str());
    cache
        .iter()
        .find(|(k, _)| part_name_key(k.as_str()) == key)
        .map(|(_, v)| v)
}

pub(super) fn load_cached_media_part_rel(
    ctx: &mut PaintCtx<'_>,
    part_id: &PartId,
    rel_id: &str,
) -> Result<Option<CachedMedia>, PaintError> {
    let key = (part_id.as_str().to_owned(), rel_id.to_owned());
    if !ctx.media_cache.contains_key(&key) {
        let Some(media) = load_media_from_package(ctx.options, ctx.pkg, part_id, rel_id)? else {
            if ctx
                .pkg
                .relationships()
                .find_by_id(Some(part_id), rel_id)
                .is_none()
            {
                ctx.record_diag(
                    FidelityDiagnosticKind::MissingMediaRelationship,
                    "unresolved_rel_id",
                );
            } else if ctx.options.strict_predecoded_media {
                ctx.record_diag(
                    FidelityDiagnosticKind::UnsupportedEmbeddedMedia,
                    "skipped_strict_predecoded",
                );
            }
            return Ok(None);
        };
        if ctx.media_cache.len() >= MAX_PAINT_MEDIA_CACHE_ENTRIES {
            ctx.media_cache.pop_first();
        }
        ctx.media_cache.insert(key.clone(), media);
    }
    Ok(ctx.media_cache.get(&key).cloned())
}

pub(super) fn load_media_from_package(
    options: &PaintOptions,
    pkg: &OoxmlPackage,
    part_id: &PartId,
    rel_id: &str,
) -> Result<Option<CachedMedia>, PaintError> {
    let Some(rel) = pkg.relationships().find_by_id(Some(part_id), rel_id) else {
        return Ok(None);
    };
    if rel.target_mode != TargetMode::Internal {
        return Err(PaintError::ExternalRelationshipRejected {
            part: part_id.as_str().to_owned(),
            rel_id: rel_id.to_owned(),
            target: rel.raw_target.clone(),
        });
    }
    let target = rel
        .resolved_target
        .as_ref()
        .ok_or_else(|| PaintError::PackagePartRead {
            part: rel.raw_target.clone(),
            reason: "internal relationship has no resolved package target".to_owned(),
        })?;
    if let Some(predecoded) = options.predecoded_media.as_deref()
        && let Some(entry) = lookup_predecoded_media(predecoded, target)
    {
        let media = match entry {
            PredecodedMediaEntry::Raster { raster, .. } => CachedMedia::Raster(Arc::clone(raster)),
            PredecodedMediaEntry::Svg {
                width_px,
                height_px,
                commands,
            } => CachedMedia::PretranslatedSvg {
                width_px: *width_px,
                height_px: *height_px,
                commands: Arc::clone(commands),
            },
        };
        return Ok(Some(media));
    }
    if options.strict_predecoded_media {
        return Ok(None);
    }
    let bytes = pkg
        .raw_part(target)
        .ok_or_else(|| PaintError::PackagePartRead {
            part: target.as_str().to_owned(),
            reason: "embedded media part missing from OPC package".to_owned(),
        })?;
    let media = if looks_like_svg(target.as_str(), bytes) {
        CachedMedia::Svg(parse_svg_tree(bytes)?)
    } else {
        CachedMedia::Raster(Arc::new(decode_raster_image(bytes)?))
    };
    Ok(Some(media))
}

pub(super) fn emit_brush_fill(
    rect: kurbo::Rect,
    vector_path: Option<&kurbo::BezPath>,
    brush: PaintBrush,
    list: &mut PageDisplayList,
) {
    let path = vector_path
        .cloned()
        .unwrap_or_else(|| rect_to_closed_path(rect));
    list.push(DisplayCommand::FillPathBrush(Box::new(BrushFillPath {
        path,
        fill_rule: PaintFillRule::NonZero,
        brush,
    })));
}
