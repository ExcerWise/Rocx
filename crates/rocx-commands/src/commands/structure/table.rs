use super::{
    CaretPosition, CommandError, DocumentProtectionEdit, DocumentSelection, EditorSession,
    NodeKind, OoxmlElement, OoxmlNode, OoxmlPackage, StoreRejection, StoryScope, TableAlignment,
    TableCellHorizontalAlignment, TableCellMarginsSpec, TableCellVerticalAlignment,
    TableFloatingPositionSpec, TableLookSpec, TableWidthUnit, TransactionOptions, TreeDocOp, Value,
    ancestor_sdt_id, check_selection_editable, collect_table_cell_ids, enabled_state,
    find_element_in_part, first_paragraph_inside, is_node_content_locked, json, localized_disabled,
    localized_reason, obj_or_empty, opt_bool, opt_i32, opt_node_id, opt_node_id_list, opt_str,
    opt_u32, opt_usize, parse_double_opt_str, parse_opt_i32_list, parse_table_borders,
    read_document_protection, read_tracking_settings, reject_unknown_keys, resolve_table_location,
    resolve_target_cell_ids, story_part, validate_hex_or_auto,
};

pub(super) fn can_edit_sel(session: &EditorSession) -> super::super::CanExecuteState {
    if let Some(key) = check_selection_editable(session) {
        return localized_disabled(session, key);
    }
    enabled_state(false)
}

pub(super) fn can_in_table(session: &EditorSession) -> super::super::CanExecuteState {
    if let Some(key) = check_selection_editable(session) {
        return localized_disabled(session, key);
    }
    if resolve_table_location(session).is_some() || !session.selection().table_cells().is_empty() {
        enabled_state(false)
    } else {
        localized_disabled(session, "disabledReason.unavailable")
    }
}

pub(super) fn can_merge_cells(session: &EditorSession) -> super::super::CanExecuteState {
    if let Some(key) = check_selection_editable(session) {
        return localized_disabled(session, key);
    }
    if session.selection().table_cells().len() >= 2 {
        enabled_state(false)
    } else {
        localized_disabled(session, "disabledReason.mergeNeedsSelection")
    }
}

pub(super) fn can_body_only_toc(session: &EditorSession) -> super::super::CanExecuteState {
    if !matches!(session.selection().story(), StoryScope::Body) {
        return localized_disabled(session, "disabledReason.bodyOnlyToc");
    }
    can_edit_sel(session)
}

pub(super) fn can_always_hf_state(_session: &EditorSession) -> super::super::CanExecuteState {
    enabled_state(false)
}

pub(super) fn can_form_design_mode(session: &EditorSession) -> super::super::CanExecuteState {
    enabled_state(session.form_design_mode())
}

pub(super) fn can_toggle_form_control(session: &EditorSession) -> super::super::CanExecuteState {
    let pkg = session.package();
    if read_tracking_settings(pkg).track_revisions {
        return localized_disabled(session, "disabledReason.trackedOnly");
    }
    let prot = read_document_protection(pkg);
    if prot.enforced
        && !matches!(
            prot.edit,
            DocumentProtectionEdit::None | DocumentProtectionEdit::Forms
        )
    {
        return localized_disabled(session, "disabledReason.viewing");
    }
    enabled_state(false)
}

pub(super) fn can_edit_bib_lifecycle(session: &EditorSession) -> super::super::CanExecuteState {
    let pkg = session.package();
    if read_tracking_settings(pkg).track_revisions {
        return localized_disabled(session, "disabledReason.trackedOnly");
    }
    let prot = read_document_protection(pkg);
    if prot.enforced {
        match prot.edit {
            DocumentProtectionEdit::None => {}
            DocumentProtectionEdit::TrackedChanges => {
                return localized_disabled(session, "disabledReason.trackedOnly");
            }
            DocumentProtectionEdit::ReadOnly
            | DocumentProtectionEdit::Comments
            | DocumentProtectionEdit::Forms => {
                return localized_disabled(session, "disabledReason.viewing");
            }
        }
    }
    enabled_state(false)
}

pub(super) fn can_body_only_note(session: &EditorSession) -> super::super::CanExecuteState {
    if !matches!(session.selection().story(), StoryScope::Body) {
        return localized_disabled(session, "disabledReason.bodyOnlyNote");
    }
    can_edit_sel(session)
}

pub(super) fn can_edit_sdt(session: &EditorSession) -> super::super::CanExecuteState {
    if super::super::is_read_only_protected(session.package()) {
        return localized_disabled(session, "disabledReason.viewing");
    }
    let Some(sdt_id) = session
        .selection()
        .selected_sdt()
        .or_else(|| ancestor_sdt_id(session))
    else {
        return localized_disabled(session, "disabledReason.noContentControl");
    };
    if let Some(part) = story_part(session.package(), session.selection().story())
        && is_node_content_locked(&part.root, sdt_id, false)
    {
        return localized_disabled(session, "disabledReason.contentLocked");
    }
    enabled_state(false)
}

pub(super) fn can_drawing(session: &EditorSession) -> super::super::CanExecuteState {
    if let Some(key) = check_selection_editable(session) {
        return localized_disabled(session, key);
    }
    if session.selection().selected_drawing().is_some()
        && !crate::slots::selected_drawing_is_embedded_object(session)
    {
        enabled_state(false)
    } else {
        localized_disabled(session, "disabledReason.noDrawing")
    }
}

pub(super) fn can_picture_drawing(session: &EditorSession) -> super::super::CanExecuteState {
    if let Some(key) = check_selection_editable(session) {
        return localized_disabled(session, key);
    }
    if session.selection().selected_drawing().is_some()
        && !crate::slots::selected_drawing_is_media_or_ole(session)
    {
        enabled_state(false)
    } else {
        localized_disabled(session, "disabledReason.noDrawing")
    }
}

pub(crate) fn package_has_any_picture_drawing(pkg: &OoxmlPackage) -> bool {
    fn has_blip(elem: &OoxmlElement) -> bool {
        if elem.kind == NodeKind::PictureBlip {
            return true;
        }
        elem.children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .any(|ce| has_blip(ce))
    }
    pkg.parts()
        .values()
        .any(|p| !p.part_id.as_str().ends_with(".rels") && has_blip(&p.root))
}

pub(super) fn can_compress_images(session: &EditorSession) -> super::super::CanExecuteState {
    if let Some(key) = check_selection_editable(session) {
        return localized_disabled(session, key);
    }
    if crate::slots::selected_drawing_is_media_or_ole(session) {
        return localized_disabled(session, "disabledReason.noDrawing");
    }
    if session.selection().selected_drawing().is_some() || session.cached_has_any_picture_drawing()
    {
        enabled_state(false)
    } else {
        localized_disabled(session, "disabledReason.noDrawing")
    }
}

pub(super) fn exec_table_insert(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    let rows = opt_usize(map, "rows")?.unwrap_or(2);
    let cols = opt_usize(map, "cols")?.unwrap_or(2);
    let insert_after = opt_bool(map, "insertAfter")?.unwrap_or(true);
    let anchor_block_id = opt_node_id(map, "anchorBlockId")?
        .unwrap_or(session.ordered_selection().start.paragraph_id);
    let style_id = opt_str(map, "styleId")?.map(ToOwned::to_owned);
    let column_widths_twips = parse_opt_i32_list(map, "columnWidthsTwips")?;
    let story = session.selection().story().clone();

    let change = session.transact_story(
        story.clone(),
        [TreeDocOp::InsertTable {
            anchor_block_id,
            insert_after,
            rows,
            cols,
            column_widths_twips,
            style_id,
        }],
        TransactionOptions::interactive(),
    )?;

    let (table_id, cell_ids, first_para) = {
        let part = story_part(session.package(), &story)
            .ok_or_else(|| CommandError::BadRequest("active story missing".to_owned()))?;
        let table_id = change
            .created_nodes
            .iter()
            .copied()
            .find(|&id| find_element_in_part(part, id).is_some_and(|e| e.is_wml("tbl")))
            .ok_or_else(|| CommandError::BadRequest("inserted table missing".to_owned()))?;
        let tbl_elem = find_element_in_part(part, table_id)
            .ok_or_else(|| CommandError::BadRequest("inserted table missing".to_owned()))?;
        let mut cells = Vec::new();
        collect_table_cell_ids(tbl_elem, &mut cells);
        let first_p = cells
            .first()
            .and_then(|&cid| find_element_in_part(part, cid).and_then(first_paragraph_inside));
        (table_id, cells, first_p)
    };

    if let Some(pid) = first_para {
        let part_id = session.selection().part_id().clone();
        session.set_selection(DocumentSelection::collapsed(
            story,
            CaretPosition {
                part_id,
                paragraph_id: pid,
                utf16_offset: 0,
            },
        ))?;
    }
    let cell_u64s: Vec<u64> = cell_ids.iter().map(|c| c.0).collect();
    Ok((true, json!({ "tableId": table_id.0, "cellIds": cell_u64s })))
}

pub(super) fn exec_table_insert_row(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    let loc = resolve_table_location(session);
    let table_id = opt_node_id(map, "tableId")?
        .or_else(|| loc.as_ref().map(|l| l.table_id))
        .ok_or_else(|| CommandError::BadRequest("missing `tableId`".to_owned()))?;
    let after = opt_bool(map, "after")?.unwrap_or(true);
    let row_index = opt_usize(map, "rowIndex")?
        .or_else(|| loc.as_ref().map(|l| l.row_index + usize::from(after)))
        .ok_or_else(|| CommandError::BadRequest("missing `rowIndex`".to_owned()))?;
    let story = session.selection().story().clone();
    session.transact_story(
        story,
        [TreeDocOp::InsertTableRow {
            table_id,
            row_index,
        }],
        TransactionOptions::interactive(),
    )?;
    Ok((true, json!({})))
}

pub(super) fn exec_table_delete_row(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    let loc = resolve_table_location(session);
    let row_id = opt_node_id(map, "rowId")?
        .or_else(|| loc.map(|l| l.row_id))
        .ok_or_else(|| CommandError::BadRequest("missing `rowId`".to_owned()))?;
    let story = session.selection().story().clone();
    session.transact_story(
        story,
        [TreeDocOp::DeleteTableRow { row_id }],
        TransactionOptions::interactive(),
    )?;
    Ok((true, json!({})))
}

pub(super) fn exec_table_insert_col(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    let loc = resolve_table_location(session);
    let table_id = opt_node_id(map, "tableId")?
        .or_else(|| loc.as_ref().map(|l| l.table_id))
        .ok_or_else(|| CommandError::BadRequest("missing `tableId`".to_owned()))?;
    let after = opt_bool(map, "after")?.unwrap_or(true);
    let col_index = opt_usize(map, "colIndex")?
        .or_else(|| loc.as_ref().map(|l| l.col_index + usize::from(after)))
        .ok_or_else(|| CommandError::BadRequest("missing `colIndex`".to_owned()))?;
    let width_twips = opt_i32(map, "widthTwips")?;
    let story = session.selection().story().clone();
    session.transact_story(
        story,
        [TreeDocOp::InsertTableColumn {
            table_id,
            col_index,
            width_twips,
        }],
        TransactionOptions::interactive(),
    )?;
    Ok((true, json!({})))
}

pub(super) fn exec_table_delete_col(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    let loc = resolve_table_location(session);
    let table_id = opt_node_id(map, "tableId")?
        .or_else(|| loc.as_ref().map(|l| l.table_id))
        .ok_or_else(|| CommandError::BadRequest("missing `tableId`".to_owned()))?;
    let col_index = opt_usize(map, "colIndex")?
        .or_else(|| loc.map(|l| l.col_index))
        .ok_or_else(|| CommandError::BadRequest("missing `colIndex`".to_owned()))?;
    let story = session.selection().story().clone();
    session.transact_story(
        story,
        [TreeDocOp::DeleteTableColumn {
            table_id,
            col_index,
        }],
        TransactionOptions::interactive(),
    )?;
    Ok((true, json!({})))
}

pub(super) fn exec_table_merge_cells(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    let loc = resolve_table_location(session);
    let table_id = opt_node_id(map, "tableId")?
        .or_else(|| loc.map(|l| l.table_id))
        .ok_or_else(|| CommandError::BadRequest("missing `tableId`".to_owned()))?;
    let cell_ids = opt_node_id_list(map, "cellIds")?
        .unwrap_or_else(|| session.selection().table_cells().to_vec());
    if cell_ids.len() < 2 {
        return Err(CommandError::Rejected(StoreRejection::InvalidOperation(
            localized_reason(session, "disabledReason.mergeNeedsSelection"),
        )));
    }
    let story = session.selection().story().clone();
    session.transact_story(
        story,
        [TreeDocOp::MergeTableCells { table_id, cell_ids }],
        TransactionOptions::interactive(),
    )?;
    Ok((true, json!({})))
}

pub(super) fn exec_table_split_cell(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    let loc = resolve_table_location(session);
    let cell_id = opt_node_id(map, "cellId")?
        .or_else(|| session.selection().table_cells().first().copied())
        .or_else(|| loc.map(|l| l.cell_id))
        .ok_or_else(|| CommandError::BadRequest("missing `cellId`".to_owned()))?;
    let rows = opt_usize(map, "rows")?.unwrap_or(1);
    let cols = opt_usize(map, "cols")?.unwrap_or(2);
    let story = session.selection().story().clone();
    session.transact_story(
        story,
        [TreeDocOp::SplitTableCell {
            cell_id,
            rows,
            cols,
        }],
        TransactionOptions::interactive(),
    )?;
    Ok((true, json!({})))
}

pub(super) fn exec_table_col_widths(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    let loc = resolve_table_location(session);
    let table_id = opt_node_id(map, "tableId")?
        .or_else(|| loc.map(|l| l.table_id))
        .ok_or_else(|| CommandError::BadRequest("missing `tableId`".to_owned()))?;
    let widths_twips = parse_opt_i32_list(map, "widthsTwips")?
        .ok_or_else(|| CommandError::BadRequest("missing `widthsTwips`".to_owned()))?;
    let story = session.selection().story().clone();
    session.transact_story(
        story,
        [TreeDocOp::SetTableColumnWidths {
            table_id,
            widths_twips,
        }],
        TransactionOptions::interactive(),
    )?;
    Ok((true, json!({})))
}

pub(super) fn exec_table_cell_borders(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    let cell_ids = resolve_target_cell_ids(session, map)?;
    let borders = parse_table_borders(map.get("borders"))?;
    let story = session.selection().story().clone();
    session.transact_story(
        story,
        [TreeDocOp::SetTableCellBorders { cell_ids, borders }],
        TransactionOptions::interactive(),
    )?;
    Ok((true, json!({})))
}

pub(super) fn exec_table_cell_fill(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    let cell_ids = resolve_target_cell_ids(session, map)?;
    let fill_hex = match opt_str(map, "fillHex")?.or(opt_str(map, "fill")?) {
        None | Some("clear") | Some("auto") => None,
        Some(raw) => Some(validate_hex_or_auto(raw)?),
    };
    let story = session.selection().story().clone();
    session.transact_story(
        story,
        [TreeDocOp::SetTableCellFill { cell_ids, fill_hex }],
        TransactionOptions::interactive(),
    )?;
    Ok((true, json!({})))
}

pub(super) fn parse_v_align_str(s: &str) -> Result<TableCellVerticalAlignment, CommandError> {
    match s {
        "top" => Ok(TableCellVerticalAlignment::Top),
        "center" => Ok(TableCellVerticalAlignment::Center),
        "bottom" => Ok(TableCellVerticalAlignment::Bottom),
        other => Err(CommandError::BadRequest(format!(
            "unsupported cell alignment `{other}`"
        ))),
    }
}

pub(super) fn parse_h_align_str(s: &str) -> Result<TableCellHorizontalAlignment, CommandError> {
    match s {
        "left" => Ok(TableCellHorizontalAlignment::Left),
        "center" => Ok(TableCellHorizontalAlignment::Center),
        "right" => Ok(TableCellHorizontalAlignment::Right),
        "both" | "justify" => Ok(TableCellHorizontalAlignment::Both),
        other => Err(CommandError::BadRequest(format!(
            "unsupported cell horizontal alignment `{other}`"
        ))),
    }
}

pub(super) fn parse_v_align_double_opt(
    map: &serde_json::Map<String, Value>,
    key: &str,
) -> Result<Option<Option<TableCellVerticalAlignment>>, CommandError> {
    match map.get(key) {
        None => Ok(None),
        Some(Value::Null) => Ok(Some(None)),
        Some(Value::String(s)) => Ok(Some(Some(parse_v_align_str(s)?))),
        Some(_) => Err(CommandError::BadRequest(format!(
            "`{key}` must be string or null"
        ))),
    }
}

pub(super) fn parse_h_align_opt(
    map: &serde_json::Map<String, Value>,
    key: &str,
) -> Result<Option<TableCellHorizontalAlignment>, CommandError> {
    opt_str(map, key)?.map(parse_h_align_str).transpose()
}

pub(super) fn parse_width_unit_str(s: &str) -> Result<TableWidthUnit, CommandError> {
    match s {
        "auto" => Ok(TableWidthUnit::Auto),
        "dxa" => Ok(TableWidthUnit::Dxa),
        "pct" => Ok(TableWidthUnit::Pct),
        other => Err(CommandError::BadRequest(format!(
            "unsupported width unit `{other}`"
        ))),
    }
}

pub(super) fn parse_table_width_pair(
    map: &serde_json::Map<String, Value>,
    val_key: &str,
    unit_key: &str,
) -> Result<Option<(i32, TableWidthUnit)>, CommandError> {
    let val = opt_i32(map, val_key)?;
    let unit = opt_str(map, unit_key)?
        .map(parse_width_unit_str)
        .transpose()?;
    match (val, unit) {
        (None, None) => Ok(None),
        (Some(v), Some(u)) => Ok(Some((v, u))),
        (Some(v), None) => Ok(Some((v, TableWidthUnit::Dxa))),
        (None, Some(TableWidthUnit::Auto)) => Ok(Some((0, TableWidthUnit::Auto))),
        (None, Some(_)) => Err(CommandError::BadRequest(format!(
            "`{val_key}` is required when `{unit_key}` is dxa or pct"
        ))),
    }
}

pub(super) fn parse_table_align_double_opt(
    map: &serde_json::Map<String, Value>,
    key: &str,
) -> Result<Option<Option<TableAlignment>>, CommandError> {
    match map.get(key) {
        None => Ok(None),
        Some(Value::Null) => Ok(Some(None)),
        Some(Value::String(s)) => match s.as_str() {
            "left" => Ok(Some(Some(TableAlignment::Left))),
            "center" => Ok(Some(Some(TableAlignment::Center))),
            "right" => Ok(Some(Some(TableAlignment::Right))),
            other => Err(CommandError::BadRequest(format!(
                "unsupported table alignment `{other}`"
            ))),
        },
        Some(_) => Err(CommandError::BadRequest(format!(
            "`{key}` must be string or null"
        ))),
    }
}

pub(super) fn parse_margins_obj(val: &Value) -> Result<TableCellMarginsSpec, CommandError> {
    let obj = val
        .as_object()
        .ok_or_else(|| CommandError::BadRequest("margins must be object".to_owned()))?;
    reject_unknown_keys(obj, &["top", "bottom", "left", "right"])?;
    Ok(TableCellMarginsSpec {
        top: opt_u32(obj, "top")?,
        bottom: opt_u32(obj, "bottom")?,
        left: opt_u32(obj, "left")?,
        right: opt_u32(obj, "right")?,
    })
}

pub(super) fn parse_margins_double_opt(
    map: &serde_json::Map<String, Value>,
    key: &str,
) -> Result<Option<Option<TableCellMarginsSpec>>, CommandError> {
    match map.get(key) {
        None => Ok(None),
        Some(Value::Null) => Ok(Some(None)),
        Some(v) => Ok(Some(Some(parse_margins_obj(v)?))),
    }
}

pub(super) fn parse_look_obj(val: &Value) -> Result<TableLookSpec, CommandError> {
    let obj = val
        .as_object()
        .ok_or_else(|| CommandError::BadRequest("`look` must be object".to_owned()))?;
    reject_unknown_keys(
        obj,
        &[
            "firstRow",
            "lastRow",
            "firstColumn",
            "lastColumn",
            "noHBand",
            "noVBand",
        ],
    )?;
    Ok(TableLookSpec {
        first_row: opt_bool(obj, "firstRow")?.unwrap_or(false),
        last_row: opt_bool(obj, "lastRow")?.unwrap_or(false),
        first_column: opt_bool(obj, "firstColumn")?.unwrap_or(false),
        last_column: opt_bool(obj, "lastColumn")?.unwrap_or(false),
        no_h_band: opt_bool(obj, "noHBand")?.unwrap_or(false),
        no_v_band: opt_bool(obj, "noVBand")?.unwrap_or(false),
    })
}

pub(super) fn parse_floating_pos_double_opt(
    map: &serde_json::Map<String, Value>,
    key: &str,
) -> Result<Option<Option<TableFloatingPositionSpec>>, CommandError> {
    match map.get(key) {
        None => Ok(None),
        Some(Value::Null) => Ok(Some(None)),
        Some(v) => {
            let obj = v.as_object().ok_or_else(|| {
                CommandError::BadRequest("`floatingPosition` must be object or null".to_owned())
            })?;
            reject_unknown_keys(
                obj,
                &[
                    "horzAnchor",
                    "vertAnchor",
                    "tblpX",
                    "tblpY",
                    "tblpXSpec",
                    "tblpYSpec",
                    "leftFromText",
                    "rightFromText",
                    "topFromText",
                    "bottomFromText",
                    "overlap",
                ],
            )?;
            Ok(Some(Some(TableFloatingPositionSpec {
                horz_anchor: opt_str(obj, "horzAnchor")?.map(str::to_owned),
                vert_anchor: opt_str(obj, "vertAnchor")?.map(str::to_owned),
                tblp_x: opt_i32(obj, "tblpX")?,
                tblp_y: opt_i32(obj, "tblpY")?,
                tblp_x_spec: opt_str(obj, "tblpXSpec")?.map(str::to_owned),
                tblp_y_spec: opt_str(obj, "tblpYSpec")?.map(str::to_owned),
                left_from_text: opt_u32(obj, "leftFromText")?,
                right_from_text: opt_u32(obj, "rightFromText")?,
                top_from_text: opt_u32(obj, "topFromText")?,
                bottom_from_text: opt_u32(obj, "bottomFromText")?,
                overlap: opt_str(obj, "overlap")?.map(str::to_owned),
            })))
        }
    }
}

pub(super) fn exec_table_cell_align(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    let cell_ids = resolve_target_cell_ids(session, map)?;
    let has_v = map.contains_key("align");
    let alignment = match opt_str(map, "align")? {
        None => None,
        Some(s) => Some(parse_v_align_str(s)?),
    };
    let h_align = parse_h_align_opt(map, "hAlign")?;
    let story = session.selection().story().clone();
    let op = if let Some(h) = h_align {
        TreeDocOp::SetTableCellProperties {
            cell_ids,
            width: None,
            margins: None,
            wrap_text: None,
            v_align: has_v.then_some(alignment),
            h_align: Some(h),
        }
    } else {
        TreeDocOp::SetTableCellVerticalAlignment {
            cell_ids,
            alignment,
        }
    };
    session.transact_story(story, [op], TransactionOptions::interactive())?;
    Ok((true, json!({})))
}

pub(super) fn exec_table_properties(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    let loc = resolve_table_location(session);
    let table_id = opt_node_id(map, "tableId")?
        .or_else(|| loc.map(|l| l.table_id))
        .ok_or_else(|| CommandError::BadRequest("missing `tableId`".to_owned()))?;
    let style_id = parse_double_opt_str(map, "styleId")?;
    let alignment = match map.get("alignment") {
        None => None,
        Some(Value::Null) => Some(None),
        Some(Value::String(s)) => Some(Some(match s.as_str() {
            "left" => TableAlignment::Left,
            "center" => TableAlignment::Center,
            "right" => TableAlignment::Right,
            other => {
                return Err(CommandError::BadRequest(format!(
                    "unsupported table alignment `{other}`"
                )));
            }
        })),
        Some(_) => {
            return Err(CommandError::BadRequest(
                "`alignment` must be string or null".to_owned(),
            ));
        }
    };
    let width_twips = match map.get("widthTwips") {
        None => None,
        Some(Value::Null) => Some(None),
        Some(v) => Some(Some(
            i32::try_from(v.as_i64().ok_or_else(|| {
                CommandError::BadRequest("`widthTwips` must be integer or null".to_owned())
            })?)
            .map_err(|_| CommandError::BadRequest("`widthTwips` out of i32 range".to_owned()))?,
        )),
    };
    let borders = if map.contains_key("borders") {
        Some(parse_table_borders(map.get("borders"))?)
    } else {
        None
    };
    let header_row_count = opt_usize(map, "headerRowCount")?;
    let story = session.selection().story().clone();
    session.transact_story(
        story,
        [TreeDocOp::SetTableProperties {
            table_id,
            style_id,
            alignment,
            width_twips,
            borders,
            header_row_count,
        }],
        TransactionOptions::interactive(),
    )?;
    Ok((true, json!({})))
}
