use super::{
    CommandError, ContentControlKind, ContentControlListItem, ContentControlLock,
    DrawingAnchorSpec, DrawingPositionSpec, DrawingWrap, DrawingWrapText, EditorSession,
    EngineError, FormValidationRule, HorizontalAlign, HorizontalPlacement, HorizontalRelativeFrom,
    NodeId, NodeKind, OoxmlElement, StoreRejection, TableBorderEdge, TableBorderWrite,
    TableLocation, TocEntry, TransactionOptions, TreeDocOp, Value, VerticalAlign,
    VerticalPlacement, VerticalRelativeFrom, build_embedded_update_spec, embedded_summary_to_json,
    ensure_paragraph_unprotected, find_element_in_part, inline_sdt_at_utf16, json,
    list_embedded_objects, localized_reason, obj_or_empty, opt_bool, opt_f64, opt_i64, opt_node_id,
    opt_node_id_list, opt_str, opt_u32, opt_u64, parse_opt_part_id, read_bounded_file,
    read_embedded_summary_json, read_embedded_summary_with_story, reject_unknown_keys, req_str,
    resolve_read_str, resolve_target_embedded_node_id, story_part, u32_to_usize,
    validate_hex_or_auto,
};

pub(super) fn exec_media_update(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(
        map,
        &[
            "nodeId",
            "drawingId",
            "partId",
            "displayAsIcon",
            "url",
            "title",
            "label",
            "posterPath",
            "posterBytesBase64",
            "posterContentType",
        ],
    )?;
    let node_id = resolve_target_embedded_node_id(session, map)?;
    let explicit_part = parse_opt_part_id(map)?;
    let (story_opt, summary) =
        read_embedded_summary_with_story(session, node_id, explicit_part.as_ref())?;
    let part_id = summary.part_id.clone();
    let story = story_opt.ok_or_else(|| {
        CommandError::Rejected(StoreRejection::InvalidOperation(
            "embedded object is not inside an editable story part".to_owned(),
        ))
    })?;
    if let Some(paragraph_id) = summary.paragraph_id {
        ensure_paragraph_unprotected(session, &story, paragraph_id)?;
    }
    let spec = build_embedded_update_spec(session, map, &summary)?;
    session.transact_story(
        story,
        [TreeDocOp::UpdateEmbeddedObject { node_id, spec }],
        TransactionOptions::interactive(),
    )?;
    let (_, updated_summary) = read_embedded_summary_with_story(session, node_id, Some(&part_id))?;
    Ok((true, embedded_summary_to_json(&updated_summary)))
}

pub(super) fn exec_media_inspect(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(map, &["nodeId", "drawingId", "partId"])?;
    let explicit_part = parse_opt_part_id(map)?;
    if let Some(target_id) = opt_node_id(map, "nodeId")?.or(opt_node_id(map, "drawingId")?) {
        let (_, summary) =
            read_embedded_summary_with_story(session, target_id, explicit_part.as_ref())?;
        return Ok((false, embedded_summary_to_json(&summary)));
    }
    if let Some(selected_id) = session.selection().selected_drawing()
        && let Ok(summary) = read_embedded_summary_json(session, selected_id)
    {
        return Ok((false, summary));
    }
    let items: Vec<Value> = list_embedded_objects(session.package())
        .iter()
        .map(embedded_summary_to_json)
        .collect();
    Ok((false, json!({ "items": items })))
}

pub(crate) fn selection_in_table(session: &EditorSession) -> bool {
    if !session.selection().table_cells().is_empty() {
        return true;
    }
    let ordered = session.ordered_selection();
    let Some(part) = story_part(session.package(), session.selection().story()) else {
        return false;
    };
    find_table_location_in_elem(&part.root, ordered.start.paragraph_id).is_some()
        || (ordered.end.paragraph_id != ordered.start.paragraph_id
            && find_table_location_in_elem(&part.root, ordered.end.paragraph_id).is_some())
}

pub(super) fn resolve_table_location(session: &EditorSession) -> Option<TableLocation> {
    let story = session.selection().story();
    let ordered = session.ordered_selection();
    let part = story_part(session.package(), story)?;
    find_table_location_in_elem(&part.root, ordered.start.paragraph_id)
}

pub(super) fn find_table_location_in_elem(
    elem: &OoxmlElement,
    target_para: NodeId,
) -> Option<TableLocation> {
    if elem.is_wml("tbl") {
        let mut row_idx = 0usize;
        for child in &elem.children {
            let Some(tr) = child.as_element().filter(|e| e.is_wml("tr")) else {
                continue;
            };
            let mut col_idx = 0usize;
            for tc_node in &tr.children {
                let Some(tc) = tc_node.as_element().filter(|e| e.is_wml("tc")) else {
                    continue;
                };
                if subtree_contains_node(tc, target_para) {
                    for inner in &tc.children {
                        if let Some(ie) = inner.as_element()
                            && let Some(deeper) = find_table_location_in_elem(ie, target_para)
                        {
                            return Some(deeper);
                        }
                    }
                    return Some(TableLocation {
                        table_id: elem.id,
                        row_id: tr.id,
                        cell_id: tc.id,
                        row_index: row_idx,
                        col_index: col_idx,
                    });
                }
                col_idx += 1;
            }
            row_idx += 1;
        }
    }
    for child in &elem.children {
        if let Some(ce) = child.as_element()
            && let Some(found) = find_table_location_in_elem(ce, target_para)
        {
            return Some(found);
        }
    }
    None
}

pub(super) fn subtree_contains_node(elem: &OoxmlElement, target: NodeId) -> bool {
    if elem.id == target {
        return true;
    }
    elem.children.iter().any(|c| {
        c.as_element()
            .is_some_and(|e| subtree_contains_node(e, target))
    })
}

pub(super) fn collect_table_cell_ids(elem: &OoxmlElement, out: &mut Vec<NodeId>) {
    for child in &elem.children {
        let Some(ce) = child.as_element() else {
            continue;
        };
        if ce.is_wml("tr") {
            for tc_node in &ce.children {
                if let Some(tc) = tc_node.as_element().filter(|e| e.is_wml("tc")) {
                    out.push(tc.id);
                }
            }
        }
    }
}

pub(super) fn first_paragraph_inside(elem: &OoxmlElement) -> Option<NodeId> {
    if elem.kind == NodeKind::Paragraph {
        return Some(elem.id);
    }
    for child in &elem.children {
        if let Some(ce) = child.as_element()
            && let Some(p) = first_paragraph_inside(ce)
        {
            return Some(p);
        }
    }
    None
}

pub(super) fn first_child_element_by_name(elem: &OoxmlElement, local: &str) -> Option<NodeId> {
    for child in &elem.children {
        if let Some(ce) = child.as_element() {
            if ce.is_wml(local) {
                return Some(ce.id);
            }
            if let Some(found) = first_child_element_by_name(ce, local) {
                return Some(found);
            }
        }
    }
    None
}

pub(super) fn resolve_target_cell_ids(
    session: &EditorSession,
    map: &serde_json::Map<String, Value>,
) -> Result<Vec<NodeId>, CommandError> {
    if let Some(ids) = opt_node_id_list(map, "cellIds")? {
        return Ok(ids);
    }
    let selected = session.selection().table_cells();
    if !selected.is_empty() {
        return Ok(selected.to_vec());
    }
    if let Some(loc) = resolve_table_location(session) {
        return Ok(vec![loc.cell_id]);
    }
    Err(CommandError::BadRequest(
        "no table cells targeted".to_owned(),
    ))
}

pub(super) fn resolve_target_drawing_id(
    session: &EditorSession,
    map: &serde_json::Map<String, Value>,
) -> Result<NodeId, CommandError> {
    opt_node_id(map, "drawingId")?
        .or_else(|| session.selection().selected_drawing())
        .ok_or_else(|| {
            CommandError::Rejected(StoreRejection::InvalidOperation(localized_reason(
                session,
                "disabledReason.noDrawing",
            )))
        })
}

pub(crate) fn active_sdt_id(session: &EditorSession) -> Option<NodeId> {
    session
        .selection()
        .selected_sdt()
        .or_else(|| ancestor_sdt_id(session))
}

pub(super) fn ancestor_sdt_id(session: &EditorSession) -> Option<NodeId> {
    let story = session.selection().story();
    let ordered = session.ordered_selection();
    let part = story_part(session.package(), story)?;
    find_enclosing_sdt(&part.root, ordered.start.paragraph_id, None).or_else(|| {
        find_element_in_part(part, ordered.start.paragraph_id)
            .and_then(|para| inline_sdt_at_utf16(para, u32_to_usize(ordered.start.utf16_offset)))
    })
}

pub(super) fn find_enclosing_sdt(
    elem: &OoxmlElement,
    target: NodeId,
    cur_sdt: Option<NodeId>,
) -> Option<NodeId> {
    let next_sdt = if elem.is_wml("sdt") {
        Some(elem.id)
    } else {
        cur_sdt
    };
    if elem.id == target {
        return next_sdt;
    }
    for child in &elem.children {
        if let Some(ce) = child.as_element()
            && let Some(found) = find_enclosing_sdt(ce, target, next_sdt)
        {
            return Some(found);
        }
    }
    None
}

pub(super) fn parse_opt_i32_list(
    map: &serde_json::Map<String, Value>,
    key: &str,
) -> Result<Option<Vec<i32>>, CommandError> {
    let Some(raw) = map.get(key) else {
        return Ok(None);
    };
    if raw.is_null() {
        return Ok(None);
    }
    let arr = raw
        .as_array()
        .ok_or_else(|| CommandError::BadRequest(format!("`{key}` must be integer array")))?;
    let mut out = Vec::with_capacity(arr.len());
    for item in arr {
        let v = item
            .as_i64()
            .ok_or_else(|| CommandError::BadRequest(format!("`{key}` items must be integers")))?;
        let i = i32::try_from(v)
            .map_err(|_| CommandError::BadRequest(format!("`{key}` item out of i32 range")))?;
        out.push(i);
    }
    Ok(Some(out))
}

pub(super) fn parse_table_borders(
    raw: Option<&Value>,
) -> Result<Vec<TableBorderWrite>, CommandError> {
    let Some(val) = raw else {
        return Ok(Vec::new());
    };
    let arr = val
        .as_array()
        .ok_or_else(|| CommandError::BadRequest("`borders` must be an array".to_owned()))?;
    let mut out = Vec::with_capacity(arr.len());
    for item in arr {
        let obj = item
            .as_object()
            .ok_or_else(|| CommandError::BadRequest("border item must be object".to_owned()))?;
        let edge = match req_str(obj, "edge")? {
            "top" => TableBorderEdge::Top,
            "left" => TableBorderEdge::Left,
            "bottom" => TableBorderEdge::Bottom,
            "right" => TableBorderEdge::Right,
            "insideH" => TableBorderEdge::InsideH,
            "insideV" => TableBorderEdge::InsideV,
            "tl2br" => TableBorderEdge::Tl2Br,
            "tr2bl" => TableBorderEdge::Tr2Bl,
            other => {
                return Err(CommandError::BadRequest(format!(
                    "unsupported table border edge `{other}`"
                )));
            }
        };
        let style = req_str(obj, "val")?;
        let mut bw = TableBorderWrite::new(edge, style);
        bw.size_eighths_pt = opt_u32(obj, "sizeEighthsPt")?;
        bw.space_pt = opt_u32(obj, "spacePt")?;
        bw.color = match opt_str(obj, "color")? {
            Some(c) => Some(validate_hex_or_auto(c)?),
            None => None,
        };
        out.push(bw);
    }
    Ok(out)
}

pub(super) fn parse_toc_entries(raw: Option<&Value>) -> Result<Vec<TocEntry>, CommandError> {
    let Some(val) = raw else {
        return Ok(Vec::new());
    };
    let arr = val
        .as_array()
        .ok_or_else(|| CommandError::BadRequest("`entries` must be an array".to_owned()))?;
    let mut out = Vec::with_capacity(arr.len());
    for item in arr {
        let obj = item
            .as_object()
            .ok_or_else(|| CommandError::BadRequest("TOC entry must be object".to_owned()))?;
        let level_u64 = opt_u64(obj, "level")?.unwrap_or(1);
        let level = u8::try_from(level_u64)
            .map_err(|_| CommandError::BadRequest("invalid TOC level".to_owned()))?;
        out.push(TocEntry {
            title: req_str(obj, "title")?.to_owned(),
            page_number: opt_str(obj, "pageNumber")?.unwrap_or("1").to_owned(),
            bookmark: opt_str(obj, "bookmark")?.map(ToOwned::to_owned),
            level,
        });
    }
    Ok(out)
}

pub(super) fn parse_form_validation_rule_value(
    raw: &Value,
) -> Result<Option<FormValidationRule>, CommandError> {
    if raw.is_null() {
        return Ok(None);
    }
    let rule = match raw {
        Value::String(s) => match s.as_str() {
            "none" => FormValidationRule::None,
            "email" => FormValidationRule::Email,
            "phone" => FormValidationRule::Phone,
            "zipCode" | "zip" => FormValidationRule::ZipCode,
            other => {
                return Err(CommandError::BadRequest(format!(
                    "unsupported form validation rule `{other}`"
                )));
            }
        },
        Value::Object(obj) => {
            let kind = opt_str(obj, "rule")?
                .or(opt_str(obj, "type")?)
                .unwrap_or("none");
            match kind {
                "none" => FormValidationRule::None,
                "email" => FormValidationRule::Email,
                "phone" => FormValidationRule::Phone,
                "zipCode" | "zip" => match opt_str(obj, "country")? {
                    None => FormValidationRule::ZipCode,
                    Some(code) => FormValidationRule::PostalCode(
                        rocx_contracts::PostalCountry::parse(code).ok_or_else(|| {
                            CommandError::BadRequest(format!("Unsupported postal country {code}"))
                        })?,
                    ),
                },
                "numberRange" => FormValidationRule::NumberRange {
                    min: opt_f64(obj, "min")?,
                    max: opt_f64(obj, "max")?,
                },
                "regex" => FormValidationRule::Regex {
                    pattern: req_str(obj, "pattern")?.to_owned(),
                    message: opt_str(obj, "message")?.map(ToOwned::to_owned),
                },
                other => {
                    return Err(CommandError::BadRequest(format!(
                        "unsupported form validation rule `{other}`"
                    )));
                }
            }
        }
        _ => {
            return Err(CommandError::BadRequest(
                "`validation` must be null, string, or object".to_owned(),
            ));
        }
    };
    rule.validate()
        .map_err(|e| CommandError::BadRequest(e.to_string()))?;
    Ok(Some(rule))
}

pub(super) fn parse_content_control_kind(
    map: &serde_json::Map<String, Value>,
    signature_provider: &dyn rocx_contracts::OoxmlSignatureProvider,
) -> Result<ContentControlKind, CommandError> {
    let raw_kind = opt_str(map, "kind")?.unwrap_or("plainText");
    rocx_store::authorize_signature_control_kind(raw_kind, Some(signature_provider))
        .map_err(CommandError::Rejected)?;
    match raw_kind {
        "plainText" => Ok(ContentControlKind::PlainText),
        "richText" => Ok(ContentControlKind::RichText),
        "picture" => Ok(ContentControlKind::Picture),
        "checkbox" => Ok(ContentControlKind::Checkbox {
            checked: opt_bool(map, "checked")?.unwrap_or(false),
        }),
        "dropdown" | "dropDownList" | "comboBox" => {
            let combo_box = opt_bool(map, "comboBox")?.unwrap_or(raw_kind == "comboBox");
            let items_arr = map
                .get("items")
                .and_then(|v| v.as_array())
                .map_or(&[][..], Vec::as_slice);
            let mut items = Vec::with_capacity(items_arr.len());
            for item in items_arr {
                let obj = item.as_object().ok_or_else(|| {
                    CommandError::BadRequest("dropdown item must be object".to_owned())
                })?;
                items.push(ContentControlListItem {
                    display_text: req_str(obj, "displayText")?.to_owned(),
                    value: opt_str(obj, "value")?
                        .unwrap_or(req_str(obj, "displayText")?)
                        .to_owned(),
                });
            }
            Ok(ContentControlKind::Dropdown { items, combo_box })
        }
        "date" => Ok(ContentControlKind::Date {
            format: opt_str(map, "format")?.map(ToOwned::to_owned),
            locale: opt_str(map, "locale")?.map(ToOwned::to_owned),
        }),
        "signature" | "signatureLine" | "signature_line" | "digitalSignature"
        | "digital_signature" | "sig" => Ok(ContentControlKind::SignatureLine),
        "group" => Ok(ContentControlKind::Group),
        "equation" => Ok(ContentControlKind::Equation),
        "citation" => Ok(ContentControlKind::Citation),
        "bibliography" => Ok(ContentControlKind::Bibliography),
        "docPartObj" | "buildingBlock" => Ok(ContentControlKind::DocPartObj {
            gallery: opt_str(map, "gallery")?.map(ToOwned::to_owned),
            category: opt_str(map, "category")?.map(ToOwned::to_owned),
            unique: opt_bool(map, "unique")?.unwrap_or(false),
        }),
        "docPartList" | "buildingBlockGallery" => Ok(ContentControlKind::DocPartList {
            gallery: opt_str(map, "gallery")?.map(ToOwned::to_owned),
            category: opt_str(map, "category")?.map(ToOwned::to_owned),
            unique: opt_bool(map, "unique")?.unwrap_or(false),
        }),
        "repeatingSection" => {
            let allow_insert_delete = match opt_bool(map, "allowInsertDelete")? {
                Some(v) => v,
                None => !opt_bool(map, "doNotAllowInsertDelete")?.unwrap_or(false),
            };
            Ok(ContentControlKind::RepeatingSection {
                section_title: opt_str(map, "sectionTitle")?.map(ToOwned::to_owned),
                allow_insert_delete,
            })
        }
        "repeatingSectionItem" => Ok(ContentControlKind::RepeatingSectionItem),
        other => Err(CommandError::BadRequest(format!(
            "unsupported content control kind `{other}`"
        ))),
    }
}

pub(super) fn parse_opt_sdt_lock(
    raw: Option<&str>,
) -> Result<Option<ContentControlLock>, CommandError> {
    match raw {
        None => Ok(None),
        Some("unlocked") => Ok(Some(ContentControlLock::Unlocked)),
        Some("sdtLocked") => Ok(Some(ContentControlLock::SdtLocked)),
        Some("contentLocked") => Ok(Some(ContentControlLock::ContentLocked)),
        Some("sdtContentLocked") => Ok(Some(ContentControlLock::SdtContentLocked)),
        Some(other) => Err(CommandError::BadRequest(format!(
            "unsupported content control lock `{other}`"
        ))),
    }
}

pub(super) fn parse_drawing_wrap_with_default_behind(
    map: &serde_json::Map<String, Value>,
) -> Result<(DrawingWrap, bool), CommandError> {
    let wrap_text = match opt_str(map, "wrapText")?.unwrap_or("bothSides") {
        "bothSides" => DrawingWrapText::BothSides,
        "left" => DrawingWrapText::Left,
        "right" => DrawingWrapText::Right,
        "largest" => DrawingWrapText::Largest,
        other => {
            return Err(CommandError::BadRequest(format!(
                "unsupported wrapText `{other}`"
            )));
        }
    };
    match req_str(map, "mode")? {
        "inline" => Ok((DrawingWrap::Inline, false)),
        "none" | "inFrontOfText" => Ok((DrawingWrap::None, false)),
        "behindText" => Ok((DrawingWrap::None, true)),
        "square" => Ok((DrawingWrap::Square { wrap_text }, false)),
        "tight" => Ok((
            DrawingWrap::Tight {
                wrap_text,
                polygon: None,
            },
            false,
        )),
        "through" => Ok((
            DrawingWrap::Through {
                wrap_text,
                polygon: None,
            },
            false,
        )),
        "topAndBottom" => Ok((DrawingWrap::TopAndBottom, false)),
        other => Err(CommandError::BadRequest(format!(
            "unsupported wrap mode `{other}`"
        ))),
    }
}

pub(super) fn parse_horizontal_relative_from(
    raw: Option<&str>,
) -> Result<HorizontalRelativeFrom, CommandError> {
    match raw.unwrap_or("column") {
        "margin" => Ok(HorizontalRelativeFrom::Margin),
        "page" => Ok(HorizontalRelativeFrom::Page),
        "column" => Ok(HorizontalRelativeFrom::Column),
        "character" => Ok(HorizontalRelativeFrom::Character),
        "leftMargin" => Ok(HorizontalRelativeFrom::LeftMargin),
        "rightMargin" => Ok(HorizontalRelativeFrom::RightMargin),
        "insideMargin" => Ok(HorizontalRelativeFrom::InsideMargin),
        "outsideMargin" => Ok(HorizontalRelativeFrom::OutsideMargin),
        other => Err(CommandError::BadRequest(format!(
            "unsupported relativeFromH `{other}`"
        ))),
    }
}

pub(super) fn parse_vertical_relative_from(
    raw: Option<&str>,
) -> Result<VerticalRelativeFrom, CommandError> {
    match raw.unwrap_or("paragraph") {
        "margin" => Ok(VerticalRelativeFrom::Margin),
        "page" => Ok(VerticalRelativeFrom::Page),
        "paragraph" => Ok(VerticalRelativeFrom::Paragraph),
        "line" => Ok(VerticalRelativeFrom::Line),
        "topMargin" => Ok(VerticalRelativeFrom::TopMargin),
        "bottomMargin" => Ok(VerticalRelativeFrom::BottomMargin),
        "insideMargin" => Ok(VerticalRelativeFrom::InsideMargin),
        "outsideMargin" => Ok(VerticalRelativeFrom::OutsideMargin),
        other => Err(CommandError::BadRequest(format!(
            "unsupported relativeFromV `{other}`"
        ))),
    }
}

pub(super) fn parse_drawing_position(
    obj: &serde_json::Map<String, Value>,
) -> Result<DrawingPositionSpec, CommandError> {
    let offset_x = opt_i64(obj, "offsetXEmu")?.unwrap_or(0);
    let offset_y = opt_i64(obj, "offsetYEmu")?.unwrap_or(0);
    Ok(DrawingPositionSpec {
        relative_from_h: parse_horizontal_relative_from(opt_str(obj, "relativeFromH")?)?,
        horizontal: match opt_str(obj, "alignH")? {
            Some("left") => HorizontalPlacement::Align(HorizontalAlign::Left),
            Some("center") => HorizontalPlacement::Align(HorizontalAlign::Center),
            Some("right") => HorizontalPlacement::Align(HorizontalAlign::Right),
            Some("inside") => HorizontalPlacement::Align(HorizontalAlign::Inside),
            Some("outside") => HorizontalPlacement::Align(HorizontalAlign::Outside),
            Some(other) => {
                return Err(CommandError::BadRequest(format!(
                    "unsupported alignH `{other}`"
                )));
            }
            None => HorizontalPlacement::OffsetEmu(offset_x),
        },
        relative_from_v: parse_vertical_relative_from(opt_str(obj, "relativeFromV")?)?,
        vertical: match opt_str(obj, "alignV")? {
            Some("top") => VerticalPlacement::Align(VerticalAlign::Top),
            Some("center") => VerticalPlacement::Align(VerticalAlign::Center),
            Some("bottom") => VerticalPlacement::Align(VerticalAlign::Bottom),
            Some("inside") => VerticalPlacement::Align(VerticalAlign::Inside),
            Some("outside") => VerticalPlacement::Align(VerticalAlign::Outside),
            Some(other) => {
                return Err(CommandError::BadRequest(format!(
                    "unsupported alignV `{other}`"
                )));
            }
            None => VerticalPlacement::OffsetEmu(offset_y),
        },
    })
}

pub(super) fn parse_optional_drawing_position(
    raw: Option<&Value>,
) -> Result<Option<DrawingPositionSpec>, CommandError> {
    let Some(val) = raw else {
        return Ok(None);
    };
    if val.is_null() {
        return Ok(None);
    }
    let obj = val
        .as_object()
        .ok_or_else(|| CommandError::BadRequest("`position` must be an object".to_owned()))?;
    parse_drawing_position(obj).map(Some)
}

pub(super) fn parse_optional_drawing_anchor(
    raw: Option<&Value>,
) -> Result<Option<DrawingAnchorSpec>, CommandError> {
    let Some(val) = raw else {
        return Ok(None);
    };
    if val.is_null() {
        return Ok(None);
    }
    let obj = val
        .as_object()
        .ok_or_else(|| CommandError::BadRequest("`anchor` must be an object".to_owned()))?;
    let (wrap, default_behind) = parse_drawing_wrap_with_default_behind(obj)?;
    let position = parse_drawing_position(obj)?;
    Ok(Some(DrawingAnchorSpec {
        position,
        wrap,
        behind_doc: opt_bool(obj, "behindDoc")?.unwrap_or(default_behind),
        allow_overlap: opt_bool(obj, "allowOverlap")?.unwrap_or(true),
    }))
}

/// R7 sandbox-gated bounded image reads.
pub(super) fn read_image_payload(
    session: &EditorSession,
    map: &serde_json::Map<String, Value>,
) -> Result<(Vec<u8>, Option<String>), CommandError> {
    let max_bytes = session.resource_limits().max_part_bytes;
    if let Some(raw_path) = opt_str(map, "path")? {
        let path = resolve_read_str(session, raw_path)?;
        let bytes = read_bounded_file(&path, max_bytes)?;
        let ext = path
            .extension()
            .and_then(|s| s.to_str())
            .map(str::to_ascii_lowercase);
        let mime = match ext.as_deref() {
            Some("png") => Some("image/png".to_owned()),
            Some("jpg") | Some("jpeg") => Some("image/jpeg".to_owned()),
            Some("gif") => Some("image/gif".to_owned()),
            Some("bmp") => Some("image/bmp".to_owned()),
            Some("tif") | Some("tiff") => Some("image/tiff".to_owned()),
            Some("webp") => Some("image/webp".to_owned()),
            Some("jxl") => Some("image/jxl".to_owned()),
            Some("svg") => Some("image/svg+xml".to_owned()),
            _ => None,
        };
        return Ok((bytes, mime));
    }
    if let Some(b64) = opt_str(map, "bytesBase64")? {
        let bytes = decode_base64_bounded(b64, max_bytes)?;
        return Ok((bytes, None));
    }
    if let Some(arr) = map.get("bytes").and_then(|v| v.as_array()) {
        if arr.len() > max_bytes {
            return Err(CommandError::Engine(EngineError::ResourceLimitExceeded(
                format!("image exceeds max_part_bytes ({max_bytes})"),
            )));
        }
        let mut out = Vec::with_capacity(arr.len());
        for item in arr {
            let b = item
                .as_u64()
                .and_then(|n| u8::try_from(n).ok())
                .ok_or_else(|| CommandError::BadRequest("`bytes` must be byte array".to_owned()))?;
            out.push(b);
        }
        return Ok((out, None));
    }
    Err(CommandError::BadRequest(
        "image payload requires `path`, `bytesBase64`, or `bytes`".to_owned(),
    ))
}

pub(super) fn decode_base64_bounded(
    input: &str,
    max_bytes: usize,
) -> Result<Vec<u8>, CommandError> {
    let max_encoded = max_bytes.div_ceil(3).saturating_mul(4);
    let mut non_ws = 0usize;
    for b in input.bytes() {
        if !b.is_ascii_whitespace() {
            non_ws += 1;
            if non_ws > max_encoded {
                return Err(CommandError::Engine(EngineError::ResourceLimitExceeded(
                    format!("image exceeds max_part_bytes ({max_bytes})"),
                )));
            }
        }
    }
    let mut vals = Vec::with_capacity(non_ws);
    for b in input.bytes() {
        if b.is_ascii_whitespace() {
            continue;
        }
        if b == b'=' {
            vals.push(0xFFu8);
            continue;
        }
        let val = match b {
            b'A'..=b'Z' => b - b'A',
            b'a'..=b'z' => b - b'a' + 26,
            b'0'..=b'9' => b - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => {
                return Err(CommandError::BadRequest(
                    "invalid base64 character".to_owned(),
                ));
            }
        };
        vals.push(val);
    }
    if !vals.len().is_multiple_of(4) {
        return Err(CommandError::BadRequest("invalid base64 length".to_owned()));
    }
    let est = (vals.len() / 4) * 3;
    if est > max_bytes + 3 {
        return Err(CommandError::Engine(EngineError::ResourceLimitExceeded(
            format!("image exceeds max_part_bytes ({max_bytes})"),
        )));
    }
    let mut out = Vec::with_capacity(est);
    for chunk in vals.as_chunks::<4>().0 {
        if chunk[0] == 0xFF || chunk[1] == 0xFF {
            return Err(CommandError::BadRequest(
                "invalid base64 padding".to_owned(),
            ));
        }
        out.push((chunk[0] << 2) | (chunk[1] >> 4));
        if chunk[2] != 0xFF {
            out.push((chunk[1] << 4) | (chunk[2] >> 2));
            if chunk[3] != 0xFF {
                out.push((chunk[2] << 6) | chunk[3]);
            }
        } else if chunk[3] != 0xFF {
            return Err(CommandError::BadRequest(
                "invalid base64 padding".to_owned(),
            ));
        }
        if out.len() > max_bytes {
            return Err(CommandError::Engine(EngineError::ResourceLimitExceeded(
                format!("image exceeds max_part_bytes ({max_bytes})"),
            )));
        }
    }
    Ok(out)
}
