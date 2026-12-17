use super::{
    AppliedOpSummary, Arc, BTreeMap, ContentControlKind, ContentControlSummary,
    ContentControlValue, DataBindingSpec, FormValidationRule, InsertSdtArgs, MAX_INLINE_DEPTH,
    MAX_SDT_WALK_DEPTH, NodeId, NodeIdAllocator, NodeKind, OoxmlElement, OoxmlNode, OoxmlPackage,
    OoxmlPart, OoxmlSignatureProvider, PartId, PartIndex, ResolvedBindingTargets,
    ResolvedDataBinding, SdtContentUpdate, SdtPropsUpdateArgs, SdtTypeTag, StoreRejection,
    TreeDocOp, WmlBuilder, XPathTarget, XmlNamespace, apply_duplicate_repeating_section_item,
    apply_insert_content_control_block, apply_insert_content_control_inline,
    apply_insert_repeating_section_item, apply_remove_content_control,
    apply_remove_repeating_section_item, apply_reorder_repeating_section_item,
    apply_set_content_control_properties, apply_set_content_control_value,
    build_updated_sdt_content, classify_sdt_type, clear_showing_plc_hdr, elem_utf16_len,
    evaluate_xpath_targets, find_element_indexed, find_picture_alt_in_elem, find_sdt_pr,
    is_non_form_gallery_sdt, is_ppr, is_signature_sdt, is_skipped_inline,
    is_transparent_inline_wrapper, parse_data_binding, parse_prefix_mappings, parse_sdt_form_props,
    parse_xpath, project_final_paragraph_text, read_placeholder_text, read_sdt_kind_and_meta,
    resolve_custom_xml_parts, resolve_dropdown_display, sdt_contains_picture_blip,
    sdt_content_index, set_or_clear_showing_plc_hdr, update_checkbox_pr, update_date_pr_full_date,
    validate_form_field_value, validate_insert_sdt_args,
};

pub(super) fn elem_has_block_children(elem: &OoxmlElement) -> bool {
    elem.children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .any(|c| {
            matches!(
                c.kind,
                NodeKind::Paragraph | NodeKind::Table | NodeKind::TableRow | NodeKind::TableCell
            ) || (c.kind == NodeKind::ContentControl
                && sdt_content_index(c)
                    .and_then(|i| c.children[i].as_element())
                    .is_some_and(|sc| elem_has_block_children(sc)))
        })
}

pub(super) fn collect_sdt_content_text(elem: &OoxmlElement, depth: usize, out: &mut String) {
    if depth > 24 {
        return;
    }
    if !elem_has_block_children(elem) {
        let inline_txt = project_final_paragraph_text(elem);
        if !inline_txt.is_empty() {
            out.push_str(&inline_txt);
        }
        return;
    }
    for ch in elem.children.iter().filter_map(OoxmlNode::as_element) {
        match ch.kind {
            NodeKind::Paragraph => {
                let txt = project_final_paragraph_text(ch);
                if !out.is_empty() {
                    out.push('\n');
                }
                out.push_str(&txt);
            }
            NodeKind::ContentControl => {
                if let Some(ci) = sdt_content_index(ch)
                    && let Some(sc) = ch.children[ci].as_element()
                {
                    collect_sdt_content_text(sc, depth + 1, out);
                }
            }
            NodeKind::Table | NodeKind::TableRow | NodeKind::TableCell => {
                collect_sdt_content_text(ch, depth + 1, out);
            }
            _ => {}
        }
    }
}

/// Extracts plain display text from either an inline or block `<w:sdt>`.
pub(crate) fn extract_sdt_display_text(sdt: &OoxmlElement) -> String {
    let Some(content_elem) = sdt_content_index(sdt).and_then(|i| sdt.children[i].as_element())
    else {
        return String::new();
    };
    let mut out = String::new();
    collect_sdt_content_text(content_elem, 0, &mut out);
    out
}

pub(super) fn summarize_sdt_element(
    part_id: &PartId,
    sdt: &OoxmlElement,
    in_table_cell: bool,
    document_order: usize,
) -> ContentControlSummary {
    let props = parse_sdt_form_props(sdt);
    let (kind, full_date) = read_sdt_kind_and_meta(sdt);
    let pr = find_sdt_pr(sdt).map(|(_, p)| p);
    let alias = pr.and_then(|p| {
        p.children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|e| e.is_wml("alias"))
            .and_then(|e| e.wml_attr("val"))
            .map(str::to_owned)
    });
    let tag = pr.and_then(|p| {
        p.children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|e| e.is_wml("tag"))
            .and_then(|e| e.wml_attr("val"))
            .map(str::to_owned)
    });

    let content_elem = sdt_content_index(sdt).and_then(|i| sdt.children[i].as_element());
    let raw_text = extract_sdt_display_text(sdt);
    let has_picture = content_elem.is_some_and(|c| sdt_contains_picture_blip(c, 0));
    let picture_alt = if matches!(kind, ContentControlKind::Picture) {
        content_elem.and_then(|c| find_picture_alt_in_elem(c, 0))
    } else {
        None
    };
    let current_value = if props.showing_placeholder {
        String::new()
    } else {
        raw_text
    };
    let effective_val: &str = match &kind {
        ContentControlKind::Checkbox { checked } => {
            if *checked {
                "true"
            } else {
                ""
            }
        }
        ContentControlKind::Picture => {
            if has_picture {
                "image"
            } else {
                ""
            }
        }
        _ => current_value.as_str(),
    };
    let validation_error = if props.required || props.validation.is_some() {
        let rule = props
            .validation
            .as_ref()
            .unwrap_or(&FormValidationRule::None);
        validate_form_field_value(rule, props.required, effective_val).err()
    } else {
        None
    };

    ContentControlSummary {
        sdt_id: sdt.id,
        part_id: part_id.clone(),
        kind,
        alias,
        tag,
        lock: props.lock,
        placeholder: props.placeholder,
        showing_placeholder: props.showing_placeholder,
        tab_index: props.tab_index,
        required: props.required,
        validation: props.validation,
        current_value,
        full_date,
        picture_alt,
        validation_error,
        in_table_cell,
        document_order,
    }
}

pub(super) fn is_story_part_for_forms(part_id: &PartId, main_id: &PartId) -> bool {
    if part_id == main_id {
        return true;
    }
    let s = part_id.as_str();
    let Some(name) = s.strip_prefix("word/") else {
        return false;
    };
    name.ends_with(".xml")
        && (name.starts_with("header")
            || name.starts_with("footer")
            || name == "footnotes.xml"
            || name == "endnotes.xml")
}

pub(super) fn collect_sdts_in_element(
    part_id: &PartId,
    elem: &OoxmlElement,
    in_table_cell: bool,
    depth: usize,
    out: &mut Vec<ContentControlSummary>,
) {
    if depth > MAX_SDT_WALK_DEPTH {
        return;
    }
    if matches!(
        elem.kind,
        NodeKind::RevisionDelete | NodeKind::RevisionMoveFrom
    ) || elem.is_wml("del")
        || elem.is_wml("moveFrom")
    {
        return;
    }
    let next_tc = in_table_cell || elem.kind == NodeKind::TableCell || elem.is_wml("tc");
    if elem.kind == NodeKind::ContentControl
        && !is_signature_sdt(elem)
        && !is_non_form_gallery_sdt(elem)
    {
        let order = out.len();
        out.push(summarize_sdt_element(part_id, elem, next_tc, order));
    }
    for child in &elem.children {
        if let Some(ce) = child.as_element() {
            collect_sdts_in_element(part_id, ce, next_tc, depth + 1, out);
        }
    }
}

/// Lists all content controls across story parts (including controls inside table cells),
/// sorted by explicit `tabIndex` ascending and then document traversal order.
#[must_use]
pub fn list_document_content_controls(pkg: &OoxmlPackage) -> Vec<ContentControlSummary> {
    let mut out = Vec::new();
    let main_id = pkg.main_part_id();
    let main_part = pkg.main_part();
    collect_sdts_in_element(main_id, &main_part.root, false, 0, &mut out);
    for (part_id, part) in pkg.parts() {
        if part_id != main_id && is_story_part_for_forms(part_id, main_id) {
            collect_sdts_in_element(part_id, &part.root, false, 0, &mut out);
        }
    }
    out.sort_by_key(|s| {
        (
            s.tab_index.is_none(),
            s.tab_index.unwrap_or(0),
            s.document_order,
        )
    });
    out
}

pub(super) fn find_inline_sdt_in_children(
    children: &[OoxmlNode],
    base_utf16: usize,
    target_utf16: usize,
    depth: usize,
) -> Option<NodeId> {
    if depth > MAX_INLINE_DEPTH {
        return None;
    }
    let mut cursor = base_utf16;
    let mut boundary_match = None;
    for child in children {
        let Some(ce) = child.as_element() else {
            continue;
        };
        if is_skipped_inline(ce) || is_ppr(ce) {
            continue;
        }
        let len = elem_utf16_len(ce);
        let c_start = cursor;
        let c_end = c_start + len;
        cursor = c_end;
        let is_sdt =
            (ce.kind == NodeKind::ContentControl || ce.is_wml("sdt")) && !is_signature_sdt(ce);
        if is_sdt {
            if let Some(idx) = sdt_content_index(ce)
                && let Some(content) = ce.children[idx].as_element()
                && let Some(inner) =
                    find_inline_sdt_in_children(&content.children, c_start, target_utf16, depth + 1)
            {
                return Some(inner);
            }
            if target_utf16 >= c_start && target_utf16 < c_end {
                return Some(ce.id);
            }
            if target_utf16 == c_end {
                boundary_match = Some(ce.id);
            }
        } else if is_transparent_inline_wrapper(ce)
            && target_utf16 >= c_start
            && target_utf16 <= c_end
            && let Some(found) =
                find_inline_sdt_in_children(&ce.children, c_start, target_utf16, depth + 1)
        {
            return Some(found);
        }
    }
    boundary_match
}

/// Returns the innermost inline `<w:sdt>` `NodeId` inside `paragraph` enclosing `utf16_offset`.
#[must_use]
pub fn inline_sdt_at_utf16(paragraph: &OoxmlElement, utf16_offset: usize) -> Option<NodeId> {
    find_inline_sdt_in_children(&paragraph.children, 0, utf16_offset, 0)
}

pub(super) fn find_inline_sdt_start_in_children(
    children: &[OoxmlNode],
    base_utf16: usize,
    target_sdt_id: NodeId,
    depth: usize,
) -> Option<usize> {
    if depth > MAX_INLINE_DEPTH {
        return None;
    }
    let mut cursor = base_utf16;
    for child in children {
        let Some(ce) = child.as_element() else {
            continue;
        };
        if is_skipped_inline(ce) || is_ppr(ce) {
            continue;
        }
        let len = elem_utf16_len(ce);
        let c_start = cursor;
        cursor += len;
        if (ce.kind == NodeKind::ContentControl || ce.is_wml("sdt")) && ce.id == target_sdt_id {
            return Some(c_start);
        }
        let nested_children = if ce.kind == NodeKind::ContentControl || ce.is_wml("sdt") {
            sdt_content_index(ce)
                .and_then(|idx| ce.children[idx].as_element())
                .map(|c| &c.children[..])
        } else if is_transparent_inline_wrapper(ce) {
            Some(&ce.children[..])
        } else {
            None
        };
        if let Some(sub) = nested_children
            && let Some(found) =
                find_inline_sdt_start_in_children(sub, c_start, target_sdt_id, depth + 1)
        {
            return Some(found);
        }
    }
    None
}

/// Returns the starting UTF-16 offset of inline `sdt_id` inside `paragraph`, if present.
#[must_use]
pub fn inline_sdt_start_utf16(paragraph: &OoxmlElement, sdt_id: NodeId) -> Option<usize> {
    find_inline_sdt_start_in_children(&paragraph.children, 0, sdt_id, 0)
}

/// Applies an SDT [`TreeDocOp`] while authorizing Signature Line SDT access against
/// an optional [`OoxmlSignatureProvider`].
pub fn apply_sdt_op_with_signature_provider(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target_part: &PartId,
    op: &TreeDocOp,
    alloc: &mut NodeIdAllocator,
    signature_provider: Option<&dyn OoxmlSignatureProvider>,
) -> Result<(), StoreRejection> {
    apply_sdt_op_inner(pkg, index, target_part, op, alloc, signature_provider).map(|_| ())
}

pub(crate) fn apply_sdt_op_inner(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target_part: &PartId,
    op: &TreeDocOp,
    alloc: &mut NodeIdAllocator,
    signature_provider: Option<&dyn OoxmlSignatureProvider>,
) -> Result<AppliedOpSummary, StoreRejection> {
    match op {
        TreeDocOp::InsertContentControl {
            anchor_id,
            range,
            kind,
            alias,
            tag,
            lock,
            insert_after,
            placeholder,
            tab_index,
            required,
            validation,
        } => {
            let args = InsertSdtArgs {
                anchor_id: *anchor_id,
                range: *range,
                kind,
                alias: alias.as_deref(),
                tag: tag.as_deref(),
                lock: *lock,
                insert_after: *insert_after,
                placeholder: placeholder.as_deref(),
                tab_index: *tab_index,
                required: *required,
                validation: validation.as_ref(),
                signature_provider,
            };
            validate_insert_sdt_args(&args)?;
            match args.range {
                Some((start, end)) => apply_insert_content_control_inline(
                    pkg,
                    index,
                    target_part,
                    &args,
                    start,
                    end,
                    alloc,
                ),
                None => apply_insert_content_control_block(pkg, index, target_part, &args, alloc),
            }
        }
        TreeDocOp::SetContentControlValue { sdt_id, value } => apply_set_content_control_value(
            pkg,
            index,
            target_part,
            *sdt_id,
            value,
            alloc,
            signature_provider,
        ),
        TreeDocOp::SetContentControlProperties {
            sdt_id,
            alias,
            tag,
            lock,
            placeholder,
            tab_index,
            required,
            validation,
            kind,
        } => apply_set_content_control_properties(
            pkg,
            index,
            target_part,
            &SdtPropsUpdateArgs {
                sdt_id: *sdt_id,
                alias: alias.as_ref(),
                tag: tag.as_ref(),
                lock: *lock,
                placeholder: placeholder.as_ref(),
                tab_index: tab_index.as_ref(),
                required: *required,
                validation: validation.as_ref(),
                kind: kind.as_ref(),
                signature_provider,
            },
            alloc,
        ),
        TreeDocOp::RemoveContentControl {
            sdt_id,
            keep_content,
        } => apply_remove_content_control(
            pkg,
            index,
            target_part,
            *sdt_id,
            *keep_content,
            signature_provider,
        ),
        TreeDocOp::InsertRepeatingSectionItem {
            repeating_section_id,
            index: insert_index,
        } => apply_insert_repeating_section_item(
            pkg,
            index,
            target_part,
            *repeating_section_id,
            *insert_index,
            alloc,
        ),
        TreeDocOp::DuplicateRepeatingSectionItem {
            item_sdt_id,
            insert_after,
        } => apply_duplicate_repeating_section_item(
            pkg,
            index,
            target_part,
            *item_sdt_id,
            *insert_after,
            alloc,
        ),
        TreeDocOp::RemoveRepeatingSectionItem { item_sdt_id } => {
            apply_remove_repeating_section_item(pkg, index, target_part, *item_sdt_id)
        }
        TreeDocOp::ReorderRepeatingSectionItem {
            item_sdt_id,
            target_index,
        } => apply_reorder_repeating_section_item(
            pkg,
            index,
            target_part,
            *item_sdt_id,
            *target_index,
        ),
        _ => Err(StoreRejection::InvalidOperation(
            "unexpected non-SDT op in apply_sdt_op".to_owned(),
        )),
    }
}

pub(crate) fn sdt_has_w15_kind(sdt: &OoxmlElement, local: &str) -> bool {
    find_sdt_pr(sdt).is_some_and(|(_, pr)| {
        pr.children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .any(|c| c.namespace == XmlNamespace::W15 && c.local_name.as_ref() == local)
    })
}

pub(super) fn repeating_item_ordinal_in_section(
    section_sdt: &OoxmlElement,
    item_id: NodeId,
) -> Option<usize> {
    let content_idx = sdt_content_index(section_sdt)?;
    let content = section_sdt.children[content_idx].as_element()?;
    let mut ordinal = 0usize;
    for ch in &content.children {
        let Some(ce) = ch.as_element() else {
            continue;
        };
        if ce.kind == NodeKind::ContentControl && sdt_has_w15_kind(ce, "repeatingSectionItem") {
            if ce.id == item_id {
                return Some(ordinal);
            }
            ordinal += 1;
        }
    }
    None
}

pub(super) fn enclosing_repeating_context(
    pkg: &OoxmlPackage,
    part: &OoxmlPart,
    index: &PartIndex,
    sdt_id: NodeId,
) -> Option<(PartId, Vec<usize>)> {
    let mut cur = index.parent_of(sdt_id);
    let mut item_id: Option<NodeId> = None;
    for _ in 0..MAX_SDT_WALK_DEPTH {
        let pid = cur?;
        let elem = find_element_indexed(part, index, pid)?;
        if elem.kind == NodeKind::ContentControl {
            if item_id.is_none() && sdt_has_w15_kind(elem, "repeatingSectionItem") {
                item_id = Some(elem.id);
            } else if let Some(iid) = item_id
                && sdt_has_w15_kind(elem, "repeatingSection")
                && let Some(ord) = repeating_item_ordinal_in_section(elem, iid)
                && let Some(db) = parse_data_binding(elem)
                && let Some((cx_id, targets, _, _)) = resolve_binding_spec(pkg, &db, None)
                && let Some(XPathTarget::Element(path)) = targets.into_iter().nth(ord)
            {
                return Some((cx_id, path));
            }
        }
        cur = index.parent_of(pid);
    }
    None
}

pub(super) fn resolve_binding_spec(
    pkg: &OoxmlPackage,
    db: &DataBindingSpec,
    context: Option<&(PartId, Vec<usize>)>,
) -> Option<ResolvedBindingTargets> {
    let expr = parse_xpath(&db.xpath).ok()?;
    let prefixes = match db.prefix_mappings.as_deref() {
        Some(raw) => parse_prefix_mappings(raw).ok()?,
        None => BTreeMap::new(),
    };
    let candidates = if let Some((ctx_part, _)) = context.filter(|_| !expr.absolute) {
        vec![ctx_part.clone()]
    } else {
        resolve_custom_xml_parts(pkg, db.store_item_id.as_deref())
    };
    let ctx_path = context
        .filter(|_| !expr.absolute)
        .map(|(_, p)| p.as_slice());
    for part_id in candidates {
        let Some(cx_part) = pkg.part(&part_id) else {
            continue;
        };
        if let Ok(targets) = evaluate_xpath_targets(cx_part, &expr, &prefixes, ctx_path)
            && !targets.is_empty()
        {
            return Some((part_id, targets, expr, prefixes));
        }
    }
    None
}

pub(super) fn resolve_sdt_binding_target(
    pkg: &OoxmlPackage,
    part: &OoxmlPart,
    index: &PartIndex,
    sdt_id: NodeId,
) -> Option<ResolvedDataBinding> {
    let sdt = find_element_indexed(part, index, sdt_id)?;
    let db = parse_data_binding(sdt)?;
    let rep_ctx = enclosing_repeating_context(pkg, part, index, sdt_id);
    let (cx_id, targets, expr, prefixes) = resolve_binding_spec(pkg, &db, rep_ctx.as_ref())?;
    let target = targets.into_iter().next()?;
    let context_path = rep_ctx.filter(|_| !expr.absolute).map(|(_, p)| p);
    Some(ResolvedDataBinding {
        custom_xml_part_id: cx_id,
        target,
        expr,
        prefixes,
        context_path,
    })
}

/// Returns `true` when `sdt_id` in `part` has a `<w:dataBinding>` that resolves in `pkg`.
pub(crate) fn sdt_binding_is_resolvable(
    pkg: &OoxmlPackage,
    part: &OoxmlPart,
    index: &PartIndex,
    sdt_id: NodeId,
) -> bool {
    resolve_sdt_binding_target(pkg, part, index, sdt_id).is_some()
}

/// Returns `true` when any enclosing non-repeating `dataBinding` SDT around `node_id` resolves in `pkg`.
pub(crate) fn ancestor_data_bound_sdt_resolvable(
    pkg: &OoxmlPackage,
    part: &OoxmlPart,
    index: &PartIndex,
    node_id: NodeId,
) -> bool {
    let mut cur = index.parent_of(node_id);
    for _ in 0..MAX_SDT_WALK_DEPTH {
        let Some(pid) = cur else {
            break;
        };
        if let Some(elem) = find_element_indexed(part, index, pid)
            && elem.kind == NodeKind::ContentControl
            && !sdt_has_w15_kind(elem, "repeatingSection")
            && parse_data_binding(elem).is_some()
        {
            return resolve_sdt_binding_target(pkg, part, index, pid).is_some();
        }
        cur = index.parent_of(pid);
    }
    false
}

pub(super) fn bound_xml_string_for_value(
    value: &ContentControlValue,
    show_ph_after: bool,
    display_text: &str,
    binding: &ResolvedDataBinding,
) -> String {
    match value {
        ContentControlValue::Checkbox(checked) => {
            let prefer_numeric = matches!(&binding.target, XPathTarget::Element(_));
            let _ = prefer_numeric;
            if *checked {
                "true".to_owned()
            } else {
                "false".to_owned()
            }
        }
        ContentControlValue::Date {
            full_date,
            display_text: dt,
        } => full_date.clone().unwrap_or_else(|| dt.clone()),
        ContentControlValue::ListValue(raw) => raw.clone(),
        ContentControlValue::Text(raw) => {
            if show_ph_after {
                String::new()
            } else {
                raw.clone()
            }
        }
        _ => display_text.to_owned(),
    }
}

pub(super) fn apply_xml_value_to_sdt_element(
    part: &OoxmlPart,
    index: &PartIndex,
    sdt: &Arc<OoxmlElement>,
    xml_val: &str,
    alloc: &mut NodeIdAllocator,
) -> Result<Option<Arc<OoxmlElement>>, StoreRejection> {
    let Some(content_idx) = sdt_content_index(sdt) else {
        return Ok(None);
    };
    let Some(content) = sdt.children[content_idx].as_element() else {
        return Ok(None);
    };
    let builder = WmlBuilder::for_part(part);
    let pr_pair = find_sdt_pr(sdt);
    let sdt_type = classify_sdt_type(pr_pair.map(|(_, e)| e));
    let mut next_children = sdt.children.to_vec();
    let (display_text, allow_newlines, show_ph) = match sdt_type {
        SdtTypeTag::Checkbox => {
            let checked = matches!(xml_val.trim().to_ascii_lowercase().as_str(), "1" | "true");
            if let Some((pr_idx, pr_elem)) = pr_pair {
                let (updated_pr, glyph) =
                    update_checkbox_pr(&clear_showing_plc_hdr(pr_elem), checked, alloc);
                next_children[pr_idx] = OoxmlNode::Element(updated_pr);
                (glyph, false, false)
            } else {
                return Ok(None);
            }
        }
        SdtTypeTag::DropDown { combo_box } => {
            if let Some((pr_idx, pr_elem)) = pr_pair {
                let disp = resolve_dropdown_display(pr_elem, combo_box, xml_val)
                    .unwrap_or_else(|_| xml_val.to_owned());
                next_children[pr_idx] = OoxmlNode::Element(clear_showing_plc_hdr(pr_elem));
                (disp, false, false)
            } else {
                return Ok(None);
            }
        }
        SdtTypeTag::Date => {
            if let Some((pr_idx, pr_elem)) = pr_pair {
                let fd = (!xml_val.trim().is_empty()).then_some(xml_val);
                let updated_pr =
                    update_date_pr_full_date(&clear_showing_plc_hdr(pr_elem), fd, &builder)?;
                next_children[pr_idx] = OoxmlNode::Element(updated_pr);
            }
            (xml_val.to_owned(), false, false)
        }
        SdtTypeTag::RichText => {
            let ph = pr_pair.and_then(|(_, pr)| read_placeholder_text(pr));
            if xml_val.is_empty()
                && let Some(ph_text) = ph
            {
                (ph_text, true, true)
            } else {
                (xml_val.to_owned(), true, false)
            }
        }
        SdtTypeTag::PlainText => {
            let ph = pr_pair.and_then(|(_, pr)| read_placeholder_text(pr));
            if xml_val.is_empty()
                && let Some(ph_text) = ph
            {
                (ph_text, false, true)
            } else {
                (xml_val.to_owned(), false, false)
            }
        }
        SdtTypeTag::Picture | SdtTypeTag::Gallery => return Ok(None),
    };

    if matches!(sdt_type, SdtTypeTag::PlainText | SdtTypeTag::RichText)
        && let Some((pr_idx, pr_elem)) = pr_pair
    {
        next_children[pr_idx] = OoxmlNode::Element(set_or_clear_showing_plc_hdr(
            pr_elem, show_ph, &builder, alloc,
        ));
    }

    let sanitized_disp = if !allow_newlines && display_text.contains(['\n', '\r']) {
        display_text.replace(['\r', '\n'], " ")
    } else {
        display_text
    };
    let (updated_content, _) = build_updated_sdt_content(
        part,
        index,
        &SdtContentUpdate {
            sdt,
            content,
            value_text: &sanitized_disp,
            allow_newlines,
        },
        &builder,
        alloc,
    )?;
    next_children[content_idx] = OoxmlNode::Element(updated_content);
    Ok(Some(sdt.with_children(next_children)))
}

pub(super) fn collect_bound_sdt_ids(elem: &OoxmlElement, depth: usize, out: &mut Vec<NodeId>) {
    if depth > MAX_SDT_WALK_DEPTH {
        return;
    }
    if elem.kind == NodeKind::ContentControl
        && !sdt_has_w15_kind(elem, "repeatingSection")
        && parse_data_binding(elem).is_some()
    {
        out.push(elem.id);
    }
    for ch in &elem.children {
        if let Some(ce) = ch.as_element() {
            collect_bound_sdt_ids(ce, depth + 1, out);
        }
    }
}
