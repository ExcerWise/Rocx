use super::{
    AppliedOpSummary, Arc, ImpactClass, InsertTableCellTrackedReq, MAX_REVIEW_DEPTH,
    MoveTrackedRangeReq, NodeId, NodeIdAllocator, NodeKind, OoxmlAttribute, OoxmlElement,
    OoxmlNode, OoxmlPackage, OoxmlText, PartId, PartIndex, RevisionMeta, StoreRejection,
    TrackedDelCtx, TrackedParagraphPropsInput, TrackedParagraphTarget, TreeDocOp, WmlBuilder,
    XmlNamespace, apply_accept_or_reject_revisions, apply_delete_table_cell_tracked,
    apply_delete_table_row_tracked, apply_delete_tracked_range, apply_insert_table_cell_tracked,
    apply_insert_table_row_tracked, apply_join_paragraphs_tracked, apply_merge_table_cells_tracked,
    apply_move_tracked_range, apply_set_paragraph_properties_tracked,
    apply_set_run_properties_tracked, apply_set_table_cell_properties_tracked,
    apply_set_table_column_widths_tracked, apply_set_table_properties_tracked,
    apply_set_table_row_properties_tracked, apply_split_paragraph_tracked, clone_subtree_fresh_ids,
    collect_subtree_ids, commit_part_to_package, elem_utf16_len, find_rpr,
    insert_nodes_into_children, is_rpr, is_run_like, is_skipped_inline,
    is_transparent_inline_wrapper, replace_element_in_part,
    require_paragraph_editable_with_revisions, sdt_content_index, split_paragraph_runs_at_tracked,
    update_settings_element_with, validate_inline_plain_text,
};

/// Applies one tracked-changes or tracking-mode [`TreeDocOp`].
pub(crate) fn apply_review_op(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    part_id: &PartId,
    op: &TreeDocOp,
    alloc: &mut NodeIdAllocator,
) -> Result<AppliedOpSummary, StoreRejection> {
    let mut summary = apply_review_op_inner(pkg, index, part_id, op, alloc)?;
    if !summary.touched_parts.is_empty()
        && let Some(author) = tracked_op_author(op)
    {
        crate::ops::comments::sync_people_for_revision_author(
            pkg,
            author,
            &mut summary.touched_parts,
        )?;
    }
    Ok(summary)
}

pub(super) fn tracked_op_author(op: &TreeDocOp) -> Option<&str> {
    match op {
        TreeDocOp::InsertTrackedText { author, .. }
        | TreeDocOp::DeleteTrackedRange { author, .. }
        | TreeDocOp::SplitParagraphTracked { author, .. }
        | TreeDocOp::JoinParagraphsTracked { author, .. }
        | TreeDocOp::SetRunPropertiesTracked { author, .. }
        | TreeDocOp::SetParagraphPropertiesTracked { author, .. }
        | TreeDocOp::MoveTrackedRange { author, .. }
        | TreeDocOp::InsertTableRowTracked { author, .. }
        | TreeDocOp::DeleteTableRowTracked { author, .. }
        | TreeDocOp::InsertTableCellTracked { author, .. }
        | TreeDocOp::DeleteTableCellTracked { author, .. }
        | TreeDocOp::MergeTableCellsTracked { author, .. }
        | TreeDocOp::SetTablePropertiesTracked { author, .. }
        | TreeDocOp::SetTableRowPropertiesTracked { author, .. }
        | TreeDocOp::SetTableCellPropertiesTracked { author, .. }
        | TreeDocOp::SetTableColumnWidthsTracked { author, .. } => Some(author.as_str()),
        _ => None,
    }
}

pub(super) fn apply_review_op_inner(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    part_id: &PartId,
    op: &TreeDocOp,
    alloc: &mut NodeIdAllocator,
) -> Result<AppliedOpSummary, StoreRejection> {
    match op {
        TreeDocOp::SetTrackRevisions { enabled } => apply_set_track_revisions(pkg, *enabled),
        TreeDocOp::InsertTrackedText {
            paragraph_id,
            offset,
            text,
            revision_id,
            author,
            date,
        } => {
            let meta = RevisionMeta::parse(*revision_id, author, date)?;
            let target = TrackedParagraphTarget::new(part_id, *paragraph_id, *offset, *offset);
            apply_insert_tracked_text(pkg, index, &target, text, &meta, alloc)
        }
        TreeDocOp::DeleteTrackedRange {
            paragraph_id,
            start,
            end,
            revision_id,
            author,
            date,
        } => {
            let meta = RevisionMeta::parse(*revision_id, author, date)?;
            let target = TrackedParagraphTarget::new(part_id, *paragraph_id, *start, *end);
            apply_delete_tracked_range(pkg, index, &target, &meta, alloc)
        }
        TreeDocOp::SplitParagraphTracked {
            paragraph_id,
            offset,
            revision_id,
            author,
            date,
        } => {
            let meta = RevisionMeta::parse(*revision_id, author, date)?;
            apply_split_paragraph_tracked(pkg, index, part_id, *paragraph_id, *offset, &meta, alloc)
        }
        TreeDocOp::JoinParagraphsTracked {
            first_paragraph_id,
            second_paragraph_id,
            revision_id,
            author,
            date,
        } => {
            let meta = RevisionMeta::parse(*revision_id, author, date)?;
            apply_join_paragraphs_tracked(
                pkg,
                index,
                part_id,
                *first_paragraph_id,
                *second_paragraph_id,
                &meta,
                alloc,
            )
        }
        TreeDocOp::SetRunPropertiesTracked {
            paragraph_id,
            start,
            end,
            properties,
            revision_id,
            author,
            date,
        } => {
            let meta = RevisionMeta::parse(*revision_id, author, date)?;
            let target = TrackedParagraphTarget::new(part_id, *paragraph_id, *start, *end);
            apply_set_run_properties_tracked(pkg, index, &target, properties, &meta, alloc)
        }
        TreeDocOp::SetParagraphPropertiesTracked {
            paragraph_id,
            properties,
            suppress_line_numbers,
            revision_id,
            author,
            date,
        } => {
            let meta = RevisionMeta::parse(*revision_id, author, date)?;
            let input = TrackedParagraphPropsInput {
                target_part: part_id,
                paragraph_id: *paragraph_id,
                properties,
                suppress_line_numbers: *suppress_line_numbers,
                meta: &meta,
            };
            apply_set_paragraph_properties_tracked(pkg, index, &input, alloc)
        }
        TreeDocOp::MoveTrackedRange {
            source_paragraph_id,
            source_start,
            source_end,
            target_paragraph_id,
            target_offset,
            move_name,
            revision_id,
            author,
            date,
        } => {
            let meta = RevisionMeta::parse(*revision_id, author, date)?;
            let req = MoveTrackedRangeReq {
                part_id,
                source_paragraph_id: *source_paragraph_id,
                source_start: *source_start,
                source_end: *source_end,
                target_paragraph_id: *target_paragraph_id,
                target_offset: *target_offset,
                move_name,
                base_revision_id: *revision_id,
                meta: &meta,
            };
            apply_move_tracked_range(pkg, index, &req, alloc)
        }
        TreeDocOp::InsertTableRowTracked {
            table_id,
            row_index,
            revision_id,
            author,
            date,
        } => {
            let meta = RevisionMeta::parse(*revision_id, author, date)?;
            apply_insert_table_row_tracked(pkg, index, part_id, *table_id, *row_index, &meta, alloc)
        }
        TreeDocOp::DeleteTableRowTracked {
            row_id,
            revision_id,
            author,
            date,
        } => {
            let meta = RevisionMeta::parse(*revision_id, author, date)?;
            apply_delete_table_row_tracked(pkg, index, part_id, *row_id, *revision_id, &meta, alloc)
        }
        TreeDocOp::InsertTableCellTracked {
            row_id,
            cell_index,
            width_twips,
            revision_id,
            author,
            date,
        } => {
            let meta = RevisionMeta::parse(*revision_id, author, date)?;
            let req = InsertTableCellTrackedReq {
                part_id,
                row_id: *row_id,
                cell_index: *cell_index,
                width_twips: *width_twips,
                meta: &meta,
            };
            apply_insert_table_cell_tracked(pkg, index, &req, alloc)
        }
        TreeDocOp::DeleteTableCellTracked {
            cell_id,
            revision_id,
            author,
            date,
        } => {
            let meta = RevisionMeta::parse(*revision_id, author, date)?;
            apply_delete_table_cell_tracked(
                pkg,
                index,
                part_id,
                *cell_id,
                *revision_id,
                &meta,
                alloc,
            )
        }
        TreeDocOp::MergeTableCellsTracked {
            table_id,
            cell_ids,
            revision_id,
            author,
            date,
        } => {
            let meta = RevisionMeta::parse(*revision_id, author, date)?;
            apply_merge_table_cells_tracked(
                pkg,
                index,
                part_id,
                *table_id,
                cell_ids,
                (*revision_id, &meta),
                alloc,
            )
        }
        TreeDocOp::SetTablePropertiesTracked {
            table_id,
            spec,
            revision_id,
            author,
            date,
        } => {
            let meta = RevisionMeta::parse(*revision_id, author, date)?;
            apply_set_table_properties_tracked(
                pkg,
                index,
                part_id,
                *table_id,
                spec,
                (*revision_id, &meta),
                alloc,
            )
        }
        TreeDocOp::SetTableRowPropertiesTracked {
            row_ids,
            spec,
            revision_id,
            author,
            date,
        } => {
            let meta = RevisionMeta::parse(*revision_id, author, date)?;
            apply_set_table_row_properties_tracked(
                pkg,
                index,
                part_id,
                row_ids,
                spec,
                (*revision_id, &meta),
                alloc,
            )
        }
        TreeDocOp::SetTableCellPropertiesTracked {
            cell_ids,
            spec,
            revision_id,
            author,
            date,
        } => {
            let meta = RevisionMeta::parse(*revision_id, author, date)?;
            apply_set_table_cell_properties_tracked(
                pkg,
                index,
                part_id,
                cell_ids,
                spec,
                (*revision_id, &meta),
                alloc,
            )
        }
        TreeDocOp::SetTableColumnWidthsTracked {
            table_id,
            widths_twips,
            revision_id,
            author,
            date,
        } => {
            let meta = RevisionMeta::parse(*revision_id, author, date)?;
            apply_set_table_column_widths_tracked(
                pkg,
                index,
                part_id,
                *table_id,
                widths_twips,
                (*revision_id, &meta),
                alloc,
            )
        }
        TreeDocOp::AcceptRevisionIds { revision_ids } => {
            apply_accept_or_reject_revisions(pkg, index, part_id, revision_ids, true, alloc)
        }
        TreeDocOp::RejectRevisionIds { revision_ids } => {
            apply_accept_or_reject_revisions(pkg, index, part_id, revision_ids, false, alloc)
        }
        _ => Err(StoreRejection::InvalidOperation(
            "unexpected op routed to review handler".to_owned(),
        )),
    }
}

pub(super) fn apply_set_track_revisions(
    pkg: &mut OoxmlPackage,
    enabled: bool,
) -> Result<AppliedOpSummary, StoreRejection> {
    let outcome = update_settings_element_with(pkg, "trackRevisions", |builder, alloc, _| {
        enabled
            .then(|| builder.generic_wml(alloc.alloc(), "trackRevisions", Vec::new(), Vec::new()))
    })
    .map_err(|e| StoreRejection::InvalidOperation(e.to_string()))?;

    let mut touched_parts = Vec::new();
    if let Some(pid) = outcome.settings_part_id {
        touched_parts.push(pid);
    }
    if let Some(rid) = outcome.rels_part_id {
        touched_parts.push(rid);
    }
    Ok(AppliedOpSummary {
        impact: ImpactClass::Global,
        dirty_nodes: Vec::new(),
        created_nodes: Vec::new(),
        deleted_nodes: Vec::new(),
        touched_parts,
    })
}

pub(super) fn is_ins_or_moveto_wrapper(elem: &OoxmlElement) -> bool {
    matches!(
        elem.kind,
        NodeKind::RevisionInsert | NodeKind::RevisionMoveTo
    ) || (elem.kind == NodeKind::Generic
        && elem.namespace == XmlNamespace::Wml
        && matches!(elem.local_name.as_ref(), "ins" | "moveTo"))
}

pub(super) fn is_del_or_movefrom_wrapper(elem: &OoxmlElement) -> bool {
    matches!(
        elem.kind,
        NodeKind::RevisionDelete | NodeKind::RevisionMoveFrom
    ) || (elem.kind == NodeKind::Generic
        && elem.namespace == XmlNamespace::Wml
        && matches!(elem.local_name.as_ref(), "del" | "moveFrom"))
}

pub(super) fn is_inline_descent_wrapper(elem: &OoxmlElement) -> bool {
    matches!(
        elem.kind,
        NodeKind::Hyperlink
            | NodeKind::FldSimple
            | NodeKind::RevisionInsert
            | NodeKind::RevisionMoveTo
    ) || is_transparent_inline_wrapper(elem)
        || is_ins_or_moveto_wrapper(elem)
}

pub(super) fn clean_rpr_snapshot_children(
    rpr: &OoxmlElement,
    alloc: &mut NodeIdAllocator,
) -> Vec<OoxmlNode> {
    rpr.children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .filter(|e| {
            !(e.namespace == XmlNamespace::Wml
                && matches!(
                    e.local_name.as_ref(),
                    "rPrChange" | "ins" | "del" | "moveFrom" | "moveTo"
                ))
        })
        .map(|e| OoxmlNode::Element(clone_subtree_fresh_ids(e, alloc)))
        .collect()
}

pub(super) fn push_elem_children_rev<'a>(
    stack: &mut Vec<(usize, &'a OoxmlElement)>,
    container: &'a OoxmlElement,
    depth: usize,
) {
    for c in container
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .rev()
    {
        stack.push((depth + 1, c.as_ref()));
    }
}

pub(super) fn find_adjacent_clean_rpr(
    para: &OoxmlElement,
    offset: usize,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Option<Arc<OoxmlElement>> {
    let mut cursor = 0usize;
    let mut before_rpr = None;
    let mut first_rpr = None;
    let mut stack: Vec<(usize, &OoxmlElement)> = para
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .rev()
        .map(|e| (0, e.as_ref()))
        .collect();

    while let Some((depth, elem)) = stack.pop() {
        if depth > MAX_REVIEW_DEPTH || is_skipped_inline(elem) {
            continue;
        }
        if is_run_like(elem) {
            let rpr = find_rpr(elem).map(|(_, r)| Arc::clone(r));
            first_rpr = first_rpr.or_else(|| rpr.clone());
            if cursor <= offset {
                before_rpr = rpr.or(before_rpr);
            } else {
                before_rpr = before_rpr.or(rpr);
            }
            cursor += elem_utf16_len(elem);
        } else if (elem.kind == NodeKind::ContentControl || elem.is_wml("sdt"))
            && let Some(idx) = sdt_content_index(elem)
            && let Some(content) = elem.children[idx].as_element()
        {
            push_elem_children_rev(&mut stack, content, depth);
        } else if is_inline_descent_wrapper(elem) {
            push_elem_children_rev(&mut stack, elem, depth);
        }
    }

    let chosen = before_rpr.or(first_rpr)?;
    let children = clean_rpr_snapshot_children(&chosen, alloc);
    (!children.is_empty()).then(|| {
        builder.elem(
            alloc.alloc(),
            NodeKind::RunProperties,
            "rPr",
            Vec::new(),
            children,
        )
    })
}

pub(super) fn build_ins_text_elem(
    text: &str,
    template_rpr: Option<&Arc<OoxmlElement>>,
    meta: &RevisionMeta,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> (Arc<OoxmlElement>, Vec<NodeId>) {
    let mut created = Vec::new();
    let t_elem = builder.text_elem(alloc, text);
    created.push(t_elem.id);
    let mut run_children = Vec::with_capacity(2);
    if let Some(rpr) = template_rpr {
        let cloned = clone_subtree_fresh_ids(rpr, alloc);
        collect_subtree_ids(&cloned, &mut created);
        run_children.push(OoxmlNode::Element(cloned));
    }
    run_children.push(OoxmlNode::Element(t_elem));
    let run_id = alloc.alloc();
    created.push(run_id);
    let run_elem = builder.elem(run_id, NodeKind::Run, "r", Vec::new(), run_children);
    let ins_id = alloc.alloc();
    created.push(ins_id);
    let ins_elem = builder.elem(
        ins_id,
        NodeKind::RevisionInsert,
        "ins",
        meta.attrs(builder),
        vec![OoxmlNode::Element(run_elem)],
    );
    (ins_elem, created)
}

pub(super) fn update_field_depth_run(ce: &OoxmlElement, depth: &mut usize) {
    for inner in &ce.children {
        if let Some(fe) = inner.as_element()
            && (fe.kind == NodeKind::FldChar || fe.is_wml("fldChar"))
        {
            match fe.wml_attr("fldCharType") {
                Some("begin") => *depth = depth.saturating_add(1),
                Some("end") => *depth = depth.saturating_sub(1),
                _ => {}
            }
        }
    }
}

pub(super) fn apply_insert_tracked_text(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target: &TrackedParagraphTarget,
    text: &str,
    meta: &RevisionMeta,
    alloc: &mut NodeIdAllocator,
) -> Result<AppliedOpSummary, StoreRejection> {
    validate_inline_plain_text("text", text)?;
    let part = pkg
        .part(&target.part_id)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    let para = require_paragraph_editable_with_revisions(
        &part,
        index,
        target.paragraph_id,
        target.start,
        target.start,
        true,
        false,
    )?;
    if text.is_empty() {
        return Ok(AppliedOpSummary {
            impact: ImpactClass::TextLocal,
            dirty_nodes: Vec::new(),
            created_nodes: Vec::new(),
            deleted_nodes: Vec::new(),
            touched_parts: Vec::new(),
        });
    }

    let builder = WmlBuilder::for_part(&part);
    let split_para = split_paragraph_runs_at_tracked(para, target.start, &builder, alloc)?;
    let rpr = find_adjacent_clean_rpr(&split_para, target.start, &builder, alloc);
    let (ins_elem, created_nodes) = build_ins_text_elem(text, rpr.as_ref(), meta, &builder, alloc);

    let (next_children, _) = insert_nodes_into_children(
        &split_para.children,
        target.start,
        std::slice::from_ref(&OoxmlNode::Element(ins_elem)),
        &builder,
        alloc,
        0,
    )?;
    let updated_para = split_para.with_children(next_children);
    let updated_part = replace_element_in_part(&part, index, target.paragraph_id, updated_para)?;
    commit_part_to_package(pkg, index, updated_part);

    Ok(AppliedOpSummary {
        impact: ImpactClass::TextLocal,
        dirty_nodes: vec![target.paragraph_id],
        created_nodes,
        deleted_nodes: Vec::new(),
        touched_parts: vec![target.part_id.clone()],
    })
}

pub(super) fn clone_text_children(
    ce: &OoxmlElement,
    alloc: &mut NodeIdAllocator,
    created: &mut Vec<NodeId>,
) -> Vec<OoxmlNode> {
    ce.children
        .iter()
        .filter_map(OoxmlNode::as_text)
        .map(|t| {
            let id = alloc.alloc();
            created.push(id);
            OoxmlNode::Text(Arc::new(OoxmlText {
                id,
                value: t.value.clone(),
            }))
        })
        .collect()
}

pub(super) fn preserved_xml_space_attrs(elem: &OoxmlElement) -> Vec<OoxmlAttribute> {
    let mut attrs: Vec<OoxmlAttribute> = elem
        .attributes
        .iter()
        .filter(|a| a.namespace == XmlNamespace::Xml && a.local_name.as_ref() == "space")
        .cloned()
        .collect();
    if attrs.is_empty() {
        let needs_preserve = elem.children.iter().any(|c| {
            c.as_text().is_some_and(|t| {
                t.value.starts_with(char::is_whitespace) || t.value.ends_with(char::is_whitespace)
            })
        });
        if needs_preserve {
            attrs.push(OoxmlAttribute::new(
                XmlNamespace::Xml,
                "space",
                Some(Arc::from("xml")),
                "preserve",
            ));
        }
    }
    attrs
}

pub(super) fn convert_run_to_deleted(
    run: &OoxmlElement,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
    created: &mut Vec<NodeId>,
) -> Arc<OoxmlElement> {
    let mut children = Vec::with_capacity(run.children.len());
    for child in &run.children {
        let Some(ce) = child.as_element() else {
            continue;
        };
        if is_rpr(ce) {
            let rpr = clone_subtree_fresh_ids(ce, alloc);
            collect_subtree_ids(&rpr, created);
            children.push(OoxmlNode::Element(rpr));
        } else if ce.kind == NodeKind::Text || (ce.kind == NodeKind::Generic && ce.is_wml("t")) {
            let attrs = preserved_xml_space_attrs(ce);
            let txt = clone_text_children(ce, alloc, created);
            let dt_id = alloc.alloc();
            created.push(dt_id);
            children.push(OoxmlNode::Element(builder.elem(
                dt_id,
                NodeKind::DeletedText,
                "delText",
                attrs,
                txt,
            )));
        } else if ce.kind == NodeKind::InstrText
            || (ce.kind == NodeKind::Generic && ce.is_wml("instrText"))
        {
            let attrs = preserved_xml_space_attrs(ce);
            let txt = clone_text_children(ce, alloc, created);
            let di_id = alloc.alloc();
            created.push(di_id);
            children.push(OoxmlNode::Element(builder.generic_wml(
                di_id,
                "delInstrText",
                attrs,
                txt,
            )));
        } else {
            let cloned = clone_subtree_fresh_ids(ce, alloc);
            collect_subtree_ids(&cloned, created);
            children.push(OoxmlNode::Element(cloned));
        }
    }
    let rid = alloc.alloc();
    created.push(rid);
    builder.elem(rid, NodeKind::Run, "r", run.attributes.to_vec(), children)
}

pub(super) fn flush_pending_del_runs(
    pending: &mut Vec<Arc<OoxmlElement>>,
    out: &mut Vec<OoxmlNode>,
    ctx: &mut TrackedDelCtx<'_>,
) {
    if pending.is_empty() {
        return;
    }
    let del_id = ctx.alloc.alloc();
    ctx.created.push(del_id);
    let children = pending.drain(..).map(OoxmlNode::Element).collect();
    let del = ctx.builder.elem(
        del_id,
        NodeKind::RevisionDelete,
        "del",
        ctx.meta.attrs(ctx.builder),
        children,
    );
    out.push(OoxmlNode::Element(del));
}
