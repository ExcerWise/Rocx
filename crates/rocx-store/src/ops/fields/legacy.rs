use super::{
    AppliedOpSummary, Arc, EquationInput, ImpactClass, InlineInsertOptions, LegacyFormFieldKind,
    LegacyFormFieldSpec, MAX_LEGACY_DROPDOWN_ENTRIES, MAX_LEGACY_TEXT_MAX_LENGTH, NodeId,
    NodeIdAllocator, NodeKind, OoxmlElement, OoxmlNode, OoxmlPackage, OoxmlPart, PartId, PartIndex,
    StoreRejection, WmlBuilder, XmlNamespace, ancestor_sdt_lock, build_equation_element,
    collect_subtree_ids, commit_part_to_package, ensure_ns_bindings_if_absent,
    find_complex_field_span, find_element_indexed, has_revision_ancestor,
    insert_inline_nodes_at_offset, normalize_field_runs_if_packed, parse_i32_bytes,
    replace_complex_field_result_in_children, replace_element_in_part, require_paragraph_editable,
    subtree_has_revision_markup, validate_inline_plain_text, validate_inline_text_value,
    validate_non_empty_xml,
};

pub(super) fn find_enclosing_paragraph_id(
    part: &OoxmlPart,
    index: &PartIndex,
    node_id: NodeId,
) -> Option<NodeId> {
    let mut cur = index.parent_of(node_id);
    for _ in 0..1024 {
        let id = cur?;
        if let Some(elem) = find_element_indexed(part, index, id)
            && elem.kind == NodeKind::Paragraph
        {
            return Some(id);
        }
        cur = index.parent_of(id);
    }
    None
}

pub(super) fn apply_insert_equation(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target_part: &PartId,
    paragraph_id: NodeId,
    offset: usize,
    equation: &EquationInput,
    alloc: &mut NodeIdAllocator,
) -> Result<AppliedOpSummary, StoreRejection> {
    let part = pkg
        .part(target_part)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    let para = require_paragraph_editable(&part, index, paragraph_id, offset, offset, true)?;
    let eq_elem = build_equation_element(equation, &part, alloc)?;
    let eq_id = eq_elem.id;
    let builder = WmlBuilder::for_part(&part);
    let updated_para = insert_inline_nodes_at_offset(
        para,
        offset,
        vec![OoxmlNode::Element(eq_elem)],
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
        created_nodes: vec![eq_id],
        deleted_nodes: Vec::new(),
        touched_parts: vec![target_part.clone()],
    })
}

pub(super) fn apply_update_equation(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target_part: &PartId,
    equation_id: NodeId,
    equation: &EquationInput,
    alloc: &mut NodeIdAllocator,
) -> Result<AppliedOpSummary, StoreRejection> {
    let part = pkg
        .part(target_part)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    let eq = find_element_indexed(&part, index, equation_id)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    if eq.namespace != XmlNamespace::Omml
        || !matches!(eq.local_name.as_ref(), "oMath" | "oMathPara")
    {
        return Err(StoreRejection::InvalidOperation(
            "UpdateEquation target must be <m:oMath> or <m:oMathPara>".to_owned(),
        ));
    }
    if has_revision_ancestor(&part, index, equation_id) || subtree_has_revision_markup(&eq) {
        return Err(StoreRejection::TrackedChangesUnsupported);
    }
    let lock = ancestor_sdt_lock(&part, index, equation_id);
    if lock.content_locked || lock.data_bound {
        return Err(StoreRejection::ContentControlLocked);
    }

    let mut new_eq = build_equation_element(equation, &part, alloc)?;
    let mut target_id = equation_id;
    let mut target_old = eq;

    // Avoid nesting <m:oMathPara> inside an enclosing <m:oMathPara>.
    if target_old.local_name.as_ref() == "oMath"
        && new_eq.local_name.as_ref() == "oMathPara"
        && let Some(parent_id) = index.parent_of(equation_id)
        && let Some(parent) = find_element_indexed(&part, index, parent_id)
        && parent.namespace == XmlNamespace::Omml
        && parent.local_name.as_ref() == "oMathPara"
    {
        let omath_count = parent
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .filter(|e| e.namespace == XmlNamespace::Omml && e.local_name.as_ref() == "oMath")
            .count();
        if omath_count <= 1 {
            target_id = parent_id;
            target_old = Arc::clone(parent);
        } else if let Some(inner) = new_eq
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|e| e.namespace == XmlNamespace::Omml && e.local_name.as_ref() == "oMath")
        {
            new_eq = ensure_ns_bindings_if_absent(
                &part,
                Arc::clone(inner),
                &[("m", XmlNamespace::Omml)],
            );
        }
    }

    let replacement = new_eq.with_id(target_id);
    let mut deleted_nodes = Vec::new();
    collect_subtree_ids(&target_old, &mut deleted_nodes);
    deleted_nodes.retain(|&id| id != target_id);

    let mut created_nodes = Vec::new();
    collect_subtree_ids(&replacement, &mut created_nodes);
    created_nodes.retain(|&id| id != target_id);

    let mut dirty_nodes = Vec::with_capacity(2);
    if let Some(para_id) = find_enclosing_paragraph_id(&part, index, target_id) {
        dirty_nodes.push(para_id);
    }
    dirty_nodes.push(target_id);

    let updated_part = replace_element_in_part(&part, index, target_id, replacement)?;
    commit_part_to_package(pkg, index, updated_part);

    Ok(AppliedOpSummary {
        impact: ImpactClass::TextLocal,
        dirty_nodes,
        created_nodes,
        deleted_nodes,
        touched_parts: vec![target_part.clone()],
    })
}

pub(super) fn apply_remove_equation(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target_part: &PartId,
    equation_id: NodeId,
) -> Result<AppliedOpSummary, StoreRejection> {
    let part = pkg
        .part(target_part)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    let eq = find_element_indexed(&part, index, equation_id)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    if eq.namespace != XmlNamespace::Omml
        || !matches!(eq.local_name.as_ref(), "oMath" | "oMathPara")
    {
        return Err(StoreRejection::InvalidOperation(
            "RemoveEquation target must be <m:oMath> or <m:oMathPara>".to_owned(),
        ));
    }
    if has_revision_ancestor(&part, index, equation_id) || subtree_has_revision_markup(&eq) {
        return Err(StoreRejection::TrackedChangesUnsupported);
    }
    let lock = ancestor_sdt_lock(&part, index, equation_id);
    if lock.content_locked || lock.data_bound {
        return Err(StoreRejection::ContentControlLocked);
    }

    let loc = index
        .location(equation_id)
        .ok_or(StoreRejection::NodeNotFound)?;
    let parent_id = loc.parent.ok_or(StoreRejection::NodeNotFound)?;
    let parent = find_element_indexed(&part, index, parent_id)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();

    let mut doomed = Vec::new();
    collect_subtree_ids(&eq, &mut doomed);

    let mut next_children = parent.children.to_vec();
    next_children.remove(loc.child_index);

    // Collapse parent <m:oMathPara> if removing its final <m:oMath>.
    if parent.namespace == XmlNamespace::Omml
        && parent.local_name.as_ref() == "oMathPara"
        && !next_children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .any(|e| e.namespace == XmlNamespace::Omml && e.local_name.as_ref() == "oMath")
        && let Some(gp_loc) = index.location(parent_id)
        && let Some(gp_id) = gp_loc.parent
    {
        let gp = find_element_indexed(&part, index, gp_id)
            .ok_or(StoreRejection::NodeNotFound)?
            .clone();
        doomed.push(parent_id);
        let mut gp_children = gp.children.to_vec();
        gp_children.remove(gp_loc.child_index);
        let updated_gp = gp.with_children(gp_children);
        let updated_part = replace_element_in_part(&part, index, gp_id, updated_gp)?;
        commit_part_to_package(pkg, index, updated_part);
        return Ok(AppliedOpSummary {
            impact: ImpactClass::TextLocal,
            dirty_nodes: vec![gp_id],
            created_nodes: Vec::new(),
            deleted_nodes: doomed,
            touched_parts: vec![target_part.clone()],
        });
    }

    let updated_parent = parent.with_children(next_children);
    let updated_part = replace_element_in_part(&part, index, parent_id, updated_parent)?;
    commit_part_to_package(pkg, index, updated_part);

    Ok(AppliedOpSummary {
        impact: ImpactClass::TextLocal,
        dirty_nodes: vec![parent_id],
        created_nodes: Vec::new(),
        deleted_nodes: doomed,
        touched_parts: vec![target_part.clone()],
    })
}

pub(super) fn find_fld_char_id_for_form(
    part: &OoxmlPart,
    index: &PartIndex,
    node_id: NodeId,
) -> Option<NodeId> {
    let mut cur = Some(node_id);
    for _ in 0..8 {
        let id = cur?;
        let elem = find_element_indexed(part, index, id)?;
        if elem.kind == NodeKind::FldChar && elem.wml_attr("fldCharType") == Some("begin") {
            return Some(elem.id);
        }
        cur = index.parent_of(id);
    }
    None
}

pub(super) fn ensure_legacy_form_editable<'a>(
    part: &'a OoxmlPart,
    index: &PartIndex,
    fld_char_id: NodeId,
    expected_kind_local: &str,
) -> Result<(NodeId, &'a Arc<OoxmlElement>, usize), StoreRejection> {
    let fc_id = find_fld_char_id_for_form(part, index, fld_char_id).ok_or_else(|| {
        StoreRejection::InvalidOperation("legacy form field requires <w:fldChar begin>".to_owned())
    })?;
    let fc = find_element_indexed(part, index, fc_id).ok_or(StoreRejection::NodeNotFound)?;
    if has_revision_ancestor(part, index, fc_id) || subtree_has_revision_markup(fc) {
        return Err(StoreRejection::TrackedChangesUnsupported);
    }
    let lock = ancestor_sdt_lock(part, index, fc_id);
    if lock.content_locked || lock.data_bound {
        return Err(StoreRejection::ContentControlLocked);
    }
    let ff_idx = fc
        .children
        .iter()
        .position(|c| c.as_element().is_some_and(|e| e.is_wml("ffData")))
        .ok_or_else(|| {
            StoreRejection::InvalidOperation("fldChar does not contain <w:ffData>".to_owned())
        })?;
    let ff_data = fc.children[ff_idx]
        .as_element()
        .ok_or(StoreRejection::NodeNotFound)?;
    if ff_data
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|c| c.is_wml("enabled"))
        .and_then(|c| c.wml_attr("val"))
        .is_some_and(|v| matches!(v, "0" | "false" | "off"))
    {
        return Err(StoreRejection::InvalidOperation(
            "legacy form field is disabled (<w:enabled w:val=\"0\"/>)".to_owned(),
        ));
    }
    let kind_idx = ff_data
        .children
        .iter()
        .position(|c| {
            c.as_element()
                .is_some_and(|e| e.is_wml(expected_kind_local))
        })
        .ok_or_else(|| {
            StoreRejection::InvalidOperation(format!(
                "legacy form field does not contain <w:{expected_kind_local}>"
            ))
        })?;
    Ok((fc_id, ff_data, kind_idx))
}

pub(super) fn update_complex_field_result_if_present(
    part: OoxmlPart,
    index: &mut PartIndex,
    begin_fc_id: NodeId,
    new_result: &str,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Result<(OoxmlPart, NodeId), StoreRejection> {
    let run_id = index
        .parent_of(begin_fc_id)
        .ok_or(StoreRejection::NodeNotFound)?;
    let container_id = index
        .parent_of(run_id)
        .ok_or(StoreRejection::NodeNotFound)?;
    let container =
        find_element_indexed(&part, index, container_id).ok_or(StoreRejection::NodeNotFound)?;
    let normalized =
        normalize_field_runs_if_packed(&container.children, begin_fc_id, builder, alloc);
    match find_complex_field_span(&normalized, begin_fc_id) {
        Ok(span) if span.sep_run_idx.is_some() => {
            let (next_ch, _) = replace_complex_field_result_in_children(
                &normalized,
                begin_fc_id,
                new_result,
                builder,
                alloc,
            )?;
            let updated_part = replace_element_in_part(
                &part,
                index,
                container_id,
                container.with_children(next_ch),
            )?;
            Ok((updated_part, container_id))
        }
        Ok(_) | Err(StoreRejection::NodeNotFound) => Ok((part, container_id)),
        Err(err) => Err(err),
    }
}

pub(super) fn apply_set_legacy_checkbox(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target_part: &PartId,
    fld_char_id: NodeId,
    checked: bool,
    alloc: &mut NodeIdAllocator,
) -> Result<AppliedOpSummary, StoreRejection> {
    let part = pkg
        .part(target_part)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    let (fc_id, ff_data, kind_idx) =
        ensure_legacy_form_editable(&part, index, fld_char_id, "checkBox")?;
    let ff_data = Arc::clone(ff_data);
    let cb = ff_data.children[kind_idx]
        .as_element()
        .ok_or(StoreRejection::NodeNotFound)?;
    let builder = WmlBuilder::for_part(&part);

    // CT_FFCheckBox sequence: (size | sizeAuto)?, default?, checked?
    let mut next_cb_children: Vec<OoxmlNode> = cb
        .children
        .iter()
        .filter(|n| n.as_element().is_none_or(|e| !e.is_wml("checked")))
        .cloned()
        .collect();
    next_cb_children.push(OoxmlNode::Element(builder.generic_wml(
        alloc.alloc(),
        "checked",
        vec![builder.attr("val", if checked { "1" } else { "0" })],
        Vec::new(),
    )));

    let mut next_ff_children = ff_data.children.to_vec();
    next_ff_children[kind_idx] = OoxmlNode::Element(cb.with_children(next_cb_children));
    let updated_ff = ff_data.with_children(next_ff_children);
    let updated_part = replace_element_in_part(&part, index, ff_data.id, updated_ff)?;
    let dirty_para = index
        .parent_of(fc_id)
        .and_then(|r| index.parent_of(r))
        .unwrap_or(fc_id);
    commit_part_to_package(pkg, index, updated_part);

    Ok(AppliedOpSummary {
        impact: ImpactClass::TextLocal,
        dirty_nodes: vec![dirty_para],
        created_nodes: Vec::new(),
        deleted_nodes: Vec::new(),
        touched_parts: vec![target_part.clone()],
    })
}

pub(super) fn apply_set_legacy_dropdown(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target_part: &PartId,
    fld_char_id: NodeId,
    selected_index: usize,
    alloc: &mut NodeIdAllocator,
) -> Result<AppliedOpSummary, StoreRejection> {
    let part = pkg
        .part(target_part)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    let (fc_id, ff_data, kind_idx) =
        ensure_legacy_form_editable(&part, index, fld_char_id, "ddList")?;
    let ff_data = Arc::clone(ff_data);
    let dd = ff_data.children[kind_idx]
        .as_element()
        .ok_or(StoreRejection::NodeNotFound)?;
    let entries: Vec<&str> = dd
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .filter(|e| e.is_wml("listEntry"))
        .filter_map(|e| e.wml_attr("val"))
        .collect();
    let selected_val = (*entries
        .get(selected_index)
        .ok_or(StoreRejection::OutOfBounds)?)
    .to_owned();

    let builder = WmlBuilder::for_part(&part);
    // CT_FFDDList sequence: result?, default?, listEntry*
    let mut next_dd_children = Vec::with_capacity(dd.children.len() + 1);
    next_dd_children.push(OoxmlNode::Element(builder.generic_wml(
        alloc.alloc(),
        "result",
        vec![builder.attr("val", selected_index.to_string())],
        Vec::new(),
    )));
    for ch in &dd.children {
        if ch.as_element().is_none_or(|e| !e.is_wml("result")) {
            next_dd_children.push(ch.clone());
        }
    }

    let mut next_ff_children = ff_data.children.to_vec();
    next_ff_children[kind_idx] = OoxmlNode::Element(dd.with_children(next_dd_children));
    let updated_part = replace_element_in_part(
        &part,
        index,
        ff_data.id,
        ff_data.with_children(next_ff_children),
    )?;
    let mut working_index = PartIndex::build(&updated_part);
    let (final_part, dirty_node) = update_complex_field_result_if_present(
        updated_part,
        &mut working_index,
        fc_id,
        &selected_val,
        &builder,
        alloc,
    )?;
    commit_part_to_package(pkg, index, final_part);

    Ok(AppliedOpSummary {
        impact: ImpactClass::TextLocal,
        dirty_nodes: vec![dirty_node],
        created_nodes: Vec::new(),
        deleted_nodes: Vec::new(),
        touched_parts: vec![target_part.clone()],
    })
}

pub(super) fn apply_set_text_form_field_default(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target_part: &PartId,
    fld_char_id: NodeId,
    default_text: &str,
    alloc: &mut NodeIdAllocator,
) -> Result<AppliedOpSummary, StoreRejection> {
    validate_inline_plain_text("default_text", default_text)?;
    let part = pkg
        .part(target_part)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    let (fc_id, ff_data, kind_idx) =
        ensure_legacy_form_editable(&part, index, fld_char_id, "textInput")?;
    let ff_data = Arc::clone(ff_data);
    let ti = ff_data.children[kind_idx]
        .as_element()
        .ok_or(StoreRejection::NodeNotFound)?;

    if let Some(max_len) = ti
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml("maxLength"))
        .and_then(|e| e.wml_attr("val"))
        .and_then(|v| parse_i32_bytes(v.as_bytes()))
        && max_len > 0
        && default_text.chars().count() > usize::try_from(max_len).unwrap_or(usize::MAX)
    {
        return Err(StoreRejection::InvalidArgs(format!(
            "default_text exceeds textInput maxLength {max_len}"
        )));
    }

    let builder = WmlBuilder::for_part(&part);
    // CT_FFTextInput sequence: type?, default?, maxLength?, format?
    let mut next_ti_children: Vec<OoxmlNode> = ti
        .children
        .iter()
        .filter(|c| c.as_element().is_none_or(|e| !e.is_wml("default")))
        .cloned()
        .collect();
    let default_elem = builder.generic_wml(
        alloc.alloc(),
        "default",
        vec![builder.attr("val", default_text)],
        Vec::new(),
    );
    let insert_idx = usize::from(
        next_ti_children
            .first()
            .and_then(OoxmlNode::as_element)
            .is_some_and(|e| e.is_wml("type")),
    );
    next_ti_children.insert(insert_idx, OoxmlNode::Element(default_elem));

    let mut next_ff_children = ff_data.children.to_vec();
    next_ff_children[kind_idx] = OoxmlNode::Element(ti.with_children(next_ti_children));
    let updated_part = replace_element_in_part(
        &part,
        index,
        ff_data.id,
        ff_data.with_children(next_ff_children),
    )?;
    let mut working_index = PartIndex::build(&updated_part);
    let (final_part, dirty_node) = update_complex_field_result_if_present(
        updated_part,
        &mut working_index,
        fc_id,
        default_text,
        &builder,
        alloc,
    )?;
    commit_part_to_package(pkg, index, final_part);

    Ok(AppliedOpSummary {
        impact: ImpactClass::TextLocal,
        dirty_nodes: vec![dirty_node],
        created_nodes: Vec::new(),
        deleted_nodes: Vec::new(),
        touched_parts: vec![target_part.clone()],
    })
}

pub(super) fn validate_legacy_text_input(
    default_text: Option<&str>,
    max_length: Option<u16>,
    format: Option<&str>,
    text_type: Option<&str>,
) -> Result<(), StoreRejection> {
    if let Some(max_len) = max_length
        && (max_len == 0 || max_len > MAX_LEGACY_TEXT_MAX_LENGTH)
    {
        return Err(StoreRejection::InvalidArgs(format!(
            "legacy textInput max_length must be in 1..={MAX_LEGACY_TEXT_MAX_LENGTH}"
        )));
    }
    if let Some(def) = default_text {
        validate_inline_text_value("legacy textInput default_text", def)?;
        if let Some(max_len) = max_length
            && def.chars().count() > usize::from(max_len)
        {
            return Err(StoreRejection::InvalidArgs(format!(
                "legacy textInput default_text exceeds max_length {max_len}"
            )));
        }
    }
    if let Some(fmt) = format {
        validate_non_empty_xml("legacy textInput format", fmt)?;
        validate_inline_text_value("legacy textInput format", fmt)?;
    }
    if let Some(tt) = text_type
        && !matches!(
            tt,
            "regular" | "number" | "date" | "currentDate" | "currentTime" | "calculation"
        )
    {
        return Err(StoreRejection::InvalidArgs(format!(
            "unsupported legacy textInput type `{tt}`"
        )));
    }
    Ok(())
}

pub(super) fn validate_legacy_dropdown(
    entries: &[String],
    selected_index: usize,
) -> Result<(), StoreRejection> {
    if entries.is_empty() {
        return Err(StoreRejection::InvalidArgs(
            "legacy ddList requires at least one entry".to_owned(),
        ));
    }
    if entries.len() > MAX_LEGACY_DROPDOWN_ENTRIES {
        return Err(StoreRejection::InvalidArgs(format!(
            "legacy ddList entries exceed {MAX_LEGACY_DROPDOWN_ENTRIES}"
        )));
    }
    if selected_index >= entries.len() {
        return Err(StoreRejection::OutOfBounds);
    }
    for entry in entries {
        validate_non_empty_xml("legacy ddList entry", entry)?;
        validate_inline_text_value("legacy ddList entry", entry)?;
    }
    Ok(())
}

pub(super) fn validate_legacy_form_field_spec(
    spec: &LegacyFormFieldSpec,
) -> Result<(), StoreRejection> {
    if let Some(name) = spec.name.as_deref() {
        validate_non_empty_xml("legacy form field name", name)?;
        validate_inline_text_value("legacy form field name", name)?;
        if name.len() > 64 {
            return Err(StoreRejection::InvalidArgs(
                "legacy form field name exceeds 64 bytes".to_owned(),
            ));
        }
    }
    if let Some(help) = spec.help_text.as_deref() {
        validate_inline_text_value("legacy form field help_text", help)?;
        if help.len() > 255 {
            return Err(StoreRejection::InvalidArgs(
                "legacy form field help_text exceeds 255 bytes".to_owned(),
            ));
        }
    }
    if let Some(status) = spec.status_text.as_deref() {
        validate_inline_text_value("legacy form field status_text", status)?;
        if status.len() > 138 {
            return Err(StoreRejection::InvalidArgs(
                "legacy form field status_text exceeds 138 bytes".to_owned(),
            ));
        }
    }
    match &spec.kind {
        LegacyFormFieldKind::TextInput {
            default_text,
            max_length,
            format,
            text_type,
        } => validate_legacy_text_input(
            default_text.as_deref(),
            *max_length,
            format.as_deref(),
            text_type.as_deref(),
        ),
        LegacyFormFieldKind::CheckBox { size_half_pt, .. } => {
            if let Some(sz) = size_half_pt
                && (*sz < 2 || *sz > 3_168)
            {
                return Err(StoreRejection::InvalidArgs(
                    "legacy checkBox size_half_pt must be in 2..=3168".to_owned(),
                ));
            }
            Ok(())
        }
        LegacyFormFieldKind::DropDown {
            entries,
            selected_index,
        } => validate_legacy_dropdown(entries, *selected_index),
    }
}
