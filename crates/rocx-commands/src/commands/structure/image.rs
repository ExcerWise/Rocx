use super::{
    CommandError, DrawingCrop, DrawingWrap, EMU_PER_PT, EditorSession, FALLBACK_SQUARE_EMU,
    HistoryGroup, LegacyFormFieldKind, LegacyFormFieldSpec, MAX_DRAWING_EMU, MIN_DRAWING_EMU,
    NodeId, NodeKind, OoxmlElement, OoxmlNode, StoreRejection, StoryScope, TransactionOptions,
    TreeDocOp, Value, XmlNamespace, find_element_in_part, fit_image_size_to_bounds_pt, is_xml_safe,
    json, obj_or_empty, opt_bool, opt_f64, opt_i32, opt_i64, opt_node_id, opt_str, opt_u64,
    opt_usize, parse_double_opt_str, parse_drawing_position,
    parse_drawing_wrap_with_default_behind, parse_optional_drawing_anchor,
    parse_optional_drawing_position, probe_image_natural_size_pt, read_embedded_object_summary,
    read_image_payload, req_i32, req_i64, req_str, req_usize, resolve_section_content_size_pt,
    resolve_story_for_sdt, resolve_target_drawing_id, sanitize_hyperlink_url, story_part,
    story_part_and_id, u32_to_usize,
};

pub(super) fn exec_legacy_checkbox(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    let fld_char_id = super::super::req_node_id(map, "fldCharId")?;
    let checked = opt_bool(map, "checked")?
        .ok_or_else(|| CommandError::BadRequest("missing boolean `checked`".to_owned()))?;
    let story = resolve_story_for_sdt(session, fld_char_id);
    session.transact_story(
        story,
        [TreeDocOp::SetLegacyCheckbox {
            fld_char_id,
            checked,
        }],
        TransactionOptions::interactive(),
    )?;
    Ok((
        true,
        json!({ "fldCharId": fld_char_id.0, "checked": checked }),
    ))
}

pub(super) fn exec_legacy_dropdown(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    let fld_char_id = super::super::req_node_id(map, "fldCharId")?;
    let selected_index = req_usize(map, "selectedIndex")?;
    let story = session.selection().story().clone();
    session.transact_story(
        story,
        [TreeDocOp::SetLegacyDropdown {
            fld_char_id,
            selected_index,
        }],
        TransactionOptions::interactive(),
    )?;
    Ok((true, json!({})))
}

pub(super) fn exec_legacy_text_default(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    let fld_char_id = super::super::req_node_id(map, "fldCharId")?;
    let default_text = req_str(map, "defaultText")?.to_owned();
    let story = session.selection().story().clone();
    session.transact_story(
        story,
        [TreeDocOp::SetTextFormFieldDefault {
            fld_char_id,
            default_text,
        }],
        TransactionOptions::interactive(),
    )?;
    Ok((true, json!({})))
}

pub(super) fn opt_u16_bounded(
    map: &serde_json::Map<String, Value>,
    key: &str,
    min: u16,
    max: u16,
) -> Result<Option<u16>, CommandError> {
    let Some(val) = map.get(key) else {
        return Ok(None);
    };
    let n = val
        .as_u64()
        .and_then(|v| u16::try_from(v).ok())
        .ok_or_else(|| {
            CommandError::BadRequest(format!(
                "invalid `{key}`: expected integer in {min}..={max}"
            ))
        })?;
    if n < min || n > max {
        return Err(CommandError::BadRequest(format!(
            "invalid `{key}` ({n}): must be in {min}..={max}"
        )));
    }
    Ok(Some(n))
}

pub(super) fn opt_usize_arg(
    map: &serde_json::Map<String, Value>,
    key: &str,
) -> Result<Option<usize>, CommandError> {
    let Some(val) = map.get(key) else {
        return Ok(None);
    };
    let n = val
        .as_u64()
        .and_then(|v| usize::try_from(v).ok())
        .ok_or_else(|| {
            CommandError::BadRequest(format!("invalid `{key}`: expected non-negative integer"))
        })?;
    Ok(Some(n))
}

pub(super) fn parse_legacy_form_field_spec(
    map: &serde_json::Map<String, Value>,
) -> Result<LegacyFormFieldSpec, CommandError> {
    let raw_kind = req_str(map, "kind")?;
    let kind = match raw_kind {
        "text" | "formText" | "FORMTEXT" => LegacyFormFieldKind::TextInput {
            default_text: opt_str(map, "defaultText")?.map(ToOwned::to_owned),
            max_length: opt_u16_bounded(map, "maxLength", 1, 32_767)?,
            format: opt_str(map, "format")?.map(ToOwned::to_owned),
            text_type: opt_str(map, "textType")?.map(ToOwned::to_owned),
        },
        "checkbox" | "checkBox" | "FORMCHECKBOX" => LegacyFormFieldKind::CheckBox {
            checked: opt_bool(map, "checked")?.unwrap_or(false),
            size_half_pt: opt_u16_bounded(map, "sizeHalfPt", 2, 3_168)?,
        },
        "dropdown" | "dropDown" | "FORMDROPDOWN" => {
            let entries = map
                .get("entries")
                .and_then(Value::as_array)
                .map(|arr| {
                    arr.iter()
                        .filter_map(Value::as_str)
                        .map(ToOwned::to_owned)
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default();
            let selected_index = opt_usize_arg(map, "selectedIndex")?.unwrap_or(0);
            LegacyFormFieldKind::DropDown {
                entries,
                selected_index,
            }
        }
        other => {
            return Err(CommandError::BadRequest(format!(
                "unsupported legacy form field kind `{other}`"
            )));
        }
    };
    Ok(LegacyFormFieldSpec {
        name: opt_str(map, "name")?.map(ToOwned::to_owned),
        enabled: opt_bool(map, "enabled")?.unwrap_or(true),
        calc_on_exit: opt_bool(map, "calcOnExit")?.unwrap_or(false),
        help_text: opt_str(map, "helpText")?.map(ToOwned::to_owned),
        status_text: opt_str(map, "statusText")?.map(ToOwned::to_owned),
        kind,
    })
}

pub(super) fn exec_insert_legacy_form_field(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    let spec = parse_legacy_form_field_spec(map)?;
    let sel = session.selection().clone();
    let story = sel.story().clone();
    let paragraph_id = sel.focus().paragraph_id;
    let offset = sel.focus().utf16_offset as usize;
    session.transact_story(
        story,
        [TreeDocOp::InsertLegacyFormField {
            paragraph_id,
            offset,
            spec,
        }],
        TransactionOptions::interactive(),
    )?;
    Ok((
        true,
        json!({ "paragraphId": paragraph_id.0, "offset": offset }),
    ))
}

pub(super) fn exec_insert_repeating_section_item(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    let repeating_section_id = super::super::req_node_id(map, "sdtId")?;
    let index = map
        .get("index")
        .or_else(|| map.get("afterIndex"))
        .and_then(Value::as_u64)
        .and_then(|v| usize::try_from(v).ok());
    let story = resolve_story_for_sdt(session, repeating_section_id);
    session.transact_story(
        story,
        [TreeDocOp::InsertRepeatingSectionItem {
            repeating_section_id,
            index,
        }],
        TransactionOptions::interactive(),
    )?;
    Ok((true, json!({ "sdtId": repeating_section_id.0 })))
}

pub(super) fn exec_duplicate_repeating_section_item(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    let item_sdt_id = super::super::req_node_id(map, "sdtId")?;
    let insert_after = opt_bool(map, "insertAfter")?.unwrap_or(true);
    let story = resolve_story_for_sdt(session, item_sdt_id);
    session.transact_story(
        story,
        [TreeDocOp::DuplicateRepeatingSectionItem {
            item_sdt_id,
            insert_after,
        }],
        TransactionOptions::interactive(),
    )?;
    Ok((true, json!({ "sdtId": item_sdt_id.0 })))
}

pub(super) fn exec_remove_repeating_section_item(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    let item_sdt_id = super::super::req_node_id(map, "sdtId")?;
    let story = resolve_story_for_sdt(session, item_sdt_id);
    session.transact_story(
        story,
        [TreeDocOp::RemoveRepeatingSectionItem { item_sdt_id }],
        TransactionOptions::interactive(),
    )?;
    Ok((true, json!({ "sdtId": item_sdt_id.0 })))
}

pub(super) fn exec_reorder_repeating_section_item(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    let item_sdt_id = super::super::req_node_id(map, "sdtId")?;
    let target_index = req_usize(map, "targetIndex")?;
    let story = resolve_story_for_sdt(session, item_sdt_id);
    session.transact_story(
        story,
        [TreeDocOp::ReorderRepeatingSectionItem {
            item_sdt_id,
            target_index,
        }],
        TransactionOptions::interactive(),
    )?;
    Ok((true, json!({ "sdtId": item_sdt_id.0 })))
}

pub(super) fn pt_to_clamped_emu(pt: f64) -> i64 {
    (pt * EMU_PER_PT)
        .round()
        .clamp(MIN_DRAWING_EMU as f64, MAX_DRAWING_EMU as f64) as i64
}

pub(super) fn scale_other_dimension_emu(given_emu: i64, num_pt: f64, den_pt: f64) -> i64 {
    if den_pt > 0.0 && num_pt.is_finite() && den_pt.is_finite() {
        ((given_emu as f64) * (num_pt / den_pt))
            .round()
            .clamp(MIN_DRAWING_EMU as f64, MAX_DRAWING_EMU as f64) as i64
    } else {
        given_emu
    }
}

pub(super) fn resolve_insert_image_emu(
    session: &EditorSession,
    map: &serde_json::Map<String, Value>,
    bytes: &[u8],
    content_type: &str,
    paragraph_id: NodeId,
) -> Result<(i64, i64), CommandError> {
    let opt_w = opt_i64(map, "widthEmu")?;
    let opt_h = opt_i64(map, "heightEmu")?;
    match (opt_w, opt_h) {
        (Some(w), Some(h)) => Ok((w, h)),
        (Some(w), None) => {
            let h = probe_image_natural_size_pt(bytes, Some(content_type))
                .map_or(w, |(nw, nh)| scale_other_dimension_emu(w, nh, nw));
            Ok((w, h))
        }
        (None, Some(h)) => {
            let w = probe_image_natural_size_pt(bytes, Some(content_type))
                .map_or(h, |(nw, nh)| scale_other_dimension_emu(h, nw, nh));
            Ok((w, h))
        }
        (None, None) => {
            let Some((nw_pt, nh_pt)) = probe_image_natural_size_pt(bytes, Some(content_type))
            else {
                return Ok((FALLBACK_SQUARE_EMU, FALLBACK_SQUARE_EMU));
            };
            let bounds = resolve_section_content_size_pt(session.package(), Some(paragraph_id));
            let (fit_w_pt, fit_h_pt) = fit_image_size_to_bounds_pt(
                nw_pt,
                nh_pt,
                bounds.column_width_pt,
                bounds.margin_height_pt,
                false,
            );
            Ok((pt_to_clamped_emu(fit_w_pt), pt_to_clamped_emu(fit_h_pt)))
        }
    }
}

pub(super) fn exec_image_insert(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    let (bytes, inferred_mime) = read_image_payload(session, map)?;
    let content_type = opt_str(map, "contentType")?
        .map(ToOwned::to_owned)
        .or(inferred_mime)
        .unwrap_or_else(|| "image/png".to_owned());
    let name = opt_str(map, "name")?.unwrap_or("Picture").to_owned();
    if !is_xml_safe(&name) {
        return Err(CommandError::BadRequest("invalid image name".to_owned()));
    }
    let alt_text = opt_str(map, "altText")?.map(ToOwned::to_owned);
    let anchor = parse_optional_drawing_anchor(map.get("anchor"))?;
    let is_inline = anchor.is_none();

    let story = session.selection().story().clone();
    let ordered = session.ordered_selection();
    let paragraph_id = opt_node_id(map, "paragraphId")?.unwrap_or(ordered.start.paragraph_id);
    let offset = opt_usize(map, "offset")?.unwrap_or(u32_to_usize(ordered.start.utf16_offset));
    let (width_emu, height_emu) =
        resolve_insert_image_emu(session, map, &bytes, &content_type, paragraph_id)?;

    let change = session.transact_story(
        story.clone(),
        [TreeDocOp::InsertDrawing {
            paragraph_id,
            offset,
            width_emu,
            height_emu,
            content_type,
            bytes,
            name,
            alt_text,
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
    }
    Ok((
        true,
        json!({
            "drawingId": drawing_id.map(|id| id.0),
            "widthEmu": width_emu,
            "heightEmu": height_emu,
        }),
    ))
}

pub(crate) fn delete_selected_drawing_or_embedded_op(
    session: &EditorSession,
    node_id: NodeId,
) -> TreeDocOp {
    let story = session.selection().story();
    if let Some((part_id, part)) = story_part_and_id(session.package(), story)
        && let Some(elem) = find_element_in_part(part, node_id)
    {
        let is_media_or_ole = elem.kind == NodeKind::EmbeddedObject
            || (elem.kind == NodeKind::Drawing
                && read_embedded_object_summary(session.package(), &part_id, elem, None).is_some());
        if is_media_or_ole {
            return TreeDocOp::DeleteEmbeddedObject { node_id };
        }
    }
    TreeDocOp::DeleteDrawing {
        drawing_id: node_id,
    }
}

pub(super) fn exec_image_delete(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    let drawing_id = resolve_target_drawing_id(session, map)?;
    let story = session.selection().story().clone();
    let op = delete_selected_drawing_or_embedded_op(session, drawing_id);
    session.transact_story(story, [op], TransactionOptions::interactive())?;
    if session.selection().selected_drawing() == Some(drawing_id) {
        session.selection_mut_direct().set_selected_drawing(None);
    }
    Ok((true, json!({})))
}

pub(super) fn exec_image_resize(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    let drawing_id = resolve_target_drawing_id(session, map)?;
    let width_emu = req_i64(map, "widthEmu")?;
    let height_emu = req_i64(map, "heightEmu")?;
    let position = parse_optional_drawing_position(map.get("position"))?;
    let story = session.selection().story().clone();
    let mut ops = vec![TreeDocOp::ResizeDrawing {
        drawing_id,
        width_emu,
        height_emu,
    }];
    if let Some(pos) = position {
        ops.push(TreeDocOp::PositionDrawing {
            drawing_id,
            position: pos,
        });
    }
    session.transact_story(story, ops, TransactionOptions::interactive())?;
    Ok((true, json!({})))
}

pub(super) fn exec_image_position(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    let drawing_id = resolve_target_drawing_id(session, map)?;
    let pos_obj = match map.get("position") {
        Some(raw) => raw
            .as_object()
            .ok_or_else(|| CommandError::BadRequest("`position` must be an object".to_owned()))?,
        None => map,
    };
    let position = parse_drawing_position(pos_obj)?;
    let story = session.selection().story().clone();
    session.transact_story(
        story,
        [TreeDocOp::PositionDrawing {
            drawing_id,
            position,
        }],
        TransactionOptions::interactive(),
    )?;
    Ok((true, json!({})))
}

pub(super) fn reject_media_or_ole_picture_op(
    session: &EditorSession,
    node_id: NodeId,
) -> Result<(), CommandError> {
    let story = session.selection().story();
    if let Some((part_id, part)) = story_part_and_id(session.package(), story)
        && let Some(elem) = find_element_in_part(part, node_id)
        && read_embedded_object_summary(session.package(), &part_id, elem, None).is_some()
    {
        return Err(CommandError::Rejected(StoreRejection::InvalidOperation(
            "embedded media and OLE cards do not support Picture crop, replace, opacity, effects, or compress actions"
                .to_owned(),
        )));
    }
    Ok(())
}

pub(super) fn exec_image_crop(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    let drawing_id = resolve_target_drawing_id(session, map)?;
    reject_media_or_ole_picture_op(session, drawing_id)?;
    let crop = DrawingCrop {
        left: req_i32(map, "left")?,
        top: req_i32(map, "top")?,
        right: req_i32(map, "right")?,
        bottom: req_i32(map, "bottom")?,
    };
    let resize = match (opt_i64(map, "widthEmu")?, opt_i64(map, "heightEmu")?) {
        (Some(w), Some(h)) => Some((w, h)),
        (None, None) => None,
        _ => {
            return Err(CommandError::BadRequest(
                "`widthEmu` and `heightEmu` must both be provided together".to_owned(),
            ));
        }
    };
    let position = parse_optional_drawing_position(map.get("position"))?;
    let story = session.selection().story().clone();
    let mut ops = vec![TreeDocOp::CropDrawing { drawing_id, crop }];
    if let Some((width_emu, height_emu)) = resize {
        ops.push(TreeDocOp::ResizeDrawing {
            drawing_id,
            width_emu,
            height_emu,
        });
    }
    if let Some(pos) = position {
        ops.push(TreeDocOp::PositionDrawing {
            drawing_id,
            position: pos,
        });
    }
    session.transact_story(story, ops, TransactionOptions::interactive())?;
    Ok((true, json!({})))
}

pub(super) fn exec_image_wrap(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    let drawing_id = resolve_target_drawing_id(session, map)?;
    let (wrap, default_behind) = parse_drawing_wrap_with_default_behind(map)?;
    let is_inline = wrap == DrawingWrap::Inline;
    let explicit_behind = opt_bool(map, "behindDoc")?;
    let story = session.selection().story().clone();
    let mut ops = vec![TreeDocOp::SetDrawingWrap { drawing_id, wrap }];
    if !is_inline {
        ops.push(TreeDocOp::SetDrawingBehindDoc {
            drawing_id,
            behind_doc: explicit_behind.unwrap_or(default_behind),
        });
    }
    session.transact_story(story, ops, TransactionOptions::interactive())?;
    Ok((true, json!({})))
}

pub(super) fn parse_opacity_pct_1000(
    map: &serde_json::Map<String, Value>,
) -> Result<i32, CommandError> {
    if let Some(raw_1000) = opt_i32(map, "opacity1000")? {
        if !(0..=100_000).contains(&raw_1000) {
            return Err(CommandError::BadRequest(
                "`opacity1000` must be between 0 and 100000".to_owned(),
            ));
        }
        return Ok(raw_1000);
    }
    if let Some(pct) = opt_f64(map, "opacityPct")? {
        if !pct.is_finite() || !(0.0..=100.0).contains(&pct) {
            return Err(CommandError::BadRequest(
                "`opacityPct` must be between 0 and 100".to_owned(),
            ));
        }
        let scaled = (pct * 1000.0).round().clamp(0.0, 100_000.0) as i32;
        return Ok(scaled);
    }
    Err(CommandError::BadRequest(
        "`image.opacity` requires `opacity1000` or `opacityPct`".to_owned(),
    ))
}

pub(super) fn exec_image_opacity(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    let drawing_id = resolve_target_drawing_id(session, map)?;
    reject_media_or_ole_picture_op(session, drawing_id)?;
    let opacity_pct_1000 = parse_opacity_pct_1000(map)?;
    let history_group = opt_u64(map, "historyGroup")?;
    let story = session.selection().story().clone();
    let mut opts = TransactionOptions::interactive();
    if let Some(group) = history_group {
        opts.history_group = Some(HistoryGroup::new(group));
    }
    session.transact_story(
        story,
        [TreeDocOp::SetDrawingOpacity {
            drawing_id,
            opacity_pct_1000,
        }],
        opts,
    )?;
    Ok((true, json!({ "opacity1000": opacity_pct_1000 })))
}

pub(super) fn find_enclosing_paragraph(
    elem: &OoxmlElement,
    target: NodeId,
    cur_p: Option<NodeId>,
) -> Option<NodeId> {
    let next_p = if elem.is_wml("p") {
        Some(elem.id)
    } else {
        cur_p
    };
    if elem.id == target {
        return next_p;
    }
    for child in &elem.children {
        if let OoxmlNode::Element(ce) = child
            && let Some(found) = find_enclosing_paragraph(ce, target, next_p)
        {
            return Some(found);
        }
    }
    None
}

pub(super) fn find_drawing_extent_width_pt(drawing: &OoxmlElement) -> Option<f64> {
    let mut stack = vec![drawing];
    while let Some(el) = stack.pop() {
        if el.local_name.as_ref() == "extent"
            && let Some(cx) = el
                .attr(&XmlNamespace::None, "cx")
                .and_then(|s| s.parse::<f64>().ok())
            && cx > 0.0
        {
            return Some(cx / EMU_PER_PT);
        }
        for child in &el.children {
            if let OoxmlNode::Element(ce) = child {
                stack.push(ce);
            }
        }
    }
    None
}

pub(super) fn compute_replace_resize_emu(
    session: &EditorSession,
    story: &StoryScope,
    drawing_id: NodeId,
    bytes: &[u8],
    content_type: &str,
) -> Option<(i64, i64)> {
    let (nw_pt, nh_pt) = probe_image_natural_size_pt(bytes, Some(content_type))?;
    let part = story_part(session.package(), story);
    let enclosing_para_id = part.and_then(|p| find_enclosing_paragraph(&p.root, drawing_id, None));
    let current_w_pt = part
        .and_then(|p| find_element_in_part(p, drawing_id))
        .and_then(find_drawing_extent_width_pt);
    let bounds = resolve_section_content_size_pt(session.package(), enclosing_para_id);
    let target_w_pt = current_w_pt
        .filter(|w| w.is_finite() && *w > 0.0)
        .unwrap_or(bounds.column_width_pt)
        .min(bounds.column_width_pt);
    let proportional_h_pt = if nw_pt > 0.0 {
        target_w_pt * (nh_pt / nw_pt)
    } else {
        target_w_pt
    };
    let (fit_w_pt, fit_h_pt) = fit_image_size_to_bounds_pt(
        target_w_pt,
        proportional_h_pt,
        target_w_pt,
        bounds.margin_height_pt,
        false,
    );
    Some((pt_to_clamped_emu(fit_w_pt), pt_to_clamped_emu(fit_h_pt)))
}

pub(super) fn exec_image_replace(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    let drawing_id = resolve_target_drawing_id(session, map)?;
    reject_media_or_ole_picture_op(session, drawing_id)?;
    let (bytes, inferred_mime) = read_image_payload(session, map)?;
    let content_type = opt_str(map, "contentType")?
        .map(ToOwned::to_owned)
        .or(inferred_mime)
        .unwrap_or_else(|| "image/png".to_owned());
    let preserve_size = opt_bool(map, "preserveSize")?.unwrap_or(false);
    let story = session.selection().story().clone();
    let resize_target = if preserve_size {
        None
    } else {
        compute_replace_resize_emu(session, &story, drawing_id, &bytes, &content_type)
    };
    let mut ops = vec![TreeDocOp::ReplaceDrawingResource {
        drawing_id,
        content_type,
        bytes,
    }];
    if let Some((width_emu, height_emu)) = resize_target {
        ops.push(TreeDocOp::CropDrawing {
            drawing_id,
            crop: DrawingCrop {
                left: 0,
                top: 0,
                right: 0,
                bottom: 0,
            },
        });
        ops.push(TreeDocOp::ResizeDrawing {
            drawing_id,
            width_emu,
            height_emu,
        });
    }
    session.transact_story(story, ops, TransactionOptions::interactive())?;
    Ok((true, json!({ "drawingId": drawing_id.0 })))
}

pub(super) fn exec_image_metadata(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    let drawing_id = resolve_target_drawing_id(session, map)?;
    let name = opt_str(map, "name")?.map(ToOwned::to_owned);
    let alt_text = parse_double_opt_str(map, "altText")?;
    let title = parse_double_opt_str(map, "title")?;
    let decorative = opt_bool(map, "decorative")?;
    let raw_link = parse_double_opt_str(map, "hyperlink")?;
    let hyperlink = match raw_link {
        None => None,
        Some(None) => Some(None),
        Some(Some(u)) => {
            let safe = sanitize_hyperlink_url(&u).ok_or_else(|| {
                CommandError::Rejected(StoreRejection::InvalidOperation(format!(
                    "unsafe drawing hyperlink URL rejected: `{u}`"
                )))
            })?;
            Some(Some(safe))
        }
    };
    let story = session.selection().story().clone();
    session.transact_story(
        story,
        [TreeDocOp::SetDrawingMetadata {
            drawing_id,
            name,
            alt_text,
            title,
            hyperlink,
            decorative,
        }],
        TransactionOptions::interactive(),
    )?;
    Ok((true, json!({})))
}

pub(super) fn exec_image_transform(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    let drawing_id = resolve_target_drawing_id(session, map)?;
    let rotation_60k = opt_i32(map, "rotation60k")?;
    let flip_h = opt_bool(map, "flipH")?;
    let flip_v = opt_bool(map, "flipV")?;
    let history_group = opt_u64(map, "historyGroup")?;
    let story = session.selection().story().clone();
    let mut opts = TransactionOptions::interactive();
    if let Some(group) = history_group {
        opts.history_group = Some(HistoryGroup::new(group));
    }
    session.transact_story(
        story,
        [TreeDocOp::TransformDrawing {
            drawing_id,
            rotation_60k,
            flip_h,
            flip_v,
        }],
        opts,
    )?;
    Ok((true, json!({})))
}
