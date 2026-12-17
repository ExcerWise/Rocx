use super::{
    ChartAxisBoundsUpdate, ChartAxisTarget, ChartLegendPos, ChartPlotKind, ChartSeriesUpdate,
    ChartSummary, CommandError, EditorSession, MAX_SMARTART_DEPTH, NodeId, NodeKind, NoteKind,
    OoxmlPart, PartId, ShapeUpdateSpec, SmartArtColorPalette, SmartArtLayoutKind, SmartArtNode,
    SmartArtNodeRole, SmartArtSpec, StoreRejection, StoryScope, TransactionOptions, TreeDocOp,
    Value, exec_insert_shape_inner, find_element_in_part, json, obj_or_empty, opt_bool, opt_i64,
    opt_node_id, opt_str, opt_u64, opt_usize, parse_double_opt_str, parse_opt_hex_patch,
    parse_opt_text_insets, parse_optional_drawing_anchor, parse_shape_dash_arg,
    parse_shape_preset_arg, parse_vertical_anchor_arg, read_chart_summary, read_shape_summary_json,
    read_smartart_spec, reject_unknown_keys, req_str, resolve_target_drawing_id, story_part,
    story_part_and_id, u32_to_usize,
};

pub(super) fn exec_insert_textbox(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    exec_insert_shape_inner(session, params, true)
}

pub(super) fn exec_shape_style(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(
        map,
        &[
            "drawingId",
            "preset",
            "fillHex",
            "strokeHex",
            "strokeWidthEmu",
            "strokeDash",
            "verticalAnchor",
            "textInsets",
            "text",
            "bodyText",
        ],
    )?;
    let drawing_id = resolve_target_drawing_id(session, map)?;
    let update = ShapeUpdateSpec {
        preset: opt_str(map, "preset")?
            .map(parse_shape_preset_arg)
            .transpose()?,
        fill_hex: parse_opt_hex_patch(map, "fillHex")?,
        stroke_hex: parse_opt_hex_patch(map, "strokeHex")?,
        stroke_width_emu: opt_i64(map, "strokeWidthEmu")?,
        stroke_dash: opt_str(map, "strokeDash")?
            .map(parse_shape_dash_arg)
            .transpose()?,
        vertical_anchor: opt_str(map, "verticalAnchor")?
            .map(parse_vertical_anchor_arg)
            .transpose()?,
        text_insets: parse_opt_text_insets(map)?,
        body_text: opt_str(map, "text")?
            .or(opt_str(map, "bodyText")?)
            .map(ToOwned::to_owned),
    };
    let story = session.selection().story().clone();
    session.transact_story(
        story,
        [TreeDocOp::UpdateShapeStyle { drawing_id, update }],
        TransactionOptions::interactive(),
    )?;
    Ok((true, read_shape_summary_json(session, drawing_id)?))
}

pub(super) fn exec_shape_set_text(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(map, &["drawingId", "text"])?;
    let drawing_id = resolve_target_drawing_id(session, map)?;
    let text = req_str(map, "text")?;
    let update = ShapeUpdateSpec {
        body_text: Some(text.to_owned()),
        ..ShapeUpdateSpec::default()
    };
    let story = session.selection().story().clone();
    session.transact_story(
        story,
        [TreeDocOp::UpdateShapeStyle { drawing_id, update }],
        TransactionOptions::interactive(),
    )?;
    Ok((true, read_shape_summary_json(session, drawing_id)?))
}

pub(super) fn exec_shape_link_textbox(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(map, &["sourceDrawingId", "targetDrawingId"])?;
    let source_drawing_id = opt_node_id(map, "sourceDrawingId")?
        .ok_or_else(|| CommandError::BadRequest("missing sourceDrawingId".to_owned()))?;
    let target_drawing_id = opt_node_id(map, "targetDrawingId")?
        .ok_or_else(|| CommandError::BadRequest("missing targetDrawingId".to_owned()))?;
    let story = session.selection().story().clone();
    session.transact_story(
        story,
        [TreeDocOp::LinkTextBoxes {
            source_drawing_id,
            target_drawing_id,
        }],
        TransactionOptions::interactive(),
    )?;
    let src = read_shape_summary_json(session, source_drawing_id)?;
    let dst = read_shape_summary_json(session, target_drawing_id)?;
    Ok((
        true,
        json!({
            "source": src,
            "target": dst,
        }),
    ))
}

pub(super) fn exec_shape_unlink_textbox(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(map, &["drawingId"])?;
    let drawing_id = resolve_target_drawing_id(session, map)?;
    let story = session.selection().story().clone();
    session.transact_story(
        story,
        [TreeDocOp::UnlinkTextBox { drawing_id }],
        TransactionOptions::interactive(),
    )?;
    Ok((true, read_shape_summary_json(session, drawing_id)?))
}

pub(super) fn exec_shape_inspect(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(map, &["drawingId"])?;
    let drawing_id = resolve_target_drawing_id(session, map)?;
    Ok((false, read_shape_summary_json(session, drawing_id)?))
}

pub(super) fn parse_smartart_layout_arg(raw: &str) -> Result<SmartArtLayoutKind, CommandError> {
    SmartArtLayoutKind::from_id_str(raw)
        .ok_or_else(|| CommandError::BadRequest(format!("unknown SmartArt layout `{raw}`")))
}

pub(super) fn parse_smartart_palette_arg(raw: &str) -> Result<SmartArtColorPalette, CommandError> {
    SmartArtColorPalette::from_id_str(raw)
        .ok_or_else(|| CommandError::BadRequest(format!("unknown SmartArt color palette `{raw}`")))
}

pub(super) fn parse_smartart_node_value(
    val: &Value,
    depth: usize,
    auto_seq: &mut usize,
) -> Result<SmartArtNode, CommandError> {
    if depth > MAX_SMARTART_DEPTH + 1 {
        return Err(CommandError::Rejected(StoreRejection::InvalidArgs(
            format!("SmartArt hierarchy depth exceeds maximum {MAX_SMARTART_DEPTH}"),
        )));
    }
    let obj = val.as_object().ok_or_else(|| {
        CommandError::BadRequest("SmartArt node must be a JSON object".to_owned())
    })?;
    reject_unknown_keys(obj, &["id", "label", "role", "children"])?;
    let id = match opt_str(obj, "id")? {
        Some(raw) if !raw.trim().is_empty() => raw.to_owned(),
        _ => {
            *auto_seq += 1;
            format!("n{}", *auto_seq)
        }
    };
    let label = opt_str(obj, "label")?.unwrap_or("").to_owned();
    let role = match opt_str(obj, "role")? {
        None => SmartArtNodeRole::Subordinate,
        Some(raw) => SmartArtNodeRole::from_role_str(raw).ok_or_else(|| {
            CommandError::BadRequest(format!("unknown SmartArt node role `{raw}`"))
        })?,
    };
    let children = match obj.get("children") {
        None | Some(Value::Null) => Vec::new(),
        Some(Value::Array(arr)) => {
            let mut parsed = Vec::with_capacity(arr.len());
            for child in arr {
                parsed.push(parse_smartart_node_value(child, depth + 1, auto_seq)?);
            }
            parsed
        }
        Some(_) => {
            return Err(CommandError::BadRequest(
                "SmartArt node `children` must be an array".to_owned(),
            ));
        }
    };
    Ok(SmartArtNode {
        id,
        label,
        role,
        children,
    })
}

pub(super) fn parse_smartart_nodes_array(val: &Value) -> Result<Vec<SmartArtNode>, CommandError> {
    let arr = val
        .as_array()
        .ok_or_else(|| CommandError::BadRequest("SmartArt `nodes` must be an array".to_owned()))?;
    let mut auto_seq = 0usize;
    let mut out = Vec::with_capacity(arr.len());
    for item in arr {
        out.push(parse_smartart_node_value(item, 1, &mut auto_seq)?);
    }
    Ok(out)
}

pub(super) fn smartart_node_to_json(node: &SmartArtNode) -> Value {
    let children: Vec<Value> = node.children.iter().map(smartart_node_to_json).collect();
    if node.role == SmartArtNodeRole::Assistant {
        json!({
            "id": node.id,
            "label": node.label,
            "role": "assistant",
            "children": children,
        })
    } else {
        json!({
            "id": node.id,
            "label": node.label,
            "children": children,
        })
    }
}

pub(super) fn smartart_spec_to_json(drawing_id: NodeId, spec: &SmartArtSpec) -> Value {
    let nodes: Vec<Value> = spec.nodes.iter().map(smartart_node_to_json).collect();
    json!({
        "drawingId": drawing_id.0,
        "layout": spec.layout.as_id_str(),
        "palette": spec.palette.as_id_str(),
        "widthEmu": spec.width_emu,
        "heightEmu": spec.height_emu,
        "nodes": nodes,
    })
}

pub(super) fn read_smartart_summary_json(
    session: &EditorSession,
    drawing_id: NodeId,
) -> Result<Value, CommandError> {
    let story = session.selection().story();
    let (part_id, _) = story_part_and_id(session.package(), story).ok_or_else(|| {
        CommandError::Rejected(StoreRejection::InvalidOperation(
            "active story part not found".to_owned(),
        ))
    })?;
    let spec = read_smartart_spec(session.package(), &part_id, drawing_id).ok_or_else(|| {
        CommandError::Rejected(StoreRejection::InvalidOperation(
            "selected drawing is not a SmartArt diagram".to_owned(),
        ))
    })?;
    Ok(smartart_spec_to_json(drawing_id, &spec))
}

pub(super) fn exec_insert_smartart(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(
        map,
        &[
            "layout",
            "palette",
            "widthEmu",
            "heightEmu",
            "nodes",
            "paragraphId",
            "offset",
            "anchor",
            "headEnd",
            "tailEnd",
        ],
    )?;
    let defaults = SmartArtSpec::default();
    let layout = match opt_str(map, "layout")? {
        Some(raw) => parse_smartart_layout_arg(raw)?,
        None => defaults.layout,
    };
    let palette = match opt_str(map, "palette")? {
        Some(raw) => parse_smartart_palette_arg(raw)?,
        None => defaults.palette,
    };
    let width_emu = opt_i64(map, "widthEmu")?.unwrap_or(defaults.width_emu);
    let height_emu = opt_i64(map, "heightEmu")?.unwrap_or(defaults.height_emu);
    let nodes = match map.get("nodes") {
        None | Some(Value::Null) => defaults.nodes,
        Some(val) => parse_smartart_nodes_array(val)?,
    };
    let spec = SmartArtSpec {
        layout,
        palette,
        width_emu,
        height_emu,
        nodes,
    };
    let anchor = parse_optional_drawing_anchor(map.get("anchor"))?;
    let story = session.selection().story().clone();
    let ordered = session.ordered_selection();
    let paragraph_id = opt_node_id(map, "paragraphId")?.unwrap_or(ordered.start.paragraph_id);
    let offset = opt_usize(map, "offset")?.unwrap_or(u32_to_usize(ordered.start.utf16_offset));

    let change = session.transact_story(
        story.clone(),
        [TreeDocOp::InsertSmartArt {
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
        return Ok((true, read_smartart_summary_json(session, id)?));
    }
    Ok((true, json!({ "drawingId": Value::Null })))
}

pub(super) fn exec_smartart_update(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(
        map,
        &[
            "drawingId",
            "layout",
            "palette",
            "widthEmu",
            "heightEmu",
            "nodes",
        ],
    )?;
    let drawing_id = resolve_target_drawing_id(session, map)?;
    let story = session.selection().story().clone();
    let (part_id, _) = story_part_and_id(session.package(), &story).ok_or_else(|| {
        CommandError::Rejected(StoreRejection::InvalidOperation(
            "active story part not found".to_owned(),
        ))
    })?;
    let current = read_smartart_spec(session.package(), &part_id, drawing_id).ok_or_else(|| {
        CommandError::Rejected(StoreRejection::InvalidOperation(
            "selected drawing is not a SmartArt diagram".to_owned(),
        ))
    })?;
    let layout = match opt_str(map, "layout")? {
        Some(raw) => parse_smartart_layout_arg(raw)?,
        None => current.layout,
    };
    let palette = match opt_str(map, "palette")? {
        Some(raw) => parse_smartart_palette_arg(raw)?,
        None => current.palette,
    };
    let width_emu = opt_i64(map, "widthEmu")?.unwrap_or(current.width_emu);
    let height_emu = opt_i64(map, "heightEmu")?.unwrap_or(current.height_emu);
    let nodes = match map.get("nodes") {
        None | Some(Value::Null) => current.nodes,
        Some(val) => parse_smartart_nodes_array(val)?,
    };
    let spec = SmartArtSpec {
        layout,
        palette,
        width_emu,
        height_emu,
        nodes,
    };
    session.transact_story(
        story,
        [TreeDocOp::UpdateSmartArt { drawing_id, spec }],
        TransactionOptions::interactive(),
    )?;
    Ok((true, read_smartart_summary_json(session, drawing_id)?))
}

pub(super) fn exec_smartart_inspect(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(map, &["drawingId"])?;
    let drawing_id = resolve_target_drawing_id(session, map)?;
    Ok((false, read_smartart_summary_json(session, drawing_id)?))
}

pub(super) fn chart_summary_to_json(drawing_id: NodeId, summary: &ChartSummary) -> Value {
    let series: Vec<Value> = summary
        .series
        .iter()
        .map(|s| {
            json!({
                "name": s.name,
                "categories": s.categories,
                "values": s.values,
                "xValues": s.x_values,
                "bubbleSizes": s.bubble_sizes,
            })
        })
        .collect();
    let axes: Vec<Value> = summary
        .axes
        .iter()
        .map(|a| {
            json!({
                "axId": a.ax_id,
                "kind": a.kind,
                "pos": a.pos,
                "min": a.min,
                "max": a.max,
                "reversed": a.reversed,
                "logBase": a.log_base,
                "title": a.title,
            })
        })
        .collect();
    json!({
        "drawingId": drawing_id.0,
        "chartPartId": summary.chart_part_id.as_str(),
        "isChartEx": summary.is_chart_ex,
        "plotKind": summary.plot_kind.map(ChartPlotKind::as_id_str),
        "title": summary.title,
        "legendVisible": summary.legend_visible,
        "legendPos": summary.legend_pos.map(ChartLegendPos::as_c_str),
        "hasExternalData": summary.has_external_data,
        "series": series,
        "axes": axes,
    })
}

pub(super) fn resolve_chart_story_and_part(
    session: &EditorSession,
    drawing_id: NodeId,
) -> Result<(StoryScope, PartId), CommandError> {
    let pkg = session.package();
    let is_drawing_node = |part: &OoxmlPart| {
        find_element_in_part(part, drawing_id)
            .is_some_and(|e| e.kind == NodeKind::Drawing || e.is_wml("drawing"))
    };
    let mut scopes = Vec::with_capacity(6);
    scopes.push(session.selection().story().clone());
    scopes.push(StoryScope::Body);
    scopes.push(StoryScope::NotesPart {
        note_kind: NoteKind::Footnote,
    });
    scopes.push(StoryScope::NotesPart {
        note_kind: NoteKind::Endnote,
    });
    for rel in pkg.relationships().for_owner(Some(pkg.main_part_id())) {
        if rel.rel_type == rocx_store::REL_TYPE_HEADER
            || rel.rel_type == rocx_store::REL_TYPE_FOOTER
        {
            scopes.push(StoryScope::HeaderFooter {
                rel_id: rel.id.clone(),
            });
        }
    }
    let mut fallback_drawing: Option<(StoryScope, PartId)> = None;
    for scope in scopes {
        let Some((pid, part)) = story_part_and_id(pkg, &scope) else {
            continue;
        };
        if !is_drawing_node(part) {
            continue;
        }
        if read_chart_summary(pkg, &pid, drawing_id).is_some() {
            return Ok((scope, pid));
        }
        if fallback_drawing.is_none() {
            fallback_drawing = Some((scope, pid));
        }
    }
    fallback_drawing.ok_or_else(|| {
        CommandError::Rejected(StoreRejection::InvalidOperation(
            "chart drawing not found in any story".to_owned(),
        ))
    })
}

pub(super) fn read_chart_summary_json(
    session: &EditorSession,
    drawing_id: NodeId,
) -> Result<Value, CommandError> {
    let (_, part_id) = resolve_chart_story_and_part(session, drawing_id)?;
    let summary = read_chart_summary(session.package(), &part_id, drawing_id).ok_or_else(|| {
        CommandError::Rejected(StoreRejection::InvalidOperation(
            "selected drawing is not a chart".to_owned(),
        ))
    })?;
    Ok(chart_summary_to_json(drawing_id, &summary))
}

pub(super) fn parse_opt_str_vec(
    map: &serde_json::Map<String, Value>,
    key: &str,
) -> Result<Option<Vec<String>>, CommandError> {
    let Some(val) = map.get(key) else {
        return Ok(None);
    };
    if val.is_null() {
        return Ok(None);
    }
    let arr = val
        .as_array()
        .ok_or_else(|| CommandError::BadRequest(format!("`{key}` must be an array of strings")))?;
    let mut out = Vec::with_capacity(arr.len());
    for item in arr {
        let s = item
            .as_str()
            .ok_or_else(|| CommandError::BadRequest(format!("`{key}` elements must be strings")))?;
        out.push(s.to_owned());
    }
    Ok(Some(out))
}

pub(super) fn parse_opt_f64_vec(
    map: &serde_json::Map<String, Value>,
    key: &str,
) -> Result<Option<Vec<f64>>, CommandError> {
    let Some(val) = map.get(key) else {
        return Ok(None);
    };
    if val.is_null() {
        return Ok(None);
    }
    let arr = val
        .as_array()
        .ok_or_else(|| CommandError::BadRequest(format!("`{key}` must be an array of numbers")))?;
    let mut out = Vec::with_capacity(arr.len());
    for item in arr {
        let n = item.as_f64().filter(|v| v.is_finite()).ok_or_else(|| {
            CommandError::BadRequest(format!("`{key}` elements must be finite numbers"))
        })?;
        out.push(n);
    }
    Ok(Some(out))
}

pub(super) fn parse_double_opt_f64(
    map: &serde_json::Map<String, Value>,
    key: &str,
) -> Result<Option<Option<f64>>, CommandError> {
    match map.get(key) {
        None => Ok(None),
        Some(Value::Null) => Ok(Some(None)),
        Some(v) => v
            .as_f64()
            .filter(|n| n.is_finite())
            .map(|n| Some(Some(n)))
            .ok_or_else(|| {
                CommandError::BadRequest(format!("`{key}` must be a finite number or null"))
            }),
    }
}

pub(super) fn exec_chart_inspect(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(map, &["drawingId"])?;
    let drawing_id = resolve_target_drawing_id(session, map)?;
    Ok((false, read_chart_summary_json(session, drawing_id)?))
}

pub(super) fn exec_chart_update_series(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(
        map,
        &[
            "drawingId",
            "seriesIndex",
            "name",
            "categories",
            "values",
            "xValues",
            "bubbleSizes",
        ],
    )?;
    let drawing_id = resolve_target_drawing_id(session, map)?;
    let series_index = opt_usize(map, "seriesIndex")?.unwrap_or(0);
    let update = ChartSeriesUpdate {
        series_index,
        name: opt_str(map, "name")?.map(str::to_owned),
        categories: parse_opt_str_vec(map, "categories")?,
        values: parse_opt_f64_vec(map, "values")?,
        x_values: parse_opt_f64_vec(map, "xValues")?,
        bubble_sizes: parse_opt_f64_vec(map, "bubbleSizes")?,
    };
    let (story, _) = resolve_chart_story_and_part(session, drawing_id)?;
    session.transact_story(
        story,
        [TreeDocOp::UpdateChartSeries { drawing_id, update }],
        TransactionOptions::interactive(),
    )?;
    Ok((true, read_chart_summary_json(session, drawing_id)?))
}

pub(super) fn exec_chart_set_title(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(map, &["drawingId", "title"])?;
    let drawing_id = resolve_target_drawing_id(session, map)?;
    let title = match parse_double_opt_str(map, "title")? {
        None => {
            return Err(CommandError::BadRequest(
                "missing `title` (string or null)".to_owned(),
            ));
        }
        Some(inner) => inner,
    };
    let (story, _) = resolve_chart_story_and_part(session, drawing_id)?;
    session.transact_story(
        story,
        [TreeDocOp::SetChartTitle { drawing_id, title }],
        TransactionOptions::interactive(),
    )?;
    Ok((true, read_chart_summary_json(session, drawing_id)?))
}

pub(super) fn exec_chart_set_type(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(map, &["drawingId", "type"])?;
    let drawing_id = resolve_target_drawing_id(session, map)?;
    let raw_type = req_str(map, "type")?;
    let kind = ChartPlotKind::from_id_str(raw_type)
        .ok_or_else(|| CommandError::BadRequest(format!("unsupported chart type `{raw_type}`")))?;
    let (story, _) = resolve_chart_story_and_part(session, drawing_id)?;
    session.transact_story(
        story,
        [TreeDocOp::SetChartType { drawing_id, kind }],
        TransactionOptions::interactive(),
    )?;
    Ok((true, read_chart_summary_json(session, drawing_id)?))
}

pub(super) fn exec_chart_set_legend(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(map, &["drawingId", "visible", "pos"])?;
    let drawing_id = resolve_target_drawing_id(session, map)?;
    let pos = match opt_str(map, "pos")? {
        Some(raw) => Some(ChartLegendPos::from_id_str(raw).ok_or_else(|| {
            CommandError::BadRequest(format!("unknown chart legend position `{raw}`"))
        })?),
        None => None,
    };
    let visible = match opt_bool(map, "visible")? {
        Some(v) => v,
        None if pos.is_some() => true,
        None => {
            return Err(CommandError::BadRequest(
                "chart.setLegend requires `visible` or `pos`".to_owned(),
            ));
        }
    };
    let (story, _) = resolve_chart_story_and_part(session, drawing_id)?;
    session.transact_story(
        story,
        [TreeDocOp::SetChartLegend {
            drawing_id,
            visible,
            pos,
        }],
        TransactionOptions::interactive(),
    )?;
    Ok((true, read_chart_summary_json(session, drawing_id)?))
}

pub(super) fn exec_chart_set_axis_bounds(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(
        map,
        &[
            "drawingId",
            "target",
            "axId",
            "min",
            "max",
            "reversed",
            "logBase",
            "title",
        ],
    )?;
    let drawing_id = resolve_target_drawing_id(session, map)?;
    let target = if let Some(ax_id) = opt_u64(map, "axId")? {
        ChartAxisTarget::ByAxId(ax_id)
    } else {
        match opt_str(map, "target")? {
            None | Some("primaryValue") => ChartAxisTarget::PrimaryValue,
            Some("secondaryValue") => ChartAxisTarget::SecondaryValue,
            Some("primaryCategory") => ChartAxisTarget::PrimaryCategory,
            Some("secondaryCategory") => ChartAxisTarget::SecondaryCategory,
            Some(other) => {
                return Err(CommandError::BadRequest(format!(
                    "unknown chart axis target `{other}`"
                )));
            }
        }
    };
    let update = ChartAxisBoundsUpdate {
        target,
        min: parse_double_opt_f64(map, "min")?,
        max: parse_double_opt_f64(map, "max")?,
        reversed: opt_bool(map, "reversed")?,
        log_base: parse_double_opt_f64(map, "logBase")?,
        title: parse_double_opt_str(map, "title")?,
    };
    let (story, _) = resolve_chart_story_and_part(session, drawing_id)?;
    session.transact_story(
        story,
        [TreeDocOp::SetChartAxisBounds { drawing_id, update }],
        TransactionOptions::interactive(),
    )?;
    Ok((true, read_chart_summary_json(session, drawing_id)?))
}
