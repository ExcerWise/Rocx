use super::{
    ASVG_NS_URI, CommandError, CompressedImageTarget, CropRectFraction, EMU_PER_PT, EditorSession,
    HistoryGroup, ImageColorMode, ImageCompressPlanOptions, ImageCompressPreview,
    ImageCompressionFormat, ImageCompressionOptions, ImageCompressionPreset, NodeId, NodeKind,
    OoxmlElement, OoxmlPackage, OoxmlPart, PaintError, PartId, PartIndex, PlannedCompressionBatch,
    ShapeInsertSpec, ShapePresetKind, ShapeStrokeDash, ShapeSummary, ShapeTextInsets,
    ShapeVerticalAnchor, StoreRejection, StoryScope, TargetMode, TransactionOptions, TreeDocOp,
    Value, XmlNamespace, compress_raster_image, find_element_in_part, is_drawing_editable,
    is_xml_safe, json, obj_or_empty, opt_bool, opt_f64, opt_i64, opt_node_id, opt_str, opt_u64,
    opt_usize, parse_optional_drawing_anchor, read_drawing_effects, read_embedded_object_summary,
    read_shape_summary, reject_media_or_ole_picture_op, reject_unknown_keys,
    resolve_target_drawing_id, story_part, story_part_and_id, u32_to_usize,
};

pub(super) fn opt_i16(
    map: &serde_json::Map<String, Value>,
    key: &str,
) -> Result<Option<i16>, CommandError> {
    let Some(val) = opt_i64(map, key)? else {
        return Ok(None);
    };
    i16::try_from(val)
        .map(Some)
        .map_err(|_| CommandError::BadRequest(format!("`{key}` value {val} out of i16 range")))
}

pub(super) fn parse_effects_from_map(
    mut base: rocx_contracts::ImageEffectsSpec,
    map: &serde_json::Map<String, Value>,
) -> Result<rocx_contracts::ImageEffectsSpec, CommandError> {
    if opt_bool(map, "reset")? == Some(true) {
        return Ok(rocx_contracts::ImageEffectsSpec::default());
    }
    if let Some(mode_raw) = opt_str(map, "colorMode")? {
        base.color_mode = ImageColorMode::from_id_str(mode_raw).ok_or_else(|| {
            CommandError::BadRequest(format!("unknown image colorMode `{mode_raw}`"))
        })?;
    }
    if let Some(v) = opt_i16(map, "brightness")? {
        base.brightness = v;
    }
    if let Some(v) = opt_i16(map, "contrast")? {
        base.contrast = v;
    }
    if let Some(v) = opt_i16(map, "saturation")? {
        base.saturation = v;
    }
    if let Some(g) = opt_f64(map, "gamma")? {
        if !g.is_finite() {
            return Err(CommandError::BadRequest(
                "`gamma` must be finite".to_owned(),
            ));
        }
        base.gamma = g as f32;
    }
    if let Some(v) = opt_i16(map, "redOffset")? {
        base.red_offset = v;
    }
    if let Some(v) = opt_i16(map, "greenOffset")? {
        base.green_offset = v;
    }
    if let Some(v) = opt_i16(map, "blueOffset")? {
        base.blue_offset = v;
    }
    if let Some(raw_t) = opt_i64(map, "bilevelThreshold")? {
        base.bilevel_threshold = u8::try_from(raw_t).map_err(|_| {
            CommandError::BadRequest(format!("`bilevelThreshold` {raw_t} must be in 0..=255"))
        })?;
    }
    base.validate()
        .map_err(|e| CommandError::BadRequest(e.to_string()))?;
    Ok(base)
}

pub(super) fn exec_image_effects(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    let drawing_id = resolve_target_drawing_id(session, map)?;
    reject_media_or_ole_picture_op(session, drawing_id)?;
    let story = session.selection().story().clone();
    let current = story_part(session.package(), &story)
        .and_then(|part| find_element_in_part(part, drawing_id))
        .map(read_drawing_effects)
        .unwrap_or_default();
    let effects = parse_effects_from_map(current, map)?;
    let history_group = opt_u64(map, "historyGroup")?;
    let mut opts = TransactionOptions::interactive();
    if let Some(group) = history_group {
        opts.history_group = Some(HistoryGroup::new(group));
    }
    session.transact_story(
        story,
        [TreeDocOp::SetDrawingEffects {
            drawing_id,
            effects,
        }],
        opts,
    )?;
    Ok((
        true,
        json!({
            "drawingId": drawing_id.0,
            "colorMode": effects.color_mode.as_id_str(),
            "isIdentity": effects.is_identity(),
        }),
    ))
}

pub(super) fn looks_like_svg_payload(
    target_path: &str,
    content_type: Option<&str>,
    bytes: &[u8],
) -> bool {
    if target_path.to_ascii_lowercase().ends_with(".svg")
        || content_type.is_some_and(|ct| ct.eq_ignore_ascii_case("image/svg+xml"))
    {
        return true;
    }
    let slice = &bytes[..bytes.len().min(2048)];
    let Ok(text) = std::str::from_utf8(slice) else {
        return false;
    };
    let trimmed = text.trim_start_matches(['\u{FEFF}', ' ', '\t', '\r', '\n']);
    trimmed.starts_with("<svg") || (trimmed.starts_with("<?xml") && trimmed.contains("<svg"))
}

pub(super) fn inspect_drawing_blip_and_geom(
    drawing: &OoxmlElement,
) -> (Option<String>, bool, f64, f64, CropRectFraction) {
    let mut embed_rid = None;
    let mut has_svg_blip = false;
    let mut cx_emu = None;
    let mut cy_emu = None;
    let mut xfrm_cx = None;
    let mut xfrm_cy = None;
    let mut crop = CropRectFraction::default();

    let mut stack = vec![drawing];
    while let Some(el) = stack.pop() {
        match el.local_name.as_ref() {
            "blip" if el.namespace == XmlNamespace::DrawingMl => {
                if embed_rid.is_none() {
                    embed_rid = el.attr(&XmlNamespace::Rels, "embed").map(ToOwned::to_owned);
                }
            }
            "svgBlip" if el.namespace.as_str() == ASVG_NS_URI => {
                has_svg_blip = true;
            }
            "extent" if cx_emu.is_none() => {
                cx_emu = el
                    .attr(&XmlNamespace::None, "cx")
                    .and_then(|s| s.parse::<i64>().ok());
                cy_emu = el
                    .attr(&XmlNamespace::None, "cy")
                    .and_then(|s| s.parse::<i64>().ok());
            }
            "ext" if el.namespace == XmlNamespace::DrawingMl && xfrm_cx.is_none() => {
                xfrm_cx = el
                    .attr(&XmlNamespace::None, "cx")
                    .and_then(|s| s.parse::<i64>().ok());
                xfrm_cy = el
                    .attr(&XmlNamespace::None, "cy")
                    .and_then(|s| s.parse::<i64>().ok());
            }
            "srcRect" if el.namespace == XmlNamespace::DrawingMl => {
                let pct = |k: &str| {
                    el.attr(&XmlNamespace::None, k)
                        .and_then(|s| s.parse::<f64>().ok())
                        .map_or(0.0, |v| (v / 100_000.0).clamp(0.0, 0.99))
                };
                crop = CropRectFraction {
                    left: pct("l"),
                    top: pct("t"),
                    right: pct("r"),
                    bottom: pct("b"),
                };
            }
            _ => {}
        }
        for child in el.children.iter().rev() {
            if let Some(ce) = child.as_element() {
                stack.push(ce);
            }
        }
    }
    let w_pt = cx_emu
        .or(xfrm_cx)
        .filter(|&v| v > 0)
        .map_or(0.0, |v| v as f64 / EMU_PER_PT);
    let h_pt = cy_emu
        .or(xfrm_cy)
        .filter(|&v| v > 0)
        .map_or(0.0, |v| v as f64 / EMU_PER_PT);
    (embed_rid, has_svg_blip, w_pt, h_pt, crop)
}

pub(super) fn collect_part_drawings(elem: &OoxmlElement, out: &mut Vec<NodeId>) {
    if elem.kind == NodeKind::Drawing {
        out.push(elem.id);
        return;
    }
    for child in &elem.children {
        if let Some(ce) = child.as_element() {
            collect_part_drawings(ce, out);
        }
    }
}

pub(super) fn is_document_story_part(part: &OoxmlPart) -> bool {
    let name = part.part_id.as_str();
    !name.ends_with(".rels")
        && (part.root.kind == NodeKind::Document
            || (part.root.namespace == XmlNamespace::Wml
                && matches!(
                    part.root.local_name.as_ref(),
                    "hdr" | "ftr" | "footnotes" | "endnotes"
                )))
}

pub(super) fn collect_compress_candidates(
    pkg: &OoxmlPackage,
    story: &StoryScope,
    target_drawing: Option<NodeId>,
    apply_to_all: bool,
    filter_uneditable: bool,
) -> Result<Vec<(PartId, NodeId)>, CommandError> {
    if !apply_to_all {
        let Some(did) = target_drawing else {
            return Err(CommandError::Rejected(StoreRejection::InvalidOperation(
                "no drawing selected".to_owned(),
            )));
        };
        let Some((part_id, part)) = story_part_and_id(pkg, story) else {
            return Err(CommandError::Rejected(StoreRejection::NodeNotFound));
        };
        if find_element_in_part(part, did).is_none() {
            return Err(CommandError::Rejected(StoreRejection::NodeNotFound));
        }
        if filter_uneditable {
            let idx = PartIndex::build(part);
            if !is_drawing_editable(pkg, &part_id, &idx, did) {
                return Ok(Vec::new());
            }
        }
        return Ok(vec![(part_id, did)]);
    }

    let mut candidates = Vec::new();
    for (part_id, part) in pkg.parts() {
        if !is_document_story_part(part) {
            continue;
        }
        let mut ids = Vec::new();
        collect_part_drawings(&part.root, &mut ids);
        if ids.is_empty() {
            continue;
        }
        let idx = filter_uneditable.then(|| PartIndex::build(part));
        for id in ids {
            if let Some(elem) = find_element_in_part(part, id)
                && read_embedded_object_summary(pkg, part_id, elem, None).is_some()
            {
                continue;
            }
            if let Some(ref part_idx) = idx
                && !is_drawing_editable(pkg, part_id, part_idx, id)
            {
                continue;
            }
            candidates.push((part_id.clone(), id));
        }
    }
    Ok(candidates)
}

pub(super) fn plan_single_drawing_compression(
    pkg: &OoxmlPackage,
    part_id: &PartId,
    drawing_id: NodeId,
    plan_opts: ImageCompressPlanOptions,
    preview: &mut ImageCompressPreview,
) -> Result<Option<CompressedImageTarget>, CommandError> {
    let Some(part) = pkg.part(part_id) else {
        return Ok(None);
    };
    let Some(drawing) = find_element_in_part(part, drawing_id) else {
        return Ok(None);
    };
    let (embed_rid_opt, has_svg_blip, w_pt, h_pt, crop) = inspect_drawing_blip_and_geom(drawing);
    if has_svg_blip {
        preview.skipped_svg_count += 1;
        return Ok(None);
    }
    let Some(rel_id) = embed_rid_opt else {
        return Ok(None);
    };
    let Some(rel) = pkg.relationships().find_by_id(Some(part_id), &rel_id) else {
        return Ok(None);
    };
    if rel.target_mode != TargetMode::Internal {
        return Ok(None);
    }
    let Some(target_media) = &rel.resolved_target else {
        return Ok(None);
    };
    let Some(raw_bytes) = pkg.raw_part(target_media) else {
        return Ok(None);
    };
    let media_ct = pkg.content_types().resolve(target_media.as_str());
    if looks_like_svg_payload(target_media.as_str(), media_ct, raw_bytes) {
        preview.skipped_svg_count += 1;
        return Ok(None);
    }

    let img_opts = ImageCompressionOptions {
        target_ppi: plan_opts.effective_target_ppi(),
        jpeg_quality: plan_opts.jpeg_quality,
        jxl_quality: plan_opts.jxl_quality,
        format: plan_opts.format,
        display_width_pt: w_pt,
        display_height_pt: h_pt,
        crop,
        delete_cropped_areas: plan_opts.delete_cropped_areas,
    };
    let res = match compress_raster_image(raw_bytes, &img_opts) {
        Ok(r) => r,
        Err(PaintError::UnsupportedImageFormat(_)) => {
            preview.skipped_unshrunk_count += 1;
            return Ok(None);
        }
        Err(err) => return Err(CommandError::BadRequest(err.to_string())),
    };
    if res.bytes.len() >= raw_bytes.len() {
        preview.skipped_unshrunk_count += 1;
        return Ok(None);
    }
    preview.target_count += 1;
    preview.original_bytes = preview.original_bytes.saturating_add(raw_bytes.len());
    preview.compressed_bytes = preview.compressed_bytes.saturating_add(res.bytes.len());
    Ok(Some(CompressedImageTarget {
        part_id: Some(part_id.clone()),
        drawing_id,
        content_type: res.content_type.to_owned(),
        bytes: res.bytes,
        reset_crop: res.crop_baked,
    }))
}

pub(super) fn plan_image_compression(
    pkg: &OoxmlPackage,
    story: &StoryScope,
    target_drawing: Option<NodeId>,
    opts: ImageCompressPlanOptions,
    filter_uneditable: bool,
) -> Result<PlannedCompressionBatch, CommandError> {
    let candidates = collect_compress_candidates(
        pkg,
        story,
        target_drawing,
        opts.apply_to_all,
        filter_uneditable,
    )?;
    let mut targets = Vec::new();
    let mut preview = ImageCompressPreview::default();
    for (part_id, drawing_id) in candidates {
        if let Some(target) =
            plan_single_drawing_compression(pkg, &part_id, drawing_id, opts, &mut preview)?
        {
            targets.push(target);
        }
    }
    Ok(PlannedCompressionBatch { targets, preview })
}

/// Computes live byte-savings preview for [`ActiveDialog::CompressImage`](super) without mutating `session`.
pub fn preview_image_compression(
    session: &EditorSession,
    opts: ImageCompressPlanOptions,
) -> Result<ImageCompressPreview, CommandError> {
    let batch = plan_image_compression(
        session.package(),
        session.selection().story(),
        session.selection().selected_drawing(),
        opts,
        true,
    )?;
    Ok(batch.preview)
}

pub(super) fn parse_compress_preset(raw: &str) -> Result<ImageCompressionPreset, CommandError> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "print220" | "print" | "220" => Ok(ImageCompressionPreset::Print220),
        "web150" | "web" | "150" => Ok(ImageCompressionPreset::Web150),
        "email96" | "email" | "96" => Ok(ImageCompressionPreset::Email96),
        "custom" => Ok(ImageCompressionPreset::Custom),
        _ => Err(CommandError::BadRequest(format!(
            "unknown image compression preset `{raw}`"
        ))),
    }
}

pub(super) fn parse_compress_format(raw: &str) -> Result<ImageCompressionFormat, CommandError> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "auto" => Ok(ImageCompressionFormat::Auto),
        "jpeg" | "jpg" => Ok(ImageCompressionFormat::Jpeg),
        "png" => Ok(ImageCompressionFormat::Png),
        "jxl" | "jpegxl" | "jpeg-xl" | "jpeg_xl" => Ok(ImageCompressionFormat::Jxl),
        _ => Err(CommandError::BadRequest(format!(
            "unknown image compression format `{raw}`"
        ))),
    }
}

pub(super) fn parse_compress_quality_param(
    map: &serde_json::Map<String, Value>,
    key: &str,
) -> Result<Option<u8>, CommandError> {
    match opt_i64(map, key)? {
        Some(q) => {
            let q8 = u8::try_from(q).map_err(|_| {
                CommandError::BadRequest(format!("`{key}` {q} must be in 10..=100"))
            })?;
            if !(10..=100).contains(&q8) {
                return Err(CommandError::BadRequest(format!(
                    "`{key}` {q8} must be in 10..=100"
                )));
            }
            Ok(Some(q8))
        }
        None => Ok(None),
    }
}

pub(super) fn parse_compress_plan_options(
    map: &serde_json::Map<String, Value>,
) -> Result<ImageCompressPlanOptions, CommandError> {
    let raw_target_ppi = opt_i64(map, "targetPpi")?;
    let custom_ppi = match raw_target_ppi {
        Some(v) => {
            let ppi = u16::try_from(v).map_err(|_| {
                CommandError::BadRequest(format!("`targetPpi` {v} must be in 1..=2400"))
            })?;
            if !(1..=2400).contains(&ppi) {
                return Err(CommandError::BadRequest(format!(
                    "`targetPpi` {ppi} must be in 1..=2400"
                )));
            }
            Some(ppi)
        }
        None => None,
    };
    let preset = match opt_str(map, "preset")? {
        Some(raw) => parse_compress_preset(raw)?,
        None if custom_ppi.is_some() => ImageCompressionPreset::Custom,
        None => ImageCompressionPreset::Print220,
    };
    if preset == ImageCompressionPreset::Custom && custom_ppi.is_none() {
        return Err(CommandError::BadRequest(
            "`custom` compression preset requires `targetPpi`".to_owned(),
        ));
    }
    let quality_opt = parse_compress_quality_param(map, "quality")?;
    let jpeg_quality_opt = parse_compress_quality_param(map, "jpegQuality")?;
    let jxl_quality_opt = parse_compress_quality_param(map, "jxlQuality")?;
    let jxl_lossless = opt_bool(map, "jxlLossless")?.unwrap_or(false);
    if jxl_lossless && jxl_quality_opt.is_some_and(|q| q < 100) {
        return Err(CommandError::BadRequest(
            "`jxlLossless` conflicts with `jxlQuality` < 100".to_owned(),
        ));
    }
    let jpeg_quality = jpeg_quality_opt.or(quality_opt).unwrap_or(85);
    let jxl_quality = if jxl_lossless {
        Some(100)
    } else {
        jxl_quality_opt.or(quality_opt)
    };
    let format = match opt_str(map, "format")? {
        Some(raw) => parse_compress_format(raw)?,
        None => ImageCompressionFormat::Auto,
    };
    let delete_cropped_areas = opt_bool(map, "deleteCroppedAreas")?.unwrap_or(false);
    let apply_to_all = opt_bool(map, "applyToAll")?.unwrap_or(false);

    Ok(ImageCompressPlanOptions {
        preset,
        custom_ppi,
        jpeg_quality,
        jxl_quality,
        format,
        delete_cropped_areas,
        apply_to_all,
    })
}

pub(super) fn exec_image_compress(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    let opts = parse_compress_plan_options(map)?;
    let target_drawing = if opts.apply_to_all {
        opt_node_id(map, "drawingId")?.or_else(|| session.selection().selected_drawing())
    } else {
        let drawing_id = resolve_target_drawing_id(session, map)?;
        reject_media_or_ole_picture_op(session, drawing_id)?;
        Some(drawing_id)
    };
    let story = session.selection().story().clone();
    let batch = plan_image_compression(
        session.package(),
        &story,
        target_drawing,
        opts,
        opts.apply_to_all,
    )?;
    if batch.targets.is_empty() {
        return Ok((
            false,
            json!({
                "compressedCount": 0,
                "skippedSvgCount": batch.preview.skipped_svg_count,
                "skippedUnshrunkCount": batch.preview.skipped_unshrunk_count,
                "originalBytes": 0,
                "compressedBytes": 0,
                "savedBytes": 0,
            }),
        ));
    }

    session.transact_story(
        story,
        [TreeDocOp::CompressDrawingImages {
            targets: batch.targets,
        }],
        TransactionOptions::interactive(),
    )?;
    let p = batch.preview;
    Ok((
        true,
        json!({
            "compressedCount": p.target_count,
            "skippedSvgCount": p.skipped_svg_count,
            "skippedUnshrunkCount": p.skipped_unshrunk_count,
            "originalBytes": p.original_bytes,
            "compressedBytes": p.compressed_bytes,
            "savedBytes": p.saved_bytes(),
        }),
    ))
}

pub(super) fn parse_shape_preset_arg(raw: &str) -> Result<ShapePresetKind, CommandError> {
    ShapePresetKind::from_prst_str(raw)
        .ok_or_else(|| CommandError::BadRequest(format!("unknown shape preset: {raw}")))
}

pub(super) fn parse_shape_dash_arg(raw: &str) -> Result<ShapeStrokeDash, CommandError> {
    ShapeStrokeDash::from_prst_str(raw)
        .ok_or_else(|| CommandError::BadRequest(format!("unknown shape strokeDash: {raw}")))
}

pub(super) fn parse_vertical_anchor_arg(raw: &str) -> Result<ShapeVerticalAnchor, CommandError> {
    match raw {
        "t" | "top" => Ok(ShapeVerticalAnchor::Top),
        "ctr" | "center" | "middle" => Ok(ShapeVerticalAnchor::Center),
        "b" | "bottom" => Ok(ShapeVerticalAnchor::Bottom),
        _ => Err(CommandError::BadRequest(format!(
            "unknown verticalAnchor: {raw}"
        ))),
    }
}

pub(super) fn normalize_shape_hex(raw: &str) -> Result<String, CommandError> {
    let trimmed = raw.trim().trim_start_matches('#');
    if trimmed.len() != 6 || !trimmed.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(CommandError::BadRequest(format!(
            "invalid 6-digit hex color: {raw}"
        )));
    }
    Ok(trimmed.to_ascii_uppercase())
}

pub(super) fn parse_opt_hex_patch(
    map: &serde_json::Map<String, Value>,
    key: &str,
) -> Result<Option<Option<String>>, CommandError> {
    match map.get(key) {
        None => Ok(None),
        Some(Value::Null) => Ok(Some(None)),
        Some(Value::String(s)) => Ok(Some(Some(normalize_shape_hex(s)?))),
        Some(_) => Err(CommandError::BadRequest(format!(
            "{key} must be a 6-digit hex color string or null"
        ))),
    }
}

pub(super) fn parse_opt_text_insets(
    map: &serde_json::Map<String, Value>,
) -> Result<Option<ShapeTextInsets>, CommandError> {
    let Some(val) = map.get("textInsets") else {
        return Ok(None);
    };
    let obj = val
        .as_object()
        .ok_or_else(|| CommandError::BadRequest("textInsets must be an object".to_owned()))?;
    reject_unknown_keys(obj, &["leftEmu", "topEmu", "rightEmu", "bottomEmu"])?;
    let def = ShapeTextInsets::default();
    Ok(Some(ShapeTextInsets {
        left_emu: opt_i64(obj, "leftEmu")?.unwrap_or(def.left_emu),
        top_emu: opt_i64(obj, "topEmu")?.unwrap_or(def.top_emu),
        right_emu: opt_i64(obj, "rightEmu")?.unwrap_or(def.right_emu),
        bottom_emu: opt_i64(obj, "bottomEmu")?.unwrap_or(def.bottom_emu),
    }))
}

pub(super) fn shape_summary_to_json(summary: &ShapeSummary) -> Value {
    let anchor_str = match summary.vertical_anchor {
        ShapeVerticalAnchor::Top => "t",
        ShapeVerticalAnchor::Center => "ctr",
        ShapeVerticalAnchor::Bottom => "b",
    };
    json!({
        "drawingId": summary.drawing_id.0,
        "preset": summary.preset.map(|p| p.as_prst_str()),
        "fillHex": summary.fill_hex,
        "strokeHex": summary.stroke_hex,
        "strokeWidthEmu": summary.stroke_width_emu,
        "strokeDash": summary.stroke_dash.as_prst_str(),
        "isTextbox": summary.is_textbox,
        "verticalAnchor": anchor_str,
        "textInsets": {
            "leftEmu": summary.text_insets.left_emu,
            "topEmu": summary.text_insets.top_emu,
            "rightEmu": summary.text_insets.right_emu,
            "bottomEmu": summary.text_insets.bottom_emu,
        },
        "linkedTxbxId": summary.linked_txbx_id,
        "linkedTxbxSeq": summary.linked_txbx_seq,
        "bodyText": summary.body_text,
    })
}

pub(super) fn read_shape_summary_json(
    session: &EditorSession,
    drawing_id: NodeId,
) -> Result<Value, CommandError> {
    let story = session.selection().story();
    let (part_id, _) = story_part_and_id(session.package(), story).ok_or_else(|| {
        CommandError::Rejected(StoreRejection::InvalidOperation(
            "active story part not found".to_owned(),
        ))
    })?;
    let summary = read_shape_summary(session.package(), &part_id, drawing_id).ok_or_else(|| {
        CommandError::Rejected(StoreRejection::InvalidOperation(
            "selected drawing is not a shape".to_owned(),
        ))
    })?;
    Ok(shape_summary_to_json(&summary))
}

pub(super) fn parse_line_end_arg(raw: &str) -> Result<String, CommandError> {
    if matches!(
        raw,
        "none" | "triangle" | "stealth" | "diamond" | "oval" | "arrow"
    ) {
        Ok(raw.to_owned())
    } else {
        Err(CommandError::BadRequest(format!(
            "unsupported line end arrow `{raw}`"
        )))
    }
}

pub(super) fn parse_shape_insert_spec(
    map: &serde_json::Map<String, Value>,
    default_textbox: bool,
) -> Result<ShapeInsertSpec, CommandError> {
    let preset = match opt_str(map, "preset")? {
        Some(raw) => parse_shape_preset_arg(raw)?,
        None => ShapePresetKind::Rect,
    };
    let is_textbox = opt_bool(map, "isTextbox")?.unwrap_or(default_textbox);
    let default_h = if is_textbox { 457_200 } else { 914_400 };
    let width_emu = opt_i64(map, "widthEmu")?.unwrap_or(1_828_800);
    let height_emu = opt_i64(map, "heightEmu")?.unwrap_or(default_h);
    let default_name = if is_textbox { "Text Box" } else { "Shape" };
    let name = opt_str(map, "name")?.unwrap_or(default_name).to_owned();
    if !is_xml_safe(&name) {
        return Err(CommandError::BadRequest("invalid shape name".to_owned()));
    }
    let alt_text = opt_str(map, "altText")?.map(ToOwned::to_owned);
    if let Some(alt) = alt_text.as_deref()
        && !is_xml_safe(alt)
    {
        return Err(CommandError::BadRequest("invalid shape altText".to_owned()));
    }
    let default_fill = if is_textbox { "FFFFFF" } else { "4F81BD" };
    let default_stroke = if is_textbox { "000000" } else { "2F5597" };
    let fill_hex = match parse_opt_hex_patch(map, "fillHex")? {
        None => Some(default_fill.to_owned()),
        Some(v) => v,
    };
    let stroke_hex = match parse_opt_hex_patch(map, "strokeHex")? {
        None => Some(default_stroke.to_owned()),
        Some(v) => v,
    };
    let stroke_width_emu =
        opt_i64(map, "strokeWidthEmu")?.unwrap_or(if is_textbox { 9_525 } else { 12_700 });
    let stroke_dash = match opt_str(map, "strokeDash")? {
        Some(raw) => parse_shape_dash_arg(raw)?,
        None => ShapeStrokeDash::Solid,
    };
    let text_arg = opt_str(map, "text")?.or(opt_str(map, "bodyText")?);
    let body_text = if is_textbox {
        Some(text_arg.unwrap_or("").to_owned())
    } else {
        text_arg.map(ToOwned::to_owned)
    };
    let vertical_anchor = match opt_str(map, "verticalAnchor")? {
        Some(raw) => parse_vertical_anchor_arg(raw)?,
        None => ShapeVerticalAnchor::Top,
    };
    let text_insets = parse_opt_text_insets(map)?;
    let head_end = opt_str(map, "headEnd")?
        .map(parse_line_end_arg)
        .transpose()?;
    let tail_end = opt_str(map, "tailEnd")?
        .map(parse_line_end_arg)
        .transpose()?;
    Ok(ShapeInsertSpec {
        preset,
        width_emu,
        height_emu,
        name,
        alt_text,
        fill_hex,
        stroke_hex,
        stroke_width_emu,
        stroke_dash,
        is_textbox,
        body_text,
        vertical_anchor,
        text_insets,
        head_end,
        tail_end,
    })
}

pub(super) fn exec_insert_shape_inner(
    session: &mut EditorSession,
    params: &Value,
    default_textbox: bool,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(
        map,
        &[
            "preset",
            "widthEmu",
            "heightEmu",
            "name",
            "altText",
            "fillHex",
            "strokeHex",
            "strokeWidthEmu",
            "strokeDash",
            "isTextbox",
            "text",
            "bodyText",
            "verticalAnchor",
            "textInsets",
            "paragraphId",
            "offset",
            "anchor",
            "headEnd",
            "tailEnd",
        ],
    )?;
    let spec = parse_shape_insert_spec(map, default_textbox)?;
    let anchor = parse_optional_drawing_anchor(map.get("anchor"))?;
    let story = session.selection().story().clone();
    let ordered = session.ordered_selection();
    let paragraph_id = opt_node_id(map, "paragraphId")?.unwrap_or(ordered.start.paragraph_id);
    let offset = opt_usize(map, "offset")?.unwrap_or(u32_to_usize(ordered.start.utf16_offset));

    let change = session.transact_story(
        story.clone(),
        [TreeDocOp::InsertShape {
            paragraph_id,
            offset,
            spec,
            anchor,
        }],
        TransactionOptions::interactive(),
    )?;
    let drawing_id =
        story_part(session.package(), &story).and_then(|part| {
            change.created_nodes.iter().copied().find(|&id| {
                find_element_in_part(part, id).is_some_and(|e| e.kind == NodeKind::Drawing)
            })
        });
    if let Some(id) = drawing_id {
        session
            .selection_mut_direct()
            .set_selected_drawing(Some(id));
        return Ok((true, read_shape_summary_json(session, id)?));
    }
    Ok((true, json!({ "drawingId": Value::Null })))
}

pub(super) fn exec_insert_shape(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    exec_insert_shape_inner(session, params, false)
}
