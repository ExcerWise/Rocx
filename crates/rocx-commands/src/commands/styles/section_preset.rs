use super::{
    ApplyPresetPlan, BTreeSet, CaretPosition, CommandError, DocumentSelection, EditorSession,
    LifecycleOp, MAX_STYLE_ID_LEN, NodeId, NodeKind, OoxmlElement, OoxmlNode, OoxmlPart,
    OoxmlProperty, SECTION_PAGE_PRESETS, SectionBreakType, SelectionMark, StoreRejection,
    StoryScope, StyleDefinition, StyleKind, StyleOp, StylePatch, THEME_PRESETS,
    TableStyleConditional, TableStylePatch, ThemeColorSchemeSpec, ThemeFontSchemeSpec,
    ThemePresetInfo, TransactionOptions, TreeDocOp, TreePackageStore, Value, body_anchor_paragraph,
    collect_story_paragraphs, ensure_selection_editable, extract_paragraph_d8,
    extract_run_d8_props_at_offset, extract_run_elem_d8_props, find_child_wml,
    find_element_in_part, find_new_tail_paragraph_in_part, find_section_page_preset,
    find_theme_preset, get_style, is_xml_safe, json, list_styles, localized_reason, obj_or_empty,
    opt_bool, opt_str, opt_u32, overlapping_run_elements, paragraph_has_sect_pr,
    parse_double_opt_str, parse_opt_border_writes, parse_opt_cell_vertical_align,
    parse_table_style_region, remove_props, req_str, selected_run_ranges, settings_part_id,
    story_part, u32_to_usize, usize_to_u32, validate_hex_rgb,
};

pub(super) fn exec_style_modify_table_style(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    let style_id = req_str(map, "styleId")?.to_owned();
    let patch_obj = map.get("patch").and_then(|v| v.as_object()).unwrap_or(map);
    let mut patch = TableStylePatch::default();
    if let Some(region_str) = opt_str(patch_obj, "region")? {
        patch.region = Some(parse_table_style_region(region_str)?);
    }
    if let Some(rm) = opt_bool(patch_obj, "removeRegion")? {
        patch.remove_region = rm;
    }
    if patch_obj.contains_key("rowBandSize") {
        patch.row_band_size = Some(opt_u32(patch_obj, "rowBandSize")?);
    }
    if patch_obj.contains_key("colBandSize") {
        patch.col_band_size = Some(opt_u32(patch_obj, "colBandSize")?);
    }
    patch.tbl_borders = parse_opt_border_writes(patch_obj, "tblBorders")?;
    patch.tc_borders = parse_opt_border_writes(patch_obj, "tcBorders")?;
    patch.cell_fill_hex = parse_double_opt_str(patch_obj, "cellFillHex")?;
    patch.tbl_fill_hex = parse_double_opt_str(patch_obj, "tblFillHex")?;
    patch.cell_vertical_align = parse_opt_cell_vertical_align(patch_obj)?;
    patch.p_pr = parse_opt_prop_list(patch_obj, "pPr", "p_pr")?;
    patch.r_pr = parse_opt_prop_list(patch_obj, "rPr", "r_pr")?;
    patch.tbl_pr = parse_opt_prop_list(patch_obj, "tblPr", "tbl_pr")?;
    patch.tr_pr = parse_opt_prop_list(patch_obj, "trPr", "tr_pr")?;
    patch.tc_pr = parse_opt_prop_list(patch_obj, "tcPr", "tc_pr")?;

    session.apply_style_op(
        StyleOp::ModifyTableStyle { style_id, patch },
        TransactionOptions::interactive(),
    )?;
    Ok((true, json!({})))
}

pub(super) fn validate_table_style_id_param(
    raw: &str,
    field: &str,
) -> Result<String, CommandError> {
    if raw.is_empty() || raw.len() > MAX_STYLE_ID_LEN || !is_xml_safe(raw) {
        return Err(CommandError::BadRequest(format!(
            "invalid `{field}` parameter"
        )));
    }
    Ok(raw.to_owned())
}

pub(super) fn normalize_optional_fill_hex(
    raw: Option<&str>,
) -> Result<Option<String>, CommandError> {
    let Some(val) = raw else {
        return Ok(None);
    };
    let trimmed = val.trim();
    if trimmed.is_empty()
        || trimmed.eq_ignore_ascii_case("clear")
        || trimmed.eq_ignore_ascii_case("auto")
    {
        return Ok(None);
    }
    Ok(Some(validate_hex_rgb(trimmed)?))
}

pub(super) fn upsert_shd_in_props(props: &mut Vec<OoxmlProperty>, fill_hex: Option<String>) {
    if let Some(hex) = fill_hex {
        remove_props(props, &["shd"]);
        props.push(OoxmlProperty::with_attrs(
            "shd",
            [("val", "clear"), ("color", "auto"), ("fill", hex.as_str())],
        ));
    }
}

pub(super) fn upsert_band_size_in_props(
    props: &mut Vec<OoxmlProperty>,
    local_name: &str,
    size: Option<u32>,
) -> Result<(), CommandError> {
    let Some(val) = size else {
        return Ok(());
    };
    if val == 0 || val > 64 {
        return Err(CommandError::BadRequest(format!(
            "`{local_name}` must be within 1..=64"
        )));
    }
    remove_props(props, &[local_name]);
    props.push(OoxmlProperty::val(local_name, val.to_string()));
    Ok(())
}

pub(super) fn parse_table_conditional_item(
    item: &Value,
) -> Result<TableStyleConditional, CommandError> {
    let obj = item.as_object().ok_or_else(|| {
        CommandError::BadRequest("conditional entry must be a JSON object".to_owned())
    })?;
    let region_str = opt_str(obj, "region")?
        .or(opt_str(obj, "type")?)
        .ok_or_else(|| CommandError::BadRequest("conditional entry missing `region`".to_owned()))?;
    let region = parse_table_style_region(region_str)?;

    let p_pr = parse_opt_prop_list(obj, "pPr", "p_pr")?.unwrap_or_default();
    let r_pr = parse_opt_prop_list(obj, "rPr", "r_pr")?.unwrap_or_default();
    let mut tbl_pr = parse_opt_prop_list(obj, "tblPr", "tbl_pr")?.unwrap_or_default();
    let tr_pr = parse_opt_prop_list(obj, "trPr", "tr_pr")?.unwrap_or_default();
    let mut tc_pr = parse_opt_prop_list(obj, "tcPr", "tc_pr")?.unwrap_or_default();
    let tbl_borders = parse_opt_border_writes(obj, "tblBorders")?.unwrap_or_default();
    let tc_borders = parse_opt_border_writes(obj, "tcBorders")?.unwrap_or_default();

    let cell_fill = normalize_optional_fill_hex(opt_str(obj, "cellFillHex")?)?;
    let tbl_fill = normalize_optional_fill_hex(opt_str(obj, "tblFillHex")?)?;
    upsert_shd_in_props(&mut tc_pr, cell_fill);
    upsert_shd_in_props(&mut tbl_pr, tbl_fill);

    if let Some(Some(valign)) = parse_opt_cell_vertical_align(obj)? {
        remove_props(&mut tc_pr, &["vAlign"]);
        tc_pr.push(OoxmlProperty::val("vAlign", valign.as_wml_str()));
    }

    Ok(TableStyleConditional {
        region,
        p_pr,
        r_pr,
        tbl_pr,
        tbl_borders,
        tr_pr,
        tc_pr,
        tc_borders,
    })
}

pub(super) fn parse_table_conditionals_array(
    map: &serde_json::Map<String, Value>,
) -> Result<Vec<TableStyleConditional>, CommandError> {
    let Some(raw) = map.get("conditionals") else {
        return Ok(Vec::new());
    };
    if raw.is_null() {
        return Ok(Vec::new());
    }
    let arr = raw
        .as_array()
        .ok_or_else(|| CommandError::BadRequest("`conditionals` must be an array".to_owned()))?;
    let mut out = Vec::with_capacity(arr.len());
    let mut seen = BTreeSet::new();
    for item in arr {
        let cond = parse_table_conditional_item(item)?;
        if !seen.insert(cond.region.as_wml_str()) {
            return Err(CommandError::BadRequest(format!(
                "duplicate conditional region `{}`",
                cond.region.as_wml_str()
            )));
        }
        out.push(cond);
    }
    Ok(out)
}

pub(super) fn exec_style_create_table_style(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    let style_id = validate_table_style_id_param(req_str(map, "styleId")?, "styleId")?;
    let name = opt_str(map, "name")?.unwrap_or(&style_id).to_owned();
    let mut def = StyleDefinition::new(StyleKind::Table, style_id.clone(), name);
    def.is_custom = true;
    def.based_on = opt_str(map, "basedOn")?
        .map(|s| validate_table_style_id_param(s, "basedOn"))
        .transpose()?;
    def.ui_priority = opt_u32(map, "uiPriority")?;
    def.quick_style = opt_bool(map, "qFormat")?
        .or(opt_bool(map, "quickStyle")?)
        .unwrap_or(true);
    def.semi_hidden = opt_bool(map, "semiHidden")?.unwrap_or(false);
    def.unhide_when_used = opt_bool(map, "unhideWhenUsed")?.unwrap_or(true);

    def.p_pr = parse_opt_prop_list(map, "pPr", "p_pr")?.unwrap_or_default();
    def.r_pr = parse_opt_prop_list(map, "rPr", "r_pr")?.unwrap_or_default();
    def.tbl_pr = parse_opt_prop_list(map, "tblPr", "tbl_pr")?.unwrap_or_default();
    def.tr_pr = parse_opt_prop_list(map, "trPr", "tr_pr")?.unwrap_or_default();
    def.tc_pr = parse_opt_prop_list(map, "tcPr", "tc_pr")?.unwrap_or_default();
    def.tbl_borders = parse_opt_border_writes(map, "tblBorders")?.unwrap_or_default();
    def.tc_borders = parse_opt_border_writes(map, "tcBorders")?.unwrap_or_default();

    upsert_band_size_in_props(
        &mut def.tbl_pr,
        "tblStyleRowBandSize",
        opt_u32(map, "rowBandSize")?,
    )?;
    upsert_band_size_in_props(
        &mut def.tbl_pr,
        "tblStyleColBandSize",
        opt_u32(map, "colBandSize")?,
    )?;
    let cell_fill = normalize_optional_fill_hex(opt_str(map, "cellFillHex")?)?;
    let tbl_fill = normalize_optional_fill_hex(opt_str(map, "tblFillHex")?)?;
    upsert_shd_in_props(&mut def.tc_pr, cell_fill);
    upsert_shd_in_props(&mut def.tbl_pr, tbl_fill);
    if let Some(Some(valign)) = parse_opt_cell_vertical_align(map)? {
        remove_props(&mut def.tc_pr, &["vAlign"]);
        def.tc_pr
            .push(OoxmlProperty::val("vAlign", valign.as_wml_str()));
    }
    def.tbl_style_pr = parse_table_conditionals_array(map)?;

    session.apply_style_op(StyleOp::CreateStyle(def), TransactionOptions::interactive())?;
    Ok((true, json!({ "styleId": style_id })))
}

pub(super) fn exec_style_duplicate_table_style(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    let source_id = validate_table_style_id_param(req_str(map, "sourceStyleId")?, "sourceStyleId")?;
    let new_id = validate_table_style_id_param(req_str(map, "newStyleId")?, "newStyleId")?;
    let source = get_style(session.package(), &source_id).ok_or_else(|| {
        CommandError::BadRequest(format!("table style `{source_id}` does not exist"))
    })?;
    if source.kind != StyleKind::Table {
        return Err(CommandError::BadRequest(format!(
            "style `{source_id}` is not a table style"
        )));
    }
    let default_name = format!("{} Copy", source.name);
    let new_name = opt_str(map, "newName")?.unwrap_or(&default_name);
    if new_name.trim().is_empty() || !is_xml_safe(new_name) {
        return Err(CommandError::BadRequest(
            "invalid `newName` parameter".to_owned(),
        ));
    }

    let mut cloned = source;
    cloned.style_id = new_id.clone();
    cloned.name = new_name.to_owned();
    cloned.is_default = false;
    cloned.is_custom = true;
    session.apply_style_op(
        StyleOp::CreateStyle(cloned),
        TransactionOptions::interactive(),
    )?;
    Ok((true, json!({ "styleId": new_id })))
}

pub(super) fn merge_ooxml_props(
    base: &[OoxmlProperty],
    overlay: &[OoxmlProperty],
) -> Vec<OoxmlProperty> {
    let mut merged = base.to_vec();
    for prop in overlay {
        merged.retain(|existing| existing.local_name != prop.local_name);
        merged.push(prop.clone());
    }
    merged
}

pub(super) fn extract_selection_run_direct_props(
    session: &EditorSession,
    story: &StoryScope,
    ordered: &crate::selection::OrderedSelection,
    para: &OoxmlElement,
) -> Vec<OoxmlProperty> {
    let mut direct_r = if session.selection().is_collapsed() {
        session
            .pending_run_props()
            .map(ToOwned::to_owned)
            .unwrap_or_else(|| {
                let off = session.projected_to_final_caret(
                    story,
                    ordered.start.paragraph_id,
                    u32_to_usize(ordered.start.utf16_offset),
                );
                extract_run_d8_props_at_offset(para, off)
            })
    } else if let Ok(ranges) = selected_run_ranges(session, story, ordered)
        && let Some((pid, fs, fe)) = ranges.first()
        && *pid == ordered.start.paragraph_id
        && let Some(run) = overlapping_run_elements(para, *fs, *fe).first()
    {
        extract_run_elem_d8_props(run)
    } else {
        let off = session.projected_to_final_caret(
            story,
            ordered.start.paragraph_id,
            u32_to_usize(ordered.start.utf16_offset),
        );
        extract_run_d8_props_at_offset(para, off)
    };
    remove_props(&mut direct_r, &["rStyle"]);
    direct_r
}

pub(super) fn exec_style_update_from_selection(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    let story = session.selection().story().clone();
    let ordered = session.ordered_selection();
    let (target_id, direct_p, direct_r) = {
        let part = story_part(session.package(), &story)
            .ok_or_else(|| CommandError::BadRequest("active story missing".to_owned()))?;
        let para = find_element_in_part(part, ordered.start.paragraph_id)
            .ok_or_else(|| CommandError::BadRequest("selection paragraph missing".to_owned()))?;
        let explicit = opt_str(map, "styleId")?.map(ToOwned::to_owned);
        let inferred = find_child_wml(para, "pPr")
            .and_then(|ppr| find_child_wml(ppr, "pStyle"))
            .and_then(|ps| ps.wml_attr("val"))
            .unwrap_or("Normal")
            .to_owned();
        let style_id = explicit.unwrap_or(inferred);
        let validated = validate_table_style_id_param(&style_id, "styleId")?;
        let mut p_props = extract_paragraph_d8(para);
        remove_props(&mut p_props, &["pStyle"]);
        let r_props = extract_selection_run_direct_props(session, &story, &ordered, para);
        (validated, p_props, r_props)
    };

    let def = get_style(session.package(), &target_id)
        .ok_or_else(|| CommandError::BadRequest(format!("style `{target_id}` does not exist")))?;
    if !matches!(def.kind, StyleKind::Paragraph | StyleKind::Character) {
        return Err(CommandError::BadRequest(format!(
            "style `{target_id}` cannot be updated from text selection"
        )));
    }
    let next_r = (!direct_r.is_empty()).then(|| merge_ooxml_props(&def.r_pr, &direct_r));
    let next_p = (def.kind == StyleKind::Paragraph && !direct_p.is_empty())
        .then(|| merge_ooxml_props(&def.p_pr, &direct_p));
    if next_r.is_none() && next_p.is_none() {
        return Ok((false, json!({ "styleId": target_id, "updated": false })));
    }

    let patch = StylePatch {
        p_pr: next_p,
        r_pr: next_r,
        ..StylePatch::default()
    };
    session.apply_style_op(
        StyleOp::ModifyStyle {
            style_id: target_id.clone(),
            patch,
        },
        TransactionOptions::interactive(),
    )?;
    Ok((true, json!({ "styleId": target_id, "updated": true })))
}

pub(super) fn paragraph_uses_style(
    para: &OoxmlElement,
    style_id: &str,
    kind: StyleKind,
    default_para_id: &str,
) -> bool {
    match kind {
        StyleKind::Character => {
            let mark_hit = find_child_wml(para, "pPr")
                .and_then(|ppr| find_child_wml(ppr, "rPr"))
                .and_then(|rpr| find_child_wml(rpr, "rStyle"))
                .and_then(|rs| rs.wml_attr("val"))
                == Some(style_id);
            if mark_hit {
                return true;
            }
            para.children
                .iter()
                .filter_map(OoxmlNode::as_element)
                .any(|e| {
                    e.is_wml("r")
                        && find_child_wml(e, "rPr")
                            .and_then(|rpr| find_child_wml(rpr, "rStyle"))
                            .and_then(|rs| rs.wml_attr("val"))
                            == Some(style_id)
                })
        }
        StyleKind::Paragraph => {
            let explicit = find_child_wml(para, "pPr")
                .and_then(|ppr| find_child_wml(ppr, "pStyle"))
                .and_then(|ps| ps.wml_attr("val"));
            explicit.unwrap_or(default_para_id) == style_id
        }
        StyleKind::Table | StyleKind::Numbering => false,
    }
}

pub(super) fn exec_style_select_all_instances(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    let style_id = validate_table_style_id_param(req_str(map, "styleId")?, "styleId")?;
    let def_kind = if let Some(def) = get_style(session.package(), &style_id) {
        def.kind
    } else if style_id == "DefaultParagraphFont" {
        StyleKind::Character
    } else if style_id == "Normal" {
        StyleKind::Paragraph
    } else {
        return Err(CommandError::BadRequest(format!(
            "style `{style_id}` does not exist"
        )));
    };
    let default_para_id = list_styles(session.package())
        .into_iter()
        .find(|s| s.kind == StyleKind::Paragraph && s.is_default)
        .map_or_else(|| "Normal".to_owned(), |s| s.style_id);

    let main_part = session.package().main_part();
    let main_part_id = session.package().main_part_id().clone();
    let all_paras = collect_story_paragraphs(main_part);
    let mut matched = Vec::new();
    let mut first_end_utf16 = 0u32;
    for pid in all_paras {
        let Some(para) = find_element_in_part(main_part, pid) else {
            continue;
        };
        if paragraph_uses_style(para, &style_id, def_kind, &default_para_id) {
            if matched.is_empty() {
                let proj_len = session.project_paragraph_text(para).encode_utf16().count();
                first_end_utf16 = usize_to_u32(proj_len)?;
            }
            matched.push(pid);
        }
    }

    if let Some(&first_pid) = matched.first() {
        let sel = DocumentSelection::new(
            StoryScope::Body,
            CaretPosition {
                part_id: main_part_id.clone(),
                paragraph_id: first_pid,
                utf16_offset: 0,
            },
            CaretPosition {
                part_id: main_part_id,
                paragraph_id: first_pid,
                utf16_offset: first_end_utf16,
            },
        )?;
        session.set_selection(sel)?;
    }

    let raw_ids: Vec<u64> = matched.iter().map(|id| id.0).collect();
    Ok((
        false,
        json!({
            "styleId": style_id,
            "count": raw_ids.len(),
            "paragraphIds": raw_ids,
        }),
    ))
}

pub(super) fn find_body_wml(part: &OoxmlPart) -> Option<&OoxmlElement> {
    part.root
        .children
        .iter()
        .find_map(|c| c.as_element().filter(|e| e.is_wml("body")))
        .map(std::ops::Deref::deref)
}

pub(super) fn collect_mid_section_owners(part: &OoxmlPart) -> Vec<(NodeId, &OoxmlElement)> {
    fn walk<'a>(elem: &'a OoxmlElement, in_table: bool, out: &mut Vec<(NodeId, &'a OoxmlElement)>) {
        if elem.kind == NodeKind::Drawing || elem.is_wml("txbxContent") {
            return;
        }
        let next_in_table = in_table || elem.kind == NodeKind::Table;
        if elem.kind == NodeKind::Paragraph {
            if !in_table
                && let Some(ppr) = find_child_wml(elem, "pPr")
                && let Some(sect) = find_child_wml(ppr, "sectPr")
            {
                out.push((elem.id, sect));
            }
            return;
        }
        for child in &elem.children {
            if let Some(ce) = child.as_element() {
                walk(ce, next_in_table, out);
            }
        }
    }
    let mut out = Vec::new();
    if let Some(body) = find_body_wml(part) {
        walk(body, false, &mut out);
    }
    out
}

pub(crate) fn resolve_section_index_and_elem(
    part: &OoxmlPart,
    anchor_pid: Option<NodeId>,
) -> (usize, Option<&OoxmlElement>) {
    let mids = collect_mid_section_owners(part);
    let body_trailing = find_body_wml(part).and_then(|b| find_child_wml(b, "sectPr"));
    let Some(anchor) = anchor_pid else {
        return (mids.len(), body_trailing);
    };
    let mut seen_anchor = false;
    fn find_owner_idx(
        elem: &OoxmlElement,
        anchor: NodeId,
        in_table: bool,
        mid_idx: &mut usize,
        seen: &mut bool,
    ) -> Option<usize> {
        if elem.kind == NodeKind::Drawing || elem.is_wml("txbxContent") {
            return None;
        }
        if elem.id == anchor {
            *seen = true;
        }
        let next_in_table = in_table || elem.kind == NodeKind::Table;
        if elem.kind == NodeKind::Paragraph {
            if !*seen {
                for child in &elem.children {
                    if let Some(ce) = child.as_element()
                        && let Some(hit) = find_owner_idx(ce, anchor, next_in_table, mid_idx, seen)
                    {
                        return Some(hit);
                    }
                }
            }
            if !in_table
                && find_child_wml(elem, "pPr")
                    .and_then(|ppr| find_child_wml(ppr, "sectPr"))
                    .is_some()
            {
                let cur = *mid_idx;
                *mid_idx += 1;
                if *seen {
                    return Some(cur);
                }
            }
            return None;
        }
        for child in &elem.children {
            if let Some(ce) = child.as_element()
                && let Some(hit) = find_owner_idx(ce, anchor, next_in_table, mid_idx, seen)
            {
                return Some(hit);
            }
        }
        None
    }

    let mut mid_idx = 0usize;
    let found_idx = find_body_wml(part)
        .and_then(|body| find_owner_idx(body, anchor, false, &mut mid_idx, &mut seen_anchor));
    match found_idx {
        Some(idx) => (idx, mids.get(idx).map(|&(_, e)| e)),
        None => (mids.len(), body_trailing),
    }
}

pub(super) fn attr_i32(elem: Option<&OoxmlElement>, attr: &str, default: i32) -> i32 {
    elem.and_then(|e| e.wml_attr(attr))
        .and_then(|s| s.parse::<i32>().ok())
        .unwrap_or(default)
}

pub(super) fn flag_enabled(elem: Option<&OoxmlElement>) -> bool {
    elem.is_some_and(|e| {
        e.wml_attr("val")
            .is_none_or(|v| !matches!(v, "0" | "false" | "off"))
    })
}

pub(super) fn settings_mirror_margins_enabled(session: &EditorSession) -> bool {
    let Some(sid) = settings_part_id(session.package()) else {
        return false;
    };
    let Some(part) = session.package().part(&sid) else {
        return false;
    };
    flag_enabled(find_child_wml(&part.root, "mirrorMargins"))
}

pub(super) fn resolved_section_summary_json(session: &EditorSession) -> Value {
    let main = session.package().main_part();
    let (sec_idx, sect) = resolve_section_index_and_elem(main, body_anchor_paragraph(session));
    let pg_sz = sect.and_then(|s| find_child_wml(s, "pgSz"));
    let pg_mar = sect.and_then(|s| find_child_wml(s, "pgMar"));
    let cols = sect.and_then(|s| find_child_wml(s, "cols"));
    let v_align = sect.and_then(|s| find_child_wml(s, "vAlign"));
    let title_pg = sect.and_then(|s| find_child_wml(s, "titlePg"));

    let page_w = attr_i32(pg_sz, "w", 12_240);
    let page_h = attr_i32(pg_sz, "h", 15_840);
    let orient = pg_sz
        .and_then(|e| e.wml_attr("orient"))
        .unwrap_or(if page_w > page_h {
            "landscape"
        } else {
            "portrait"
        });
    let margin_top = attr_i32(pg_mar, "top", 1_440);
    let margin_right = attr_i32(pg_mar, "right", 1_440);
    let margin_bottom = attr_i32(pg_mar, "bottom", 1_440);
    let margin_left = attr_i32(pg_mar, "left", 1_440);
    let gutter = attr_i32(pg_mar, "gutter", 0);
    let col_num = attr_i32(cols, "num", 1).clamp(1, 45) as u16;
    let col_space = attr_i32(cols, "space", 720);
    let col_sep = cols
        .and_then(|e| e.wml_attr("sep"))
        .is_some_and(|v| !matches!(v, "0" | "false"));
    let v_align_str = v_align.and_then(|e| e.wml_attr("val")).unwrap_or("top");
    let diff_first = flag_enabled(title_pg);
    let mirror = settings_mirror_margins_enabled(session);
    let matching = SECTION_PAGE_PRESETS.iter().find(|p| {
        p.page_width_twips == page_w
            && p.page_height_twips == page_h
            && p.orientation.as_wml_str() == orient
            && p.margin_top_twips == margin_top
            && p.margin_right_twips == margin_right
            && p.margin_bottom_twips == margin_bottom
            && p.margin_left_twips == margin_left
            && p.gutter_twips == gutter
            && p.columns == col_num
            && p.column_separator == col_sep
            && p.different_first_page == diff_first
            && p.mirror_margins == mirror
    });

    json!({
        "sectionIndex": sec_idx,
        "pageWidthTwips": page_w,
        "pageHeightTwips": page_h,
        "orientation": orient,
        "marginTopTwips": margin_top,
        "marginRightTwips": margin_right,
        "marginBottomTwips": margin_bottom,
        "marginLeftTwips": margin_left,
        "gutterTwips": gutter,
        "columns": col_num,
        "columnSpaceTwips": col_space,
        "columnSeparator": col_sep,
        "verticalAlign": v_align_str,
        "differentFirstPage": diff_first,
        "mirrorMargins": mirror,
        "matchingPresetId": matching.map(|p| p.id),
    })
}

pub(super) fn exec_section_list_presets(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let _ = obj_or_empty(params)?;
    let presets = serde_json::to_value(SECTION_PAGE_PRESETS)
        .map_err(|e| CommandError::InternalError(format!("preset serialization error: {e}")))?;
    let current = resolved_section_summary_json(session);
    Ok((
        false,
        json!({ "presets": presets, "currentSection": current }),
    ))
}

pub(super) fn parse_section_break_type_opt(
    raw: Option<&str>,
) -> Result<SectionBreakType, CommandError> {
    match raw.unwrap_or("nextPage") {
        "nextPage" => Ok(SectionBreakType::NextPage),
        "evenPage" => Ok(SectionBreakType::EvenPage),
        "oddPage" => Ok(SectionBreakType::OddPage),
        "continuous" => Ok(SectionBreakType::Continuous),
        other => Err(CommandError::BadRequest(format!(
            "unsupported breakType `{other}`"
        ))),
    }
}

pub(super) fn apply_section_preset_in_store(
    store: &mut TreePackageStore,
    plan: ApplyPresetPlan,
    sel_mark: SelectionMark,
) -> Result<(Option<NodeId>, Option<SelectionMark>), CommandError> {
    let mut final_anchor = plan.anchor_pid;
    let mut new_tail = None;
    let mut sel_after = Some(sel_mark);

    if plan.insert_break {
        let mut ops = plan.delete_ops;
        ops.push(TreeDocOp::SplitParagraph {
            paragraph_id: plan.head_id,
            offset: plan.final_split_off,
            tail_style_id: None,
        });
        let change =
            store.transact_story(StoryScope::Body, ops, TransactionOptions::interactive())?;
        let tail_id = find_new_tail_paragraph_in_part(
            store.package().main_part(),
            &change.created_nodes,
            plan.head_id,
        );
        let mark_para = if plan.already_has_sect {
            tail_id
        } else {
            plan.head_id
        };
        store.transact_story(
            StoryScope::Body,
            [TreeDocOp::SetSectionMark {
                paragraph_id: mark_para,
                break_type: Some(plan.break_type),
            }],
            TransactionOptions::interactive(),
        )?;
        final_anchor = Some(tail_id);
        new_tail = Some(tail_id);
        sel_after = Some(SelectionMark {
            paragraph_id: tail_id,
            start: 0,
            end: 0,
        });
    }

    let setup = plan.preset.to_page_setup_spec(final_anchor);
    store.transact_story(
        StoryScope::Body,
        [TreeDocOp::SetSectionPageSetup(Box::new(setup))],
        TransactionOptions::interactive(),
    )?;
    let sec_idx = if plan.whole_doc && !plan.insert_break {
        None
    } else {
        Some(resolve_section_index_and_elem(store.package().main_part(), final_anchor).0)
    };
    store.apply_lifecycle_op(
        &LifecycleOp::SetSectionFurnitureOptions {
            even_and_odd_headers: None,
            different_first_page: Some(plan.preset.different_first_page),
            section_index: sec_idx,
        },
        TransactionOptions::interactive(),
    )?;
    store.apply_lifecycle_op(
        &LifecycleOp::SetMirrorMargins(plan.preset.mirror_margins),
        TransactionOptions::interactive(),
    )?;
    Ok((new_tail, sel_after))
}

pub(super) fn exec_section_apply_preset(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    ensure_selection_editable(session)?;
    let raw_id = req_str(map, "presetId")?;
    let preset = find_section_page_preset(raw_id)
        .ok_or_else(|| CommandError::BadRequest(format!("unknown section preset `{raw_id}`")))?;
    let insert_break = opt_bool(map, "insertBreak")?.unwrap_or(false);
    let break_type = parse_section_break_type_opt(opt_str(map, "breakType")?)?;
    let whole_doc = opt_bool(map, "wholeDocument")?.unwrap_or(false);

    if insert_break && !matches!(session.selection().story(), StoryScope::Body) {
        return Err(CommandError::Rejected(StoreRejection::InvalidOperation(
            localized_reason(session, "disabledReason.bodyOnlySectionBreak"),
        )));
    }

    let ordered = session.ordered_selection();
    let head_id = ordered.start.paragraph_id;
    let final_split_off = session.projected_to_final_caret(
        &StoryScope::Body,
        head_id,
        u32_to_usize(ordered.start.utf16_offset),
    );
    let already_has_sect = find_element_in_part(session.package().main_part(), head_id)
        .is_some_and(paragraph_has_sect_pr);
    let delete_ops = if insert_break && !session.selection().is_collapsed() {
        session.build_delete_selection_ops(&StoryScope::Body, &ordered)?
    } else {
        Vec::new()
    };
    let anchor_pid = if insert_break || whole_doc {
        None
    } else {
        body_anchor_paragraph(session)
    };
    let sel_mark = session.final_selection_mark();
    let plan = ApplyPresetPlan {
        preset,
        insert_break,
        break_type,
        whole_doc,
        head_id,
        final_split_off,
        already_has_sect,
        delete_ops,
        anchor_pid,
    };

    let tail_opt = session.with_atomic_package_undo(StoryScope::Body, Some(sel_mark), |store| {
        apply_section_preset_in_store(store, plan, sel_mark)
    })?;
    if let Some(tail_id) = tail_opt {
        let part_id = session.package().main_part_id().clone();
        session.set_selection(DocumentSelection::collapsed(
            StoryScope::Body,
            CaretPosition {
                part_id,
                paragraph_id: tail_id,
                utf16_offset: 0,
            },
        ))?;
    }

    Ok((
        true,
        json!({
            "presetId": preset.id,
            "insertBreak": insert_break,
            "caretParagraphId": tail_opt.map(|id| id.0),
        }),
    ))
}

pub(super) fn resolve_preset_param<'a>(
    map: &'a serde_json::Map<String, Value>,
    keys: &[&str],
) -> Result<Option<&'a str>, CommandError> {
    for k in keys {
        if let Some(val) = opt_str(map, k)? {
            return Ok(Some(val));
        }
    }
    Ok(None)
}

pub(super) fn require_theme_preset(raw: &str) -> Result<&'static ThemePresetInfo, CommandError> {
    find_theme_preset(raw)
        .ok_or_else(|| CommandError::BadRequest(format!("unknown theme preset `{raw}`")))
}

pub(super) fn exec_design_apply_theme(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    let raw = resolve_preset_param(map, &["theme", "preset", "name"])?
        .ok_or_else(|| CommandError::BadRequest("missing `theme` parameter".to_owned()))?;
    let preset = require_theme_preset(raw)?;
    let op = LifecycleOp::ApplyTheme {
        name: Some(preset.id.to_owned()),
        colors: Some(Box::new(preset.to_color_spec())),
        fonts: Some(Box::new(preset.to_font_spec())),
    };
    session.apply_lifecycle_op(&op, TransactionOptions::interactive())?;
    Ok((
        true,
        json!({
            "theme": preset.id,
            "colorScheme": preset.id,
            "fontScheme": preset.id,
        }),
    ))
}

pub(super) fn parse_custom_color_scheme(
    map: &serde_json::Map<String, Value>,
    fallback_name: &str,
) -> Result<ThemeColorSchemeSpec, CommandError> {
    let base = THEME_PRESETS[0].to_color_spec();
    let get_hex = |key: &str, default_val: &str| -> Result<String, CommandError> {
        Ok(opt_str(map, key)?.unwrap_or(default_val).to_owned())
    };
    Ok(ThemeColorSchemeSpec {
        name: opt_str(map, "name")?.unwrap_or(fallback_name).to_owned(),
        dk1: get_hex("dk1", &base.dk1)?,
        lt1: get_hex("lt1", &base.lt1)?,
        dk2: get_hex("dk2", &base.dk2)?,
        lt2: get_hex("lt2", &base.lt2)?,
        accent1: get_hex("accent1", &base.accent1)?,
        accent2: get_hex("accent2", &base.accent2)?,
        accent3: get_hex("accent3", &base.accent3)?,
        accent4: get_hex("accent4", &base.accent4)?,
        accent5: get_hex("accent5", &base.accent5)?,
        accent6: get_hex("accent6", &base.accent6)?,
        hlink: get_hex("hlink", &base.hlink)?,
        fol_hlink: get_hex("folHlink", &base.fol_hlink)?,
    })
}

pub(super) fn exec_design_apply_color_scheme(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    let colors = if map.contains_key("accent1") || map.contains_key("dk1") {
        let name = opt_str(map, "name")?.unwrap_or("Custom");
        parse_custom_color_scheme(map, name)?
    } else {
        let raw = resolve_preset_param(map, &["scheme", "colorScheme", "preset", "name"])?
            .ok_or_else(|| CommandError::BadRequest("missing `scheme` parameter".to_owned()))?;
        require_theme_preset(raw)?.to_color_spec()
    };
    let scheme_name = colors.name.clone();
    let op = LifecycleOp::ApplyTheme {
        name: None,
        colors: Some(Box::new(colors)),
        fonts: None,
    };
    session.apply_lifecycle_op(&op, TransactionOptions::interactive())?;
    Ok((true, json!({ "colorScheme": scheme_name })))
}

pub(super) fn exec_design_apply_font_scheme(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    let fonts = if map.contains_key("majorLatin") || map.contains_key("minorLatin") {
        let major_latin = req_str(map, "majorLatin")?.to_owned();
        let minor_latin = req_str(map, "minorLatin")?.to_owned();
        ThemeFontSchemeSpec {
            name: opt_str(map, "name")?.unwrap_or("Custom").to_owned(),
            major_latin,
            minor_latin,
            major_east_asia: opt_str(map, "majorEastAsia")?.map(ToOwned::to_owned),
            minor_east_asia: opt_str(map, "minorEastAsia")?.map(ToOwned::to_owned),
            major_cs: opt_str(map, "majorCs")?.map(ToOwned::to_owned),
            minor_cs: opt_str(map, "minorCs")?.map(ToOwned::to_owned),
        }
    } else {
        let raw = resolve_preset_param(map, &["scheme", "fontScheme", "preset", "name"])?
            .ok_or_else(|| CommandError::BadRequest("missing `scheme` parameter".to_owned()))?;
        require_theme_preset(raw)?.to_font_spec()
    };
    let scheme_name = fonts.name.clone();
    let op = LifecycleOp::ApplyTheme {
        name: None,
        colors: None,
        fonts: Some(Box::new(fonts)),
    };
    session.apply_lifecycle_op(&op, TransactionOptions::interactive())?;
    Ok((true, json!({ "fontScheme": scheme_name })))
}

pub(super) fn parse_style_kind(raw: &str) -> Result<StyleKind, CommandError> {
    match raw {
        "paragraph" => Ok(StyleKind::Paragraph),
        "character" => Ok(StyleKind::Character),
        "table" => Ok(StyleKind::Table),
        "numbering" => Ok(StyleKind::Numbering),
        other => Err(CommandError::BadRequest(format!(
            "unsupported style kind `{other}`"
        ))),
    }
}

pub(super) fn parse_opt_prop_list(
    map: &serde_json::Map<String, Value>,
    primary: &str,
    alt: &str,
) -> Result<Option<Vec<OoxmlProperty>>, CommandError> {
    let Some(raw) = map.get(primary).or_else(|| map.get(alt)) else {
        return Ok(None);
    };
    if raw.is_null() {
        return Ok(None);
    }
    let props: Vec<OoxmlProperty> = serde_json::from_value(raw.clone())
        .map_err(|e| CommandError::BadRequest(format!("invalid `{primary}` property list: {e}")))?;
    Ok(Some(props))
}
