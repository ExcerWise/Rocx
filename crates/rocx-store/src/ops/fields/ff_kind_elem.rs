use super::{
    AppliedOpSummary, Arc, BTreeMap, ComplexFieldSpan, FormulaRefreshTarget, ImpactClass,
    InlineInsertOptions, LegacyFormFieldKind, LegacyFormFieldSpec, MAX_DOC_VAR_NAME_BYTES,
    MAX_DOC_VAR_VALUE_BYTES, MAX_DOC_VARS_COUNT, NodeId, NodeIdAllocator, NodeKind, OoxmlElement,
    OoxmlNode, OoxmlPackage, PartId, PartIndex, ResourceLimits, StoreRejection, TableFormulaGrid,
    TableMatrix, WarningCollector, WmlBuilder, XmlNamespace, ancestor_sdt_lock, build_ooxml_part,
    build_result_run, collect_subtree_ids, commit_part_to_package, enclosing_table_id,
    evaluate_table_cell_formula, extract_fld_simple_rpr, extract_table_formula_grid,
    find_complex_field_span, find_element_indexed, find_first_fld_char_in_run, find_rpr,
    find_table_and_cell_coords, fld_char_run, has_revision_ancestor, insert_inline_nodes_at_offset,
    is_allowed_formula_instruction, is_paragraph_forms_protected, is_ppr, is_run_like,
    is_valid_xml_text, normalize_field_runs_if_packed, project_final_run_text, read_xml_bounded,
    replace_complex_field_result_in_children, replace_element_in_part, require_paragraph_editable,
    require_table_editable, settings_part_id, strip_formula_picture, subtree_has_locked_sdt,
    subtree_has_revision_markup, upsert_settings_element, validate_inline_text_value,
    validate_legacy_form_field_spec, wml_instr_text_elem,
};

pub(super) fn build_ff_kind_elem(
    kind: &LegacyFormFieldKind,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> (&'static str, Option<String>, Arc<OoxmlElement>) {
    match kind {
        LegacyFormFieldKind::TextInput {
            default_text,
            max_length,
            format,
            text_type,
        } => {
            let mut ch = Vec::new();
            if let Some(tt) = text_type.as_deref() {
                ch.push(OoxmlNode::Element(builder.generic_wml(
                    alloc.alloc(),
                    "type",
                    vec![builder.attr("val", tt)],
                    Vec::new(),
                )));
            }
            if let Some(def) = default_text.as_deref() {
                ch.push(OoxmlNode::Element(builder.generic_wml(
                    alloc.alloc(),
                    "default",
                    vec![builder.attr("val", def)],
                    Vec::new(),
                )));
            }
            if let Some(max_len) = max_length {
                ch.push(OoxmlNode::Element(builder.generic_wml(
                    alloc.alloc(),
                    "maxLength",
                    vec![builder.attr("val", max_len.to_string())],
                    Vec::new(),
                )));
            }
            if let Some(fmt) = format.as_deref() {
                ch.push(OoxmlNode::Element(builder.generic_wml(
                    alloc.alloc(),
                    "format",
                    vec![builder.attr("val", fmt)],
                    Vec::new(),
                )));
            }
            let display = default_text.clone().unwrap_or_else(|| "     ".to_owned());
            (
                "FORMTEXT",
                Some(display),
                builder.generic_wml(alloc.alloc(), "textInput", Vec::new(), ch),
            )
        }
        LegacyFormFieldKind::CheckBox {
            checked,
            size_half_pt,
        } => {
            let mut ch = Vec::with_capacity(3);
            match size_half_pt {
                Some(sz) => ch.push(OoxmlNode::Element(builder.generic_wml(
                    alloc.alloc(),
                    "size",
                    vec![builder.attr("val", sz.to_string())],
                    Vec::new(),
                ))),
                None => ch.push(OoxmlNode::Element(builder.generic_wml(
                    alloc.alloc(),
                    "sizeAuto",
                    Vec::new(),
                    Vec::new(),
                ))),
            }
            let val = if *checked { "1" } else { "0" };
            ch.push(OoxmlNode::Element(builder.generic_wml(
                alloc.alloc(),
                "default",
                vec![builder.attr("val", val)],
                Vec::new(),
            )));
            ch.push(OoxmlNode::Element(builder.generic_wml(
                alloc.alloc(),
                "checked",
                vec![builder.attr("val", val)],
                Vec::new(),
            )));
            (
                "FORMCHECKBOX",
                None,
                builder.generic_wml(alloc.alloc(), "checkBox", Vec::new(), ch),
            )
        }
        LegacyFormFieldKind::DropDown {
            entries,
            selected_index,
        } => {
            let mut ch = Vec::with_capacity(entries.len() + 2);
            ch.push(OoxmlNode::Element(builder.generic_wml(
                alloc.alloc(),
                "result",
                vec![builder.attr("val", selected_index.to_string())],
                Vec::new(),
            )));
            ch.push(OoxmlNode::Element(builder.generic_wml(
                alloc.alloc(),
                "default",
                vec![builder.attr("val", selected_index.to_string())],
                Vec::new(),
            )));
            for entry in entries {
                ch.push(OoxmlNode::Element(builder.generic_wml(
                    alloc.alloc(),
                    "listEntry",
                    vec![builder.attr("val", entry.as_str())],
                    Vec::new(),
                )));
            }
            let display = entries.get(*selected_index).cloned().unwrap_or_default();
            (
                "FORMDROPDOWN",
                Some(display),
                builder.generic_wml(alloc.alloc(), "ddList", Vec::new(), ch),
            )
        }
    }
}

pub(super) fn build_ff_data_elem(
    spec: &LegacyFormFieldSpec,
    kind_elem: Arc<OoxmlElement>,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Arc<OoxmlElement> {
    // CT_FFData schema order (entryMacro/exitMacro strictly omitted for inert security).
    let mut ch = Vec::new();
    if let Some(name) = spec.name.as_deref() {
        ch.push(OoxmlNode::Element(builder.generic_wml(
            alloc.alloc(),
            "name",
            vec![builder.attr("val", name)],
            Vec::new(),
        )));
    }
    let enabled_attrs = if spec.enabled {
        Vec::new()
    } else {
        vec![builder.attr("val", "0")]
    };
    ch.push(OoxmlNode::Element(builder.generic_wml(
        alloc.alloc(),
        "enabled",
        enabled_attrs,
        Vec::new(),
    )));
    if spec.calc_on_exit {
        ch.push(OoxmlNode::Element(builder.generic_wml(
            alloc.alloc(),
            "calcOnExit",
            vec![builder.attr("val", "1")],
            Vec::new(),
        )));
    }
    if let Some(help) = spec.help_text.as_deref() {
        ch.push(OoxmlNode::Element(builder.generic_wml(
            alloc.alloc(),
            "helpText",
            vec![builder.attr("type", "text"), builder.attr("val", help)],
            Vec::new(),
        )));
    }
    if let Some(status) = spec.status_text.as_deref() {
        ch.push(OoxmlNode::Element(builder.generic_wml(
            alloc.alloc(),
            "statusText",
            vec![builder.attr("type", "text"), builder.attr("val", status)],
            Vec::new(),
        )));
    }
    ch.push(OoxmlNode::Element(kind_elem));
    builder.generic_wml(alloc.alloc(), "ffData", Vec::new(), ch)
}

pub(super) fn apply_insert_legacy_form_field(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target_part: &PartId,
    paragraph_id: NodeId,
    offset: usize,
    spec: &LegacyFormFieldSpec,
    alloc: &mut NodeIdAllocator,
) -> Result<AppliedOpSummary, StoreRejection> {
    validate_legacy_form_field_spec(spec)?;
    let part = pkg
        .part(target_part)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    let para = require_paragraph_editable(&part, index, paragraph_id, offset, offset, true)?;
    let builder = WmlBuilder::for_part(&part);

    let (instr_kw, display_opt, kind_elem) = build_ff_kind_elem(&spec.kind, &builder, alloc);
    let ff_data = build_ff_data_elem(spec, kind_elem, &builder, alloc);

    let begin_fc_id = alloc.alloc();
    let begin_fc = builder.elem(
        begin_fc_id,
        NodeKind::FldChar,
        "fldChar",
        vec![builder.attr("fldCharType", "begin")],
        vec![OoxmlNode::Element(ff_data)],
    );
    let begin_run = OoxmlNode::Element(builder.elem(
        alloc.alloc(),
        NodeKind::Run,
        "r",
        Vec::new(),
        vec![OoxmlNode::Element(begin_fc)],
    ));
    let instr_elem = wml_instr_text_elem(&builder, alloc, &format!(" {instr_kw} "));
    let instr_run = OoxmlNode::Element(builder.elem(
        alloc.alloc(),
        NodeKind::Run,
        "r",
        Vec::new(),
        vec![OoxmlNode::Element(instr_elem)],
    ));
    let (_, end_run) = fld_char_run("end", &builder, alloc);

    let mut runs = vec![begin_run, instr_run];
    if let Some(display) = display_opt {
        let (_, sep_run) = fld_char_run("separate", &builder, alloc);
        runs.push(sep_run);
        if !display.is_empty() {
            runs.push(build_result_run(&display, None, &builder, alloc));
        }
    }
    runs.push(end_run);

    let updated_para = insert_inline_nodes_at_offset(
        para,
        offset,
        runs,
        InlineInsertOptions {
            allow_inside_hyperlink: false,
            allow_inside_sdt: true,
        },
        &builder,
        alloc,
    )?;
    let updated_part = replace_element_in_part(&part, index, paragraph_id, updated_para)?;
    commit_part_to_package(pkg, index, updated_part);

    Ok(AppliedOpSummary {
        impact: ImpactClass::TextLocal,
        dirty_nodes: vec![paragraph_id],
        created_nodes: vec![begin_fc_id],
        deleted_nodes: Vec::new(),
        touched_parts: vec![target_part.clone()],
    })
}

pub(super) fn build_complex_field_runs_with_rpr(
    instruction: &str,
    result: Option<&str>,
    rpr: Option<&Arc<OoxmlElement>>,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> (NodeId, Vec<OoxmlNode>) {
    let (begin_fc_id, begin_run) = fld_char_run("begin", builder, alloc);
    let instr_node = wml_instr_text_elem(builder, alloc, &format!(" {} ", instruction.trim()));
    let instr_run = OoxmlNode::Element(builder.elem(
        alloc.alloc(),
        NodeKind::Run,
        "r",
        Vec::new(),
        vec![OoxmlNode::Element(instr_node)],
    ));
    let (_, sep_run) = fld_char_run("separate", builder, alloc);
    let (_, end_run) = fld_char_run("end", builder, alloc);

    let mut runs = Vec::with_capacity(5);
    runs.push(begin_run);
    runs.push(instr_run);
    runs.push(sep_run);
    if let Some(res) = result
        && !res.is_empty()
    {
        runs.push(build_result_run(res, rpr, builder, alloc));
    }
    runs.push(end_run);
    (begin_fc_id, runs)
}

pub(super) fn normalize_formula_number_format(
    number_format: Option<&str>,
) -> Result<Option<String>, StoreRejection> {
    let Some(raw) = number_format else {
        return Ok(None);
    };
    validate_inline_text_value("number_format", raw)?;
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("General") {
        return Ok(None);
    }
    if trimmed.contains(['"', '\\']) || trimmed.len() > 128 {
        return Err(StoreRejection::InvalidArgs(
            "number_format cannot contain quotes, backslashes, or exceed 128 bytes".to_owned(),
        ));
    }
    Ok(Some(trimmed.to_owned()))
}

pub(super) fn first_paragraph_run_rpr(para: &OoxmlElement) -> Option<Arc<OoxmlElement>> {
    for child in &para.children {
        let Some(ce) = child.as_element() else {
            continue;
        };
        if is_run_like(ce)
            && let Some((_, rpr)) = find_rpr(ce)
        {
            return Some(Arc::clone(rpr));
        }
        if ce.kind == NodeKind::FldSimple
            && let Some(rpr) = extract_fld_simple_rpr(ce)
        {
            return Some(Arc::clone(rpr));
        }
    }
    None
}

pub(super) fn apply_set_table_cell_formula(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target_part: &PartId,
    cell_id: NodeId,
    formula: &str,
    number_format: Option<&str>,
    alloc: &mut NodeIdAllocator,
) -> Result<AppliedOpSummary, StoreRejection> {
    validate_inline_text_value("formula", formula)?;
    let fmt = normalize_formula_number_format(number_format)?;
    let trimmed_formula = formula.trim();
    if !is_allowed_formula_instruction(trimmed_formula) {
        return Err(StoreRejection::InvalidArgs(format!(
            "disallowed or invalid table formula `{trimmed_formula}`"
        )));
    }
    let full_instr = match fmt {
        Some(ref pic) => {
            let base = strip_formula_picture(trimmed_formula);
            format!("{base} \\# \"{pic}\"")
        }
        None => trimmed_formula.to_owned(),
    };
    if !is_allowed_formula_instruction(&full_instr) {
        return Err(StoreRejection::InvalidArgs(format!(
            "disallowed or invalid table formula `{full_instr}`"
        )));
    }

    let part = pkg
        .part(target_part)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    let cell = find_element_indexed(&part, index, cell_id)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    if cell.kind != NodeKind::TableCell {
        return Err(StoreRejection::InvalidOperation(
            "SetTableCellFormula target must be <w:tc>".to_owned(),
        ));
    }
    if has_revision_ancestor(&part, index, cell_id) || subtree_has_revision_markup(&cell) {
        return Err(StoreRejection::TrackedChangesUnsupported);
    }
    let lock = ancestor_sdt_lock(&part, index, cell_id);
    if lock.content_locked || lock.data_bound || subtree_has_locked_sdt(&cell) {
        return Err(StoreRejection::ContentControlLocked);
    }

    let tbl_id = enclosing_table_id(&part, index, cell_id).ok_or_else(|| {
        StoreRejection::InvalidOperation("table cell has no enclosing <w:tbl>".to_owned())
    })?;
    let tbl = find_element_indexed(&part, index, tbl_id).ok_or(StoreRejection::NodeNotFound)?;
    let (grid, row, col) = find_table_and_cell_coords(tbl, cell_id).ok_or_else(|| {
        StoreRejection::InvalidOperation("cell coordinates not found in table grid".to_owned())
    })?;
    let cached = evaluate_table_cell_formula(&grid, row, col, &full_instr, fmt.as_deref());

    let builder = WmlBuilder::for_part(&part);
    let para_idx = cell.children.iter().position(|c| {
        c.as_element()
            .is_some_and(|e| e.kind == NodeKind::Paragraph)
    });
    let mut next_cell_children = cell.children.to_vec();
    let (para_id, deleted_nodes, created_nodes) = match para_idx {
        Some(idx) => {
            let old_para = cell.children[idx]
                .as_element()
                .ok_or(StoreRejection::NodeNotFound)?;
            let rpr = first_paragraph_run_rpr(old_para);
            let (begin_id, fld_runs) = build_complex_field_runs_with_rpr(
                &full_instr,
                Some(&cached),
                rpr.as_ref(),
                &builder,
                alloc,
            );
            let mut next_p_children = Vec::with_capacity(fld_runs.len() + 2);
            let mut deleted = Vec::new();
            for ch in &old_para.children {
                if let Some(ce) = ch.as_element()
                    && (is_ppr(ce)
                        || matches!(ce.kind, NodeKind::BookmarkStart | NodeKind::BookmarkEnd))
                {
                    next_p_children.push(ch.clone());
                } else if let Some(ce) = ch.as_element() {
                    collect_subtree_ids(ce, &mut deleted);
                }
            }
            next_p_children.extend(fld_runs);
            let updated_para = old_para.with_children(next_p_children);
            next_cell_children[idx] = OoxmlNode::Element(updated_para);
            (old_para.id, deleted, vec![begin_id])
        }
        None => {
            let new_pid = alloc.alloc();
            let (begin_id, fld_runs) = build_complex_field_runs_with_rpr(
                &full_instr,
                Some(&cached),
                None,
                &builder,
                alloc,
            );
            let new_para = builder.elem(new_pid, NodeKind::Paragraph, "p", Vec::new(), fld_runs);
            next_cell_children.push(OoxmlNode::Element(new_para));
            (new_pid, Vec::new(), vec![new_pid, begin_id])
        }
    };

    let updated_cell = cell.with_children(next_cell_children);
    let updated_part = replace_element_in_part(&part, index, cell_id, updated_cell)?;
    commit_part_to_package(pkg, index, updated_part);

    Ok(AppliedOpSummary {
        impact: ImpactClass::TextLocal,
        dirty_nodes: vec![para_id],
        created_nodes,
        deleted_nodes,
        touched_parts: vec![target_part.clone()],
    })
}

pub(super) fn project_fld_simple_text(elem: &OoxmlElement) -> String {
    let mut out = String::new();
    for ch in &elem.children {
        if let Some(ce) = ch.as_element()
            && is_run_like(ce)
        {
            out.push_str(&project_final_run_text(ce));
        }
    }
    out
}

pub(super) fn extract_complex_span_result_text(
    children: &[OoxmlNode],
    span: &ComplexFieldSpan,
) -> String {
    let Some(sep_idx) = span.sep_run_idx else {
        return String::new();
    };
    let mut out = String::new();
    for node in children.iter().take(span.end_run_idx).skip(sep_idx + 1) {
        if let Some(ce) = node.as_element()
            && is_run_like(ce)
        {
            out.push_str(&project_final_run_text(ce));
        }
    }
    out
}

pub(super) fn fld_char_type(node: &OoxmlNode) -> Option<&str> {
    let e = node.as_element()?;
    (e.kind == NodeKind::FldChar || e.is_wml("fldChar"))
        .then(|| e.wml_attr("fldCharType"))
        .flatten()
}

pub(super) fn span_has_trailing_fld_char(
    children: &[OoxmlNode],
    span: &ComplexFieldSpan,
    begin_fc_id: NodeId,
) -> bool {
    let mut started = false;
    let mut depth = 0usize;
    let mut ended = false;
    let fld_chars = children[span.begin_run_idx..=span.end_run_idx]
        .iter()
        .filter_map(OoxmlNode::as_element)
        .filter(|e| is_run_like(e))
        .flat_map(|r| r.children.iter())
        .filter_map(|n| {
            n.as_element()
                .and_then(|e| fld_char_type(n).map(|ty| (e.id, ty)))
        });
    for (id, ty) in fld_chars {
        if ended {
            return true;
        }
        if !started {
            started = id == begin_fc_id && ty == "begin";
            depth = usize::from(started);
        } else if ty == "begin" {
            depth += 1;
        } else if ty == "end" {
            depth = depth.saturating_sub(1);
            ended = depth == 0;
        }
    }
    false
}

pub(super) fn advance_untouched_complex_field(
    cur_children: &mut Vec<OoxmlNode>,
    raw_span: &ComplexFieldSpan,
    fc_id: NodeId,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> usize {
    if span_has_trailing_fld_char(cur_children, raw_span, fc_id) {
        let normalized = normalize_field_runs_if_packed(cur_children, fc_id, builder, alloc);
        if let Ok(span) = find_complex_field_span(&normalized, fc_id) {
            *cur_children = normalized;
            return span.end_run_idx + 1;
        }
    }
    raw_span.end_run_idx + 1
}

pub(super) fn try_refresh_complex_formula(
    cur_children: &mut Vec<OoxmlNode>,
    idx: usize,
    fc_id: NodeId,
    target: &FormulaRefreshTarget<'_>,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Result<(usize, bool), StoreRejection> {
    let Ok(raw_span) = find_complex_field_span(cur_children, fc_id) else {
        return Ok((idx + 1, false));
    };
    if !raw_span.instruction.trim_start().starts_with('=') {
        let next_idx =
            advance_untouched_complex_field(cur_children, &raw_span, fc_id, builder, alloc);
        return Ok((next_idx, false));
    }
    let normalized = normalize_field_runs_if_packed(cur_children, fc_id, builder, alloc);
    let Ok(span) = find_complex_field_span(&normalized, fc_id) else {
        return Ok((raw_span.end_run_idx + 1, false));
    };
    let next_val = evaluate_table_cell_formula(
        target.grid,
        target.row,
        target.col,
        span.instruction.trim(),
        None,
    );
    let cur_val = extract_complex_span_result_text(&normalized, &span);
    if span.sep_run_idx.is_none() || cur_val != next_val {
        let (updated_children, _) = replace_complex_field_result_in_children(
            &normalized,
            fc_id,
            &next_val,
            builder,
            alloc,
        )?;
        *cur_children = updated_children;
        let next_idx =
            find_complex_field_span(cur_children, fc_id).map_or(idx + 1, |s| s.end_run_idx + 1);
        return Ok((next_idx, true));
    }
    let next_idx = advance_untouched_complex_field(cur_children, &raw_span, fc_id, builder, alloc);
    Ok((next_idx, false))
}

pub(super) fn refresh_formula_in_paragraph(
    para: &Arc<OoxmlElement>,
    grid: &TableFormulaGrid,
    row: usize,
    col: usize,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
    dirty: &mut Vec<NodeId>,
) -> Result<Arc<OoxmlElement>, StoreRejection> {
    if subtree_has_revision_markup(para) || subtree_has_locked_sdt(para) {
        return Ok(Arc::clone(para));
    }
    let target = FormulaRefreshTarget { grid, row, col };
    let mut cur_children = para.children.to_vec();
    let mut changed = false;
    let mut i = 0usize;

    while i < cur_children.len() {
        let Some(ce) = cur_children[i].as_element().cloned() else {
            i += 1;
            continue;
        };
        if ce.kind == NodeKind::FldSimple {
            if let Some(instr) = ce.wml_attr("instr")
                && instr.trim_start().starts_with('=')
            {
                let next_val = evaluate_table_cell_formula(grid, row, col, instr, None);
                if project_fld_simple_text(&ce) != next_val {
                    let rpr = extract_fld_simple_rpr(&ce).cloned();
                    let next_ch = if next_val.is_empty() {
                        Vec::new()
                    } else {
                        vec![build_result_run(&next_val, rpr.as_ref(), builder, alloc)]
                    };
                    cur_children[i] = OoxmlNode::Element(ce.with_children(next_ch));
                    changed = true;
                }
            }
            i += 1;
            continue;
        }
        if is_run_like(&ce)
            && let Some((_, fc_id, "begin")) = find_first_fld_char_in_run(&ce)
        {
            let (next_i, updated) =
                try_refresh_complex_formula(&mut cur_children, i, fc_id, &target, builder, alloc)?;
            if updated {
                changed = true;
            }
            i = next_i;
            continue;
        }
        i += 1;
    }

    if changed {
        if !dirty.contains(&para.id) {
            dirty.push(para.id);
        }
        Ok(para.with_children(cur_children))
    } else {
        Ok(Arc::clone(para))
    }
}

pub(super) fn refresh_formula_in_cell_block(
    elem: &Arc<OoxmlElement>,
    grid: &TableFormulaGrid,
    row: usize,
    col: usize,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
    dirty: &mut Vec<NodeId>,
) -> Result<Arc<OoxmlElement>, StoreRejection> {
    if elem.kind == NodeKind::Table {
        return Ok(Arc::clone(elem));
    }
    if elem.kind == NodeKind::Paragraph {
        return refresh_formula_in_paragraph(elem, grid, row, col, builder, alloc, dirty);
    }
    let mut changed = false;
    let mut next_children = Vec::with_capacity(elem.children.len());
    for ch in &elem.children {
        let Some(ce) = ch.as_element() else {
            next_children.push(ch.clone());
            continue;
        };
        let updated = refresh_formula_in_cell_block(ce, grid, row, col, builder, alloc, dirty)?;
        if !Arc::ptr_eq(&updated, ce) {
            changed = true;
        }
        next_children.push(OoxmlNode::Element(updated));
    }
    if changed {
        Ok(elem.with_children(next_children))
    } else {
        Ok(Arc::clone(elem))
    }
}

/// Returns `true` when `table_id` in `part_id` can refresh formulas without lock, revision, or `Forms` rejection.
#[must_use]
pub fn is_table_formula_updatable(
    pkg: &OoxmlPackage,
    part_id: &PartId,
    index: &PartIndex,
    table_id: NodeId,
) -> bool {
    let Some(part) = pkg.part(part_id) else {
        return false;
    };
    require_table_editable(part, index, table_id, false).is_ok()
        && !is_paragraph_forms_protected(pkg, part_id, index, table_id)
}

pub(super) fn apply_refresh_table_formulas(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target_part: &PartId,
    table_id: NodeId,
    alloc: &mut NodeIdAllocator,
) -> Result<AppliedOpSummary, StoreRejection> {
    let part = pkg
        .part(target_part)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    let tbl = require_table_editable(&part, index, table_id, false)?.clone();
    let grid = extract_table_formula_grid(&tbl);
    let matrix = TableMatrix::from_table(&tbl)?;

    let mut cell_coords = BTreeMap::new();
    for r in &matrix.rows {
        for cell in &r.cells {
            if cell.anchor_row == cell.row_idx {
                cell_coords.insert(cell.elem.id, (cell.row_idx, cell.col_start));
            }
        }
    }

    let builder = WmlBuilder::for_part(&part);
    let mut dirty = Vec::new();
    let mut tbl_changed = false;
    let mut next_tbl_children = tbl.children.to_vec();

    for tr_node in &mut next_tbl_children {
        let Some(tr) = tr_node.as_element().cloned() else {
            continue;
        };
        if tr.kind != NodeKind::TableRow {
            continue;
        }
        let mut tr_changed = false;
        let mut next_tr_children = tr.children.to_vec();
        for tc_node in &mut next_tr_children {
            let Some(tc) = tc_node.as_element().cloned() else {
                continue;
            };
            if tc.kind != NodeKind::TableCell {
                continue;
            }
            let Some(&(row, col)) = cell_coords.get(&tc.id) else {
                continue;
            };
            let updated_tc =
                refresh_formula_in_cell_block(&tc, &grid, row, col, &builder, alloc, &mut dirty)?;
            if !Arc::ptr_eq(&updated_tc, &tc) {
                *tc_node = OoxmlNode::Element(updated_tc);
                tr_changed = true;
            }
        }
        if tr_changed {
            *tr_node = OoxmlNode::Element(tr.with_children(next_tr_children));
            tbl_changed = true;
        }
    }

    if !tbl_changed {
        return Ok(AppliedOpSummary {
            impact: ImpactClass::TextLocal,
            dirty_nodes: Vec::new(),
            created_nodes: Vec::new(),
            deleted_nodes: Vec::new(),
            touched_parts: Vec::new(),
        });
    }

    let updated_tbl = tbl.with_children(next_tbl_children);
    let updated_part = replace_element_in_part(&part, index, table_id, updated_tbl)?;
    commit_part_to_package(pkg, index, updated_part);

    Ok(AppliedOpSummary {
        impact: ImpactClass::TextLocal,
        dirty_nodes: dirty,
        created_nodes: Vec::new(),
        deleted_nodes: Vec::new(),
        touched_parts: vec![target_part.clone()],
    })
}

pub(super) fn doc_var_attr_wml_or_none<'a>(elem: &'a OoxmlElement, local: &str) -> Option<&'a str> {
    elem.wml_attr(local)
        .or_else(|| elem.attr(&XmlNamespace::None, local))
}

pub(super) fn collect_doc_vars_from_ooxml(root: &OoxmlElement, out: &mut BTreeMap<String, String>) {
    let Some(doc_vars) = root
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml("docVars") || e.local_name.as_ref() == "docVars")
    else {
        return;
    };
    for node in &doc_vars.children {
        if out.len() >= MAX_DOC_VARS_COUNT {
            break;
        }
        let Some(var) = node.as_element() else {
            continue;
        };
        if !(var.is_wml("docVar") || var.local_name.as_ref() == "docVar") {
            continue;
        }
        let Some(name) = doc_var_attr_wml_or_none(var, "name").map(str::trim) else {
            continue;
        };
        if name.is_empty() {
            continue;
        }
        let val = doc_var_attr_wml_or_none(var, "val").unwrap_or("");
        out.insert(name.to_owned(), val.to_owned());
    }
}

/// Reads `<w:docVars><w:docVar w:name="..." w:val="..."/></w:docVars>` from `word/settings.xml`,
/// handling both modeled XML parts and raw XML parts cleanly.
#[must_use]
pub fn read_doc_variables(pkg: &OoxmlPackage) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    let settings_id = settings_part_id(pkg).or_else(|| PartId::new("word/settings.xml").ok());
    if let Some(ref pid) = settings_id {
        if let Some(part) = pkg.part(pid) {
            collect_doc_vars_from_ooxml(&part.root, &mut out);
            return out;
        }
        if let Some(raw_bytes) = pkg.raw_part(pid)
            && let Ok(raw_root) = read_xml_bounded(raw_bytes, &ResourceLimits::DEFAULT)
        {
            let mut warnings = WarningCollector::new(ResourceLimits::DEFAULT.max_warnings);
            if let Ok(part) = build_ooxml_part(
                pid.clone(),
                "application/vnd.openxmlformats-officedocument.wordprocessingml.settings+xml",
                &raw_root,
                &mut warnings,
            ) {
                collect_doc_vars_from_ooxml(&part.root, &mut out);
            }
        }
    }
    out
}

pub(super) fn validate_doc_var_name(name: &str) -> Result<String, StoreRejection> {
    let trimmed = name.trim();
    if trimmed.is_empty()
        || trimmed.len() > MAX_DOC_VAR_NAME_BYTES
        || !is_valid_xml_text(trimmed)
        || trimmed.contains(['\r', '\n'])
    {
        return Err(StoreRejection::InvalidArgs(
            "document variable name must be non-empty XML 1.0 text (<= 255 bytes) without line breaks".to_owned(),
        ));
    }
    Ok(trimmed.to_owned())
}

pub(super) fn validate_doc_var_value(value: &str) -> Result<(), StoreRejection> {
    if value.len() > MAX_DOC_VAR_VALUE_BYTES || !is_valid_xml_text(value) {
        return Err(StoreRejection::InvalidArgs(
            "document variable value must be valid XML 1.0 text (<= 65536 bytes)".to_owned(),
        ));
    }
    Ok(())
}

pub(super) fn build_doc_vars_element(
    vars: &[(String, String)],
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> OoxmlElement {
    let children = vars
        .iter()
        .map(|(k, v)| {
            OoxmlNode::Element(builder.elem(
                alloc.alloc(),
                NodeKind::Generic,
                "docVar",
                vec![
                    builder.attr("name", k.as_str()),
                    builder.attr("val", v.as_str()),
                ],
                Vec::new(),
            ))
        })
        .collect();
    Arc::try_unwrap(builder.elem(
        alloc.alloc(),
        NodeKind::Generic,
        "docVars",
        Vec::new(),
        children,
    ))
    .unwrap_or_else(|arc| (*arc).clone())
}

/// Inserts, updates, or removes a `<w:docVar>` entry inside `word/settings.xml`.
pub fn set_doc_variable(
    pkg: &mut OoxmlPackage,
    name: &str,
    value: Option<&str>,
    alloc: &mut NodeIdAllocator,
) -> Result<(), StoreRejection> {
    let _ = apply_set_doc_variable(pkg, name, value, alloc)?;
    Ok(())
}

pub(super) fn apply_set_doc_variable(
    pkg: &mut OoxmlPackage,
    name: &str,
    value: Option<&str>,
    alloc: &mut NodeIdAllocator,
) -> Result<AppliedOpSummary, StoreRejection> {
    let clean_name = validate_doc_var_name(name)?;
    if let Some(v) = value {
        validate_doc_var_value(v)?;
    }

    let mut existing: Vec<(String, String)> = read_doc_variables(pkg).into_iter().collect();
    if let Some(v) = value {
        if let Some(slot) = existing
            .iter_mut()
            .find(|(k, _)| k.eq_ignore_ascii_case(&clean_name))
        {
            slot.0 = clean_name;
            slot.1 = v.to_owned();
        } else {
            if existing.len() >= MAX_DOC_VARS_COUNT {
                return Err(StoreRejection::InvalidArgs(format!(
                    "document variable count exceeds limit ({MAX_DOC_VARS_COUNT})"
                )));
            }
            existing.push((clean_name, v.to_owned()));
        }
    } else {
        existing.retain(|(k, _)| !k.eq_ignore_ascii_case(&clean_name));
    }

    let builder = settings_part_id(pkg)
        .and_then(|pid| pkg.part(&pid))
        .map_or_else(
            || WmlBuilder::for_part(pkg.main_part()),
            WmlBuilder::for_part,
        );
    let next_elem =
        (!existing.is_empty()).then(|| build_doc_vars_element(&existing, &builder, alloc));
    let outcome = upsert_settings_element(pkg, "docVars", next_elem)
        .map_err(|err| StoreRejection::InvalidOperation(err.to_string()))?;
    let touched_parts = outcome
        .settings_part_id
        .into_iter()
        .chain(outcome.rels_part_id)
        .collect();
    Ok(AppliedOpSummary {
        impact: ImpactClass::Global,
        dirty_nodes: Vec::new(),
        created_nodes: Vec::new(),
        deleted_nodes: Vec::new(),
        touched_parts,
    })
}
