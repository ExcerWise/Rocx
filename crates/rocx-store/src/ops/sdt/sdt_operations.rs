use super::{
    AppliedOpSummary, Arc, ContentControlKind, FormValidationRule, ImpactClass,
    InlineInsertOptions, InsertSdtArgs, MAX_INLINE_DEPTH, MAX_SDT_WALK_DEPTH, NodeId,
    NodeIdAllocator, NodeKind, OoxmlElement, OoxmlNode, OoxmlPackage, OoxmlPart,
    OoxmlSignatureProvider, PartId, PartIndex, ROCX_EXT_NS, SdtContentUpdate, SdtPrBuildArgs,
    SdtTypeTag, StoreRejection, WmlBuilder, WrapSdtTarget, XmlNamespace, ancestor_sdt_lock,
    authorize_signature_sdt_provider, build_sdt_pr, check_field_balance_for_range,
    check_nested_sdt_elem, check_transparent_wrapper_elem, clone_subtree_fresh_ids,
    collect_subtree_ids, commit_part_to_package, default_inline_nodes_for_kind, elem_utf16_len,
    ensure_ns_bindings_if_absent, find_element_indexed, find_ppr, find_rpr, has_revision_ancestor,
    insert_inline_nodes_at_offset, is_ppr, is_run_like, is_signature_sdt, is_skipped_inline,
    is_transparent_inline_wrapper, is_valid_block_container, is_valid_xml_text,
    kind_accepts_initial_placeholder, replace_element_in_part, require_paragraph_editable,
    sdt_content_index, split_paragraph_runs_at, validate_form_rule_definition,
    validate_inline_plain_text, validate_non_empty_xml, validate_sdt_kind_inputs,
};

pub(super) fn check_sdt_non_overlapping(
    children: &[OoxmlNode],
    q_start: usize,
    q_end: usize,
    cursor: &mut usize,
    depth: usize,
) -> Result<(), StoreRejection> {
    if depth > MAX_INLINE_DEPTH {
        return Ok(());
    }
    for child in children {
        let Some(ce) = child.as_element() else {
            continue;
        };
        if is_skipped_inline(ce) || is_ppr(ce) {
            continue;
        }
        let len = elem_utf16_len(ce);
        let c_start = *cursor;
        let c_end = c_start + len;
        if ce.kind == NodeKind::ContentControl || ce.is_wml("sdt") {
            check_nested_sdt_elem(ce, q_start, q_end, c_start, c_end, depth)?;
        } else if is_transparent_inline_wrapper(ce) {
            check_transparent_wrapper_elem(ce, q_start, q_end, c_start, c_end, depth)?;
        } else if (ce.kind == NodeKind::Hyperlink || ce.is_wml("hyperlink"))
            && q_start < c_end
            && q_end > c_start
        {
            return Err(StoreRejection::InvalidOperation(
                "cannot wrap a range inside or crossing a hyperlink in an inline SDT".to_owned(),
            ));
        }
        *cursor = c_end;
    }
    Ok(())
}

pub(super) fn wrap_children_with_sdt(
    children: &[OoxmlNode],
    target: &WrapSdtTarget<'_>,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
    depth: usize,
) -> Result<(Vec<OoxmlNode>, bool), StoreRejection> {
    let q_start = target.q_start;
    let q_end = target.q_end;
    let sdt_id = target.sdt_id;
    let sdt_pr = target.sdt_pr;
    if depth > MAX_INLINE_DEPTH {
        return Ok((children.to_vec(), false));
    }
    let mut cursor = 0usize;
    let mut before = Vec::new();
    let mut wrapped = Vec::new();
    let mut after = Vec::new();
    let mut inside = false;

    for child in children {
        let Some(ce) = child.as_element() else {
            if inside {
                wrapped.push(child.clone());
            } else {
                before.push(child.clone());
            }
            continue;
        };
        if is_ppr(ce) {
            before.push(child.clone());
            continue;
        }
        let len = elem_utf16_len(ce);
        let c_start = cursor;
        let c_end = c_start + len;
        if len > 0
            && q_start >= c_start
            && q_end <= c_end
            && (ce.kind == NodeKind::ContentControl || ce.is_wml("sdt"))
            && !(q_start == c_start && q_end == c_end)
            && let Some(idx) = sdt_content_index(ce)
            && let Some(content) = ce.children[idx].as_element()
        {
            let (nested, did) = wrap_children_with_sdt(
                &content.children,
                &WrapSdtTarget {
                    q_start: q_start - c_start,
                    q_end: q_end - c_start,
                    sdt_id,
                    sdt_pr,
                },
                builder,
                alloc,
                depth + 1,
            )?;
            if did {
                let mut out = before;
                let mut next_sdt = ce.children.to_vec();
                next_sdt[idx] = OoxmlNode::Element(content.with_children(nested));
                out.push(OoxmlNode::Element(ce.with_children(next_sdt)));
                let rem = children
                    .iter()
                    .position(|n| n.as_element().is_some_and(|e| e.id == ce.id))
                    .map_or(children.len(), |i| i + 1);
                out.extend(children[rem..].iter().cloned());
                return Ok((out, true));
            }
        } else if len > 0
            && q_start >= c_start
            && q_end <= c_end
            && is_transparent_inline_wrapper(ce)
            && !(q_start == c_start && q_end == c_end)
        {
            let (nested, did) = wrap_children_with_sdt(
                &ce.children,
                &WrapSdtTarget {
                    q_start: q_start - c_start,
                    q_end: q_end - c_start,
                    sdt_id,
                    sdt_pr,
                },
                builder,
                alloc,
                depth + 1,
            )?;
            if did {
                let mut out = before;
                out.push(OoxmlNode::Element(ce.with_children(nested)));
                let rem = children
                    .iter()
                    .position(|n| n.as_element().is_some_and(|e| e.id == ce.id))
                    .map_or(children.len(), |i| i + 1);
                out.extend(children[rem..].iter().cloned());
                return Ok((out, true));
            }
        }

        if len == 0 {
            if inside && c_start < q_end {
                wrapped.push(child.clone());
            } else if c_end <= q_start && !inside {
                before.push(child.clone());
            } else {
                after.push(child.clone());
            }
            continue;
        }
        cursor = c_end;
        if c_end <= q_start {
            before.push(child.clone());
        } else if c_start >= q_end {
            inside = false;
            after.push(child.clone());
        } else {
            inside = true;
            wrapped.push(child.clone());
            if cursor >= q_end {
                inside = false;
            }
        }
    }

    if wrapped.is_empty() {
        return Ok((children.to_vec(), false));
    }

    let sdt_content = builder.elem(
        alloc.alloc(),
        NodeKind::ContentControlContent,
        "sdtContent",
        Vec::new(),
        wrapped,
    );
    let sdt = builder.elem(
        sdt_id,
        NodeKind::ContentControl,
        "sdt",
        Vec::new(),
        vec![
            OoxmlNode::Element(Arc::clone(sdt_pr)),
            OoxmlNode::Element(sdt_content),
        ],
    );
    let mut out = before;
    out.push(OoxmlNode::Element(sdt));
    out.extend(after);
    Ok((out, true))
}

pub(super) fn validate_insert_sdt_args(args: &InsertSdtArgs<'_>) -> Result<(), StoreRejection> {
    if let Some(a) = args.alias {
        validate_non_empty_xml("SDT alias", a)?;
        validate_inline_plain_text("SDT alias", a)?;
    }
    if let Some(t) = args.tag {
        validate_non_empty_xml("SDT tag", t)?;
        validate_inline_plain_text("SDT tag", t)?;
    }
    if let Some(p) = args.placeholder {
        validate_non_empty_xml("SDT placeholder", p)?;
        validate_inline_plain_text("SDT placeholder", p)?;
    }
    if let Some(rule) = args.validation {
        validate_form_rule_definition(rule).map_err(StoreRejection::InvalidArgs)?;
    }
    validate_sdt_kind_inputs(args.kind)
}

pub(super) fn has_signature_sdt_ancestor(
    part: &OoxmlPart,
    index: &PartIndex,
    mut node_id: NodeId,
) -> bool {
    for _ in 0..MAX_SDT_WALK_DEPTH {
        let Some(elem) = find_element_indexed(part, index, node_id) else {
            break;
        };
        if elem.kind == NodeKind::ContentControl && is_signature_sdt(elem) {
            return true;
        }
        let Some(parent) = index.parent_of(node_id) else {
            break;
        };
        node_id = parent;
    }
    false
}

pub(super) fn check_signature_sdt_ancestor(
    part: &OoxmlPart,
    index: &PartIndex,
    node_id: NodeId,
    signature_provider: Option<&dyn OoxmlSignatureProvider>,
) -> Result<(), StoreRejection> {
    if has_signature_sdt_ancestor(part, index, node_id) {
        authorize_signature_sdt_provider(signature_provider)?;
    }
    Ok(())
}

pub(super) fn check_signature_sdt_target(
    sdt: &OoxmlElement,
    signature_provider: Option<&dyn OoxmlSignatureProvider>,
) -> Result<(), StoreRejection> {
    if is_signature_sdt(sdt) {
        authorize_signature_sdt_provider(signature_provider)?;
    }
    Ok(())
}

pub(super) fn finalize_sdt_element(
    part: &OoxmlPart,
    sdt: Arc<OoxmlElement>,
    kind: &ContentControlKind,
    has_validation: bool,
) -> Arc<OoxmlElement> {
    let mut bindings: Vec<(&'static str, XmlNamespace)> = Vec::new();
    if matches!(kind, ContentControlKind::Checkbox { .. }) {
        bindings.push(("w14", XmlNamespace::W14));
    }
    if matches!(
        kind,
        ContentControlKind::RepeatingSection { .. } | ContentControlKind::RepeatingSectionItem
    ) {
        bindings.push(("w15", XmlNamespace::W15));
    }
    if has_validation {
        bindings.push(("rocx", XmlNamespace::from_uri(ROCX_EXT_NS)));
    }
    if bindings.is_empty() {
        sdt
    } else {
        ensure_ns_bindings_if_absent(part, sdt, &bindings)
    }
}

pub(super) fn apply_insert_content_control_inline(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target_part: &PartId,
    args: &InsertSdtArgs<'_>,
    start: usize,
    end: usize,
    alloc: &mut NodeIdAllocator,
) -> Result<AppliedOpSummary, StoreRejection> {
    if start > end {
        return Err(StoreRejection::InvalidArgs(
            "InsertContentControl inline range requires start <= end".to_owned(),
        ));
    }
    if matches!(
        args.kind,
        ContentControlKind::RepeatingSection { .. } | ContentControlKind::RepeatingSectionItem
    ) {
        return Err(StoreRejection::InvalidOperation(
            "repeatingSection and repeatingSectionItem require block placement (range = None)"
                .to_owned(),
        ));
    }
    let part = pkg
        .part(target_part)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    check_signature_sdt_ancestor(&part, index, args.anchor_id, args.signature_provider)?;
    if matches!(args.kind, ContentControlKind::SignatureLine) {
        authorize_signature_sdt_provider(args.signature_provider)?;
    }
    let para = require_paragraph_editable(&part, index, args.anchor_id, start, end, true)?;
    let builder = WmlBuilder::for_part(&part);
    let showing_placeholder =
        start == end && args.placeholder.is_some() && kind_accepts_initial_placeholder(args.kind);
    let has_validation = args.required
        || args
            .validation
            .is_some_and(|r| !matches!(r, FormValidationRule::None));
    let sdt_pr = build_sdt_pr(
        &part,
        &SdtPrBuildArgs {
            alias: args.alias,
            tag: args.tag,
            lock: args.lock,
            kind: args.kind,
            placeholder: args.placeholder,
            showing_placeholder,
            tab_index: args.tab_index,
            required: args.required,
            validation: args.validation,
        },
        &builder,
        alloc,
    );
    let sdt_id = alloc.alloc();

    let updated_para = if start == end {
        let ph_text = showing_placeholder.then_some(args.placeholder).flatten();
        let inline_nodes = default_inline_nodes_for_kind(args.kind, ph_text, &builder, alloc);
        let sdt_content = builder.elem(
            alloc.alloc(),
            NodeKind::ContentControlContent,
            "sdtContent",
            Vec::new(),
            inline_nodes,
        );
        let raw_sdt = builder.elem(
            sdt_id,
            NodeKind::ContentControl,
            "sdt",
            Vec::new(),
            vec![OoxmlNode::Element(sdt_pr), OoxmlNode::Element(sdt_content)],
        );
        let sdt = finalize_sdt_element(&part, raw_sdt, args.kind, has_validation);
        insert_inline_nodes_at_offset(
            para,
            start,
            vec![OoxmlNode::Element(sdt)],
            InlineInsertOptions {
                allow_inside_hyperlink: false,
                allow_inside_sdt: true,
            },
            &builder,
            alloc,
        )?
    } else {
        let mut cursor = 0usize;
        check_sdt_non_overlapping(&para.children, start, end, &mut cursor, 0)?;
        check_field_balance_for_range(&para.children, start, end)?;
        let split_start = split_paragraph_runs_at(para, start, &builder, alloc)?;
        let split_both = split_paragraph_runs_at(&split_start, end, &builder, alloc)?;
        let pr_final = finalize_sdt_element(&part, sdt_pr, args.kind, has_validation);
        let (next_children, did_wrap) = wrap_children_with_sdt(
            &split_both.children,
            &WrapSdtTarget {
                q_start: start,
                q_end: end,
                sdt_id,
                sdt_pr: &pr_final,
            },
            &builder,
            alloc,
            0,
        )?;
        if !did_wrap {
            return Err(StoreRejection::InvalidOperation(
                "could not wrap target range in content control".to_owned(),
            ));
        }
        split_both.with_children(next_children)
    };

    let updated_part = replace_element_in_part(&part, index, args.anchor_id, updated_para)?;
    commit_part_to_package(pkg, index, updated_part);

    Ok(AppliedOpSummary {
        impact: ImpactClass::ParagraphLocal,
        dirty_nodes: vec![args.anchor_id],
        created_nodes: vec![sdt_id],
        deleted_nodes: Vec::new(),
        touched_parts: vec![target_part.clone()],
    })
}

pub(super) fn apply_insert_content_control_block(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target_part: &PartId,
    args: &InsertSdtArgs<'_>,
    alloc: &mut NodeIdAllocator,
) -> Result<AppliedOpSummary, StoreRejection> {
    let part = pkg
        .part(target_part)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    let anchor =
        find_element_indexed(&part, index, args.anchor_id).ok_or(StoreRejection::NodeNotFound)?;
    if !matches!(
        anchor.kind,
        NodeKind::Paragraph | NodeKind::Table | NodeKind::ContentControl
    ) {
        return Err(StoreRejection::InvalidOperation(
            "block InsertContentControl anchor must be a paragraph, table, or content control"
                .to_owned(),
        ));
    }
    check_signature_sdt_ancestor(&part, index, args.anchor_id, args.signature_provider)?;
    if matches!(args.kind, ContentControlKind::SignatureLine) {
        authorize_signature_sdt_provider(args.signature_provider)?;
    }
    if has_revision_ancestor(&part, index, args.anchor_id) {
        return Err(StoreRejection::TrackedChangesUnsupported);
    }
    let lock = ancestor_sdt_lock(&part, index, args.anchor_id);
    if lock.content_locked || lock.data_bound {
        return Err(StoreRejection::ContentControlLocked);
    }
    let loc = index
        .location(args.anchor_id)
        .ok_or(StoreRejection::NodeNotFound)?;
    let parent_id = loc.parent.ok_or(StoreRejection::NodeNotFound)?;
    let parent = find_element_indexed(&part, index, parent_id)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    if !is_valid_block_container(&parent) {
        return Err(StoreRejection::InvalidOperation(
            "InsertContentControl block anchor must reside in a valid block container".to_owned(),
        ));
    }

    let builder = WmlBuilder::for_part(&part);
    let showing_placeholder =
        args.placeholder.is_some() && kind_accepts_initial_placeholder(args.kind);
    let has_validation = args.required
        || args
            .validation
            .is_some_and(|r| !matches!(r, FormValidationRule::None));
    let sdt_pr = build_sdt_pr(
        &part,
        &SdtPrBuildArgs {
            alias: args.alias,
            tag: args.tag,
            lock: args.lock,
            kind: args.kind,
            placeholder: args.placeholder,
            showing_placeholder,
            tab_index: args.tab_index,
            required: args.required,
            validation: args.validation,
        },
        &builder,
        alloc,
    );
    let ph_text = showing_placeholder.then_some(args.placeholder).flatten();
    let p_children = default_inline_nodes_for_kind(args.kind, ph_text, &builder, alloc);
    let inner_para = builder.elem(
        alloc.alloc(),
        NodeKind::Paragraph,
        "p",
        Vec::new(),
        p_children,
    );
    let content_children = if matches!(args.kind, ContentControlKind::RepeatingSection { .. }) {
        let item_pr = build_sdt_pr(
            &part,
            &SdtPrBuildArgs {
                alias: None,
                tag: None,
                lock: None,
                kind: &ContentControlKind::RepeatingSectionItem,
                placeholder: None,
                showing_placeholder: false,
                tab_index: None,
                required: false,
                validation: None,
            },
            &builder,
            alloc,
        );
        let item_content = builder.elem(
            alloc.alloc(),
            NodeKind::ContentControlContent,
            "sdtContent",
            Vec::new(),
            vec![OoxmlNode::Element(inner_para)],
        );
        let item_sdt = builder.elem(
            alloc.alloc(),
            NodeKind::ContentControl,
            "sdt",
            Vec::new(),
            vec![
                OoxmlNode::Element(item_pr),
                OoxmlNode::Element(item_content),
            ],
        );
        vec![OoxmlNode::Element(item_sdt)]
    } else {
        vec![OoxmlNode::Element(inner_para)]
    };
    let sdt_content = builder.elem(
        alloc.alloc(),
        NodeKind::ContentControlContent,
        "sdtContent",
        Vec::new(),
        content_children,
    );
    let sdt_id = alloc.alloc();
    let raw_sdt = builder.elem(
        sdt_id,
        NodeKind::ContentControl,
        "sdt",
        Vec::new(),
        vec![OoxmlNode::Element(sdt_pr), OoxmlNode::Element(sdt_content)],
    );
    let sdt = finalize_sdt_element(&part, raw_sdt, args.kind, has_validation);

    let insert_idx = if args.insert_after {
        loc.child_index + 1
    } else {
        loc.child_index
    };
    let mut next_children = parent.children.to_vec();
    next_children.insert(insert_idx, OoxmlNode::Element(sdt));
    let updated_part =
        replace_element_in_part(&part, index, parent_id, parent.with_children(next_children))?;
    commit_part_to_package(pkg, index, updated_part);

    Ok(AppliedOpSummary {
        impact: ImpactClass::FlowStructural,
        dirty_nodes: vec![parent_id],
        created_nodes: vec![sdt_id],
        deleted_nodes: Vec::new(),
        touched_parts: vec![target_part.clone()],
    })
}

pub(super) fn find_sdt_pr(sdt: &OoxmlElement) -> Option<(usize, &Arc<OoxmlElement>)> {
    sdt.children.iter().enumerate().find_map(|(i, c)| {
        c.as_element()
            .filter(|e| e.kind == NodeKind::ContentControlProperties || e.is_wml("sdtPr"))
            .map(|e| (i, e))
    })
}

pub(super) fn classify_sdt_type(pr: Option<&Arc<OoxmlElement>>) -> SdtTypeTag {
    let Some(pr) = pr else {
        return SdtTypeTag::RichText;
    };
    for child in &pr.children {
        let Some(ce) = child.as_element() else {
            continue;
        };
        match ce.kind {
            NodeKind::ContentControlText => return SdtTypeTag::PlainText,
            NodeKind::ContentControlCheckbox => return SdtTypeTag::Checkbox,
            NodeKind::ContentControlDropDownList => {
                return SdtTypeTag::DropDown { combo_box: false };
            }
            NodeKind::ContentControlComboBox => {
                return SdtTypeTag::DropDown { combo_box: true };
            }
            NodeKind::ContentControlDate => return SdtTypeTag::Date,
            NodeKind::ContentControlPicture => return SdtTypeTag::Picture,
            _ if ce.is_w14("checkbox") => return SdtTypeTag::Checkbox,
            _ if ce.is_wml("dropDownList") => return SdtTypeTag::DropDown { combo_box: false },
            _ if ce.is_wml("comboBox") => return SdtTypeTag::DropDown { combo_box: true },
            _ if ce.is_wml("date") => return SdtTypeTag::Date,
            _ if ce.is_wml("picture") => return SdtTypeTag::Picture,
            _ if ce.is_wml("text") => return SdtTypeTag::PlainText,
            _ if ce.is_wml("richText") => return SdtTypeTag::RichText,
            _ if ce.is_wml("group")
                || ce.is_wml("equation")
                || ce.is_wml("citation")
                || ce.is_wml("bibliography")
                || ce.is_wml("docPartObj")
                || ce.is_wml("docPartList")
                || (ce.namespace == XmlNamespace::W15
                    && matches!(
                        ce.local_name.as_ref(),
                        "repeatingSection" | "repeatingSectionItem"
                    )) =>
            {
                return SdtTypeTag::Gallery;
            }
            _ => {}
        }
    }
    SdtTypeTag::RichText
}

pub(super) fn first_rpr_in_nodes(nodes: &[OoxmlNode]) -> Option<Arc<OoxmlElement>> {
    for node in nodes {
        let Some(ce) = node.as_element() else {
            continue;
        };
        if is_run_like(ce)
            && let Some((_, rpr)) = find_rpr(ce)
        {
            return Some(Arc::clone(rpr));
        }
        if ce.kind == NodeKind::Paragraph
            && let Some(found) = first_rpr_in_nodes(&ce.children)
        {
            return Some(found);
        }
    }
    None
}

pub(super) fn make_text_run(
    text: &str,
    rpr: Option<&Arc<OoxmlElement>>,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> OoxmlNode {
    let mut ch = Vec::with_capacity(2);
    if let Some(p) = rpr {
        ch.push(OoxmlNode::Element(clone_subtree_fresh_ids(p, alloc)));
    }
    if text.is_empty() {
        ch.push(OoxmlNode::Element(builder.elem(
            alloc.alloc(),
            NodeKind::Text,
            "t",
            Vec::new(),
            Vec::new(),
        )));
    } else {
        ch.push(OoxmlNode::Element(builder.text_elem(alloc, text)));
    }
    OoxmlNode::Element(builder.elem(alloc.alloc(), NodeKind::Run, "r", Vec::new(), ch))
}

pub(super) fn is_block_level_sdt(
    part: &OoxmlPart,
    index: &PartIndex,
    sdt: &OoxmlElement,
    content: &OoxmlElement,
) -> bool {
    if content
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .any(|e| matches!(e.kind, NodeKind::Paragraph | NodeKind::Table))
    {
        return true;
    }
    index
        .parent_of(sdt.id)
        .and_then(|pid| find_element_indexed(part, index, pid))
        .is_some_and(|p| is_valid_block_container(p))
}

pub(super) fn build_updated_sdt_content(
    part: &OoxmlPart,
    index: &PartIndex,
    upd: &SdtContentUpdate<'_>,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Result<(Arc<OoxmlElement>, Vec<NodeId>), StoreRejection> {
    let sdt = upd.sdt;
    let content = upd.content;
    let value_text = upd.value_text;
    let allow_newlines = upd.allow_newlines;
    if !is_valid_xml_text(value_text) {
        return Err(StoreRejection::InvalidArgs(
            "SDT text contains invalid XML 1.0 characters".to_owned(),
        ));
    }
    if (!allow_newlines || !is_block_level_sdt(part, index, sdt, content))
        && value_text.contains(['\n', '\r'])
    {
        return Err(StoreRejection::InvalidArgs(
            "inline or plain-text SDT values cannot contain line breaks".to_owned(),
        ));
    }

    let mut deleted = Vec::new();
    for ch in &content.children {
        if let Some(ce) = ch.as_element() {
            collect_subtree_ids(ce, &mut deleted);
        }
    }

    let rpr = first_rpr_in_nodes(&content.children);
    let next_children = if is_block_level_sdt(part, index, sdt, content) {
        let first_p = content
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|e| e.kind == NodeKind::Paragraph);
        let ppr = first_p.and_then(|p| find_ppr(p).map(|(_, prop)| prop));
        let clean_text = value_text.replace("\r\n", "\n");
        let lines: Vec<&str> = clean_text.split('\n').collect();
        lines
            .into_iter()
            .enumerate()
            .map(|(idx, line)| {
                let mut ch = Vec::with_capacity(2);
                if idx == 0
                    && let Some(prop) = ppr
                {
                    ch.push(OoxmlNode::Element(clone_subtree_fresh_ids(prop, alloc)));
                }
                ch.push(make_text_run(line, rpr.as_ref(), builder, alloc));
                OoxmlNode::Element(builder.elem(
                    alloc.alloc(),
                    NodeKind::Paragraph,
                    "p",
                    Vec::new(),
                    ch,
                ))
            })
            .collect()
    } else {
        vec![make_text_run(value_text, rpr.as_ref(), builder, alloc)]
    };

    Ok((content.with_children(next_children), deleted))
}
