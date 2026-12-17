use super::{
    BTreeSet, CommandError, EditorSession, NodeId, NodeKind, OoxmlElement, OoxmlNode,
    StoreRejection, StoryScope, TableRowHeightRule, TableSortDirection, TableSortKey,
    TableSortSpec, TableSortType, TableWidthUnit, TextTableSeparator, TransactionOptions,
    TreeDocOp, Value, check_paragraphs_unprotected, ensure_selection_editable,
    find_element_in_part, first_paragraph_inside, is_node_content_locked, json, obj_or_empty,
    opt_bool, opt_f64, opt_i32, opt_node_id, opt_node_id_list, opt_str, opt_usize,
    parse_double_opt_str, parse_floating_pos_double_opt, parse_h_align_opt, parse_look_obj,
    parse_margins_double_opt, parse_margins_obj, parse_table_align_double_opt, parse_table_borders,
    parse_table_width_pair, parse_v_align_double_opt, reject_unknown_keys, req_str, req_usize,
    resolve_table_location, resolve_target_cell_ids, story_part, story_part_and_id,
};

pub(super) fn parse_row_height_twips(
    map: &serde_json::Map<String, Value>,
) -> Result<Option<i32>, CommandError> {
    let twips = opt_i32(map, "heightTwips")?;
    let pt_opt = opt_f64(map, "heightPt")?;
    match (twips, pt_opt) {
        (Some(_), Some(_)) => Err(CommandError::BadRequest(
            "pass either `heightTwips` or `heightPt`, not both".to_owned(),
        )),
        (Some(h), None) => {
            if !(0..=31_680).contains(&h) {
                return Err(CommandError::BadRequest(format!(
                    "`heightTwips` ({h}) must be in 0..=31680"
                )));
            }
            Ok(Some(h))
        }
        (None, Some(pt)) => {
            if !pt.is_finite() || !(0.0..=1_584.0).contains(&pt) {
                return Err(CommandError::BadRequest(format!(
                    "`heightPt` ({pt}) must be finite in 0.0..=1584.0"
                )));
            }
            #[allow(clippy::cast_possible_truncation)]
            Ok(Some((pt * 20.0).round() as i32))
        }
        (None, None) => Ok(None),
    }
}

pub(super) fn parse_row_height_rule(
    map: &serde_json::Map<String, Value>,
) -> Result<Option<TableRowHeightRule>, CommandError> {
    match opt_str(map, "rule")? {
        None => Ok(None),
        Some("exact" | "Exact") => Ok(Some(TableRowHeightRule::Exact)),
        Some("atLeast" | "AtLeast" | "at_least") => Ok(Some(TableRowHeightRule::AtLeast)),
        Some("auto" | "Auto") => Ok(Some(TableRowHeightRule::Auto)),
        Some(other) => Err(CommandError::BadRequest(format!(
            "unsupported row height rule `{other}`"
        ))),
    }
}

pub(super) fn collect_story_paragraphs_into(elem: &OoxmlElement, out: &mut Vec<NodeId>) {
    if elem.is_wml("p") {
        out.push(elem.id);
    }
    for child in &elem.children {
        if let Some(ce) = child.as_element() {
            collect_story_paragraphs_into(ce, out);
        }
    }
}

pub(super) fn exec_table_row_height(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(map, &["rowId", "heightTwips", "heightPt", "rule"])?;
    ensure_selection_editable(session)?;
    if !map.contains_key("heightTwips")
        && !map.contains_key("heightPt")
        && !map.contains_key("rule")
    {
        return Err(CommandError::BadRequest(
            "table.rowHeight requires `heightTwips`, `heightPt`, or `rule`".to_owned(),
        ));
    }

    let loc = resolve_table_location(session);
    let row_id = opt_node_id(map, "rowId")?
        .or_else(|| loc.map(|l| l.row_id))
        .ok_or_else(|| CommandError::BadRequest("missing `rowId`".to_owned()))?;
    let height_twips = parse_row_height_twips(map)?;
    let rule = parse_row_height_rule(map)?;
    let story = session.selection().story().clone();
    let (part_id, part) = story_part_and_id(session.package(), &story)
        .ok_or_else(|| CommandError::BadRequest("active story missing".to_owned()))?;
    let row_elem = find_element_in_part(part, row_id).ok_or(StoreRejection::NodeNotFound)?;
    if is_node_content_locked(&part.root, row_id, false) {
        return Err(CommandError::Rejected(StoreRejection::ContentControlLocked));
    }
    let mut row_paras = Vec::new();
    collect_story_paragraphs_into(row_elem, &mut row_paras);
    if row_paras.is_empty() {
        row_paras.push(row_id);
    }
    check_paragraphs_unprotected(session, &story, &part_id, &part.root, &row_paras)?;

    let change = session.transact_story(
        story,
        [TreeDocOp::SetTableRowHeight {
            row_id,
            height_twips,
            rule,
        }],
        TransactionOptions::interactive(),
    )?;
    let changed = change.from_revision != change.to_revision || !change.touched_parts.is_empty();
    Ok((
        changed,
        json!({
            "rowId": row_id.0,
            "heightTwips": height_twips,
            "rule": rule.map(TableRowHeightRule::as_wml_str),
        }),
    ))
}

pub(super) fn resolve_target_row_ids(
    session: &EditorSession,
    map: &serde_json::Map<String, Value>,
) -> Result<Vec<NodeId>, CommandError> {
    if let Some(ids) = opt_node_id_list(map, "rowIds")? {
        return Ok(ids);
    }
    if let Some(rid) = opt_node_id(map, "rowId")? {
        return Ok(vec![rid]);
    }
    if let Some(loc) = resolve_table_location(session) {
        return Ok(vec![loc.row_id]);
    }
    Err(CommandError::BadRequest(
        "missing `rowId` or `rowIds`".to_owned(),
    ))
}

pub(super) fn exec_table_advanced_properties(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(
        map,
        &[
            "tableId",
            "styleId",
            "alignment",
            "widthVal",
            "widthTwips",
            "widthUnit",
            "autoFit",
            "indentTwips",
            "look",
            "defaultCellMargins",
            "cellSpacingTwips",
            "floatingPosition",
            "caption",
            "description",
            "borders",
            "headerRowCount",
            "bidiVisual",
        ],
    )?;
    ensure_selection_editable(session)?;
    let loc = resolve_table_location(session);
    let table_id = opt_node_id(map, "tableId")?
        .or_else(|| loc.map(|l| l.table_id))
        .ok_or_else(|| CommandError::BadRequest("missing `tableId`".to_owned()))?;
    let story = session.selection().story().clone();
    check_target_node_editable(session, &story, table_id)?;

    let style_id = parse_double_opt_str(map, "styleId")?;
    let alignment = parse_table_align_double_opt(map, "alignment")?;
    let borders = if map.contains_key("borders") {
        Some(parse_table_borders(map.get("borders"))?)
    } else {
        None
    };
    let header_row_count = opt_usize(map, "headerRowCount")?;

    let width = if map.contains_key("widthVal") || map.contains_key("widthUnit") {
        parse_table_width_pair(map, "widthVal", "widthUnit")?
    } else {
        match map.get("widthTwips") {
            None => None,
            Some(Value::Null) => Some((0, TableWidthUnit::Auto)),
            Some(v) => {
                let w = i32::try_from(v.as_i64().ok_or_else(|| {
                    CommandError::BadRequest("`widthTwips` must be integer or null".to_owned())
                })?)
                .map_err(|_| {
                    CommandError::BadRequest("`widthTwips` out of i32 range".to_owned())
                })?;
                Some((w, TableWidthUnit::Dxa))
            }
        }
    };
    let auto_fit = opt_bool(map, "autoFit")?;
    let indent_twips = opt_i32(map, "indentTwips")?;
    let look = map.get("look").map(parse_look_obj).transpose()?;
    let default_cell_margins = map
        .get("defaultCellMargins")
        .map(parse_margins_obj)
        .transpose()?;
    let cell_spacing_twips = match map.get("cellSpacingTwips") {
        None => None,
        Some(Value::Null) => Some(None),
        Some(v) => {
            let sp = u32::try_from(v.as_u64().ok_or_else(|| {
                CommandError::BadRequest("`cellSpacingTwips` must be uint or null".to_owned())
            })?)
            .map_err(|_| {
                CommandError::BadRequest("`cellSpacingTwips` out of u32 range".to_owned())
            })?;
            Some(Some(sp))
        }
    };
    let floating_position = parse_floating_pos_double_opt(map, "floatingPosition")?;
    let caption = parse_double_opt_str(map, "caption")?;
    let description = parse_double_opt_str(map, "description")?;
    let bidi_visual = opt_bool(map, "bidiVisual")?;

    let mut ops = Vec::new();
    if style_id.is_some() || alignment.is_some() || borders.is_some() || header_row_count.is_some()
    {
        ops.push(TreeDocOp::SetTableProperties {
            table_id,
            style_id,
            alignment,
            width_twips: None,
            borders,
            header_row_count,
        });
    }
    if look.is_some()
        || auto_fit.is_some()
        || width.is_some()
        || indent_twips.is_some()
        || default_cell_margins.is_some()
        || cell_spacing_twips.is_some()
        || floating_position.is_some()
        || caption.is_some()
        || description.is_some()
    {
        ops.push(TreeDocOp::SetTableLookAndOptions {
            table_id,
            look,
            auto_fit,
            width,
            indent_twips,
            default_cell_margins,
            cell_spacing_twips,
            floating_position,
            caption,
            description,
        });
    }
    if let Some(bidi) = bidi_visual {
        ops.push(TreeDocOp::SetTableBidiVisual {
            table_id,
            bidi_visual: bidi,
        });
    }
    if ops.is_empty() {
        return Err(CommandError::BadRequest(
            "table.advancedProperties requires at least one property".to_owned(),
        ));
    }
    let change = session.transact_story(story, ops, TransactionOptions::interactive())?;
    let changed = change.from_revision != change.to_revision || !change.touched_parts.is_empty();
    Ok((changed, json!({ "tableId": table_id.0 })))
}

pub(super) fn exec_table_row_properties(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(
        map,
        &[
            "rowId",
            "rowIds",
            "heightTwips",
            "heightPt",
            "rule",
            "cantSplit",
            "allowBreak",
            "isHeader",
            "rowAlignment",
            "hAlign",
            "vAlign",
        ],
    )?;
    ensure_selection_editable(session)?;
    let row_ids = resolve_target_row_ids(session, map)?;
    let story = session.selection().story().clone();
    for &rid in &row_ids {
        check_target_node_editable(session, &story, rid)?;
    }

    let height_twips = if map.contains_key("heightTwips") && map["heightTwips"].is_null() {
        Some(None)
    } else {
        parse_row_height_twips(map)?.map(Some)
    };
    let height_rule = parse_row_height_rule(map)?;
    let cant_split = match (opt_bool(map, "cantSplit")?, opt_bool(map, "allowBreak")?) {
        (Some(_), Some(_)) => {
            return Err(CommandError::BadRequest(
                "pass either `cantSplit` or `allowBreak`, not both".to_owned(),
            ));
        }
        (Some(c), None) => Some(c),
        (None, Some(a)) => Some(!a),
        (None, None) => None,
    };
    let is_header = opt_bool(map, "isHeader")?;
    let row_alignment = parse_table_align_double_opt(map, "rowAlignment")?;
    let cell_h_align = parse_h_align_opt(map, "hAlign")?;
    let cell_v_align = parse_v_align_double_opt(map, "vAlign")?;

    let change = session.transact_story(
        story,
        [TreeDocOp::SetTableRowProperties {
            row_ids: row_ids.clone(),
            height_twips,
            height_rule,
            cant_split,
            is_header,
            row_alignment,
            cell_h_align,
            cell_v_align,
        }],
        TransactionOptions::interactive(),
    )?;
    let changed = change.from_revision != change.to_revision || !change.touched_parts.is_empty();
    Ok((changed, json!({ "rowCount": row_ids.len() })))
}

pub(super) fn exec_table_column_properties(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(
        map,
        &[
            "tableId",
            "colIndex",
            "widthVal",
            "widthUnit",
            "hAlign",
            "vAlign",
        ],
    )?;
    ensure_selection_editable(session)?;
    let loc = resolve_table_location(session);
    let table_id = opt_node_id(map, "tableId")?
        .or_else(|| loc.as_ref().map(|l| l.table_id))
        .ok_or_else(|| CommandError::BadRequest("missing `tableId`".to_owned()))?;
    let col_index = opt_usize(map, "colIndex")?
        .or_else(|| loc.as_ref().map(|l| l.col_index))
        .ok_or_else(|| CommandError::BadRequest("missing `colIndex`".to_owned()))?;
    let story = session.selection().story().clone();
    check_target_node_editable(session, &story, table_id)?;

    let width = parse_table_width_pair(map, "widthVal", "widthUnit")?;
    let cell_h_align = parse_h_align_opt(map, "hAlign")?;
    let cell_v_align = parse_v_align_double_opt(map, "vAlign")?;

    let change = session.transact_story(
        story,
        [TreeDocOp::SetTableColumnProperties {
            table_id,
            col_index,
            width,
            cell_h_align,
            cell_v_align,
        }],
        TransactionOptions::interactive(),
    )?;
    let changed = change.from_revision != change.to_revision || !change.touched_parts.is_empty();
    Ok((
        changed,
        json!({ "tableId": table_id.0, "colIndex": col_index }),
    ))
}

pub(super) fn exec_table_cell_properties(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(
        map,
        &[
            "cellIds",
            "widthVal",
            "widthUnit",
            "margins",
            "wrapText",
            "vAlign",
            "hAlign",
        ],
    )?;
    ensure_selection_editable(session)?;
    let cell_ids = resolve_target_cell_ids(session, map)?;
    let story = session.selection().story().clone();
    for &cid in &cell_ids {
        check_target_node_editable(session, &story, cid)?;
    }

    let width = parse_table_width_pair(map, "widthVal", "widthUnit")?;
    let margins = parse_margins_double_opt(map, "margins")?;
    let wrap_text = opt_bool(map, "wrapText")?;
    let v_align = parse_v_align_double_opt(map, "vAlign")?;
    let h_align = parse_h_align_opt(map, "hAlign")?;

    let change = session.transact_story(
        story,
        [TreeDocOp::SetTableCellProperties {
            cell_ids: cell_ids.clone(),
            width,
            margins,
            wrap_text,
            v_align,
            h_align,
        }],
        TransactionOptions::interactive(),
    )?;
    let changed = change.from_revision != change.to_revision || !change.touched_parts.is_empty();
    Ok((changed, json!({ "cellCount": cell_ids.len() })))
}

pub(super) fn exec_table_distribute_columns(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(map, &["tableId"])?;
    ensure_selection_editable(session)?;
    let loc = resolve_table_location(session);
    let table_id = opt_node_id(map, "tableId")?
        .or_else(|| loc.map(|l| l.table_id))
        .ok_or_else(|| CommandError::BadRequest("missing `tableId`".to_owned()))?;
    let story = session.selection().story().clone();
    check_target_node_editable(session, &story, table_id)?;
    let part = story_part(session.package(), &story)
        .ok_or_else(|| CommandError::BadRequest("active story missing".to_owned()))?;
    let tbl = find_element_in_part(part, table_id).ok_or(StoreRejection::NodeNotFound)?;

    let existing_cols: Vec<i32> = tbl
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.kind == NodeKind::TableGrid)
        .map(|grid| {
            grid.children
                .iter()
                .filter_map(OoxmlNode::as_element)
                .filter(|c| c.is_wml("gridCol"))
                .filter_map(|c| c.wml_attr("w").and_then(|s| s.parse::<i32>().ok()))
                .collect()
        })
        .unwrap_or_default();
    let num_cols = if existing_cols.is_empty() {
        tbl.children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|e| e.kind == NodeKind::TableRow)
            .map_or(1, |r| {
                r.children
                    .iter()
                    .filter_map(OoxmlNode::as_element)
                    .filter(|c| c.kind == NodeKind::TableCell)
                    .count()
                    .max(1)
            })
    } else {
        existing_cols.len()
    };
    let total_w: i32 = if existing_cols.is_empty() {
        (num_cols as i32) * 2400
    } else {
        existing_cols
            .iter()
            .fold(0_i32, |acc, &w| acc.saturating_add(w.max(120)))
    };
    let base = (total_w / (num_cols as i32)).max(120);
    let rem = (total_w % (num_cols as i32)).max(0) as usize;
    let widths_twips: Vec<i32> = (0..num_cols)
        .map(|i| base + if i < rem { 1 } else { 0 })
        .collect();

    let change = session.transact_story(
        story,
        [TreeDocOp::SetTableColumnWidths {
            table_id,
            widths_twips: widths_twips.clone(),
        }],
        TransactionOptions::interactive(),
    )?;
    let changed = change.from_revision != change.to_revision || !change.touched_parts.is_empty();
    Ok((
        changed,
        json!({ "tableId": table_id.0, "widthsTwips": widths_twips }),
    ))
}

pub(super) fn exec_table_distribute_rows(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(map, &["tableId", "rowIds"])?;
    ensure_selection_editable(session)?;
    let loc = resolve_table_location(session);
    let table_id = opt_node_id(map, "tableId")?
        .or_else(|| loc.map(|l| l.table_id))
        .ok_or_else(|| CommandError::BadRequest("missing `tableId`".to_owned()))?;
    let story = session.selection().story().clone();
    check_target_node_editable(session, &story, table_id)?;
    let part = story_part(session.package(), &story)
        .ok_or_else(|| CommandError::BadRequest("active story missing".to_owned()))?;
    let tbl = find_element_in_part(part, table_id).ok_or(StoreRejection::NodeNotFound)?;

    let all_rows: Vec<_> = tbl
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .filter(|e| e.kind == NodeKind::TableRow)
        .collect();
    let target_ids = if let Some(ids) = opt_node_id_list(map, "rowIds")? {
        ids
    } else {
        all_rows.iter().map(|r| r.id).collect()
    };
    let target_set: BTreeSet<NodeId> = target_ids.iter().copied().collect();
    let max_h = all_rows
        .iter()
        .filter(|r| target_set.contains(&r.id))
        .filter_map(|r| {
            r.children
                .iter()
                .filter_map(OoxmlNode::as_element)
                .find(|e| e.is_wml("trPr"))
                .and_then(|pr| {
                    pr.children
                        .iter()
                        .filter_map(OoxmlNode::as_element)
                        .find(|e| e.is_wml("trHeight"))
                })
                .and_then(|h| h.wml_attr("val").and_then(|s| s.parse::<i32>().ok()))
        })
        .max()
        .unwrap_or(400)
        .max(240);

    let change = session.transact_story(
        story,
        [TreeDocOp::SetTableRowProperties {
            row_ids: target_ids.clone(),
            height_twips: Some(Some(max_h)),
            height_rule: Some(TableRowHeightRule::AtLeast),
            cant_split: None,
            is_header: None,
            row_alignment: None,
            cell_h_align: None,
            cell_v_align: None,
        }],
        TransactionOptions::interactive(),
    )?;
    let changed = change.from_revision != change.to_revision || !change.touched_parts.is_empty();
    Ok((
        changed,
        json!({ "rowCount": target_ids.len(), "heightTwips": max_h }),
    ))
}

pub(super) fn check_target_node_editable(
    session: &EditorSession,
    story: &StoryScope,
    target_id: NodeId,
) -> Result<(), CommandError> {
    let (part_id, part) = story_part_and_id(session.package(), story)
        .ok_or_else(|| CommandError::BadRequest("active story missing".to_owned()))?;
    let elem = find_element_in_part(part, target_id).ok_or(StoreRejection::NodeNotFound)?;
    if is_node_content_locked(&part.root, target_id, false) {
        return Err(CommandError::Rejected(StoreRejection::ContentControlLocked));
    }
    let mut paras = Vec::new();
    collect_story_paragraphs_into(elem, &mut paras);
    if paras.is_empty() {
        paras.push(target_id);
    }
    check_paragraphs_unprotected(session, story, &part_id, &part.root, &paras)
}

pub(super) fn exec_table_formula(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(map, &["cellId", "formula", "numberFormat"])?;
    ensure_selection_editable(session)?;
    let formula = req_str(map, "formula")?.to_owned();
    let number_format = opt_str(map, "numberFormat")?.map(ToOwned::to_owned);
    let loc = resolve_table_location(session);
    let cell_id = opt_node_id(map, "cellId")?
        .or_else(|| session.selection().table_cells().first().copied())
        .or_else(|| loc.map(|l| l.cell_id))
        .ok_or_else(|| CommandError::BadRequest("missing `cellId`".to_owned()))?;

    let story = session.selection().story().clone();
    check_target_node_editable(session, &story, cell_id)?;

    let change = session.transact_story(
        story.clone(),
        [TreeDocOp::SetTableCellFormula {
            cell_id,
            formula,
            number_format,
        }],
        TransactionOptions::interactive(),
    )?;
    let changed = change.from_revision != change.to_revision || !change.touched_parts.is_empty();
    let result_text = story_part(session.package(), &story)
        .and_then(|part| find_element_in_part(part, cell_id))
        .and_then(first_paragraph_inside)
        .and_then(|pid| {
            story_part(session.package(), &story)
                .and_then(|part| find_element_in_part(part, pid))
                .map(rocx_store::project_final_paragraph_text)
        })
        .unwrap_or_default();

    Ok((
        changed,
        json!({
            "cellId": cell_id.0,
            "result": result_text,
        }),
    ))
}

pub(super) fn exec_table_refresh_formulas(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(map, &["tableId"])?;
    ensure_selection_editable(session)?;
    let loc = resolve_table_location(session);
    let table_id = opt_node_id(map, "tableId")?
        .or_else(|| loc.map(|l| l.table_id))
        .ok_or_else(|| CommandError::BadRequest("missing `tableId`".to_owned()))?;

    let story = session.selection().story().clone();
    check_target_node_editable(session, &story, table_id)?;

    let change = session.transact_story(
        story,
        [TreeDocOp::RefreshTableFormulas { table_id }],
        TransactionOptions::interactive(),
    )?;
    let changed = change.from_revision != change.to_revision || !change.touched_parts.is_empty();
    Ok((
        changed,
        json!({
            "tableId": table_id.0,
            "updatedCount": change.dirty_nodes.len(),
        }),
    ))
}

pub(super) fn parse_sort_key(item: &Value) -> Result<TableSortKey, CommandError> {
    let map = item
        .as_object()
        .ok_or_else(|| CommandError::BadRequest("each sort key must be an object".to_owned()))?;
    reject_unknown_keys(map, &["columnIndex", "sortType", "direction"])?;
    let column_index = req_usize(map, "columnIndex")?;
    let sort_type = match opt_str(map, "sortType")? {
        None | Some("text" | "Text") => TableSortType::Text,
        Some("number" | "Number") => TableSortType::Number,
        Some("date" | "Date") => TableSortType::Date,
        Some(other) => {
            return Err(CommandError::BadRequest(format!(
                "unsupported sortType `{other}`"
            )));
        }
    };
    let direction = match opt_str(map, "direction")? {
        None | Some("asc" | "ascending" | "Ascending") => TableSortDirection::Ascending,
        Some("desc" | "descending" | "Descending") => TableSortDirection::Descending,
        Some(other) => {
            return Err(CommandError::BadRequest(format!(
                "unsupported sort direction `{other}`"
            )));
        }
    };
    Ok(TableSortKey {
        column_index,
        sort_type,
        direction,
    })
}

pub(super) fn exec_table_sort(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(map, &["tableId", "keys", "hasHeaderRow", "caseSensitive"])?;
    ensure_selection_editable(session)?;
    let loc = resolve_table_location(session);
    let table_id = opt_node_id(map, "tableId")?
        .or_else(|| loc.map(|l| l.table_id))
        .ok_or_else(|| CommandError::BadRequest("missing `tableId`".to_owned()))?;
    let raw_keys = map
        .get("keys")
        .and_then(Value::as_array)
        .ok_or_else(|| CommandError::BadRequest("missing `keys` array".to_owned()))?;
    let mut keys = Vec::with_capacity(raw_keys.len());
    for item in raw_keys {
        keys.push(parse_sort_key(item)?);
    }
    let spec = TableSortSpec {
        keys,
        has_header_row: opt_bool(map, "hasHeaderRow")?.unwrap_or(false),
        case_sensitive: opt_bool(map, "caseSensitive")?.unwrap_or(false),
    };
    spec.validate()?;

    let story = session.selection().story().clone();
    check_target_node_editable(session, &story, table_id)?;

    let change = session.transact_story(
        story,
        [TreeDocOp::SortTableRows { table_id, spec }],
        TransactionOptions::interactive(),
    )?;
    let changed = change.from_revision != change.to_revision || !change.touched_parts.is_empty();
    Ok((changed, json!({ "tableId": table_id.0 })))
}

pub(super) fn parse_text_table_separator(
    map: &serde_json::Map<String, Value>,
) -> Result<TextTableSeparator, CommandError> {
    match opt_str(map, "separator")? {
        None | Some("tab" | "Tab") => Ok(TextTableSeparator::Tab),
        Some("comma" | "Comma") => Ok(TextTableSeparator::Comma),
        Some("paragraph" | "Paragraph") => Ok(TextTableSeparator::Paragraph),
        Some("other" | "Other" | "custom") => {
            let raw = req_str(map, "customChar")?;
            let mut chars = raw.chars();
            let ch = chars.next().ok_or_else(|| {
                CommandError::BadRequest("`customChar` must be a single character".to_owned())
            })?;
            if chars.next().is_some() {
                return Err(CommandError::BadRequest(
                    "`customChar` must be a single character".to_owned(),
                ));
            }
            let sep = TextTableSeparator::Other(ch);
            sep.validate()
                .map_err(|e| CommandError::BadRequest(e.to_string()))?;
            Ok(sep)
        }
        Some(other) => Err(CommandError::BadRequest(format!(
            "unsupported separator `{other}`"
        ))),
    }
}
