use super::{
    ACCEPTED_PARAGRAPH_PROPERTIES, AppliedOpSummary, Arc, ImpactClass, NodeIdAllocator, NodeKind,
    OoxmlElement, OoxmlNode, OoxmlPackage, PartIndex, PrResolveOpts, RevisionSelection,
    StoreRejection, TcPrResolveOut, TrPrResolveOut, TrackedParagraphPropsInput, WmlBuilder,
    XmlNamespace, apply_suppress_line_numbers_override, clean_ppr_snapshot_children,
    clone_subtree_fresh_ids, clone_text_children, commit_part_to_package,
    filter_prior_without_pr_change, find_ppr, is_del_or_movefrom_wrapper, is_ppr, is_rpr,
    merged_property_children, preserved_xml_space_attrs, read_tracking_settings,
    replace_element_in_part, replace_leading_pr, require_paragraph_editable_with_revisions,
    sort_property_children, validate_properties,
};

pub(super) fn apply_set_paragraph_properties_tracked(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    input: &TrackedParagraphPropsInput<'_>,
    alloc: &mut NodeIdAllocator,
) -> Result<AppliedOpSummary, StoreRejection> {
    validate_properties(input.properties, &ACCEPTED_PARAGRAPH_PROPERTIES, &[])?;
    let change_meta = (!read_tracking_settings(pkg).do_not_track_formatting).then_some(input.meta);
    let part = pkg
        .part(input.target_part)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    let para = require_paragraph_editable_with_revisions(
        &part,
        index,
        input.paragraph_id,
        0,
        0,
        true,
        false,
    )?;

    let builder = WmlBuilder::for_part(&part);
    let existing_ppr = find_ppr(para).map(|(_, p)| Arc::clone(p));
    let live_prior = existing_ppr.as_ref().map_or(&[][..], |p| &p.children);
    let filtered_prior;
    let merge_prior = match change_meta {
        Some(_) => {
            filtered_prior = filter_prior_without_pr_change(live_prior, "pPrChange");
            &filtered_prior[..]
        }
        None => live_prior,
    };
    let mut merged = merged_property_children(
        "pPr",
        merge_prior,
        input.properties,
        &ACCEPTED_PARAGRAPH_PROPERTIES,
        &[],
        &builder,
        alloc,
    );
    apply_suppress_line_numbers_override(
        pkg,
        &mut merged,
        input.suppress_line_numbers,
        &builder,
        alloc,
    );
    if let Some(meta) = change_meta {
        let snapshot_children = existing_ppr
            .as_ref()
            .map_or_else(Vec::new, |p| clean_ppr_snapshot_children(p, alloc));
        let snapshot_ppr = builder.elem(
            alloc.alloc(),
            NodeKind::ParagraphProperties,
            "pPr",
            Vec::new(),
            snapshot_children,
        );
        let change_elem = builder.generic_wml(
            alloc.alloc(),
            "pPrChange",
            meta.attrs(&builder),
            vec![OoxmlNode::Element(snapshot_ppr)],
        );
        merged.push(OoxmlNode::Element(change_elem));
    }
    let sorted = sort_property_children("pPr", merged);

    let new_ppr = (!sorted.is_empty()).then(|| match existing_ppr {
        Some(prev) => prev.with_children(sorted),
        None => builder.elem(
            alloc.alloc(),
            NodeKind::ParagraphProperties,
            "pPr",
            Vec::new(),
            sorted,
        ),
    });
    let updated_para = para.with_children(replace_leading_pr(&para.children, new_ppr, is_ppr));
    let updated_part = replace_element_in_part(&part, index, input.paragraph_id, updated_para)?;
    commit_part_to_package(pkg, index, updated_part);

    Ok(AppliedOpSummary {
        impact: ImpactClass::FlowStructural,
        dirty_nodes: vec![input.paragraph_id],
        created_nodes: Vec::new(),
        deleted_nodes: Vec::new(),
        touched_parts: vec![input.target_part.clone()],
    })
}

pub(super) fn is_matching_id(elem: &OoxmlElement, selection: RevisionSelection<'_>) -> bool {
    match selection {
        RevisionSelection::Ids(target_ids) => elem
            .wml_attr("id")
            .is_some_and(|id| target_ids.contains(id.trim())),
        RevisionSelection::All => true,
    }
}

pub(super) fn is_property_change_local(local: &str) -> bool {
    matches!(
        local,
        "rPrChange"
            | "pPrChange"
            | "tblPrChange"
            | "tblPrExChange"
            | "trPrChange"
            | "tcPrChange"
            | "sectPrChange"
            | "tblGridChange"
    )
}

pub(super) fn is_range_marker_elem(elem: &OoxmlElement) -> bool {
    matches!(
        elem.kind,
        NodeKind::MoveFromRangeStart
            | NodeKind::MoveFromRangeEnd
            | NodeKind::MoveToRangeStart
            | NodeKind::MoveToRangeEnd
    ) || (elem.namespace == XmlNamespace::Wml
        && matches!(
            elem.local_name.as_ref(),
            "moveFromRangeStart" | "moveFromRangeEnd" | "moveToRangeStart" | "moveToRangeEnd"
        ))
}

pub(super) fn restore_deleted_leaf_in_node(
    node: OoxmlNode,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> OoxmlNode {
    let Some(elem) = node.as_element() else {
        return node;
    };
    if elem.kind == NodeKind::DeletedText
        || (elem.kind == NodeKind::Generic && elem.is_wml("delText"))
    {
        let attrs = preserved_xml_space_attrs(elem);
        let mut dummy = Vec::new();
        let text_children = clone_text_children(elem, alloc, &mut dummy);
        return OoxmlNode::Element(builder.elem(
            alloc.alloc(),
            NodeKind::Text,
            "t",
            attrs,
            text_children,
        ));
    }
    if elem.kind == NodeKind::Generic && elem.is_wml("delInstrText") {
        let attrs = preserved_xml_space_attrs(elem);
        let mut dummy = Vec::new();
        let text_children = clone_text_children(elem, alloc, &mut dummy);
        return OoxmlNode::Element(builder.elem(
            alloc.alloc(),
            NodeKind::InstrText,
            "instrText",
            attrs,
            text_children,
        ));
    }
    let next_children: Vec<OoxmlNode> = elem
        .children
        .iter()
        .cloned()
        .map(|c| restore_deleted_leaf_in_node(c, builder, alloc))
        .collect();
    OoxmlNode::Element(elem.with_children(next_children))
}

pub(super) fn restore_unwrapped_deleted_leaves_in_elem(
    elem: &Arc<OoxmlElement>,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Arc<OoxmlElement> {
    if is_del_or_movefrom_wrapper(elem) {
        return Arc::clone(elem);
    }
    if elem.kind == NodeKind::DeletedText
        || (elem.kind == NodeKind::Generic && elem.is_wml("delText"))
        || (elem.kind == NodeKind::Generic && elem.is_wml("delInstrText"))
    {
        return match restore_deleted_leaf_in_node(
            OoxmlNode::Element(Arc::clone(elem)),
            builder,
            alloc,
        ) {
            OoxmlNode::Element(e) => e,
            OoxmlNode::Text(_) => Arc::clone(elem),
        };
    }
    let next_children: Vec<OoxmlNode> = elem
        .children
        .iter()
        .map(|c| match c {
            OoxmlNode::Element(ce) => {
                OoxmlNode::Element(restore_unwrapped_deleted_leaves_in_elem(ce, builder, alloc))
            }
            OoxmlNode::Text(_) => c.clone(),
        })
        .collect();
    elem.with_children(next_children)
}

pub(super) fn collect_hoisted_comment_markers(elem: &OoxmlElement, out: &mut Vec<OoxmlNode>) {
    for child in &elem.children {
        if let Some(ce) = child.as_element() {
            if matches!(
                ce.kind,
                NodeKind::CommentRangeStart | NodeKind::CommentRangeEnd
            ) {
                out.push(child.clone());
            } else {
                collect_hoisted_comment_markers(ce, out);
            }
        }
    }
}

pub(super) fn pr_container_snapshot_children(
    change_elem: &OoxmlElement,
    container_local: &str,
    alloc: &mut NodeIdAllocator,
) -> Vec<OoxmlNode> {
    let Some(inner) = change_elem
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml(container_local))
    else {
        return Vec::new();
    };
    inner
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .map(|c| OoxmlNode::Element(clone_subtree_fresh_ids(c, alloc)))
        .collect()
}

pub(super) fn extract_live_ppr_mark_elems(
    nodes: &[OoxmlNode],
    alloc: &mut NodeIdAllocator,
) -> Vec<OoxmlNode> {
    let mut marks = Vec::new();
    for node in nodes {
        let Some(ce) = node.as_element() else {
            continue;
        };
        if !is_rpr(ce) {
            continue;
        }
        for rc in &ce.children {
            if let Some(re) = rc.as_element()
                && re.namespace == XmlNamespace::Wml
                && matches!(
                    re.local_name.as_ref(),
                    "ins" | "del" | "moveFrom" | "moveTo"
                )
            {
                marks.push(OoxmlNode::Element(clone_subtree_fresh_ids(re, alloc)));
            }
        }
    }
    marks
}

pub(super) fn merge_restored_ppr_rpr_marks(
    snap_children: &mut Vec<OoxmlNode>,
    live_marks: Vec<OoxmlNode>,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) {
    if live_marks.is_empty() {
        return;
    }
    if let Some(pos) = snap_children
        .iter()
        .position(|n| n.as_element().is_some_and(|e| is_rpr(e)))
        && let Some(rpr) = snap_children[pos].as_element()
    {
        let mut rpr_children: Vec<OoxmlNode> = rpr
            .children
            .iter()
            .filter(|n| {
                n.as_element().is_none_or(|e| {
                    !(e.namespace == XmlNamespace::Wml
                        && matches!(e.local_name.as_ref(), "ins" | "del" | "moveFrom" | "moveTo"))
                })
            })
            .cloned()
            .collect();
        rpr_children.extend(live_marks);
        let sorted_rpr = sort_property_children("rPr", rpr_children);
        snap_children[pos] = OoxmlNode::Element(rpr.with_children(sorted_rpr));
        return;
    }

    let sorted_rpr = sort_property_children("rPr", live_marks);
    let rpr = builder.elem(
        alloc.alloc(),
        NodeKind::RunProperties,
        "rPr",
        Vec::new(),
        sorted_rpr,
    );
    snap_children.push(OoxmlNode::Element(rpr));
}

pub(super) fn resolve_pr_change_in_container(
    elem: &Arc<OoxmlElement>,
    opts: PrResolveOpts<'_>,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> (Option<Arc<OoxmlElement>>, bool) {
    let mut changed = false;
    let mut next_children = Vec::with_capacity(elem.children.len());
    let mut restored_children: Option<Vec<OoxmlNode>> = None;

    for child in &elem.children {
        let Some(ce) = child.as_element() else {
            next_children.push(child.clone());
            continue;
        };
        if ce.namespace == XmlNamespace::Wml
            && is_property_change_local(&ce.local_name)
            && is_matching_id(ce, opts.target_ids)
        {
            changed = true;
            if !opts.accept {
                restored_children = Some(pr_container_snapshot_children(
                    ce,
                    opts.container_local,
                    alloc,
                ));
            }
            continue;
        }
        next_children.push(child.clone());
    }

    if let Some(mut snap_children) = restored_children {
        if opts.container_local == "pPr" {
            let live_marks = extract_live_ppr_mark_elems(&next_children, alloc);
            merge_restored_ppr_rpr_marks(&mut snap_children, live_marks, builder, alloc);
        }
        let preserved: Vec<OoxmlNode> = next_children
            .into_iter()
            .filter(|n| {
                n.as_element().is_some_and(|e| {
                    e.is_wml("sectPr")
                        || (e.namespace == XmlNamespace::Wml
                            && is_property_change_local(&e.local_name))
                })
            })
            .collect();
        let mut combined = snap_children;
        combined.extend(preserved);
        next_children = sort_property_children(opts.container_local, combined);
    }

    let any_changed = opts.prior_changed || changed;
    if any_changed
        && next_children.is_empty()
        && opts.container_local != "sectPr"
        && opts.container_local != "tblGrid"
    {
        (None, true)
    } else if any_changed {
        (Some(elem.with_children(next_children)), true)
    } else {
        (Some(Arc::clone(elem)), false)
    }
}

pub(super) fn strip_ppr_rpr_marks(
    rpr_elem: &Arc<OoxmlElement>,
    target_ids: RevisionSelection<'_>,
    accept: bool,
    merge_with_next: &mut bool,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> (Option<Arc<OoxmlElement>>, bool) {
    let mut changed = false;
    let mut rpr_children = Vec::with_capacity(rpr_elem.children.len());
    for rc in &rpr_elem.children {
        if let Some(re) = rc.as_element()
            && re.namespace == XmlNamespace::Wml
            && matches!(
                re.local_name.as_ref(),
                "ins" | "del" | "moveFrom" | "moveTo"
            )
            && is_matching_id(re, target_ids)
        {
            changed = true;
            let is_del_mark = matches!(re.local_name.as_ref(), "del" | "moveFrom");
            let is_ins_mark = matches!(re.local_name.as_ref(), "ins" | "moveTo");
            if (accept && is_del_mark) || (!accept && is_ins_mark) {
                *merge_with_next = true;
            }
            continue;
        }
        rpr_children.push(rc.clone());
    }
    let intermediate = if changed {
        rpr_elem.with_children(rpr_children)
    } else {
        Arc::clone(rpr_elem)
    };
    resolve_pr_change_in_container(
        &intermediate,
        PrResolveOpts {
            container_local: "rPr",
            target_ids,
            accept,
            prior_changed: changed,
        },
        builder,
        alloc,
    )
}

pub(super) fn parse_numbering_original(original: &str) -> (Option<String>, Option<String>) {
    let trimmed = original.trim();
    if trimmed.is_empty() {
        return (None, None);
    }
    let mut ilvl = None;
    let mut num_id = None;
    for part in trimmed.split([',', ';']) {
        if let Some((k, v)) = part.split_once('=') {
            let key = k.trim();
            let val = v.trim();
            if key == "ilvl" && !val.is_empty() {
                ilvl = Some(val.to_owned());
            } else if key == "numId" && !val.is_empty() {
                num_id = Some(val.to_owned());
            }
        }
    }
    if ilvl.is_none() && trimmed.starts_with('%') {
        let digits: String = trimmed[1..]
            .chars()
            .take_while(|c| c.is_ascii_digit())
            .collect();
        if let Ok(one_based) = digits.parse::<u8>()
            && (1..=9).contains(&one_based)
        {
            ilvl = Some((one_based - 1).to_string());
        }
    }
    (ilvl, num_id)
}

pub(super) fn upsert_num_pr_val_child(
    children: &mut Vec<OoxmlNode>,
    local: &str,
    val: &str,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) {
    children.retain(|n| n.as_element().is_none_or(|e| !e.is_wml(local)));
    children.push(OoxmlNode::Element(builder.generic_wml(
        alloc.alloc(),
        local,
        vec![builder.attr("val", val)],
        Vec::new(),
    )));
}

pub(super) fn resolve_num_pr_node(
    num_pr: &Arc<OoxmlElement>,
    target_ids: RevisionSelection<'_>,
    accept: bool,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> (Option<Arc<OoxmlElement>>, bool) {
    let mut changed = false;
    let mut drop_num_pr = false;
    let mut restore_ilvl: Option<String> = None;
    let mut restore_num_id: Option<String> = None;
    let mut next_children = Vec::with_capacity(num_pr.children.len());

    for child in &num_pr.children {
        let Some(ce) = child.as_element() else {
            next_children.push(child.clone());
            continue;
        };
        if ce.is_wml("numberingChange") && is_matching_id(ce, target_ids) {
            changed = true;
            if !accept {
                let orig_attr = ce
                    .wml_attr("original")
                    .or_else(|| ce.attr(&XmlNamespace::None, "original"))
                    .map(str::trim)
                    .filter(|s| !s.is_empty());
                if let Some(orig) = orig_attr {
                    let (ilvl_opt, num_id_opt) = parse_numbering_original(orig);
                    if let Some(lvl) = ilvl_opt {
                        restore_ilvl = Some(lvl);
                    }
                    if let Some(nid) = num_id_opt {
                        restore_num_id = Some(nid);
                    }
                } else {
                    drop_num_pr = true;
                }
            }
            continue;
        }
        if ce.is_wml("ins") && is_matching_id(ce, target_ids) {
            changed = true;
            if !accept {
                drop_num_pr = true;
            }
            continue;
        }
        next_children.push(child.clone());
    }

    if !changed {
        return (Some(Arc::clone(num_pr)), false);
    }
    if drop_num_pr {
        return (None, true);
    }
    if let Some(lvl) = restore_ilvl {
        upsert_num_pr_val_child(&mut next_children, "ilvl", &lvl, builder, alloc);
    }
    if let Some(nid) = restore_num_id {
        upsert_num_pr_val_child(&mut next_children, "numId", &nid, builder, alloc);
    }
    let sorted = sort_property_children("numPr", next_children);
    if sorted.is_empty() {
        (None, true)
    } else {
        (Some(num_pr.with_children(sorted)), true)
    }
}

pub(super) fn resolve_ppr_child(
    ce: &Arc<OoxmlElement>,
    target_ids: RevisionSelection<'_>,
    accept: bool,
    merge_with_next: &mut bool,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> (Option<Arc<OoxmlElement>>, bool) {
    if is_rpr(ce) {
        return strip_ppr_rpr_marks(ce, target_ids, accept, merge_with_next, builder, alloc);
    }
    if ce.is_wml("numPr") {
        return resolve_num_pr_node(ce, target_ids, accept, builder, alloc);
    }
    if ce.is_wml("sectPr") {
        return resolve_pr_change_in_container(
            ce,
            PrResolveOpts {
                container_local: "sectPr",
                target_ids,
                accept,
                prior_changed: false,
            },
            builder,
            alloc,
        );
    }
    (Some(Arc::clone(ce)), false)
}

pub(super) fn resolve_ppr_node(
    ppr: &Arc<OoxmlElement>,
    target_ids: RevisionSelection<'_>,
    accept: bool,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> (Option<Arc<OoxmlElement>>, bool, bool) {
    let mut changed = false;
    let mut merge_with_next = false;
    let mut pre_children = Vec::with_capacity(ppr.children.len());

    for child in &ppr.children {
        let Some(ce) = child.as_element() else {
            pre_children.push(child.clone());
            continue;
        };
        let (kept_child, child_chg) =
            resolve_ppr_child(ce, target_ids, accept, &mut merge_with_next, builder, alloc);
        if child_chg {
            changed = true;
        }
        if let Some(kept) = kept_child {
            pre_children.push(OoxmlNode::Element(kept));
        }
    }

    let intermediate = if changed {
        ppr.with_children(pre_children)
    } else {
        Arc::clone(ppr)
    };
    let (final_ppr, ppr_chg) = resolve_pr_change_in_container(
        &intermediate,
        PrResolveOpts {
            container_local: "pPr",
            target_ids,
            accept,
            prior_changed: changed,
        },
        builder,
        alloc,
    );
    (final_ppr, ppr_chg, merge_with_next)
}

pub(super) fn resolve_tr_pr_node(
    trpr: &Arc<OoxmlElement>,
    target_ids: RevisionSelection<'_>,
    accept: bool,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> TrPrResolveOut {
    let mut changed = false;
    let mut delete_row = false;
    let mut unwrap_deleted_leaves = false;
    let mut next_children = Vec::with_capacity(trpr.children.len());

    for child in &trpr.children {
        let Some(ce) = child.as_element() else {
            next_children.push(child.clone());
            continue;
        };
        if ce.namespace == XmlNamespace::Wml
            && matches!(ce.local_name.as_ref(), "ins" | "del")
            && is_matching_id(ce, target_ids)
        {
            changed = true;
            if (accept && ce.is_wml("del")) || (!accept && ce.is_wml("ins")) {
                delete_row = true;
            } else if !accept && ce.is_wml("del") {
                unwrap_deleted_leaves = true;
            }
            continue;
        }
        next_children.push(child.clone());
    }

    let intermediate = if changed {
        trpr.with_children(next_children)
    } else {
        Arc::clone(trpr)
    };
    let (resolved, chg2) = resolve_pr_change_in_container(
        &intermediate,
        PrResolveOpts {
            container_local: "trPr",
            target_ids,
            accept,
            prior_changed: changed,
        },
        builder,
        alloc,
    );
    TrPrResolveOut {
        resolved,
        changed: chg2,
        delete_row,
        unwrap_deleted_leaves,
    }
}

pub(super) fn apply_vmerge_orig_on_reject(
    children: &mut Vec<OoxmlNode>,
    cell_merge: &OoxmlElement,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) {
    children.retain(|n| n.as_element().is_none_or(|e| !e.is_wml("vMerge")));
    let orig = cell_merge
        .wml_attr("vMergeOrig")
        .or_else(|| cell_merge.attr(&XmlNamespace::None, "vMergeOrig"));
    let restored_val = match orig {
        Some("rest" | "restart") => Some("restart"),
        Some("cont" | "continue") => Some("continue"),
        _ => None,
    };
    if let Some(val) = restored_val {
        children.push(OoxmlNode::Element(builder.generic_wml(
            alloc.alloc(),
            "vMerge",
            vec![builder.attr("val", val)],
            Vec::new(),
        )));
    }
}

pub(super) fn resolve_tc_pr_node(
    tcpr: &Arc<OoxmlElement>,
    target_ids: RevisionSelection<'_>,
    accept: bool,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> TcPrResolveOut {
    let mut changed = false;
    let mut delete_cell = false;
    let mut unwrap_deleted_leaves = false;
    let mut merge_orig_to_restore: Option<Arc<OoxmlElement>> = None;
    let mut next_children = Vec::with_capacity(tcpr.children.len());

    for child in &tcpr.children {
        let Some(ce) = child.as_element() else {
            next_children.push(child.clone());
            continue;
        };
        if ce.namespace == XmlNamespace::Wml
            && matches!(ce.local_name.as_ref(), "cellIns" | "cellDel" | "cellMerge")
            && is_matching_id(ce, target_ids)
        {
            changed = true;
            if ce.is_wml("cellIns") && !accept {
                delete_cell = true;
            } else if ce.is_wml("cellDel") {
                if accept {
                    delete_cell = true;
                } else {
                    unwrap_deleted_leaves = true;
                }
            } else if ce.is_wml("cellMerge") && !accept {
                merge_orig_to_restore = Some(Arc::clone(ce));
            }
            continue;
        }
        next_children.push(child.clone());
    }

    if let Some(cm) = merge_orig_to_restore {
        apply_vmerge_orig_on_reject(&mut next_children, &cm, builder, alloc);
        next_children = sort_property_children("tcPr", next_children);
    }

    let intermediate = if changed {
        tcpr.with_children(next_children)
    } else {
        Arc::clone(tcpr)
    };
    let (resolved, chg2) = resolve_pr_change_in_container(
        &intermediate,
        PrResolveOpts {
            container_local: "tcPr",
            target_ids,
            accept,
            prior_changed: changed,
        },
        builder,
        alloc,
    );
    TcPrResolveOut {
        resolved,
        changed: chg2,
        delete_cell,
        unwrap_deleted_leaves,
    }
}
