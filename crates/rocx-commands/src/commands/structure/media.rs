use super::{
    BarcodeSpec, BarcodeSymbology, CommandError, EditorSession, EmbeddedMediaSpec,
    EmbeddedObjectKind, EmbeddedObjectSummary, EmbeddedObjectUpdateSpec, MAX_EMBEDDED_OBJECT_BYTES,
    MediaPosterImage, NodeId, NodeKind, OoxmlElement, OoxmlPackage, OoxmlPart, PartId,
    QrErrorCorrection, StoreRejection, StoryScope, TransactionOptions, TreeDocOp, Value,
    check_paragraphs_unprotected, decode_base64_bounded, ec_level_id_str,
    extract_embedded_object_bytes_in_part, find_element_in_part, find_enclosing_paragraph, json,
    localized_reason, normalize_hex_rgb, obj_or_empty, opt_bool, opt_i64, opt_node_id, opt_str,
    opt_usize, parse_ec_level_str, parse_optional_drawing_anchor, parse_symbology_str,
    read_barcode_spec, read_bounded_file, read_embedded_object_summary, reject_unknown_keys,
    req_str, resolve_read_str, resolve_story_and_part_matching, resolve_target_drawing_id,
    story_part, story_part_and_id, story_scope_for_part_id, symbology_id_str, u32_to_usize,
    write_document_bytes,
};

pub(super) fn parse_barcode_symbology_arg(raw: &str) -> Result<BarcodeSymbology, CommandError> {
    parse_symbology_str(raw)
        .ok_or_else(|| CommandError::BadRequest(format!("unsupported barcode symbology `{raw}`")))
}

pub(super) fn parse_barcode_ec_arg(raw: &str) -> Result<QrErrorCorrection, CommandError> {
    parse_ec_level_str(raw)
        .ok_or_else(|| CommandError::BadRequest(format!("unsupported QR error correction `{raw}`")))
}

pub(super) fn parse_barcode_bg_patch(
    map: &serde_json::Map<String, Value>,
    default_bg: Option<String>,
) -> Result<Option<String>, CommandError> {
    match map.get("bgHex") {
        None => Ok(default_bg),
        Some(Value::Null) => Ok(None),
        Some(Value::String(s)) => {
            if s.trim().is_empty() {
                Ok(None)
            } else {
                Ok(Some(normalize_hex_rgb(s)?))
            }
        }
        Some(_) => Err(CommandError::BadRequest(
            "parameter `bgHex` must be a hex string or null".to_owned(),
        )),
    }
}

pub(super) fn barcode_spec_to_json(drawing_id: NodeId, spec: &BarcodeSpec) -> Value {
    json!({
        "drawingId": drawing_id.0,
        "symbology": symbology_id_str(spec.symbology),
        "payload": spec.payload,
        "ecLevel": ec_level_id_str(spec.ec_level),
        "fgHex": spec.fg_hex,
        "bgHex": spec.bg_hex,
        "showHumanText": spec.show_human_text,
        "widthEmu": spec.width_emu,
        "heightEmu": spec.height_emu,
    })
}

pub(super) fn read_barcode_summary_json(
    session: &EditorSession,
    drawing_id: NodeId,
) -> Result<Value, CommandError> {
    let story = session.selection().story();
    let (_, part) = story_part_and_id(session.package(), story).ok_or_else(|| {
        CommandError::Rejected(StoreRejection::InvalidOperation(
            "active story part not found".to_owned(),
        ))
    })?;
    let elem = find_element_in_part(part, drawing_id)
        .ok_or(CommandError::Rejected(StoreRejection::NodeNotFound))?;
    let spec = read_barcode_spec(elem).ok_or_else(|| {
        CommandError::Rejected(StoreRejection::InvalidOperation(
            "selected drawing is not a barcode".to_owned(),
        ))
    })?;
    Ok(barcode_spec_to_json(drawing_id, &spec))
}

pub(super) fn build_barcode_spec_from_map(
    map: &serde_json::Map<String, Value>,
    base: BarcodeSpec,
) -> Result<BarcodeSpec, CommandError> {
    let symbology = match opt_str(map, "symbology")? {
        Some(raw) => parse_barcode_symbology_arg(raw)?,
        None => base.symbology,
    };
    let payload = match opt_str(map, "payload")? {
        Some(s) => s.to_owned(),
        None => base.payload,
    };
    let ec_level = match opt_str(map, "ecLevel")? {
        Some(raw) => parse_barcode_ec_arg(raw)?,
        None => base.ec_level,
    };
    let fg_hex = match opt_str(map, "fgHex")? {
        Some(raw) => normalize_hex_rgb(raw)?,
        None => base.fg_hex,
    };
    let bg_hex = parse_barcode_bg_patch(map, base.bg_hex)?;
    let show_human_text = opt_bool(map, "showHumanText")?.unwrap_or(base.show_human_text);
    let width_emu = opt_i64(map, "widthEmu")?.unwrap_or(base.width_emu);
    let height_emu = opt_i64(map, "heightEmu")?.unwrap_or(base.height_emu);
    Ok(BarcodeSpec {
        symbology,
        payload,
        ec_level,
        fg_hex,
        bg_hex,
        show_human_text,
        width_emu,
        height_emu,
    })
}

pub(super) fn exec_insert_barcode(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(
        map,
        &[
            "symbology",
            "payload",
            "ecLevel",
            "fgHex",
            "bgHex",
            "showHumanText",
            "widthEmu",
            "heightEmu",
            "paragraphId",
            "offset",
            "anchor",
            "headEnd",
            "tailEnd",
        ],
    )?;
    let spec = build_barcode_spec_from_map(map, BarcodeSpec::default())?;
    let anchor = parse_optional_drawing_anchor(map.get("anchor"))?;
    let is_inline = anchor.is_none();
    let story = session.selection().story().clone();
    let ordered = session.ordered_selection();
    let paragraph_id = opt_node_id(map, "paragraphId")?.unwrap_or(ordered.start.paragraph_id);
    let offset = opt_usize(map, "offset")?.unwrap_or(u32_to_usize(ordered.start.utf16_offset));

    let change = session.transact_story(
        story.clone(),
        [TreeDocOp::InsertBarcode {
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
        if is_inline {
            let part_id = story_part_and_id(session.package(), &story)
                .map(|(pid, _)| pid)
                .unwrap_or_else(|| session.selection().part_id().clone());
            let next_offset = u32::try_from(offset.saturating_add(1)).unwrap_or(u32::MAX);
            let mut next_sel = crate::selection::DocumentSelection::collapsed(
                story.clone(),
                rocx_layout::CaretPosition {
                    part_id,
                    paragraph_id,
                    utf16_offset: next_offset,
                },
            );
            next_sel.set_selected_drawing(Some(id));
            let _ = session.set_selection(next_sel);
        } else {
            session
                .selection_mut_direct()
                .set_selected_drawing(Some(id));
        }
        return Ok((true, read_barcode_summary_json(session, id)?));
    }
    Ok((true, json!({ "drawingId": Value::Null })))
}

pub(super) fn exec_barcode_update(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(
        map,
        &[
            "drawingId",
            "symbology",
            "payload",
            "ecLevel",
            "fgHex",
            "bgHex",
            "showHumanText",
            "widthEmu",
            "heightEmu",
        ],
    )?;
    let drawing_id = resolve_target_drawing_id(session, map)?;
    let story = session.selection().story().clone();
    let (_, part) = story_part_and_id(session.package(), &story).ok_or_else(|| {
        CommandError::Rejected(StoreRejection::InvalidOperation(
            "active story part not found".to_owned(),
        ))
    })?;
    let current = find_element_in_part(part, drawing_id)
        .and_then(read_barcode_spec)
        .ok_or_else(|| {
            CommandError::Rejected(StoreRejection::InvalidOperation(
                "selected drawing is not a barcode".to_owned(),
            ))
        })?;
    let spec = build_barcode_spec_from_map(map, current)?;
    session.transact_story(
        story,
        [TreeDocOp::UpdateBarcode { drawing_id, spec }],
        TransactionOptions::interactive(),
    )?;
    Ok((true, read_barcode_summary_json(session, drawing_id)?))
}

pub(super) fn exec_barcode_inspect(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(map, &["drawingId"])?;
    let drawing_id = resolve_target_drawing_id(session, map)?;
    Ok((false, read_barcode_summary_json(session, drawing_id)?))
}

pub(super) fn embedded_kind_id_str(kind: EmbeddedObjectKind) -> &'static str {
    match kind {
        EmbeddedObjectKind::OleObject => "oleObject",
        EmbeddedObjectKind::Audio => "audio",
        EmbeddedObjectKind::Video => "video",
        EmbeddedObjectKind::OnlineMedia => "onlineMedia",
    }
}

pub(super) fn embedded_summary_to_json(s: &EmbeddedObjectSummary) -> Value {
    json!({
        "nodeId": s.node_id.0,
        "drawingId": s.node_id.0,
        "partId": s.part_id.as_str(),
        "kind": embedded_kind_id_str(s.kind),
        "label": s.label,
        "filename": s.filename,
        "kindBadge": s.kind_badge,
        "sizeLabel": s.size_label,
        "sizeBytes": s.size_bytes,
        "progId": s.prog_id,
        "onlineUrl": s.online_url,
        "targetPart": s.target_part.as_ref().map(PartId::as_str),
        "displayAsIcon": s.display_as_icon,
    })
}

pub(super) fn summarize_embedded_in_part(
    pkg: &OoxmlPackage,
    part_id: &PartId,
    part: &OoxmlPart,
    elem: &OoxmlElement,
    node_id: NodeId,
) -> Result<EmbeddedObjectSummary, CommandError> {
    let para_id = find_enclosing_paragraph(&part.root, node_id, None);
    read_embedded_object_summary(pkg, part_id, elem, para_id).ok_or_else(|| {
        CommandError::Rejected(StoreRejection::InvalidOperation(
            "node is not an embedded OLE object or media card".to_owned(),
        ))
    })
}

pub(super) fn read_embedded_summary_in_explicit_part(
    session: &EditorSession,
    part_id: &PartId,
    node_id: NodeId,
) -> Result<(Option<StoryScope>, EmbeddedObjectSummary), CommandError> {
    let pkg = session.package();
    let part = pkg
        .part(part_id)
        .ok_or(CommandError::Rejected(StoreRejection::NodeNotFound))?;
    let elem = find_element_in_part(part, node_id)
        .ok_or(CommandError::Rejected(StoreRejection::NodeNotFound))?;
    let summary = summarize_embedded_in_part(pkg, part_id, part, elem, node_id)?;
    let story = story_scope_for_part_id(pkg, part_id);
    Ok((story, summary))
}

pub(super) fn read_embedded_summary_with_story(
    session: &EditorSession,
    node_id: NodeId,
    explicit_part: Option<&PartId>,
) -> Result<(Option<StoryScope>, EmbeddedObjectSummary), CommandError> {
    if let Some(part_id) = explicit_part {
        return read_embedded_summary_in_explicit_part(session, part_id, node_id);
    }
    let pkg = session.package();
    if let Some((story, part_id, part, elem)) =
        resolve_story_and_part_matching(session, node_id, |p, pid, el| {
            read_embedded_object_summary(p, pid, el, None).is_some()
        })
    {
        let summary = summarize_embedded_in_part(pkg, &part_id, part, elem, node_id)?;
        return Ok((Some(story), summary));
    }
    let mut saw_non_embedded = false;
    for (part_id, part) in pkg.parts() {
        if part_id.as_str().ends_with(".rels") {
            continue;
        }
        if let Some(elem) = find_element_in_part(part, node_id) {
            if let Ok(summary) = summarize_embedded_in_part(pkg, part_id, part, elem, node_id) {
                return Ok((None, summary));
            }
            saw_non_embedded = true;
        }
    }
    if saw_non_embedded {
        return Err(CommandError::Rejected(StoreRejection::InvalidOperation(
            "node is not an embedded OLE object or media card".to_owned(),
        )));
    }
    Err(CommandError::Rejected(StoreRejection::NodeNotFound))
}

pub(super) fn read_embedded_summary_struct(
    session: &EditorSession,
    node_id: NodeId,
) -> Result<EmbeddedObjectSummary, CommandError> {
    read_embedded_summary_with_story(session, node_id, None).map(|(_, summary)| summary)
}

pub(super) fn parse_opt_part_id(
    map: &serde_json::Map<String, Value>,
) -> Result<Option<PartId>, CommandError> {
    opt_str(map, "partId")?
        .map(PartId::new)
        .transpose()
        .map_err(|e| CommandError::BadRequest(e.to_string()))
}

pub(super) fn read_embedded_summary_json(
    session: &EditorSession,
    node_id: NodeId,
) -> Result<Value, CommandError> {
    let summary = read_embedded_summary_struct(session, node_id)?;
    Ok(embedded_summary_to_json(&summary))
}

pub(super) fn read_sandboxed_media_payload(
    session: &EditorSession,
    map: &serde_json::Map<String, Value>,
    max_bytes: usize,
) -> Result<Option<(String, Vec<u8>)>, CommandError> {
    let path_opt = opt_str(map, "path")?;
    let b64_opt = opt_str(map, "bytesBase64")?;
    if path_opt.is_some() && b64_opt.is_some() {
        return Err(CommandError::BadRequest(
            "specify either `path` or `bytesBase64`, not both".to_owned(),
        ));
    }
    if let Some(raw_path) = path_opt {
        let path = resolve_read_str(session, raw_path)?;
        let bytes = read_bounded_file(&path, max_bytes)?;
        let leaf = match opt_str(map, "filename")? {
            Some(name) => name.to_owned(),
            None => path
                .file_name()
                .and_then(|s| s.to_str())
                .map(str::to_owned)
                .ok_or_else(|| {
                    CommandError::BadRequest("invalid file path leaf name".to_owned())
                })?,
        };
        return Ok(Some((leaf, bytes)));
    }
    if let Some(b64) = b64_opt {
        let filename = req_str(map, "filename")?.to_owned();
        let bytes = decode_base64_bounded(b64, max_bytes)?;
        return Ok(Some((filename, bytes)));
    }
    Ok(None)
}

pub(super) fn mime_for_image_ext(path: &std::path::Path) -> Result<&'static str, CommandError> {
    let ext = path
        .extension()
        .and_then(|s| s.to_str())
        .map(str::to_ascii_lowercase);
    match ext.as_deref() {
        Some("png") => Ok("image/png"),
        Some("jpg") | Some("jpeg") => Ok("image/jpeg"),
        Some("gif") => Ok("image/gif"),
        Some("bmp") => Ok("image/bmp"),
        Some("tif") | Some("tiff") => Ok("image/tiff"),
        Some("webp") => Ok("image/webp"),
        Some("jxl") => Ok("image/jxl"),
        Some("svg") => Ok("image/svg+xml"),
        _ => Err(CommandError::BadRequest(
            "poster image must have an allowlisted image extension".to_owned(),
        )),
    }
}

pub(super) fn read_optional_poster_image(
    session: &EditorSession,
    map: &serde_json::Map<String, Value>,
) -> Result<Option<MediaPosterImage>, CommandError> {
    let path_opt = opt_str(map, "posterPath")?;
    let b64_opt = opt_str(map, "posterBytesBase64")?;
    if path_opt.is_some() && b64_opt.is_some() {
        return Err(CommandError::BadRequest(
            "specify either `posterPath` or `posterBytesBase64`, not both".to_owned(),
        ));
    }
    let max_bytes = session.resource_limits().max_part_bytes;
    if let Some(raw_poster) = path_opt {
        let path = resolve_read_str(session, raw_poster)?;
        let mime = mime_for_image_ext(&path)?.to_owned();
        let bytes = read_bounded_file(&path, max_bytes)?;
        return Ok(Some(MediaPosterImage {
            content_type: mime,
            bytes,
        }));
    }
    if let Some(b64) = b64_opt {
        let bytes = decode_base64_bounded(b64, max_bytes)?;
        let content_type = opt_str(map, "posterContentType")?
            .unwrap_or("image/png")
            .to_owned();
        return Ok(Some(MediaPosterImage {
            content_type,
            bytes,
        }));
    }
    Ok(None)
}

pub(super) fn resolve_target_embedded_node_id(
    session: &EditorSession,
    map: &serde_json::Map<String, Value>,
) -> Result<NodeId, CommandError> {
    opt_node_id(map, "nodeId")?
        .or(opt_node_id(map, "drawingId")?)
        .or_else(|| session.selection().selected_drawing())
        .ok_or_else(|| {
            CommandError::Rejected(StoreRejection::InvalidOperation(localized_reason(
                session,
                "disabledReason.noDrawing",
            )))
        })
}

pub(super) fn ensure_paragraph_unprotected(
    session: &EditorSession,
    story: &StoryScope,
    paragraph_id: NodeId,
) -> Result<(), CommandError> {
    if let Some((part_id, part)) = story_part_and_id(session.package(), story) {
        check_paragraphs_unprotected(session, story, &part_id, &part.root, &[paragraph_id])?;
    }
    Ok(())
}

pub(super) fn exec_insert_ole_object(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(
        map,
        &[
            "path",
            "filename",
            "bytesBase64",
            "progId",
            "displayAsIcon",
            "paragraphId",
            "offset",
        ],
    )?;
    let story = session.selection().story().clone();
    let ordered = session.ordered_selection();
    let paragraph_id = opt_node_id(map, "paragraphId")?.unwrap_or(ordered.start.paragraph_id);
    let offset = opt_usize(map, "offset")?.unwrap_or(u32_to_usize(ordered.start.utf16_offset));
    ensure_paragraph_unprotected(session, &story, paragraph_id)?;

    let max_bytes = MAX_EMBEDDED_OBJECT_BYTES.min(session.resource_limits().max_part_bytes);
    let (filename, bytes) =
        read_sandboxed_media_payload(session, map, max_bytes)?.ok_or_else(|| {
            CommandError::BadRequest("insert.oleObject requires `path` or `bytesBase64`".to_owned())
        })?;
    let prog_id = opt_str(map, "progId")?.map(str::to_owned);
    let display_as_icon = opt_bool(map, "displayAsIcon")?.unwrap_or(true);

    let change = session.transact_story(
        story,
        [TreeDocOp::InsertOleObject {
            paragraph_id,
            offset,
            filename,
            bytes,
            prog_id,
            display_as_icon,
        }],
        TransactionOptions::interactive(),
    )?;
    let node_id = change.created_nodes.first().copied();
    if let Some(id) = node_id {
        session
            .selection_mut_direct()
            .set_selected_drawing(Some(id));
        return Ok((true, read_embedded_summary_json(session, id)?));
    }
    Ok((true, json!({ "nodeId": Value::Null })))
}

pub(super) fn exec_insert_media(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(
        map,
        &[
            "path",
            "filename",
            "bytesBase64",
            "url",
            "title",
            "label",
            "posterPath",
            "posterBytesBase64",
            "posterContentType",
            "widthEmu",
            "heightEmu",
            "paragraphId",
            "offset",
            "anchor",
            "headEnd",
            "tailEnd",
        ],
    )?;
    let story = session.selection().story().clone();
    let ordered = session.ordered_selection();
    let paragraph_id = opt_node_id(map, "paragraphId")?.unwrap_or(ordered.start.paragraph_id);
    let offset = opt_usize(map, "offset")?.unwrap_or(u32_to_usize(ordered.start.utf16_offset));
    ensure_paragraph_unprotected(session, &story, paragraph_id)?;

    let anchor = parse_optional_drawing_anchor(map.get("anchor"))?;
    let width_emu = opt_i64(map, "widthEmu")?;
    let height_emu = opt_i64(map, "heightEmu")?;
    let label = opt_str(map, "label")?
        .or(opt_str(map, "title")?)
        .map(str::to_owned);
    let max_bytes = MAX_EMBEDDED_OBJECT_BYTES.min(session.resource_limits().max_part_bytes);
    let file_payload = read_sandboxed_media_payload(session, map, max_bytes)?;
    let url_opt = opt_str(map, "url")?;

    let spec = match (file_payload, url_opt) {
        (Some(_), Some(_)) => {
            return Err(CommandError::BadRequest(
                "insert.media cannot specify both a local file and `url`".to_owned(),
            ));
        }
        (Some((filename, bytes)), None) => {
            let poster_image = read_optional_poster_image(session, map)?;
            EmbeddedMediaSpec::LocalMedia {
                filename,
                bytes,
                label,
                width_emu,
                height_emu,
                poster_image,
                anchor,
            }
        }
        (None, Some(url)) => EmbeddedMediaSpec::OnlineMedia {
            url: url.to_owned(),
            title: label,
            width_emu,
            height_emu,
            anchor,
        },
        (None, None) => {
            return Err(CommandError::BadRequest(
                "insert.media requires `path`, `bytesBase64`, or `url`".to_owned(),
            ));
        }
    };

    let change = session.transact_story(
        story,
        [TreeDocOp::InsertEmbeddedMedia {
            paragraph_id,
            offset,
            spec,
        }],
        TransactionOptions::interactive(),
    )?;
    let node_id = change.created_nodes.first().copied();
    if let Some(id) = node_id {
        session
            .selection_mut_direct()
            .set_selected_drawing(Some(id));
        return Ok((true, read_embedded_summary_json(session, id)?));
    }
    Ok((true, json!({ "nodeId": Value::Null })))
}

pub(super) fn exec_media_extract(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(
        map,
        &["nodeId", "drawingId", "partId", "outputPath", "path"],
    )?;
    let node_id = resolve_target_embedded_node_id(session, map)?;
    let explicit_part = parse_opt_part_id(map)?;
    let raw_out = opt_str(map, "outputPath")?
        .or(opt_str(map, "path")?)
        .ok_or_else(|| {
            CommandError::BadRequest("media.extract requires `outputPath`".to_owned())
        })?;
    let (_, summary) = read_embedded_summary_with_story(session, node_id, explicit_part.as_ref())?;
    let (out_name, bytes) =
        extract_embedded_object_bytes_in_part(session.package(), &summary.part_id, node_id)?;
    let written = write_document_bytes(
        session.sandbox(),
        std::path::Path::new(raw_out.trim()),
        &bytes,
    )?;
    Ok((
        false,
        json!({
            "nodeId": node_id.0,
            "filename": out_name,
            "bytesWritten": bytes.len(),
            "outputPath": written.to_string_lossy(),
        }),
    ))
}

pub(super) fn exec_media_remove(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(map, &["nodeId", "drawingId", "partId"])?;
    let node_id = resolve_target_embedded_node_id(session, map)?;
    let explicit_part = parse_opt_part_id(map)?;
    let (story_opt, summary) =
        read_embedded_summary_with_story(session, node_id, explicit_part.as_ref())?;
    let story = story_opt.ok_or_else(|| {
        CommandError::Rejected(StoreRejection::InvalidOperation(
            "embedded object is not inside an editable story part".to_owned(),
        ))
    })?;
    if let Some(paragraph_id) = summary.paragraph_id {
        ensure_paragraph_unprotected(session, &story, paragraph_id)?;
    }
    session.transact_story(
        story,
        [TreeDocOp::DeleteEmbeddedObject { node_id }],
        TransactionOptions::interactive(),
    )?;
    if session.selection().selected_drawing() == Some(node_id) {
        session.selection_mut_direct().set_selected_drawing(None);
    }
    Ok((true, json!({ "nodeId": node_id.0 })))
}

pub(super) fn reject_media_update_keys(
    map: &serde_json::Map<String, Value>,
    forbidden: &[&str],
    context: &str,
) -> Result<(), CommandError> {
    for &key in forbidden {
        if map.contains_key(key) {
            return Err(CommandError::BadRequest(format!(
                "media.update for {context} does not accept `{key}`"
            )));
        }
    }
    Ok(())
}

pub(super) fn build_embedded_update_spec(
    session: &EditorSession,
    map: &serde_json::Map<String, Value>,
    summary: &EmbeddedObjectSummary,
) -> Result<EmbeddedObjectUpdateSpec, CommandError> {
    match summary.kind {
        EmbeddedObjectKind::OleObject => {
            reject_media_update_keys(
                map,
                &[
                    "url",
                    "title",
                    "label",
                    "posterPath",
                    "posterBytesBase64",
                    "posterContentType",
                ],
                "OLE object",
            )?;
            let display_as_icon = opt_bool(map, "displayAsIcon")?.ok_or_else(|| {
                CommandError::BadRequest(
                    "media.update for OLE object requires `displayAsIcon`".to_owned(),
                )
            })?;
            Ok(EmbeddedObjectUpdateSpec::Ole { display_as_icon })
        }
        EmbeddedObjectKind::Audio | EmbeddedObjectKind::Video => {
            reject_media_update_keys(map, &["url", "displayAsIcon"], "local media")?;
            let label = opt_str(map, "label")?
                .or(opt_str(map, "title")?)
                .map(str::to_owned);
            let poster_image = read_optional_poster_image(session, map)?;
            if label.is_none() && poster_image.is_none() {
                return Err(CommandError::BadRequest(
                    "media.update for local media requires `label` or poster image".to_owned(),
                ));
            }
            Ok(EmbeddedObjectUpdateSpec::Media {
                label,
                poster_image,
            })
        }
        EmbeddedObjectKind::OnlineMedia => {
            reject_media_update_keys(
                map,
                &[
                    "displayAsIcon",
                    "posterPath",
                    "posterBytesBase64",
                    "posterContentType",
                ],
                "online media",
            )?;
            let url_arg = opt_str(map, "url")?.map(str::to_owned);
            let title_arg = opt_str(map, "title")?
                .or(opt_str(map, "label")?)
                .map(str::to_owned);
            if url_arg.is_none() && title_arg.is_none() {
                return Err(CommandError::BadRequest(
                    "media.update for online media requires `url` or `title`".to_owned(),
                ));
            }
            let url = url_arg
                .or_else(|| summary.online_url.clone())
                .ok_or_else(|| {
                    CommandError::Rejected(StoreRejection::InvalidOperation(
                        "existing online media card is missing `url`".to_owned(),
                    ))
                })?;
            let title = title_arg.or_else(|| Some(summary.label.clone()));
            Ok(EmbeddedObjectUpdateSpec::OnlineMedia { url, title })
        }
    }
}
