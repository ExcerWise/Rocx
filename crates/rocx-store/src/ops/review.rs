//! Tracked-changes mutation primitives (`SetTrackRevisions`, tracked authoring, accept/reject).

use std::collections::BTreeSet;
use std::sync::Arc;

use rocx_contracts::{NodeId, PartId};

use crate::errors::StoreRejection;
use crate::namespaces::XmlNamespace;
use crate::ops::formatting::{
    apply_suppress_line_numbers_override, merged_property_children, sort_property_children,
    validate_properties,
};
use crate::ops::table::{
    SetTableCellPropsArgs, SetTableRowPropsArgs, TableMatrix, TablePropsArgs,
    TrackedTableCellPropertiesSpec, TrackedTablePropertiesSpec, TrackedTableRowPropertiesSpec,
    VMergeKind, build_empty_cell, cell_blocks, clone_row_for_insert, find_tbl_grid, find_tbl_pr,
    find_tc_pr, find_tr_pr, is_meaningful_cell_block, mutate_row_element_props,
    mutate_single_cell_props, mutate_tbl_pr_for_args, remove_rows_from_table,
    repair_vmerge_for_deleted_row, replace_cells_in_tr, replace_tbl_grid, sum_grid_width,
    update_tc_pr, update_tr_pr, validate_cell_props_args, validate_merge_rectangle,
    validate_row_props_args, validate_table_props_args, with_tc_w_and_span,
};
use crate::ops::text::{
    contains_section_mark, elem_utf16_len, is_run_like, is_skipped_inline,
    is_transparent_inline_wrapper, merge_joined_ppr, require_paragraph_editable_with_revisions,
    sdt_content_index, split_container_at_mode, split_inline_sdt_mode,
    split_paragraph_runs_at_tracked, split_run_node, validate_inline_plain_text,
};
use crate::ops::{
    ACCEPTED_PARAGRAPH_PROPERTIES, ACCEPTED_RUN_PROPERTIES, ADDITIVE_RUN_PROPERTIES,
    AppliedOpSummary, ImpactClass, MAX_PAGE_SIZE_TWIPS, OoxmlProperty, TreeDocOp, WmlBuilder,
    ancestor_sdt_lock, clone_ppr_without_sect_pr, clone_subtree_fresh_ids, collect_subtree_ids,
    commit_part_to_package, find_element_indexed, find_ppr, find_rpr, is_ppr, is_rpr,
    replace_element_in_part, subtree_has_locked_sdt, validate_non_empty_xml,
};
use crate::package::OoxmlPackage;
use crate::package_edit::update_settings_element_with;
use crate::revision_view::read_tracking_settings;
use crate::tree::{
    NodeIdAllocator, NodeKind, OoxmlAttribute, OoxmlElement, OoxmlNode, OoxmlPart, OoxmlText,
    PartIndex,
};
use crate::xml_util::is_valid_xml_text;

const MAX_REVIEW_DEPTH: usize = 64;

#[derive(Clone)]
struct RevisionMeta {
    rev_id: String,
    author: String,
    date: String,
}

impl RevisionMeta {
    fn parse(revision_id: i64, author: &str, date: &str) -> Result<Self, StoreRejection> {
        if revision_id < 0 {
            return Err(StoreRejection::InvalidArgs(
                "revision_id must be non-negative".to_owned(),
            ));
        }
        validate_non_empty_xml("author", author)?;
        if !is_valid_xml_text(date) || date.contains(['\n', '\r', '\t']) {
            return Err(StoreRejection::InvalidArgs(
                "date must be valid XML 1.0 text without CR/LF/TAB".to_owned(),
            ));
        }
        Ok(Self {
            rev_id: revision_id.to_string(),
            author: author.to_owned(),
            date: date.to_owned(),
        })
    }

    fn attrs(&self, builder: &WmlBuilder) -> Vec<OoxmlAttribute> {
        let mut attrs = vec![
            builder.attr("id", self.rev_id.as_str()),
            builder.attr("author", self.author.as_str()),
        ];
        if !self.date.is_empty() {
            attrs.push(builder.attr("date", self.date.as_str()));
        }
        attrs
    }
}

#[derive(Clone)]
struct TrackedParagraphTarget {
    part_id: PartId,
    paragraph_id: NodeId,
    start: usize,
    end: usize,
}

impl TrackedParagraphTarget {
    fn new(part_id: &PartId, paragraph_id: NodeId, start: usize, end: usize) -> Self {
        Self {
            part_id: part_id.clone(),
            paragraph_id,
            start,
            end,
        }
    }
}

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

fn tracked_op_author(op: &TreeDocOp) -> Option<&str> {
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

fn apply_review_op_inner(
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

fn apply_set_track_revisions(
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

fn is_ins_or_moveto_wrapper(elem: &OoxmlElement) -> bool {
    matches!(
        elem.kind,
        NodeKind::RevisionInsert | NodeKind::RevisionMoveTo
    ) || (elem.kind == NodeKind::Generic
        && elem.namespace == XmlNamespace::Wml
        && matches!(elem.local_name.as_ref(), "ins" | "moveTo"))
}

fn is_del_or_movefrom_wrapper(elem: &OoxmlElement) -> bool {
    matches!(
        elem.kind,
        NodeKind::RevisionDelete | NodeKind::RevisionMoveFrom
    ) || (elem.kind == NodeKind::Generic
        && elem.namespace == XmlNamespace::Wml
        && matches!(elem.local_name.as_ref(), "del" | "moveFrom"))
}

fn is_inline_descent_wrapper(elem: &OoxmlElement) -> bool {
    matches!(
        elem.kind,
        NodeKind::Hyperlink
            | NodeKind::FldSimple
            | NodeKind::RevisionInsert
            | NodeKind::RevisionMoveTo
    ) || is_transparent_inline_wrapper(elem)
        || is_ins_or_moveto_wrapper(elem)
}

fn clean_rpr_snapshot_children(rpr: &OoxmlElement, alloc: &mut NodeIdAllocator) -> Vec<OoxmlNode> {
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

fn push_elem_children_rev<'a>(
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

fn find_adjacent_clean_rpr(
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

fn build_ins_text_elem(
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

fn update_field_depth_run(ce: &OoxmlElement, depth: &mut usize) {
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

fn apply_insert_tracked_text(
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

fn clone_text_children(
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

fn preserved_xml_space_attrs(elem: &OoxmlElement) -> Vec<OoxmlAttribute> {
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

fn convert_run_to_deleted(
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

struct TrackedDelCtx<'a> {
    meta: &'a RevisionMeta,
    builder: &'a WmlBuilder,
    alloc: &'a mut NodeIdAllocator,
    created: &'a mut Vec<NodeId>,
    deleted: &'a mut Vec<NodeId>,
}

fn flush_pending_del_runs(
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

fn delete_tracked_container_child(
    ce: &Arc<OoxmlElement>,
    local_s: usize,
    local_e: usize,
    active_ins_author: Option<&str>,
    ctx: &mut TrackedDelCtx<'_>,
) -> Option<OoxmlNode> {
    if is_ins_or_moveto_wrapper(ce) {
        let next_author = if ce.kind == NodeKind::RevisionInsert || ce.is_wml("ins") {
            Some(ce.wml_attr("author").unwrap_or(""))
        } else {
            active_ins_author
        };
        let nested = delete_tracked_in_children(&ce.children, local_s, local_e, next_author, ctx);
        let has_kept = nested
            .iter()
            .any(|n| n.as_element().is_some_and(|e| !is_rpr(e) && !is_ppr(e)));
        if has_kept {
            return Some(OoxmlNode::Element(ce.with_children(nested)));
        }
        ctx.deleted.push(ce.id);
        return None;
    }
    if ce.kind == NodeKind::Hyperlink
        || ce.kind == NodeKind::FldSimple
        || is_transparent_inline_wrapper(ce)
    {
        let nested =
            delete_tracked_in_children(&ce.children, local_s, local_e, active_ins_author, ctx);
        return Some(OoxmlNode::Element(ce.with_children(nested)));
    }
    if (ce.kind == NodeKind::ContentControl || ce.is_wml("sdt"))
        && let Some(idx) = sdt_content_index(ce)
        && let Some(content) = ce.children[idx].as_element()
    {
        let nested =
            delete_tracked_in_children(&content.children, local_s, local_e, active_ins_author, ctx);
        let mut next_sdt = ce.children.to_vec();
        next_sdt[idx] = OoxmlNode::Element(content.with_children(nested));
        return Some(OoxmlNode::Element(ce.with_children(next_sdt)));
    }
    Some(OoxmlNode::Element(Arc::clone(ce)))
}

fn delete_tracked_in_children(
    children: &[OoxmlNode],
    del_start: usize,
    del_end: usize,
    active_ins_author: Option<&str>,
    ctx: &mut TrackedDelCtx<'_>,
) -> Vec<OoxmlNode> {
    let mut cursor = 0usize;
    let mut out = Vec::with_capacity(children.len());
    let mut pending_del_runs: Vec<Arc<OoxmlElement>> = Vec::new();
    let same_ins_author = active_ins_author == Some(ctx.meta.author.as_str());

    for child in children {
        let Some(ce) = child.as_element() else {
            flush_pending_del_runs(&mut pending_del_runs, &mut out, ctx);
            out.push(child.clone());
            continue;
        };
        if is_skipped_inline(ce) {
            flush_pending_del_runs(&mut pending_del_runs, &mut out, ctx);
            out.push(child.clone());
            continue;
        }
        let len = elem_utf16_len(ce);
        let c_start = cursor;
        let c_end = cursor + len;
        cursor = c_end;

        if len == 0 || c_end <= del_start || c_start >= del_end {
            flush_pending_del_runs(&mut pending_del_runs, &mut out, ctx);
            out.push(child.clone());
            continue;
        }
        if is_run_like(ce) {
            collect_subtree_ids(ce, ctx.deleted);
            if same_ins_author {
                flush_pending_del_runs(&mut pending_del_runs, &mut out, ctx);
            } else {
                pending_del_runs.push(convert_run_to_deleted(
                    ce,
                    ctx.builder,
                    ctx.alloc,
                    ctx.created,
                ));
            }
            continue;
        }

        flush_pending_del_runs(&mut pending_del_runs, &mut out, ctx);
        let local_s = del_start.saturating_sub(c_start);
        let local_e = (del_end - c_start).min(len);
        if let Some(kept) =
            delete_tracked_container_child(ce, local_s, local_e, active_ins_author, ctx)
        {
            out.push(kept);
        }
    }
    flush_pending_del_runs(&mut pending_del_runs, &mut out, ctx);
    out
}

fn apply_delete_tracked_range(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target: &TrackedParagraphTarget,
    meta: &RevisionMeta,
    alloc: &mut NodeIdAllocator,
) -> Result<AppliedOpSummary, StoreRejection> {
    if target.start >= target.end {
        return Err(StoreRejection::InvalidArgs(
            "DeleteTrackedRange requires start < end".to_owned(),
        ));
    }
    let part = pkg
        .part(&target.part_id)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    let para = require_paragraph_editable_with_revisions(
        &part,
        index,
        target.paragraph_id,
        target.start,
        target.end,
        true,
        false,
    )?;

    let builder = WmlBuilder::for_part(&part);
    let split_s = split_paragraph_runs_at_tracked(para, target.start, &builder, alloc)?;
    let split_both = split_paragraph_runs_at_tracked(&split_s, target.end, &builder, alloc)?;

    let mut created_nodes = Vec::new();
    let mut deleted_nodes = Vec::new();
    let mut ctx = TrackedDelCtx {
        meta,
        builder: &builder,
        alloc,
        created: &mut created_nodes,
        deleted: &mut deleted_nodes,
    };
    let next_children = delete_tracked_in_children(
        &split_both.children,
        target.start,
        target.end,
        None,
        &mut ctx,
    );
    let updated_para = split_both.with_children(next_children);
    let updated_part = replace_element_in_part(&part, index, target.paragraph_id, updated_para)?;
    commit_part_to_package(pkg, index, updated_part);

    Ok(AppliedOpSummary {
        impact: ImpactClass::TextLocal,
        dirty_nodes: vec![target.paragraph_id],
        created_nodes,
        deleted_nodes,
        touched_parts: vec![target.part_id.clone()],
    })
}

fn strip_mark_rev_from_ppr_children(children: Vec<OoxmlNode>) -> Vec<OoxmlNode> {
    let mut out = Vec::with_capacity(children.len());
    for child in children {
        let Some(ce) = child.as_element() else {
            out.push(child);
            continue;
        };
        if ce.is_wml("pPrChange") {
            continue;
        }
        if is_rpr(ce) {
            let kept: Vec<OoxmlNode> = ce
                .children
                .iter()
                .filter(|n| {
                    n.as_element().is_none_or(|e| {
                        !(e.namespace == XmlNamespace::Wml
                            && matches!(
                                e.local_name.as_ref(),
                                "ins" | "del" | "moveFrom" | "moveTo"
                            ))
                    })
                })
                .cloned()
                .collect();
            if !kept.is_empty() {
                out.push(OoxmlNode::Element(ce.with_children(kept)));
            }
            continue;
        }
        out.push(child);
    }
    out
}

fn attach_paragraph_mark_revision(
    ppr: Option<Arc<OoxmlElement>>,
    mark_local: &str,
    meta: &RevisionMeta,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Arc<OoxmlElement> {
    let mut base_children: Vec<OoxmlNode> =
        ppr.as_ref().map_or_else(Vec::new, |p| p.children.to_vec());

    let mark_elem = builder.generic_wml(alloc.alloc(), mark_local, meta.attrs(builder), Vec::new());
    let existing_rpr_pos = base_children
        .iter()
        .position(|c| c.as_element().is_some_and(|e| is_rpr(e)));

    if let Some(pos) = existing_rpr_pos
        && let Some(rpr_elem) = base_children[pos].as_element()
    {
        let mut rpr_children: Vec<OoxmlNode> = rpr_elem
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
        rpr_children.push(OoxmlNode::Element(mark_elem));
        let sorted_rpr = sort_property_children("rPr", rpr_children);
        base_children[pos] = OoxmlNode::Element(rpr_elem.with_children(sorted_rpr));
    } else {
        let new_rpr = builder.elem(
            alloc.alloc(),
            NodeKind::RunProperties,
            "rPr",
            Vec::new(),
            vec![OoxmlNode::Element(mark_elem)],
        );
        base_children.push(OoxmlNode::Element(new_rpr));
    }

    let sorted_ppr = sort_property_children("pPr", base_children);
    match ppr {
        Some(existing) => existing.with_children(sorted_ppr),
        None => builder.elem(
            alloc.alloc(),
            NodeKind::ParagraphProperties,
            "pPr",
            Vec::new(),
            sorted_ppr,
        ),
    }
}

fn build_tracked_tail_ppr(
    head_ppr_orig: Option<&Arc<OoxmlElement>>,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Option<Arc<OoxmlElement>> {
    let mut tail_ppr_children = head_ppr_orig
        .and_then(|p| clone_ppr_without_sect_pr(p, alloc))
        .map_or_else(Vec::new, |p| {
            strip_mark_rev_from_ppr_children(p.children.to_vec())
        });
    if let Some(sect_pr) = head_ppr_orig.and_then(|p| {
        p.children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|e| e.is_wml("sectPr"))
    }) {
        tail_ppr_children.push(OoxmlNode::Element(clone_subtree_fresh_ids(sect_pr, alloc)));
    }
    (!tail_ppr_children.is_empty()).then(|| {
        let sorted = sort_property_children("pPr", tail_ppr_children);
        builder.elem(
            alloc.alloc(),
            NodeKind::ParagraphProperties,
            "pPr",
            Vec::new(),
            sorted,
        )
    })
}

fn route_split_inline_child(
    child: &OoxmlNode,
    ce: &Arc<OoxmlElement>,
    bounds: (usize, usize, usize),
    head_children: &mut Vec<OoxmlNode>,
    tail_children: &mut Vec<OoxmlNode>,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Result<(), StoreRejection> {
    let (c_start, c_end, offset) = bounds;
    let len = c_end - c_start;
    if len == 0 {
        if c_start <= offset {
            head_children.push(child.clone());
        } else {
            tail_children.push(child.clone());
        }
        return Ok(());
    }
    if c_end <= offset {
        head_children.push(child.clone());
        return Ok(());
    }
    if c_start >= offset {
        tail_children.push(child.clone());
        return Ok(());
    }
    let (left, right) = if is_run_like(ce) {
        split_run_node(ce, offset - c_start, builder, alloc)?
    } else if is_inline_descent_wrapper(ce) {
        split_container_at_mode(ce, offset - c_start, true, builder, alloc)?
    } else if ce.kind == NodeKind::ContentControl || ce.is_wml("sdt") {
        split_inline_sdt_mode(ce, offset - c_start, true, builder, alloc)?
    } else {
        (Some(Arc::clone(ce)), None)
    };
    if let Some(l) = left {
        head_children.push(OoxmlNode::Element(l));
    }
    if let Some(r) = right {
        tail_children.push(OoxmlNode::Element(r));
    }
    Ok(())
}

fn apply_split_paragraph_tracked(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target_part: &PartId,
    paragraph_id: NodeId,
    offset: usize,
    meta: &RevisionMeta,
    alloc: &mut NodeIdAllocator,
) -> Result<AppliedOpSummary, StoreRejection> {
    let part = pkg
        .part(target_part)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    let para = require_paragraph_editable_with_revisions(
        &part,
        index,
        paragraph_id,
        offset,
        offset,
        true,
        false,
    )?;
    let parent_id = index
        .parent_of(paragraph_id)
        .ok_or(StoreRejection::NodeNotFound)?;
    let loc = index
        .location(paragraph_id)
        .ok_or(StoreRejection::NodeNotFound)?;
    let parent =
        find_element_indexed(&part, index, parent_id).ok_or(StoreRejection::NodeNotFound)?;

    let builder = WmlBuilder::for_part(&part);
    let head_ppr_orig = find_ppr(para).map(|(_, p)| Arc::clone(p));
    let head_ppr_base = head_ppr_orig
        .as_ref()
        .and_then(|p| clone_ppr_without_sect_pr(p, alloc));
    let head_ppr = attach_paragraph_mark_revision(head_ppr_base, "ins", meta, &builder, alloc);
    let tail_ppr = build_tracked_tail_ppr(head_ppr_orig.as_ref(), &builder, alloc);

    let mut head_children = vec![OoxmlNode::Element(head_ppr)];
    let mut tail_children = Vec::new();
    if let Some(tppr) = tail_ppr {
        tail_children.push(OoxmlNode::Element(tppr));
    }

    let mut cursor = 0usize;
    for child in &para.children {
        let Some(ce) = child.as_element() else {
            continue;
        };
        if is_ppr(ce) {
            continue;
        }
        let c_start = cursor;
        let c_end = cursor + elem_utf16_len(ce);
        cursor = c_end;
        route_split_inline_child(
            child,
            ce,
            (c_start, c_end, offset),
            &mut head_children,
            &mut tail_children,
            &builder,
            alloc,
        )?;
    }

    let tail_id = alloc.alloc();
    let head_para = para.with_children(head_children);
    let tail_para = builder.elem(tail_id, NodeKind::Paragraph, "p", Vec::new(), tail_children);

    let mut next_parent_children = parent.children.to_vec();
    next_parent_children[loc.child_index] = OoxmlNode::Element(head_para);
    next_parent_children.insert(loc.child_index + 1, OoxmlNode::Element(tail_para));
    let updated_parent = parent.with_children(next_parent_children);
    let updated_part = replace_element_in_part(&part, index, parent_id, updated_parent)?;
    commit_part_to_package(pkg, index, updated_part);

    Ok(AppliedOpSummary {
        impact: ImpactClass::FlowStructural,
        dirty_nodes: vec![paragraph_id],
        created_nodes: vec![tail_id],
        deleted_nodes: Vec::new(),
        touched_parts: vec![target_part.clone()],
    })
}

fn apply_join_paragraphs_tracked(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target_part: &PartId,
    first_id: NodeId,
    second_id: NodeId,
    meta: &RevisionMeta,
    alloc: &mut NodeIdAllocator,
) -> Result<AppliedOpSummary, StoreRejection> {
    if first_id == second_id {
        return Err(StoreRejection::NotAdjacentSiblings);
    }
    let part = pkg
        .part(target_part)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    let loc1 = index
        .location(first_id)
        .ok_or(StoreRejection::NodeNotFound)?;
    let loc2 = index
        .location(second_id)
        .ok_or(StoreRejection::NodeNotFound)?;
    if loc1.parent != loc2.parent
        || loc1.parent.is_none()
        || loc1.child_index + 1 != loc2.child_index
    {
        return Err(StoreRejection::NotAdjacentSiblings);
    }
    let first = find_element_indexed(&part, index, first_id).ok_or(StoreRejection::NodeNotFound)?;
    let second =
        find_element_indexed(&part, index, second_id).ok_or(StoreRejection::NodeNotFound)?;
    if first.kind != NodeKind::Paragraph || second.kind != NodeKind::Paragraph {
        return Err(StoreRejection::InvalidOperation(
            "JoinParagraphsTracked requires two paragraphs".to_owned(),
        ));
    }
    let l1 = ancestor_sdt_lock(&part, index, first_id);
    let l2 = ancestor_sdt_lock(&part, index, second_id);
    if l1.content_locked || l1.data_bound || l2.content_locked || l2.data_bound {
        return Err(StoreRejection::ContentControlLocked);
    }

    let builder = WmlBuilder::for_part(&part);
    let orig_ppr = find_ppr(first).map(|(_, p)| Arc::clone(p));
    let updated_ppr = attach_paragraph_mark_revision(orig_ppr, "del", meta, &builder, alloc);

    let mut next_children = Vec::with_capacity(first.children.len() + 1);
    next_children.push(OoxmlNode::Element(updated_ppr));
    for child in &first.children {
        if child.as_element().is_none_or(|e| !is_ppr(e)) {
            next_children.push(child.clone());
        }
    }

    let updated_first = first.with_children(next_children);
    let updated_part = replace_element_in_part(&part, index, first_id, updated_first)?;
    commit_part_to_package(pkg, index, updated_part);

    Ok(AppliedOpSummary {
        impact: ImpactClass::FlowStructural,
        dirty_nodes: vec![first_id],
        created_nodes: Vec::new(),
        deleted_nodes: Vec::new(),
        touched_parts: vec![target_part.clone()],
    })
}

fn filter_prior_without_pr_change(live_prior: &[OoxmlNode], change_local: &str) -> Vec<OoxmlNode> {
    live_prior
        .iter()
        .filter(|n| n.as_element().is_none_or(|e| !e.is_wml(change_local)))
        .cloned()
        .collect()
}

fn replace_leading_pr(
    children: &[OoxmlNode],
    new_pr: Option<Arc<OoxmlElement>>,
    is_target_pr: fn(&OoxmlElement) -> bool,
) -> Vec<OoxmlNode> {
    let extra = usize::from(new_pr.is_some());
    let mut out = Vec::with_capacity(children.len() + extra);
    if let Some(pr) = new_pr {
        out.push(OoxmlNode::Element(pr));
    }
    for child in children {
        if child.as_element().is_none_or(|e| !is_target_pr(e)) {
            out.push(child.clone());
        }
    }
    out
}

fn build_rpr_with_tracked_change(
    run: &Arc<OoxmlElement>,
    properties: &[OoxmlProperty],
    meta: Option<&RevisionMeta>,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Arc<OoxmlElement> {
    let existing_rpr = find_rpr(run).map(|(_, r)| r);
    let live_prior = existing_rpr.map_or(&[][..], |r| &r.children);
    let filtered_prior;
    let merge_prior = match meta {
        Some(_) => {
            filtered_prior = filter_prior_without_pr_change(live_prior, "rPrChange");
            &filtered_prior[..]
        }
        None => live_prior,
    };
    let mut merged = merged_property_children(
        "rPr",
        merge_prior,
        properties,
        &ACCEPTED_RUN_PROPERTIES,
        &ADDITIVE_RUN_PROPERTIES,
        builder,
        alloc,
    );
    if let Some(meta) = meta {
        let prior_clean_children =
            existing_rpr.map_or_else(Vec::new, |r| clean_rpr_snapshot_children(r, alloc));
        let snapshot_rpr = builder.elem(
            alloc.alloc(),
            NodeKind::RunProperties,
            "rPr",
            Vec::new(),
            prior_clean_children,
        );
        let change_elem = builder.generic_wml(
            alloc.alloc(),
            "rPrChange",
            meta.attrs(builder),
            vec![OoxmlNode::Element(snapshot_rpr)],
        );
        merged.push(OoxmlNode::Element(change_elem));
    }
    let sorted = sort_property_children("rPr", merged);
    let new_rpr = (!sorted.is_empty()).then(|| match existing_rpr {
        Some(prev) => prev.with_children(sorted),
        None => builder.elem(
            alloc.alloc(),
            NodeKind::RunProperties,
            "rPr",
            Vec::new(),
            sorted,
        ),
    });
    run.with_children(replace_leading_pr(&run.children, new_rpr, is_rpr))
}

fn format_tracked_runs_in_children(
    children: &[OoxmlNode],
    range: (usize, usize),
    properties: &[OoxmlProperty],
    meta: Option<&RevisionMeta>,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Vec<OoxmlNode> {
    let (start, end) = range;
    let mut cursor = 0usize;
    let mut out = Vec::with_capacity(children.len());
    for child in children {
        let Some(ce) = child.as_element() else {
            out.push(child.clone());
            continue;
        };
        if is_skipped_inline(ce) {
            out.push(child.clone());
            continue;
        }
        let len = elem_utf16_len(ce);
        let c_start = cursor;
        let c_end = cursor + len;
        cursor = c_end;

        if len == 0 || c_end <= start || c_start >= end {
            out.push(child.clone());
            continue;
        }
        let sub_range = (start.saturating_sub(c_start), (end - c_start).min(len));
        if is_run_like(ce) {
            out.push(OoxmlNode::Element(build_rpr_with_tracked_change(
                ce, properties, meta, builder, alloc,
            )));
        } else if is_inline_descent_wrapper(ce) {
            let nested = format_tracked_runs_in_children(
                &ce.children,
                sub_range,
                properties,
                meta,
                builder,
                alloc,
            );
            out.push(OoxmlNode::Element(ce.with_children(nested)));
        } else if (ce.kind == NodeKind::ContentControl || ce.is_wml("sdt"))
            && let Some(idx) = sdt_content_index(ce)
            && let Some(content) = ce.children[idx].as_element()
        {
            let nested = format_tracked_runs_in_children(
                &content.children,
                sub_range,
                properties,
                meta,
                builder,
                alloc,
            );
            let mut next_sdt = ce.children.to_vec();
            next_sdt[idx] = OoxmlNode::Element(content.with_children(nested));
            out.push(OoxmlNode::Element(ce.with_children(next_sdt)));
        } else {
            out.push(child.clone());
        }
    }
    out
}

fn apply_set_run_properties_tracked(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target: &TrackedParagraphTarget,
    properties: &[OoxmlProperty],
    meta: &RevisionMeta,
    alloc: &mut NodeIdAllocator,
) -> Result<AppliedOpSummary, StoreRejection> {
    if target.start >= target.end {
        return Err(StoreRejection::InvalidArgs(
            "SetRunPropertiesTracked requires start < end".to_owned(),
        ));
    }
    validate_properties(
        properties,
        &ACCEPTED_RUN_PROPERTIES,
        &ADDITIVE_RUN_PROPERTIES,
    )?;
    let change_meta = (!read_tracking_settings(pkg).do_not_track_formatting).then_some(meta);
    let part = pkg
        .part(&target.part_id)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    let para = require_paragraph_editable_with_revisions(
        &part,
        index,
        target.paragraph_id,
        target.start,
        target.end,
        true,
        false,
    )?;

    let builder = WmlBuilder::for_part(&part);
    let split_s = split_paragraph_runs_at_tracked(para, target.start, &builder, alloc)?;
    let split_both = split_paragraph_runs_at_tracked(&split_s, target.end, &builder, alloc)?;
    let next_children = format_tracked_runs_in_children(
        &split_both.children,
        (target.start, target.end),
        properties,
        change_meta,
        &builder,
        alloc,
    );
    let updated_para = split_both.with_children(next_children);
    let updated_part = replace_element_in_part(&part, index, target.paragraph_id, updated_para)?;
    commit_part_to_package(pkg, index, updated_part);

    Ok(AppliedOpSummary {
        impact: ImpactClass::ParagraphLocal,
        dirty_nodes: vec![target.paragraph_id],
        created_nodes: Vec::new(),
        deleted_nodes: Vec::new(),
        touched_parts: vec![target.part_id.clone()],
    })
}

fn clean_ppr_snapshot_children(ppr: &OoxmlElement, alloc: &mut NodeIdAllocator) -> Vec<OoxmlNode> {
    let mut out = Vec::new();
    for child in &ppr.children {
        let Some(ce) = child.as_element() else {
            continue;
        };
        if ce.is_wml("sectPr") || ce.is_wml("pPrChange") {
            continue;
        }
        if is_rpr(ce) {
            let clean = clean_rpr_snapshot_children(ce, alloc);
            if !clean.is_empty() {
                let cloned = Arc::new(OoxmlElement {
                    id: alloc.alloc(),
                    children: clean.into_boxed_slice(),
                    ..ce.as_ref().clone()
                });
                out.push(OoxmlNode::Element(cloned));
            }
            continue;
        }
        out.push(OoxmlNode::Element(clone_subtree_fresh_ids(ce, alloc)));
    }
    out
}

struct TrackedParagraphPropsInput<'a> {
    target_part: &'a PartId,
    paragraph_id: NodeId,
    properties: &'a [OoxmlProperty],
    suppress_line_numbers: Option<bool>,
    meta: &'a RevisionMeta,
}

fn apply_set_paragraph_properties_tracked(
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

#[derive(Clone, Copy)]
pub(crate) enum RevisionSelection<'a> {
    Ids(&'a BTreeSet<String>),
    All,
}

fn is_matching_id(elem: &OoxmlElement, selection: RevisionSelection<'_>) -> bool {
    match selection {
        RevisionSelection::Ids(target_ids) => elem
            .wml_attr("id")
            .is_some_and(|id| target_ids.contains(id.trim())),
        RevisionSelection::All => true,
    }
}

fn is_property_change_local(local: &str) -> bool {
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

fn is_range_marker_elem(elem: &OoxmlElement) -> bool {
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

fn restore_deleted_leaf_in_node(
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

fn restore_unwrapped_deleted_leaves_in_elem(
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
        return match restore_deleted_leaf_in_node(OoxmlNode::Element(Arc::clone(elem)), builder, alloc)
        {
            OoxmlNode::Element(e) => e,
            OoxmlNode::Text(_) => Arc::clone(elem),
        };
    }
    let next_children: Vec<OoxmlNode> = elem
        .children
        .iter()
        .map(|c| match c {
            OoxmlNode::Element(ce) => OoxmlNode::Element(
                restore_unwrapped_deleted_leaves_in_elem(ce, builder, alloc),
            ),
            OoxmlNode::Text(_) => c.clone(),
        })
        .collect();
    elem.with_children(next_children)
}

fn collect_hoisted_comment_markers(elem: &OoxmlElement, out: &mut Vec<OoxmlNode>) {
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

fn pr_container_snapshot_children(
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

fn extract_live_ppr_mark_elems(nodes: &[OoxmlNode], alloc: &mut NodeIdAllocator) -> Vec<OoxmlNode> {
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

fn merge_restored_ppr_rpr_marks(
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

struct PrResolveOpts<'a> {
    container_local: &'a str,
    target_ids: RevisionSelection<'a>,
    accept: bool,
    prior_changed: bool,
}

fn resolve_pr_change_in_container(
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

fn strip_ppr_rpr_marks(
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

fn parse_numbering_original(original: &str) -> (Option<String>, Option<String>) {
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

fn upsert_num_pr_val_child(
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

fn resolve_num_pr_node(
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

fn resolve_ppr_child(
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

fn resolve_ppr_node(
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

struct TrPrResolveOut {
    resolved: Option<Arc<OoxmlElement>>,
    changed: bool,
    delete_row: bool,
    unwrap_deleted_leaves: bool,
}

fn resolve_tr_pr_node(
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

struct TcPrResolveOut {
    resolved: Option<Arc<OoxmlElement>>,
    changed: bool,
    delete_cell: bool,
    unwrap_deleted_leaves: bool,
}

fn apply_vmerge_orig_on_reject(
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

fn resolve_tc_pr_node(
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

#[derive(Clone, Copy, PartialEq, Eq)]
enum MergeMode {
    Strict,
    StripUnmergeable,
}

#[derive(Clone, Copy)]
struct ResolveRevisionsCfg<'a> {
    target_ids: RevisionSelection<'a>,
    accept: bool,
    merge_mode: MergeMode,
}

#[derive(Default)]
struct CustomXmlResolveState {
    unwrap_range_ids: BTreeSet<String>,
}

fn custom_xml_range_kind(elem: &OoxmlElement) -> Option<(bool, bool)> {
    if elem.namespace != XmlNamespace::Wml {
        return None;
    }
    match elem.local_name.as_ref() {
        "customXmlInsRangeStart" | "customXmlMoveToRangeStart" => Some((true, false)),
        "customXmlInsRangeEnd" | "customXmlMoveToRangeEnd" => Some((false, false)),
        "customXmlDelRangeStart" | "customXmlMoveFromRangeStart" => Some((true, true)),
        "customXmlDelRangeEnd" | "customXmlMoveFromRangeEnd" => Some((false, true)),
        _ => None,
    }
}

fn unwrap_wrapper_children(
    wrapper: &OoxmlElement,
    cfg: ResolveRevisionsCfg<'_>,
    cx_state: &mut CustomXmlResolveState,
    convert_deleted: bool,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Result<Vec<OoxmlNode>, StoreRejection> {
    let mut out = Vec::with_capacity(wrapper.children.len());
    for child in &wrapper.children {
        let Some(ce) = child.as_element() else {
            out.push(child.clone());
            continue;
        };
        let resolved = resolve_element_revisions(ce, cfg, cx_state, builder, alloc)?;
        for node in resolved.nodes {
            if convert_deleted {
                out.push(restore_deleted_leaf_in_node(node, builder, alloc));
            } else {
                out.push(node);
            }
        }
    }
    Ok(out)
}

struct ElementResolveOut {
    nodes: Vec<OoxmlNode>,
    changed: bool,
    merge_with_next: bool,
    delete_row: bool,
    delete_cell: bool,
    unwrap_deleted_leaves: bool,
}

fn is_property_container_local(elem: &OoxmlElement) -> Option<&'static str> {
    if elem.namespace != XmlNamespace::Wml {
        return None;
    }
    match elem.local_name.as_ref() {
        "rPr" => Some("rPr"),
        "tblPr" => Some("tblPr"),
        "tblPrEx" => Some("tblPrEx"),
        "sectPr" => Some("sectPr"),
        "tblGrid" => Some("tblGrid"),
        _ => None,
    }
}

fn nodes_have_only_rpr_or_empty(nodes: &[OoxmlNode]) -> bool {
    !nodes
        .iter()
        .any(|c| c.as_element().is_some_and(|e| !is_rpr(e)) || c.is_text())
}

fn merge_two_paragraphs(
    acc_para: &Arc<OoxmlElement>,
    next_para: &Arc<OoxmlElement>,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Arc<OoxmlElement> {
    let merged_ppr = merge_joined_ppr(acc_para, next_para, builder, alloc);
    let mut combined = Vec::new();
    if let Some(ppr) = merged_ppr {
        combined.push(OoxmlNode::Element(ppr));
    }
    for c in acc_para.children.iter().chain(next_para.children.iter()) {
        if c.as_element().is_none_or(|e| !is_ppr(e)) {
            combined.push(c.clone());
        }
    }
    acc_para.with_children(combined)
}

fn try_next_paragraph(
    resolved_items: &[(OoxmlNode, bool)],
    idx: usize,
    merge_mode: MergeMode,
) -> Result<Option<(&Arc<OoxmlElement>, bool)>, StoreRejection> {
    let next_para = resolved_items.get(idx).and_then(|(node, next_merge)| {
        node.as_element()
            .filter(|e| e.kind == NodeKind::Paragraph)
            .map(|e| (e, *next_merge))
    });
    match (next_para, merge_mode) {
        (Some(found), _) => Ok(Some(found)),
        (None, MergeMode::StripUnmergeable) => Ok(None),
        (None, MergeMode::Strict) => Err(StoreRejection::NotAdjacentSiblings),
    }
}

fn merge_sibling_paragraphs_in_resolved(
    resolved_items: Vec<(OoxmlNode, bool)>,
    merge_mode: MergeMode,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
    changed: &mut bool,
) -> Result<Vec<OoxmlNode>, StoreRejection> {
    let mut merged_nodes = Vec::with_capacity(resolved_items.len());
    let mut idx = 0usize;
    while idx < resolved_items.len() {
        let (cur_node, mut needs_merge) = resolved_items[idx].clone();
        idx += 1;
        if !needs_merge {
            merged_nodes.push(cur_node);
            continue;
        }
        let Some(mut acc_para) = cur_node
            .as_element()
            .filter(|e| e.kind == NodeKind::Paragraph)
            .cloned()
        else {
            if merge_mode == MergeMode::Strict {
                return Err(StoreRejection::NotAdjacentSiblings);
            }
            merged_nodes.push(cur_node);
            continue;
        };
        while needs_merge {
            let Some((next_para, next_merge)) =
                try_next_paragraph(&resolved_items, idx, merge_mode)?
            else {
                break;
            };
            idx += 1;
            *changed = true;
            acc_para = merge_two_paragraphs(&acc_para, next_para, builder, alloc);
            needs_merge = next_merge;
        }
        merged_nodes.push(OoxmlNode::Element(acc_para));
    }
    Ok(merged_nodes)
}

fn resolve_custom_xml_range_marker(
    elem: &OoxmlElement,
    cfg: ResolveRevisionsCfg<'_>,
    cx_state: &mut CustomXmlResolveState,
) -> Option<ElementResolveOut> {
    let (is_start, is_del_like) = custom_xml_range_kind(elem)?;
    if !is_matching_id(elem, cfg.target_ids) {
        return None;
    }
    let id = elem
        .wml_attr("id")
        .or_else(|| elem.attr(&XmlNamespace::None, "id"))
        .map(str::trim)
        .unwrap_or("");
    let should_unwrap = (cfg.accept && is_del_like) || (!cfg.accept && !is_del_like);
    if is_start {
        if should_unwrap && !id.is_empty() {
            cx_state.unwrap_range_ids.insert(id.to_owned());
        }
    } else if !id.is_empty() {
        cx_state.unwrap_range_ids.remove(id);
    }
    Some(ElementResolveOut {
        nodes: Vec::new(),
        changed: true,
        merge_with_next: false,
        delete_row: false,
        delete_cell: false,
        unwrap_deleted_leaves: false,
    })
}

fn custom_xml_has_leading_displaced_unwrap_start(
    elem: &OoxmlElement,
    cfg: ResolveRevisionsCfg<'_>,
) -> bool {
    let mut stack = vec![elem];
    while let Some(cur) = stack.pop() {
        for child in &cur.children {
            let Some(ce) = child.as_element() else {
                continue;
            };
            if let Some((true, is_del_like)) = custom_xml_range_kind(ce)
                && is_matching_id(ce, cfg.target_ids)
                && ce.wml_attr("displacedByCustomXml") == Some("next")
            {
                return (cfg.accept && is_del_like) || (!cfg.accept && !is_del_like);
            }
            if ce.is_wml("customXmlPr")
                || is_ppr(ce)
                || is_rpr(ce)
                || is_range_marker_elem(ce)
                || is_skipped_inline(ce)
                || (ce.namespace == XmlNamespace::Wml
                    && matches!(
                        ce.local_name.as_ref(),
                        "proofErr" | "lastRenderedPageBreak"
                    ))
            {
                continue;
            }
            if ce.kind == NodeKind::Paragraph || ce.is_wml("p") || is_run_like(ce) {
                stack.push(ce.as_ref());
                break;
            }
            break;
        }
    }
    false
}

fn resolve_inline_leaf_revision(
    elem: &Arc<OoxmlElement>,
    cfg: ResolveRevisionsCfg<'_>,
    cx_state: &mut CustomXmlResolveState,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Result<Option<ElementResolveOut>, StoreRejection> {
    if is_range_marker_elem(elem) && is_matching_id(elem, cfg.target_ids) {
        return Ok(Some(ElementResolveOut {
            nodes: Vec::new(),
            changed: true,
            merge_with_next: false,
            delete_row: false,
            delete_cell: false,
            unwrap_deleted_leaves: false,
        }));
    }
    if let Some(cx_marker_out) = resolve_custom_xml_range_marker(elem, cfg, cx_state) {
        return Ok(Some(cx_marker_out));
    }
    if elem.kind == NodeKind::Generic
        && elem.is_wml("delInstrText")
        && matches!(cfg.target_ids, RevisionSelection::All)
    {
        let nodes = if cfg.accept {
            Vec::new()
        } else {
            vec![restore_deleted_leaf_in_node(
                OoxmlNode::Element(Arc::clone(elem)),
                builder,
                alloc,
            )]
        };
        return Ok(Some(ElementResolveOut {
            nodes,
            changed: true,
            merge_with_next: false,
            delete_row: false,
            delete_cell: false,
            unwrap_deleted_leaves: false,
        }));
    }
    if is_ins_or_moveto_wrapper(elem) && is_matching_id(elem, cfg.target_ids) {
        let nodes = if cfg.accept {
            unwrap_wrapper_children(elem, cfg, cx_state, false, builder, alloc)?
        } else {
            let mut hoisted = Vec::new();
            collect_hoisted_comment_markers(elem, &mut hoisted);
            hoisted
        };
        return Ok(Some(ElementResolveOut {
            nodes,
            changed: true,
            merge_with_next: false,
            delete_row: false,
            delete_cell: false,
            unwrap_deleted_leaves: false,
        }));
    }
    if is_del_or_movefrom_wrapper(elem) && is_matching_id(elem, cfg.target_ids) {
        let nodes = if cfg.accept {
            let mut hoisted = Vec::new();
            collect_hoisted_comment_markers(elem, &mut hoisted);
            hoisted
        } else {
            unwrap_wrapper_children(elem, cfg, cx_state, true, builder, alloc)?
        };
        return Ok(Some(ElementResolveOut {
            nodes,
            changed: true,
            merge_with_next: false,
            delete_row: false,
            delete_cell: false,
            unwrap_deleted_leaves: false,
        }));
    }
    Ok(None)
}

fn resolve_element_revisions(
    elem: &Arc<OoxmlElement>,
    cfg: ResolveRevisionsCfg<'_>,
    cx_state: &mut CustomXmlResolveState,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Result<ElementResolveOut, StoreRejection> {
    if elem.kind == NodeKind::Table {
        return resolve_table_revisions(elem, cfg, cx_state, builder, alloc);
    }
    if let Some(leaf_out) = resolve_inline_leaf_revision(elem, cfg, cx_state, builder, alloc)? {
        return Ok(leaf_out);
    }
    if is_ppr(elem) {
        let (resolved, changed, merge_with_next) =
            resolve_ppr_node(elem, cfg.target_ids, cfg.accept, builder, alloc);
        return Ok(ElementResolveOut {
            nodes: resolved.into_iter().map(OoxmlNode::Element).collect(),
            changed,
            merge_with_next,
            delete_row: false,
            delete_cell: false,
            unwrap_deleted_leaves: false,
        });
    }
    if elem.is_wml("trPr") {
        let out = resolve_tr_pr_node(elem, cfg.target_ids, cfg.accept, builder, alloc);
        return Ok(ElementResolveOut {
            nodes: out.resolved.into_iter().map(OoxmlNode::Element).collect(),
            changed: out.changed,
            merge_with_next: false,
            delete_row: out.delete_row,
            delete_cell: false,
            unwrap_deleted_leaves: out.unwrap_deleted_leaves,
        });
    }
    if elem.is_wml("tcPr") {
        let out = resolve_tc_pr_node(elem, cfg.target_ids, cfg.accept, builder, alloc);
        return Ok(ElementResolveOut {
            nodes: out.resolved.into_iter().map(OoxmlNode::Element).collect(),
            changed: out.changed,
            merge_with_next: false,
            delete_row: false,
            delete_cell: out.delete_cell,
            unwrap_deleted_leaves: out.unwrap_deleted_leaves,
        });
    }
    if let Some(prop_local) = is_property_container_local(elem) {
        let (resolved, changed) = resolve_pr_change_in_container(
            elem,
            PrResolveOpts {
                container_local: prop_local,
                target_ids: cfg.target_ids,
                accept: cfg.accept,
                prior_changed: false,
            },
            builder,
            alloc,
        );
        return Ok(ElementResolveOut {
            nodes: resolved.into_iter().map(OoxmlNode::Element).collect(),
            changed,
            merge_with_next: false,
            delete_row: false,
            delete_cell: false,
            unwrap_deleted_leaves: false,
        });
    }

    let unwrap_custom_xml = elem.is_wml("customXml")
        && (!cx_state.unwrap_range_ids.is_empty()
            || custom_xml_has_leading_displaced_unwrap_start(elem, cfg));

    let mut changed = unwrap_custom_xml;
    let mut merge_self = false;
    let mut delete_self_row = false;
    let mut delete_self_cell = false;
    let mut unwrap_self_deleted_leaves = false;
    let mut resolved_items: Vec<(OoxmlNode, bool)> = Vec::with_capacity(elem.children.len());
    for child in &elem.children {
        let Some(ce) = child.as_element() else {
            if !unwrap_custom_xml {
                resolved_items.push((child.clone(), false));
            }
            continue;
        };
        if unwrap_custom_xml && ce.is_wml("customXmlPr") {
            continue;
        }
        let sub = resolve_element_revisions(ce, cfg, cx_state, builder, alloc)?;
        if sub.changed {
            changed = true;
        }
        if elem.kind == NodeKind::Paragraph && sub.merge_with_next {
            merge_self = true;
        }
        if elem.kind == NodeKind::TableRow && sub.delete_row {
            delete_self_row = true;
        }
        if elem.kind == NodeKind::TableRow && sub.unwrap_deleted_leaves {
            unwrap_self_deleted_leaves = true;
        }
        if elem.kind == NodeKind::TableCell && sub.delete_cell {
            delete_self_cell = true;
        }
        if elem.kind == NodeKind::TableCell && sub.unwrap_deleted_leaves {
            unwrap_self_deleted_leaves = true;
        }
        let sub_merge = sub.merge_with_next;
        let count = sub.nodes.len();
        for (idx, n) in sub.nodes.into_iter().enumerate() {
            resolved_items.push((
                n,
                idx + 1 == count && sub_merge && ce.kind == NodeKind::Paragraph,
            ));
        }
    }

    let mut merged_nodes = merge_sibling_paragraphs_in_resolved(
        resolved_items,
        cfg.merge_mode,
        builder,
        alloc,
        &mut changed,
    )?;
    if unwrap_self_deleted_leaves {
        changed = true;
        merged_nodes = merged_nodes
            .into_iter()
            .map(|n| match n {
                OoxmlNode::Element(ce) => {
                    OoxmlNode::Element(restore_unwrapped_deleted_leaves_in_elem(&ce, builder, alloc))
                }
                OoxmlNode::Text(_) => n,
            })
            .collect();
    }
    if unwrap_custom_xml {
        return Ok(ElementResolveOut {
            nodes: merged_nodes,
            changed: true,
            merge_with_next: merge_self,
            delete_row: delete_self_row,
            delete_cell: delete_self_cell,
            unwrap_deleted_leaves: false,
        });
    }
    if changed
        && ((is_run_like(elem) && nodes_have_only_rpr_or_empty(&merged_nodes))
            || ((is_ins_or_moveto_wrapper(elem) || is_del_or_movefrom_wrapper(elem))
                && merged_nodes.is_empty()))
    {
        return Ok(ElementResolveOut {
            nodes: Vec::new(),
            changed: true,
            merge_with_next: merge_self,
            delete_row: delete_self_row,
            delete_cell: delete_self_cell,
            unwrap_deleted_leaves: false,
        });
    }

    let next_elem = if changed {
        elem.with_children(merged_nodes)
    } else {
        Arc::clone(elem)
    };
    Ok(ElementResolveOut {
        nodes: vec![OoxmlNode::Element(next_elem)],
        changed,
        merge_with_next: merge_self,
        delete_row: delete_self_row,
        delete_cell: delete_self_cell,
        unwrap_deleted_leaves: false,
    })
}

fn repair_vmerge_for_deleted_cell(
    matrix: &TableMatrix,
    row_idx: usize,
    col_range: (usize, usize),
    cell_id: NodeId,
    rows_mut: &mut [Arc<OoxmlElement>],
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) {
    let (cell_col_start, cell_col_span) = col_range;
    let Some(next_row_slots) = matrix.slots.get(row_idx + 1) else {
        return;
    };
    let Some(next_slot) = next_row_slots.get(cell_col_start).copied().flatten() else {
        return;
    };
    let next_cell = &matrix.rows[row_idx + 1].cells[next_slot.physical_idx];
    if next_cell.vmerge != Some(VMergeKind::Continue)
        || next_cell.col_start != cell_col_start
        || next_cell.col_span != cell_col_span
    {
        return;
    }
    let continues_further = matrix
        .slots
        .get(row_idx + 2)
        .and_then(|slots| slots.get(cell_col_start))
        .copied()
        .flatten()
        .is_some_and(|s2| s2.anchor_cell_id == cell_id || s2.anchor_cell_id == next_cell.anchor_cell_id);
    let new_vm = continues_further.then_some(VMergeKind::Restart);
    let updated_next = with_tc_w_and_span(&next_cell.elem, None, None, Some(new_vm), builder, alloc);
    let mut next_children = rows_mut[row_idx + 1].children.to_vec();
    if let Some(pos) = next_children
        .iter()
        .position(|c| c.as_element().is_some_and(|e| e.id == next_cell.elem.id))
    {
        next_children[pos] = OoxmlNode::Element(updated_next);
        rows_mut[row_idx + 1] = rows_mut[row_idx + 1].with_children(next_children);
    }
}

fn remove_cells_from_table(
    tbl: &Arc<OoxmlElement>,
    deleted_cell_ids: &BTreeSet<NodeId>,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Result<Arc<OoxmlElement>, StoreRejection> {
    let matrix = TableMatrix::from_table(tbl)?;
    let old_cols = matrix.grid_widths.len();
    let mut col_has_deleted = vec![false; old_cols];
    let mut col_has_kept = vec![false; old_cols];
    let mut row_emptied = vec![false; matrix.rows.len()];

    for (r_idx, row) in matrix.rows.iter().enumerate() {
        let mut kept_in_row = 0usize;
        for cell in &row.cells {
            let is_del = deleted_cell_ids.contains(&cell.elem.id);
            for col in cell.col_start..(cell.col_start + cell.col_span).min(old_cols) {
                if is_del {
                    col_has_deleted[col] = true;
                } else {
                    col_has_kept[col] = true;
                }
            }
            if !is_del {
                kept_in_row += 1;
            }
        }
        row_emptied[r_idx] = kept_in_row == 0;
    }

    let non_empty_row_count = row_emptied.iter().filter(|&&e| !e).count();
    let mut rows_mut: Vec<Arc<OoxmlElement>> =
        matrix.rows.iter().map(|r| Arc::clone(&r.elem)).collect();
    let mut drop_row_ids = BTreeSet::new();

    for (r_idx, row) in matrix.rows.iter().enumerate() {
        if row_emptied[r_idx] {
            if non_empty_row_count > 0 {
                repair_vmerge_for_deleted_row(&matrix, r_idx, &mut rows_mut, builder, alloc);
                drop_row_ids.insert(row.elem.id);
            } else if let Some(first_cell) = row.cells.first() {
                let fallback = build_empty_cell(2400, Some(&first_cell.elem), None, 1, builder, alloc);
                rows_mut[r_idx] = replace_cells_in_tr(&rows_mut[r_idx], vec![fallback]);
            }
            continue;
        }
        for cell in &row.cells {
            if deleted_cell_ids.contains(&cell.elem.id) && cell.vmerge == Some(VMergeKind::Restart) {
                repair_vmerge_for_deleted_cell(
                    &matrix,
                    r_idx,
                    (cell.col_start, cell.col_span),
                    cell.elem.id,
                    &mut rows_mut,
                    builder,
                    alloc,
                );
            }
        }
        let next_tr_children: Vec<OoxmlNode> = rows_mut[r_idx]
            .children
            .iter()
            .filter(|c| {
                c.as_element()
                    .is_none_or(|e| !deleted_cell_ids.contains(&e.id))
            })
            .cloned()
            .collect();
        rows_mut[r_idx] = rows_mut[r_idx].with_children(next_tr_children);
    }

    let mut row_iter = rows_mut.into_iter().enumerate();
    let mut next_tbl_children = Vec::with_capacity(tbl.children.len());
    for child in &tbl.children {
        if child
            .as_element()
            .is_some_and(|e| e.kind == NodeKind::TableRow)
        {
            if let Some((idx, r_elem)) = row_iter.next()
                && !drop_row_ids.contains(&matrix.rows[idx].elem.id)
            {
                next_tbl_children.push(OoxmlNode::Element(r_elem));
            }
        } else {
            next_tbl_children.push(child.clone());
        }
    }
    let mut updated_tbl = tbl.with_children(next_tbl_children);
    let updated_matrix = TableMatrix::from_table(&updated_tbl)?;
    let max_used_cols = updated_matrix
        .rows
        .iter()
        .map(|r| r.cells.iter().map(|c| c.col_span).sum::<usize>())
        .max()
        .unwrap_or(1)
        .max(1);
    if max_used_cols < old_cols {
        let mut kept_widths = Vec::with_capacity(max_used_cols);
        for (col, &w) in matrix.grid_widths.iter().enumerate() {
            if !(col_has_deleted[col] && !col_has_kept[col]) {
                kept_widths.push(w);
            }
        }
        if kept_widths.len() > max_used_cols {
            kept_widths.truncate(max_used_cols);
        }
        if !kept_widths.is_empty() {
            updated_tbl = replace_tbl_grid(&updated_tbl, &kept_widths, builder, alloc);
        }
    }
    Ok(updated_tbl)
}

fn collect_pending_deleted_cells_in_elem(
    elem: &OoxmlElement,
    cfg: ResolveRevisionsCfg<'_>,
    out: &mut BTreeSet<NodeId>,
) -> bool {
    let mut found = false;
    let mut stack = vec![elem];
    while let Some(cur) = stack.pop() {
        if cur.kind == NodeKind::Table {
            continue;
        }
        if cur.kind == NodeKind::TableCell {
            if tc_has_pending_cell_delete(cur, cfg) {
                out.insert(cur.id);
                found = true;
            }
            continue;
        }
        for child in &cur.children {
            if let Some(ce) = child.as_element() {
                stack.push(ce);
            }
        }
    }
    found
}

fn resolve_table_revisions(
    elem: &Arc<OoxmlElement>,
    cfg: ResolveRevisionsCfg<'_>,
    cx_state: &mut CustomXmlResolveState,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Result<ElementResolveOut, StoreRejection> {
    let mut changed = false;
    let mut del_row_ids = BTreeSet::new();
    let mut del_cell_ids = BTreeSet::new();
    let mut next_children = Vec::with_capacity(elem.children.len());
    for child in &elem.children {
        let Some(ce) = child.as_element() else {
            next_children.push(child.clone());
            continue;
        };
        if collect_pending_deleted_cells_in_elem(ce, cfg, &mut del_cell_ids) {
            changed = true;
        }
        let sub = resolve_element_revisions(ce, cfg, cx_state, builder, alloc)?;
        if sub.changed {
            changed = true;
        }
        if ce.kind == NodeKind::TableRow && sub.delete_row {
            changed = true;
            for n in &sub.nodes {
                if let Some(re) = n.as_element() {
                    del_row_ids.insert(re.id);
                }
            }
        }
        next_children.extend(sub.nodes);
    }
    let mut tbl_elem = if changed {
        elem.with_children(next_children)
    } else {
        Arc::clone(elem)
    };
    if !del_row_ids.is_empty() {
        tbl_elem = remove_rows_from_table(&tbl_elem, &del_row_ids, builder, alloc)?;
    }
    if !del_cell_ids.is_empty() {
        tbl_elem = remove_cells_from_table(&tbl_elem, &del_cell_ids, builder, alloc)?;
    }
    Ok(ElementResolveOut {
        nodes: vec![OoxmlNode::Element(tbl_elem)],
        changed,
        merge_with_next: false,
        delete_row: false,
        delete_cell: false,
        unwrap_deleted_leaves: false,
    })
}

fn tc_has_pending_cell_delete(tc: &OoxmlElement, cfg: ResolveRevisionsCfg<'_>) -> bool {
    let Some(tcpr) = find_tc_pr(tc) else {
        return false;
    };
    tcpr.children.iter().filter_map(OoxmlNode::as_element).any(|c| {
        ((cfg.accept && c.is_wml("cellDel")) || (!cfg.accept && c.is_wml("cellIns")))
            && is_matching_id(c, cfg.target_ids)
    })
}

fn is_story_xml_part(part: &OoxmlPart) -> bool {
    !part.part_id.as_str().ends_with(".rels")
        && part.root.namespace == XmlNamespace::Wml
        && matches!(
            part.root.local_name.as_ref(),
            "document" | "hdr" | "ftr" | "footnotes" | "endnotes" | "comments"
        )
}

fn apply_accept_or_reject_revisions(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target_part: &PartId,
    revision_ids: &BTreeSet<String>,
    accept: bool,
    alloc: &mut NodeIdAllocator,
) -> Result<AppliedOpSummary, StoreRejection> {
    if revision_ids.is_empty() {
        return Ok(AppliedOpSummary {
            impact: ImpactClass::TextLocal,
            dirty_nodes: Vec::new(),
            created_nodes: Vec::new(),
            deleted_nodes: Vec::new(),
            touched_parts: Vec::new(),
        });
    }
    for id in revision_ids {
        validate_non_empty_xml("revision_id", id)?;
    }

    let story_part_ids: Vec<PartId> = pkg
        .parts()
        .values()
        .filter(|p| is_story_xml_part(p))
        .map(|p| p.part_id.clone())
        .collect();

    let mut touched_parts = Vec::new();
    for pid in story_part_ids {
        let Some(part) = pkg.part(&pid).cloned() else {
            continue;
        };
        let builder = WmlBuilder::for_part(&part);
        let mut local_alloc;
        let part_alloc = if &pid == target_part {
            &mut *alloc
        } else {
            local_alloc = NodeIdAllocator::from_part(&part);
            &mut local_alloc
        };
        let mut cx_state = CustomXmlResolveState::default();
        let out = resolve_element_revisions(
            &part.root,
            ResolveRevisionsCfg {
                target_ids: RevisionSelection::Ids(revision_ids),
                accept,
                merge_mode: MergeMode::Strict,
            },
            &mut cx_state,
            &builder,
            part_alloc,
        )?;
        if !out.changed {
            continue;
        }
        let next_root = out
            .nodes
            .into_iter()
            .find_map(|n| n.as_element().cloned())
            .ok_or_else(|| StoreRejection::InvalidOperation("missing story root".to_owned()))?;
        let updated_part = OoxmlPart {
            part_id: part.part_id.clone(),
            content_type: part.content_type.clone(),
            root: next_root,
        };
        if &pid == target_part {
            commit_part_to_package(pkg, index, updated_part);
        } else {
            Arc::make_mut(&mut pkg.parts).insert(pid.clone(), updated_part);
        }
        touched_parts.push(pid);
    }

    if !touched_parts.is_empty() {
        crate::ops::comments::prune_people_if_present(pkg, &mut touched_parts)?;
    }

    let impact = if touched_parts.iter().any(|p| p != target_part) {
        ImpactClass::Global
    } else if touched_parts.is_empty() {
        ImpactClass::TextLocal
    } else {
        ImpactClass::FlowStructural
    };

    Ok(AppliedOpSummary {
        impact,
        dirty_nodes: Vec::new(),
        created_nodes: Vec::new(),
        deleted_nodes: Vec::new(),
        touched_parts,
    })
}

pub(crate) fn accept_all_revisions_in_part(
    part: &OoxmlPart,
) -> Result<Option<OoxmlPart>, StoreRejection> {
    let builder = WmlBuilder::for_part(part);
    let mut alloc = NodeIdAllocator::from_part(part);
    let mut cx_state = CustomXmlResolveState::default();
    let out = resolve_element_revisions(
        &part.root,
        ResolveRevisionsCfg {
            target_ids: RevisionSelection::All,
            accept: true,
            merge_mode: MergeMode::StripUnmergeable,
        },
        &mut cx_state,
        &builder,
        &mut alloc,
    )?;
    if !out.changed {
        return Ok(None);
    }
    let next_root = out
        .nodes
        .into_iter()
        .find_map(|n| n.as_element().cloned())
        .ok_or_else(|| StoreRejection::InvalidOperation("missing part root".to_owned()))?;
    Ok(Some(OoxmlPart {
        part_id: part.part_id.clone(),
        content_type: part.content_type.clone(),
        root: next_root,
    }))
}

struct MoveTrackedRangeReq<'a> {
    part_id: &'a PartId,
    source_paragraph_id: NodeId,
    source_start: usize,
    source_end: usize,
    target_paragraph_id: NodeId,
    target_offset: usize,
    move_name: &'a str,
    base_revision_id: i64,
    meta: &'a RevisionMeta,
}

struct InsertTableCellTrackedReq<'a> {
    part_id: &'a PartId,
    row_id: NodeId,
    cell_index: usize,
    width_twips: Option<i32>,
    meta: &'a RevisionMeta,
}

fn sequential_meta(base_id: i64, offset: i64, template: &RevisionMeta) -> RevisionMeta {
    RevisionMeta {
        rev_id: base_id.saturating_add(offset).to_string(),
        author: template.author.clone(),
        date: template.date.clone(),
    }
}

fn collect_clean_runs_in_range(
    children: &[OoxmlNode],
    start: usize,
    end: usize,
    alloc: &mut NodeIdAllocator,
    created: &mut Vec<NodeId>,
) -> Vec<Arc<OoxmlElement>> {
    let mut out = Vec::new();
    let mut cursor = 0usize;
    for child in children {
        let Some(ce) = child.as_element() else {
            continue;
        };
        if is_skipped_inline(ce) {
            continue;
        }
        let len = elem_utf16_len(ce);
        let c_start = cursor;
        let c_end = cursor + len;
        cursor = c_end;
        if len == 0 || c_end <= start || c_start >= end {
            continue;
        }
        if is_run_like(ce) {
            let cloned = clone_subtree_fresh_ids(ce, alloc);
            collect_subtree_ids(&cloned, created);
            out.push(cloned);
            continue;
        }
        let local_s = start.saturating_sub(c_start);
        let local_e = (end - c_start).min(len);
        if is_inline_descent_wrapper(ce) {
            out.extend(collect_clean_runs_in_range(
                &ce.children,
                local_s,
                local_e,
                alloc,
                created,
            ));
        } else if (ce.kind == NodeKind::ContentControl || ce.is_wml("sdt"))
            && let Some(idx) = sdt_content_index(ce)
            && let Some(content) = ce.children[idx].as_element()
        {
            out.extend(collect_clean_runs_in_range(
                &content.children,
                local_s,
                local_e,
                alloc,
                created,
            ));
        }
    }
    out
}

fn insert_nodes_into_children(
    children: &[OoxmlNode],
    offset: usize,
    nodes_to_insert: &[OoxmlNode],
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
    depth: usize,
) -> Result<(Vec<OoxmlNode>, bool), StoreRejection> {
    if depth > MAX_REVIEW_DEPTH {
        return Ok((children.to_vec(), false));
    }
    let mut cursor = 0usize;
    let mut out = Vec::with_capacity(children.len() + nodes_to_insert.len());
    let mut inserted = false;
    let mut field_depth = 0usize;
    let mut insert_pos = (offset == 0).then(|| {
        children
            .iter()
            .position(|n| n.as_element().is_none_or(|e| !is_ppr(e)))
            .unwrap_or(children.len())
    });

    for child in children {
        let Some(ce) = child.as_element() else {
            out.push(child.clone());
            continue;
        };
        if inserted || is_skipped_inline(ce) {
            out.push(child.clone());
            continue;
        }
        if is_ppr(ce) {
            out.push(child.clone());
            if offset == 0 && insert_pos.is_none_or(|i| i < out.len()) {
                insert_pos = Some(out.len());
            }
            continue;
        }
        let len = elem_utf16_len(ce);
        let c_start = cursor;
        let c_end = cursor + len;
        cursor = c_end;

        if is_run_like(ce) {
            update_field_depth_run(ce, &mut field_depth);
            if field_depth == 0 && offset == c_start && len > 0 {
                out.extend(nodes_to_insert.iter().cloned());
                out.push(child.clone());
                inserted = true;
            } else {
                out.push(child.clone());
                if field_depth == 0 && offset == c_end {
                    insert_pos = Some(out.len());
                }
            }
            continue;
        }

        if offset > c_start && offset < c_end {
            let local_offset = offset - c_start;
            if is_ins_or_moveto_wrapper(ce) {
                let (left, right) =
                    split_container_at_mode(ce, local_offset, true, builder, alloc)?;
                if let Some(l) = left {
                    out.push(OoxmlNode::Element(l));
                }
                out.extend(nodes_to_insert.iter().cloned());
                if let Some(r) = right {
                    out.push(OoxmlNode::Element(r));
                }
                inserted = true;
                continue;
            }
            if ce.kind == NodeKind::Hyperlink
                || ce.kind == NodeKind::FldSimple
                || is_transparent_inline_wrapper(ce)
            {
                let (nested, did) = insert_nodes_into_children(
                    &ce.children,
                    local_offset,
                    nodes_to_insert,
                    builder,
                    alloc,
                    depth + 1,
                )?;
                out.push(OoxmlNode::Element(ce.with_children(nested)));
                inserted = did;
                continue;
            }
            if (ce.kind == NodeKind::ContentControl || ce.is_wml("sdt"))
                && field_depth == 0
                && let Some(idx) = sdt_content_index(ce)
                && let Some(content) = ce.children[idx].as_element()
            {
                let (nested, did) = insert_nodes_into_children(
                    &content.children,
                    local_offset,
                    nodes_to_insert,
                    builder,
                    alloc,
                    depth + 1,
                )?;
                let mut next_sdt = ce.children.to_vec();
                next_sdt[idx] = OoxmlNode::Element(content.with_children(nested));
                out.push(OoxmlNode::Element(ce.with_children(next_sdt)));
                inserted = did;
                continue;
            }
        }

        out.push(child.clone());
        if field_depth == 0 && offset == c_end {
            insert_pos = Some(out.len());
        }
    }

    if !inserted && (depth == 0 || offset <= cursor) {
        let pos = insert_pos.unwrap_or(out.len());
        for (i, n) in nodes_to_insert.iter().enumerate() {
            out.insert(pos + i, n.clone());
        }
        inserted = true;
    }
    Ok((out, inserted))
}

struct MoveReplaceCtx<'a> {
    replacement: &'a [OoxmlNode],
    inserted: bool,
    deleted: &'a mut Vec<NodeId>,
}

fn replace_range_in_children_with_nodes(
    children: &[OoxmlNode],
    start: usize,
    end: usize,
    ctx: &mut MoveReplaceCtx<'_>,
) -> Vec<OoxmlNode> {
    let mut cursor = 0usize;
    let mut out = Vec::with_capacity(children.len() + ctx.replacement.len());

    for child in children {
        let Some(ce) = child.as_element() else {
            out.push(child.clone());
            continue;
        };
        if is_skipped_inline(ce) {
            out.push(child.clone());
            continue;
        }
        let len = elem_utf16_len(ce);
        let c_start = cursor;
        let c_end = cursor + len;
        cursor = c_end;

        if len == 0 || c_end <= start || c_start >= end {
            out.push(child.clone());
            continue;
        }
        if is_run_like(ce) {
            collect_subtree_ids(ce, ctx.deleted);
            if !ctx.inserted {
                out.extend(ctx.replacement.iter().cloned());
                ctx.inserted = true;
            }
            continue;
        }

        let local_s = start.saturating_sub(c_start);
        let local_e = (end - c_start).min(len);
        if is_ins_or_moveto_wrapper(ce)
            || ce.kind == NodeKind::Hyperlink
            || ce.kind == NodeKind::FldSimple
            || is_transparent_inline_wrapper(ce)
        {
            let nested = replace_range_in_children_with_nodes(&ce.children, local_s, local_e, ctx);
            let has_kept = nested
                .iter()
                .any(|n| n.as_element().is_some_and(|e| !is_rpr(e) && !is_ppr(e)));
            if has_kept || !is_ins_or_moveto_wrapper(ce) {
                out.push(OoxmlNode::Element(ce.with_children(nested)));
            } else {
                ctx.deleted.push(ce.id);
            }
        } else if (ce.kind == NodeKind::ContentControl || ce.is_wml("sdt"))
            && let Some(idx) = sdt_content_index(ce)
            && let Some(content) = ce.children[idx].as_element()
        {
            let nested =
                replace_range_in_children_with_nodes(&content.children, local_s, local_e, ctx);
            let mut next_sdt = ce.children.to_vec();
            next_sdt[idx] = OoxmlNode::Element(content.with_children(nested));
            out.push(OoxmlNode::Element(ce.with_children(next_sdt)));
        } else {
            out.push(child.clone());
        }
    }
    out
}

fn build_move_nodes(
    runs: &[Arc<OoxmlElement>],
    req: &MoveTrackedRangeReq<'_>,
    do_not_track_moves: bool,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
    created: &mut Vec<NodeId>,
) -> (Vec<OoxmlNode>, Vec<OoxmlNode>) {
    let del_runs: Vec<OoxmlNode> = runs
        .iter()
        .map(|r| OoxmlNode::Element(convert_run_to_deleted(r, builder, alloc, created)))
        .collect();
    let ins_runs: Vec<OoxmlNode> = runs.iter().map(|r| OoxmlNode::Element(Arc::clone(r))).collect();

    if do_not_track_moves {
        let del_meta = sequential_meta(req.base_revision_id, 0, req.meta);
        let ins_meta = sequential_meta(req.base_revision_id, 1, req.meta);
        let del_id = alloc.alloc();
        let ins_id = alloc.alloc();
        created.push(del_id);
        created.push(ins_id);
        let del_elem = builder.elem(
            del_id,
            NodeKind::RevisionDelete,
            "del",
            del_meta.attrs(builder),
            del_runs,
        );
        let ins_elem = builder.elem(
            ins_id,
            NodeKind::RevisionInsert,
            "ins",
            ins_meta.attrs(builder),
            ins_runs,
        );
        return (
            vec![OoxmlNode::Element(del_elem)],
            vec![OoxmlNode::Element(ins_elem)],
        );
    }

    let mf_range_meta = sequential_meta(req.base_revision_id, 0, req.meta);
    let mf_meta = sequential_meta(req.base_revision_id, 1, req.meta);
    let mt_range_meta = sequential_meta(req.base_revision_id, 2, req.meta);
    let mt_meta = sequential_meta(req.base_revision_id, 3, req.meta);

    let mut mf_start_attrs = vec![
        builder.attr("id", mf_range_meta.rev_id.as_str()),
        builder.attr("name", req.move_name),
        builder.attr("author", mf_range_meta.author.as_str()),
    ];
    if !mf_range_meta.date.is_empty() {
        mf_start_attrs.push(builder.attr("date", mf_range_meta.date.as_str()));
    }
    let mut mt_start_attrs = vec![
        builder.attr("id", mt_range_meta.rev_id.as_str()),
        builder.attr("name", req.move_name),
        builder.attr("author", mt_range_meta.author.as_str()),
    ];
    if !mt_range_meta.date.is_empty() {
        mt_start_attrs.push(builder.attr("date", mt_range_meta.date.as_str()));
    }

    let mf_s_id = alloc.alloc();
    let mf_id = alloc.alloc();
    let mf_e_id = alloc.alloc();
    let mt_s_id = alloc.alloc();
    let mt_id = alloc.alloc();
    let mt_e_id = alloc.alloc();
    created.extend([mf_s_id, mf_id, mf_e_id, mt_s_id, mt_id, mt_e_id]);

    let mf_start = builder.elem(
        mf_s_id,
        NodeKind::MoveFromRangeStart,
        "moveFromRangeStart",
        mf_start_attrs,
        Vec::new(),
    );
    let mf_elem = builder.elem(
        mf_id,
        NodeKind::RevisionMoveFrom,
        "moveFrom",
        mf_meta.attrs(builder),
        del_runs,
    );
    let mf_end = builder.elem(
        mf_e_id,
        NodeKind::MoveFromRangeEnd,
        "moveFromRangeEnd",
        vec![builder.attr("id", mf_range_meta.rev_id.as_str())],
        Vec::new(),
    );

    let mt_start = builder.elem(
        mt_s_id,
        NodeKind::MoveToRangeStart,
        "moveToRangeStart",
        mt_start_attrs,
        Vec::new(),
    );
    let mt_elem = builder.elem(
        mt_id,
        NodeKind::RevisionMoveTo,
        "moveTo",
        mt_meta.attrs(builder),
        ins_runs,
    );
    let mt_end = builder.elem(
        mt_e_id,
        NodeKind::MoveToRangeEnd,
        "moveToRangeEnd",
        vec![builder.attr("id", mt_range_meta.rev_id.as_str())],
        Vec::new(),
    );

    (
        vec![
            OoxmlNode::Element(mf_start),
            OoxmlNode::Element(mf_elem),
            OoxmlNode::Element(mf_end),
        ],
        vec![
            OoxmlNode::Element(mt_start),
            OoxmlNode::Element(mt_elem),
            OoxmlNode::Element(mt_end),
        ],
    )
}

fn apply_move_tracked_range(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    req: &MoveTrackedRangeReq<'_>,
    alloc: &mut NodeIdAllocator,
) -> Result<AppliedOpSummary, StoreRejection> {
    if req.source_start >= req.source_end {
        return Err(StoreRejection::InvalidArgs(
            "MoveTrackedRange requires source_start < source_end".to_owned(),
        ));
    }
    validate_non_empty_xml("move_name", req.move_name)?;
    if req.source_paragraph_id == req.target_paragraph_id
        && req.target_offset > req.source_start
        && req.target_offset < req.source_end
    {
        return Err(StoreRejection::InvalidArgs(
            "cannot move range inside itself".to_owned(),
        ));
    }

    let part = pkg
        .part(req.part_id)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    let src_para = require_paragraph_editable_with_revisions(
        &part,
        index,
        req.source_paragraph_id,
        req.source_start,
        req.source_end,
        true,
        false,
    )?;
    let _ = require_paragraph_editable_with_revisions(
        &part,
        index,
        req.target_paragraph_id,
        req.target_offset,
        req.target_offset,
        true,
        false,
    )?;

    let builder = WmlBuilder::for_part(&part);
    let split_s = split_paragraph_runs_at_tracked(src_para, req.source_start, &builder, alloc)?;
    let split_both = split_paragraph_runs_at_tracked(&split_s, req.source_end, &builder, alloc)?;

    let mut created_nodes = Vec::new();
    let mut deleted_nodes = Vec::new();
    let runs = collect_clean_runs_in_range(
        &split_both.children,
        req.source_start,
        req.source_end,
        alloc,
        &mut created_nodes,
    );
    if runs.is_empty() {
        return Err(StoreRejection::InvalidArgs(
            "MoveTrackedRange found no movable runs in source range".to_owned(),
        ));
    }

    let do_not_track_moves = read_tracking_settings(pkg).do_not_track_moves;
    let (from_nodes, to_nodes) = build_move_nodes(
        &runs,
        req,
        do_not_track_moves,
        &builder,
        alloc,
        &mut created_nodes,
    );

    let mut replace_ctx = MoveReplaceCtx {
        replacement: &from_nodes,
        inserted: false,
        deleted: &mut deleted_nodes,
    };
    let src_children = replace_range_in_children_with_nodes(
        &split_both.children,
        req.source_start,
        req.source_end,
        &mut replace_ctx,
    );
    let updated_src = split_both.with_children(src_children);
    let part_after_src = replace_element_in_part(&part, index, req.source_paragraph_id, updated_src)?;
    let index_after_src = PartIndex::build(&part_after_src);

    let adjusted_offset = if req.source_paragraph_id == req.target_paragraph_id
        && req.target_offset >= req.source_end
    {
        req.target_offset - (req.source_end - req.source_start)
    } else {
        req.target_offset
    };

    let dst_para = find_element_indexed(&part_after_src, &index_after_src, req.target_paragraph_id)
        .ok_or(StoreRejection::NodeNotFound)?;
    let split_dst = split_paragraph_runs_at_tracked(dst_para, adjusted_offset, &builder, alloc)?;
    let (dst_children, _) =
        insert_nodes_into_children(&split_dst.children, adjusted_offset, &to_nodes, &builder, alloc, 0)?;
    let updated_dst = split_dst.with_children(dst_children);
    let final_part =
        replace_element_in_part(&part_after_src, &index_after_src, req.target_paragraph_id, updated_dst)?;
    commit_part_to_package(pkg, index, final_part);

    let mut dirty_nodes = vec![req.source_paragraph_id];
    if req.target_paragraph_id != req.source_paragraph_id {
        dirty_nodes.push(req.target_paragraph_id);
    }

    Ok(AppliedOpSummary {
        impact: ImpactClass::TextLocal,
        dirty_nodes,
        created_nodes,
        deleted_nodes,
        touched_parts: vec![req.part_id.clone()],
    })
}

fn require_table_editable_for_tracked<'a>(
    part: &'a OoxmlPart,
    index: &PartIndex,
    table_id: NodeId,
    check_subtree_locks: bool,
) -> Result<&'a Arc<OoxmlElement>, StoreRejection> {
    let tbl = find_element_indexed(part, index, table_id).ok_or(StoreRejection::NodeNotFound)?;
    if tbl.kind != NodeKind::Table {
        return Err(StoreRejection::InvalidOperation(
            "target node is not a table".to_owned(),
        ));
    }
    let lock = ancestor_sdt_lock(part, index, table_id);
    if lock.content_locked
        || lock.data_bound
        || (check_subtree_locks && subtree_has_locked_sdt(tbl))
    {
        return Err(StoreRejection::ContentControlLocked);
    }
    Ok(tbl)
}

fn row_is_tracked_deleted(tr: &OoxmlElement) -> bool {
    find_tr_pr(tr).is_some_and(|trpr| {
        trpr.children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .any(|c| c.is_wml("del"))
    })
}

fn cell_is_tracked_deleted(tc: &OoxmlElement) -> bool {
    find_tc_pr(tc).is_some_and(|tcpr| {
        tcpr.children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .any(|c| c.is_wml("cellDel"))
    })
}

fn wrap_paragraph_runs_in_rev(
    para: &Arc<OoxmlElement>,
    is_del: bool,
    meta: &RevisionMeta,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
    created: &mut Vec<NodeId>,
) -> Arc<OoxmlElement> {
    let (rev_kind, rev_local) = if is_del {
        (NodeKind::RevisionDelete, "del")
    } else {
        (NodeKind::RevisionInsert, "ins")
    };
    let mut next_children = Vec::with_capacity(para.children.len());
    let mut pending = Vec::new();
    for child in &para.children {
        let Some(ce) = child.as_element() else {
            next_children.push(child.clone());
            continue;
        };
        if is_ppr(ce) {
            next_children.push(child.clone());
            continue;
        }
        if is_run_like(ce) {
            let mapped = if is_del {
                convert_run_to_deleted(ce, builder, alloc, created)
            } else {
                clone_subtree_fresh_ids(ce, alloc)
            };
            pending.push(mapped);
            continue;
        }
        if !pending.is_empty() {
            let rev_id = alloc.alloc();
            created.push(rev_id);
            let rev_children = pending.drain(..).map(OoxmlNode::Element).collect();
            next_children.push(OoxmlNode::Element(builder.elem(
                rev_id,
                rev_kind,
                rev_local,
                meta.attrs(builder),
                rev_children,
            )));
        }
        next_children.push(child.clone());
    }
    if !pending.is_empty() {
        let rev_id = alloc.alloc();
        created.push(rev_id);
        let rev_children = pending.drain(..).map(OoxmlNode::Element).collect();
        next_children.push(OoxmlNode::Element(builder.elem(
            rev_id,
            rev_kind,
            rev_local,
            meta.attrs(builder),
            rev_children,
        )));
    }
    para.with_children(next_children)
}

fn convert_paragraph_runs_to_del(
    para: &Arc<OoxmlElement>,
    meta: &RevisionMeta,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
    created: &mut Vec<NodeId>,
) -> Arc<OoxmlElement> {
    wrap_paragraph_runs_in_rev(para, true, meta, builder, alloc, created)
}

fn attach_ppr_rpr_rev_marker(
    para: &Arc<OoxmlElement>,
    marker_local: &str,
    meta: &RevisionMeta,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
    created: &mut Vec<NodeId>,
) -> Arc<OoxmlElement> {
    let mut ppr_idx = None;
    for (idx, child) in para.children.iter().enumerate() {
        if child.as_element().is_some_and(|e| is_ppr(e)) {
            ppr_idx = Some(idx);
            break;
        }
    }
    let mark_id = alloc.alloc();
    created.push(mark_id);
    let mark_elem = builder.generic_wml(mark_id, marker_local, meta.attrs(builder), Vec::new());

    let existing_ppr = ppr_idx.and_then(|idx| para.children[idx].as_element());
    let mut ppr_children: Vec<OoxmlNode> = existing_ppr
        .map_or_else(Vec::new, |p| p.children.to_vec());
    if let Some(rpr_pos) = ppr_children
        .iter()
        .position(|c| c.as_element().is_some_and(|e| is_rpr(e)))
        && let Some(rpr_elem) = ppr_children[rpr_pos].as_element()
    {
        let mut rpr_children: Vec<OoxmlNode> = rpr_elem
            .children
            .iter()
            .filter(|n| n.as_element().is_none_or(|e| !e.is_wml(marker_local)))
            .cloned()
            .collect();
        rpr_children.push(OoxmlNode::Element(mark_elem));
        rpr_children = sort_property_children("rPr", rpr_children);
        ppr_children[rpr_pos] = OoxmlNode::Element(rpr_elem.with_children(rpr_children));
    } else {
        let rpr_elem = builder.elem(
            alloc.alloc(),
            NodeKind::RunProperties,
            "rPr",
            Vec::new(),
            vec![OoxmlNode::Element(mark_elem)],
        );
        ppr_children.push(OoxmlNode::Element(rpr_elem));
        ppr_children = sort_property_children("pPr", ppr_children);
    }
    let updated_ppr = match existing_ppr {
        Some(ppr) => ppr.with_children(ppr_children),
        None => builder.elem(
            alloc.alloc(),
            NodeKind::ParagraphProperties,
            "pPr",
            Vec::new(),
            ppr_children,
        ),
    };
    let mut next_children = para.children.to_vec();
    if let Some(idx) = ppr_idx {
        next_children[idx] = OoxmlNode::Element(updated_ppr);
    } else {
        next_children.insert(0, OoxmlNode::Element(updated_ppr));
    }
    para.with_children(next_children)
}

fn convert_cell_paragraphs_to_del_with_marks(
    cell: &Arc<OoxmlElement>,
    mark_multi_para_breaks: bool,
    meta: &RevisionMeta,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
    created: &mut Vec<NodeId>,
) -> Arc<OoxmlElement> {
    let para_indices: Vec<usize> = cell
        .children
        .iter()
        .enumerate()
        .filter_map(|(i, c)| {
            c.as_element()
                .is_some_and(|e| e.kind == NodeKind::Paragraph)
                .then_some(i)
        })
        .collect();
    let last_para_idx = para_indices.last().copied();
    let next_children: Vec<OoxmlNode> = cell
        .children
        .iter()
        .enumerate()
        .map(|(idx, c)| match c {
            OoxmlNode::Element(ce) if ce.kind == NodeKind::Paragraph => {
                let mut del_p = convert_paragraph_runs_to_del(ce, meta, builder, alloc, created);
                if mark_multi_para_breaks && Some(idx) != last_para_idx {
                    del_p = attach_ppr_rpr_rev_marker(&del_p, "del", meta, builder, alloc, created);
                }
                OoxmlNode::Element(del_p)
            }
            _ => c.clone(),
        })
        .collect();
    cell.with_children(next_children)
}

fn convert_cell_paragraphs_to_del(
    cell: &Arc<OoxmlElement>,
    meta: &RevisionMeta,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
    created: &mut Vec<NodeId>,
) -> Arc<OoxmlElement> {
    convert_cell_paragraphs_to_del_with_marks(cell, false, meta, builder, alloc, created)
}

fn apply_insert_table_row_tracked(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target_part: &PartId,
    table_id: NodeId,
    row_index: usize,
    meta: &RevisionMeta,
    alloc: &mut NodeIdAllocator,
) -> Result<AppliedOpSummary, StoreRejection> {
    let part = pkg
        .part(target_part)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    let tbl = require_table_editable_for_tracked(&part, index, table_id, false)?.clone();
    let matrix = TableMatrix::from_table(&tbl)?;
    if row_index > matrix.rows.len() {
        return Err(StoreRejection::OutOfBounds);
    }

    let builder = WmlBuilder::for_part(&part);
    let (cloned_row, mut created) = clone_row_for_insert(&matrix, row_index, &builder, alloc);
    let ins_id = alloc.alloc();
    created.push(ins_id);
    let ins_elem = builder.generic_wml(ins_id, "ins", meta.attrs(&builder), Vec::new());
    let tracked_row = update_tr_pr(
        &cloned_row,
        |children, _| {
            let mut out: Vec<OoxmlNode> = children
                .into_iter()
                .filter(|n| {
                    n.as_element().is_none_or(|e| {
                        !matches!(e.local_name.as_ref(), "ins" | "del" | "trPrChange")
                    })
                })
                .collect();
            out.push(OoxmlNode::Element(ins_elem));
            out
        },
        &builder,
        alloc,
    );

    let insert_child_idx = if row_index < matrix.rows.len() {
        matrix.rows[row_index].child_index
    } else {
        matrix
            .rows
            .last()
            .map_or(tbl.children.len(), |r| r.child_index + 1)
    };
    let mut next_children = tbl.children.to_vec();
    next_children.insert(insert_child_idx, OoxmlNode::Element(tracked_row));
    let updated_tbl = tbl.with_children(next_children);
    let updated_part = replace_element_in_part(&part, index, table_id, updated_tbl)?;
    commit_part_to_package(pkg, index, updated_part);

    Ok(AppliedOpSummary {
        impact: ImpactClass::FlowStructural,
        dirty_nodes: vec![table_id],
        created_nodes: created,
        deleted_nodes: Vec::new(),
        touched_parts: vec![target_part.clone()],
    })
}

fn apply_delete_table_row_tracked(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target_part: &PartId,
    row_id: NodeId,
    base_rev_id: i64,
    meta: &RevisionMeta,
    alloc: &mut NodeIdAllocator,
) -> Result<AppliedOpSummary, StoreRejection> {
    let part = pkg
        .part(target_part)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    let row = find_element_indexed(&part, index, row_id).ok_or(StoreRejection::NodeNotFound)?;
    if row.kind != NodeKind::TableRow {
        return Err(StoreRejection::InvalidOperation(
            "DeleteTableRowTracked target must be a table row".to_owned(),
        ));
    }
    let table_id = index
        .parent_of(row_id)
        .ok_or(StoreRejection::NodeNotFound)?;
    let tbl = require_table_editable_for_tracked(&part, index, table_id, false)?.clone();
    let row_lock = ancestor_sdt_lock(&part, index, row_id);
    if row_lock.content_locked || row_lock.data_bound || subtree_has_locked_sdt(row) {
        return Err(StoreRejection::ContentControlLocked);
    }
    if contains_section_mark(row) {
        return Err(StoreRejection::InvalidOperation(
            "cannot delete table row containing section mark".to_owned(),
        ));
    }

    let matrix = TableMatrix::from_table(&tbl)?;
    let live_rows = matrix
        .rows
        .iter()
        .filter(|r| !row_is_tracked_deleted(&r.elem))
        .count();
    if live_rows <= 1 && !row_is_tracked_deleted(row) {
        return Err(StoreRejection::BlockRequired);
    }

    let same_author_ins = find_tr_pr(row).is_some_and(|trpr| {
        trpr.children.iter().filter_map(OoxmlNode::as_element).any(|c| {
            c.is_wml("ins") && c.wml_attr("author") == Some(meta.author.as_str())
        })
    });
    let builder = WmlBuilder::for_part(&part);
    if same_author_ins && matrix.rows.len() > 1 {
        let updated_tbl = remove_rows_from_table(&tbl, &BTreeSet::from([row_id]), &builder, alloc)?;
        let updated_part = replace_element_in_part(&part, index, table_id, updated_tbl)?;
        commit_part_to_package(pkg, index, updated_part);
        return Ok(AppliedOpSummary {
            impact: ImpactClass::FlowStructural,
            dirty_nodes: vec![table_id],
            created_nodes: Vec::new(),
            deleted_nodes: vec![row_id],
            touched_parts: vec![target_part.clone()],
        });
    }

    let mut created = Vec::new();
    let del_id = alloc.alloc();
    created.push(del_id);
    let row_del_elem = builder.generic_wml(del_id, "del", meta.attrs(&builder), Vec::new());
    let mut updated_row = update_tr_pr(
        row,
        |children, _| {
            let mut out: Vec<OoxmlNode> = children
                .into_iter()
                .filter(|n| n.as_element().is_none_or(|e| !e.is_wml("del")))
                .collect();
            out.push(OoxmlNode::Element(row_del_elem));
            out
        },
        &builder,
        alloc,
    );

    let mut next_offset = 1i64;
    let next_row_children: Vec<OoxmlNode> = updated_row
        .children
        .iter()
        .map(|c| match c {
            OoxmlNode::Element(ce) if ce.kind == NodeKind::TableCell => {
                let cell_meta = sequential_meta(base_rev_id, next_offset, meta);
                next_offset += 1;
                OoxmlNode::Element(convert_cell_paragraphs_to_del(
                    ce,
                    &cell_meta,
                    &builder,
                    alloc,
                    &mut created,
                ))
            }
            _ => c.clone(),
        })
        .collect();
    updated_row = updated_row.with_children(next_row_children);

    let updated_part = replace_element_in_part(&part, index, row_id, updated_row)?;
    commit_part_to_package(pkg, index, updated_part);

    Ok(AppliedOpSummary {
        impact: ImpactClass::FlowStructural,
        dirty_nodes: vec![table_id, row_id],
        created_nodes: created,
        deleted_nodes: Vec::new(),
        touched_parts: vec![target_part.clone()],
    })
}

fn apply_insert_table_cell_tracked(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    req: &InsertTableCellTrackedReq<'_>,
    alloc: &mut NodeIdAllocator,
) -> Result<AppliedOpSummary, StoreRejection> {
    if let Some(w) = req.width_twips
        && !(1..=MAX_PAGE_SIZE_TWIPS).contains(&w)
    {
        return Err(StoreRejection::InvalidArgs(format!(
            "cell width {w} must be in 1..={MAX_PAGE_SIZE_TWIPS}"
        )));
    }
    let part = pkg
        .part(req.part_id)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    let row = find_element_indexed(&part, index, req.row_id).ok_or(StoreRejection::NodeNotFound)?;
    if row.kind != NodeKind::TableRow {
        return Err(StoreRejection::InvalidOperation(
            "InsertTableCellTracked target must be a table row".to_owned(),
        ));
    }
    let table_id = index
        .parent_of(req.row_id)
        .ok_or(StoreRejection::NodeNotFound)?;
    let tbl = require_table_editable_for_tracked(&part, index, table_id, false)?.clone();
    let row_lock = ancestor_sdt_lock(&part, index, req.row_id);
    if row_lock.content_locked || row_lock.data_bound {
        return Err(StoreRejection::ContentControlLocked);
    }

    let matrix = TableMatrix::from_table(&tbl)?;
    let row_info = matrix
        .rows
        .iter()
        .find(|r| r.elem.id == req.row_id)
        .ok_or(StoreRejection::NodeNotFound)?;
    if req.cell_index > row_info.cells.len() {
        return Err(StoreRejection::OutOfBounds);
    }
    let width = req.width_twips.unwrap_or_else(|| {
        let col = row_info
            .cells
            .get(req.cell_index)
            .or_else(|| row_info.cells.last())
            .map_or(0, |c| c.col_start);
        matrix.grid_widths.get(col).copied().unwrap_or(2_400)
    });

    let builder = WmlBuilder::for_part(&part);
    let template_tc = row_info
        .cells
        .get(req.cell_index)
        .or_else(|| row_info.cells.last())
        .map(|c| c.elem.as_ref());
    let mut new_cell = build_empty_cell(width, template_tc, None, 1, &builder, alloc);
    let mut created = Vec::new();
    collect_subtree_ids(&new_cell, &mut created);

    let cell_ins_id = alloc.alloc();
    created.push(cell_ins_id);
    let cell_ins =
        builder.generic_wml(cell_ins_id, "cellIns", req.meta.attrs(&builder), Vec::new());
    new_cell = update_tc_pr(
        &new_cell,
        |mut children, _| {
            children.push(OoxmlNode::Element(cell_ins));
            children
        },
        &builder,
        alloc,
    );

    let mut next_cells: Vec<Arc<OoxmlElement>> =
        row_info.cells.iter().map(|c| Arc::clone(&c.elem)).collect();
    next_cells.insert(req.cell_index, new_cell);
    let mut next_tr_children = Vec::with_capacity(row.children.len() + 1);
    let mut inserted = false;
    let mut cell_pos = 0usize;
    for child in &row.children {
        if child
            .as_element()
            .is_some_and(|e| e.kind == NodeKind::TableCell)
        {
            if cell_pos == req.cell_index {
                next_tr_children.push(OoxmlNode::Element(Arc::clone(&next_cells[req.cell_index])));
                inserted = true;
            }
            next_tr_children.push(child.clone());
            cell_pos += 1;
        } else {
            next_tr_children.push(child.clone());
        }
    }
    if !inserted {
        next_tr_children.push(OoxmlNode::Element(Arc::clone(&next_cells[req.cell_index])));
    }
    let updated_row = row.with_children(next_tr_children);

    let mut updated_tbl = tbl.with_children(
        tbl.children
            .iter()
            .map(|c| match c {
                OoxmlNode::Element(ce) if ce.id == req.row_id => {
                    OoxmlNode::Element(Arc::clone(&updated_row))
                }
                _ => c.clone(),
            })
            .collect(),
    );
    let new_row_cols = row_info.cells.iter().map(|c| c.col_span).sum::<usize>() + 1;
    if new_row_cols > matrix.grid_widths.len() {
        let mut widths = matrix.grid_widths.clone();
        while widths.len() < new_row_cols {
            widths.push(width);
        }
        updated_tbl = replace_tbl_grid(&updated_tbl, &widths, &builder, alloc);
    }

    let updated_part = replace_element_in_part(&part, index, table_id, updated_tbl)?;
    commit_part_to_package(pkg, index, updated_part);

    Ok(AppliedOpSummary {
        impact: ImpactClass::FlowStructural,
        dirty_nodes: vec![table_id, req.row_id],
        created_nodes: created,
        deleted_nodes: Vec::new(),
        touched_parts: vec![req.part_id.clone()],
    })
}

fn apply_delete_table_cell_tracked(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target_part: &PartId,
    cell_id: NodeId,
    _base_rev_id: i64,
    meta: &RevisionMeta,
    alloc: &mut NodeIdAllocator,
) -> Result<AppliedOpSummary, StoreRejection> {
    let part = pkg
        .part(target_part)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    let cell = find_element_indexed(&part, index, cell_id).ok_or(StoreRejection::NodeNotFound)?;
    if cell.kind != NodeKind::TableCell {
        return Err(StoreRejection::InvalidOperation(
            "DeleteTableCellTracked target must be a table cell".to_owned(),
        ));
    }
    let row_id = index
        .parent_of(cell_id)
        .ok_or(StoreRejection::NodeNotFound)?;
    let table_id = index
        .parent_of(row_id)
        .ok_or(StoreRejection::NodeNotFound)?;
    let tbl = require_table_editable_for_tracked(&part, index, table_id, false)?.clone();
    let row = find_element_indexed(&part, index, row_id).ok_or(StoreRejection::NodeNotFound)?;
    let lock = ancestor_sdt_lock(&part, index, cell_id);
    if lock.content_locked || lock.data_bound || subtree_has_locked_sdt(cell) {
        return Err(StoreRejection::ContentControlLocked);
    }
    if contains_section_mark(cell) {
        return Err(StoreRejection::InvalidOperation(
            "cannot delete table cell containing section mark".to_owned(),
        ));
    }

    let live_cells = row
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .filter(|e| e.kind == NodeKind::TableCell && !cell_is_tracked_deleted(e))
        .count();
    if live_cells <= 1 && !cell_is_tracked_deleted(cell) {
        return Err(StoreRejection::BlockRequired);
    }

    let same_author_ins = find_tc_pr(cell).is_some_and(|tcpr| {
        tcpr.children.iter().filter_map(OoxmlNode::as_element).any(|c| {
            c.is_wml("cellIns") && c.wml_attr("author") == Some(meta.author.as_str())
        })
    });
    let builder = WmlBuilder::for_part(&part);
    if same_author_ins {
        let updated_tbl =
            remove_cells_from_table(&tbl, &BTreeSet::from([cell_id]), &builder, alloc)?;
        let updated_part = replace_element_in_part(&part, index, table_id, updated_tbl)?;
        commit_part_to_package(pkg, index, updated_part);
        return Ok(AppliedOpSummary {
            impact: ImpactClass::FlowStructural,
            dirty_nodes: vec![table_id, row_id],
            created_nodes: Vec::new(),
            deleted_nodes: vec![cell_id],
            touched_parts: vec![target_part.clone()],
        });
    }

    let mut created = Vec::new();
    let del_id = alloc.alloc();
    created.push(del_id);
    let cell_del = builder.generic_wml(del_id, "cellDel", meta.attrs(&builder), Vec::new());
    let mut updated_cell = update_tc_pr(
        cell,
        |children, _| {
            let mut out: Vec<OoxmlNode> = children
                .into_iter()
                .filter(|n| n.as_element().is_none_or(|e| !e.is_wml("cellDel")))
                .collect();
            out.push(OoxmlNode::Element(cell_del));
            out
        },
        &builder,
        alloc,
    );
    updated_cell = convert_cell_paragraphs_to_del(&updated_cell, meta, &builder, alloc, &mut created);

    let updated_part = replace_element_in_part(&part, index, cell_id, updated_cell)?;
    commit_part_to_package(pkg, index, updated_part);

    Ok(AppliedOpSummary {
        impact: ImpactClass::FlowStructural,
        dirty_nodes: vec![table_id, row_id, cell_id],
        created_nodes: created,
        deleted_nodes: Vec::new(),
        touched_parts: vec![target_part.clone()],
    })
}

fn clean_tcpr_snapshot_children(tcpr: &OoxmlElement, alloc: &mut NodeIdAllocator) -> Vec<OoxmlNode> {
    tcpr.children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .filter(|e| {
            !(e.namespace == XmlNamespace::Wml
                && matches!(
                    e.local_name.as_ref(),
                    "tcPrChange" | "cellIns" | "cellDel" | "cellMerge"
                ))
        })
        .map(|e| OoxmlNode::Element(clone_subtree_fresh_ids(e, alloc)))
        .collect()
}

fn attach_cell_merge_elem(
    tc: &OoxmlElement,
    new_vmerge: VMergeKind,
    prior_vmerge: Option<VMergeKind>,
    meta: &RevisionMeta,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> (Arc<OoxmlElement>, NodeId) {
    let updated_tc = with_tc_w_and_span(tc, None, None, Some(Some(new_vmerge)), builder, alloc);
    let merge_id = alloc.alloc();
    let mut attrs = meta.attrs(builder);
    attrs.push(builder.attr(
        "vMerge",
        match new_vmerge {
            VMergeKind::Restart => "rest",
            VMergeKind::Continue => "cont",
        },
    ));
    if let Some(orig) = prior_vmerge {
        attrs.push(builder.attr(
            "vMergeOrig",
            match orig {
                VMergeKind::Restart => "rest",
                VMergeKind::Continue => "cont",
            },
        ));
    }
    let cm_elem = builder.generic_wml(merge_id, "cellMerge", attrs, Vec::new());
    let final_tc = update_tc_pr(
        &updated_tc,
        |children, _| {
            let mut out: Vec<OoxmlNode> = children
                .into_iter()
                .filter(|n| n.as_element().is_none_or(|e| !e.is_wml("cellMerge")))
                .collect();
            out.push(OoxmlNode::Element(cm_elem));
            out
        },
        builder,
        alloc,
    );
    (final_tc, merge_id)
}

fn attach_tc_pr_change(
    tc: &Arc<OoxmlElement>,
    prior_tc_pr: Option<&Arc<OoxmlElement>>,
    meta: &RevisionMeta,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Arc<OoxmlElement> {
    let snap_children = prior_tc_pr
        .map_or_else(Vec::new, |p| clean_tcpr_snapshot_children(p, alloc));
    let snap = builder.generic_wml(alloc.alloc(), "tcPr", Vec::new(), snap_children);
    let chg = builder.generic_wml(
        alloc.alloc(),
        "tcPrChange",
        meta.attrs(builder),
        vec![OoxmlNode::Element(snap)],
    );
    update_tc_pr(
        tc,
        |children, _| {
            let mut out: Vec<OoxmlNode> = children
                .into_iter()
                .filter(|n| n.as_element().is_none_or(|e| !e.is_wml("tcPrChange")))
                .collect();
            out.push(OoxmlNode::Element(chg));
            out
        },
        builder,
        alloc,
    )
}

fn build_merged_anchor_blocks(
    mut anchor_blocks: Vec<OoxmlNode>,
    copied_blocks: Vec<OoxmlNode>,
    meta: &RevisionMeta,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
    created: &mut Vec<NodeId>,
) -> Vec<OoxmlNode> {
    if anchor_blocks.is_empty() {
        anchor_blocks.push(OoxmlNode::Element(builder.elem(
            alloc.alloc(),
            NodeKind::Paragraph,
            "p",
            Vec::new(),
            Vec::new(),
        )));
    }
    if copied_blocks.is_empty() {
        return anchor_blocks;
    }

    let mut ins_blocks: Vec<OoxmlNode> = copied_blocks
        .into_iter()
        .map(|node| match node {
            OoxmlNode::Element(ce) if ce.kind == NodeKind::Paragraph => OoxmlNode::Element(
                wrap_paragraph_runs_in_rev(&ce, false, meta, builder, alloc, created),
            ),
            other => other,
        })
        .collect();

    if let Some(OoxmlNode::Element(anchor_last)) = anchor_blocks.last()
        && anchor_last.kind == NodeKind::Paragraph
        && ins_blocks
            .first()
            .and_then(OoxmlNode::as_element)
            .is_some_and(|e| e.kind == NodeKind::Paragraph)
    {
        let marked_last =
            attach_ppr_rpr_rev_marker(anchor_last, "ins", meta, builder, alloc, created);
        if let Some(slot) = anchor_blocks.last_mut() {
            *slot = OoxmlNode::Element(marked_last);
        }
    }

    let ins_len = ins_blocks.len();
    for idx in 0..ins_len.saturating_sub(1) {
        if ins_blocks
            .get(idx + 1)
            .and_then(OoxmlNode::as_element)
            .is_some_and(|e| e.kind == NodeKind::Paragraph)
            && let Some(OoxmlNode::Element(cur_p)) = ins_blocks.get(idx)
            && cur_p.kind == NodeKind::Paragraph
        {
            let marked = attach_ppr_rpr_rev_marker(cur_p, "ins", meta, builder, alloc, created);
            ins_blocks[idx] = OoxmlNode::Element(marked);
        }
    }
    anchor_blocks.extend(ins_blocks);
    anchor_blocks
}

struct TrackedContCellSpec {
    prior_vmerge: Option<VMergeKind>,
    old_col_span: usize,
    span_cols: usize,
    merged_w: i32,
}

fn build_tracked_continuation_cell(
    cell: &Arc<OoxmlElement>,
    spec: TrackedContCellSpec,
    meta: &RevisionMeta,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
    created: &mut Vec<NodeId>,
) -> Arc<OoxmlElement> {
    let prior_tc_pr = find_tc_pr(cell).cloned();
    let span_grew = spec.span_cols > spec.old_col_span;
    let mut cont_cell = with_tc_w_and_span(
        cell,
        span_grew.then_some(spec.merged_w),
        span_grew.then_some(spec.span_cols),
        Some(Some(VMergeKind::Continue)),
        builder,
        alloc,
    );
    let (cont_cm, cm_id) = attach_cell_merge_elem(
        &cont_cell,
        VMergeKind::Continue,
        spec.prior_vmerge,
        meta,
        builder,
        alloc,
    );
    created.push(cm_id);
    cont_cell = cont_cm;
    if span_grew {
        cont_cell = attach_tc_pr_change(&cont_cell, prior_tc_pr.as_ref(), meta, builder, alloc);
    }
    convert_cell_paragraphs_to_del_with_marks(&cont_cell, true, meta, builder, alloc, created)
}

fn build_tracked_merged_del_cell(
    cell: &Arc<OoxmlElement>,
    meta: &RevisionMeta,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
    created: &mut Vec<NodeId>,
) -> Arc<OoxmlElement> {
    let del_id = alloc.alloc();
    created.push(del_id);
    let cell_del = builder.generic_wml(del_id, "cellDel", meta.attrs(builder), Vec::new());
    let marked = update_tc_pr(
        cell,
        |children, _| {
            let mut out: Vec<OoxmlNode> = children
                .into_iter()
                .filter(|n| n.as_element().is_none_or(|e| !e.is_wml("cellDel")))
                .collect();
            out.push(OoxmlNode::Element(cell_del));
            out
        },
        builder,
        alloc,
    );
    convert_cell_paragraphs_to_del(&marked, meta, builder, alloc, created)
}

fn apply_merge_table_cells_tracked(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target_part: &PartId,
    table_id: NodeId,
    cell_ids: &[NodeId],
    rev: (i64, &RevisionMeta),
    alloc: &mut NodeIdAllocator,
) -> Result<AppliedOpSummary, StoreRejection> {
    let (_base_rev_id, meta) = rev;
    let part = pkg
        .part(target_part)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    let tbl = require_table_editable_for_tracked(&part, index, table_id, false)?.clone();
    let matrix = TableMatrix::from_table(&tbl)?;
    let rect = validate_merge_rectangle(&matrix, cell_ids)?;
    if rect.selected_anchors.len() < 2 {
        return Ok(AppliedOpSummary {
            impact: ImpactClass::FlowStructural,
            dirty_nodes: Vec::new(),
            created_nodes: Vec::new(),
            deleted_nodes: Vec::new(),
            touched_parts: Vec::new(),
        });
    }

    let anchor_slot =
        matrix.slots[rect.min_r][rect.min_c].ok_or(StoreRejection::CellsNotRectangle)?;
    let anchor_placement = &matrix.rows[rect.min_r].cells[anchor_slot.physical_idx];
    let anchor_cell = &anchor_placement.elem;
    let anchor_prior_tc_pr = find_tc_pr(anchor_cell).cloned();

    let mut anchor_blocks: Vec<OoxmlNode> = Vec::new();
    let mut copied_blocks: Vec<OoxmlNode> = Vec::new();
    for (r, row) in matrix
        .rows
        .iter()
        .enumerate()
        .take(rect.max_r + 1)
        .skip(rect.min_r)
    {
        for cell in &row.cells {
            if cell.col_start < rect.min_c || cell.col_start > rect.max_c {
                continue;
            }
            if contains_section_mark(&cell.elem) {
                return Err(StoreRejection::InvalidOperation(
                    "cannot merge cells containing section marks".to_owned(),
                ));
            }
            let lock = ancestor_sdt_lock(&part, index, cell.elem.id);
            if lock.content_locked || lock.data_bound || subtree_has_locked_sdt(&cell.elem) {
                return Err(StoreRejection::ContentControlLocked);
            }
            if r == rect.min_r && cell.elem.id == anchor_cell.id {
                anchor_blocks = cell_blocks(&cell.elem);
            } else if cell.vmerge != Some(VMergeKind::Continue) {
                for b in cell_blocks(&cell.elem) {
                    if is_meaningful_cell_block(&b) {
                        let fresh = match &b {
                            OoxmlNode::Element(be) => {
                                OoxmlNode::Element(clone_subtree_fresh_ids(be, alloc))
                            }
                            _ => b,
                        };
                        copied_blocks.push(fresh);
                    }
                }
            }
        }
    }

    let builder = WmlBuilder::for_part(&part);
    let mut created = Vec::new();
    let merged_blocks =
        build_merged_anchor_blocks(anchor_blocks, copied_blocks, meta, &builder, alloc, &mut created);

    let span_cols = rect.max_c - rect.min_c + 1;
    let span_rows = rect.max_r - rect.min_r + 1;
    let merged_w = sum_grid_width(&matrix.grid_widths, rect.min_c, span_cols);

    let mut updated_anchor = if span_cols > anchor_placement.col_span {
        with_tc_w_and_span(
            anchor_cell,
            Some(merged_w),
            Some(span_cols),
            None,
            &builder,
            alloc,
        )
    } else {
        Arc::clone(anchor_cell)
    };
    if span_rows > 1 {
        let (tc_with_cm, cm_id) = attach_cell_merge_elem(
            &updated_anchor,
            VMergeKind::Restart,
            anchor_placement.vmerge,
            meta,
            &builder,
            alloc,
        );
        created.push(cm_id);
        updated_anchor = tc_with_cm;
    }
    if span_cols > anchor_placement.col_span {
        updated_anchor =
            attach_tc_pr_change(&updated_anchor, anchor_prior_tc_pr.as_ref(), meta, &builder, alloc);
    }

    let mut anchor_children = Vec::with_capacity(merged_blocks.len() + 1);
    if let Some(tc_pr) = find_tc_pr(&updated_anchor) {
        anchor_children.push(OoxmlNode::Element(Arc::clone(tc_pr)));
    }
    anchor_children.extend(merged_blocks);
    let final_anchor = updated_anchor.with_children(anchor_children);

    let mut new_rows = Vec::with_capacity(matrix.rows.len());
    for (r, row) in matrix.rows.iter().enumerate() {
        if r < rect.min_r || r > rect.max_r {
            new_rows.push(Arc::clone(&row.elem));
            continue;
        }
        let mut next_cells = Vec::with_capacity(row.cells.len());
        let mut handled_first_col_in_row = false;
        for cell in &row.cells {
            let in_rect = cell.col_start >= rect.min_c && cell.col_start <= rect.max_c;
            if !in_rect {
                next_cells.push(Arc::clone(&cell.elem));
                continue;
            }
            if !handled_first_col_in_row {
                handled_first_col_in_row = true;
                if r == rect.min_r {
                    next_cells.push(Arc::clone(&final_anchor));
                } else {
                    next_cells.push(build_tracked_continuation_cell(
                        &cell.elem,
                        TrackedContCellSpec {
                            prior_vmerge: cell.vmerge,
                            old_col_span: cell.col_span,
                            span_cols,
                            merged_w,
                        },
                        meta,
                        &builder,
                        alloc,
                        &mut created,
                    ));
                }
            } else {
                next_cells.push(build_tracked_merged_del_cell(
                    &cell.elem,
                    meta,
                    &builder,
                    alloc,
                    &mut created,
                ));
            }
        }
        new_rows.push(replace_cells_in_tr(&row.elem, next_cells));
    }

    let mut row_iter = new_rows.into_iter();
    let mut next_tbl_children = Vec::with_capacity(tbl.children.len());
    for child in &tbl.children {
        if child
            .as_element()
            .is_some_and(|e| e.kind == NodeKind::TableRow)
        {
            if let Some(r_elem) = row_iter.next() {
                next_tbl_children.push(OoxmlNode::Element(r_elem));
            }
        } else {
            next_tbl_children.push(child.clone());
        }
    }
    let updated_tbl = tbl.with_children(next_tbl_children);
    let updated_part = replace_element_in_part(&part, index, table_id, updated_tbl)?;
    commit_part_to_package(pkg, index, updated_part);

    Ok(AppliedOpSummary {
        impact: ImpactClass::FlowStructural,
        dirty_nodes: vec![table_id],
        created_nodes: created,
        deleted_nodes: Vec::new(),
        touched_parts: vec![target_part.clone()],
    })
}

fn clean_tbl_or_tr_snapshot_children(
    elem: &OoxmlElement,
    drop_locals: &[&str],
    alloc: &mut NodeIdAllocator,
) -> Vec<OoxmlNode> {
    elem.children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .filter(|e| {
            !(e.namespace == XmlNamespace::Wml && drop_locals.contains(&e.local_name.as_ref()))
        })
        .map(|e| OoxmlNode::Element(clone_subtree_fresh_ids(e, alloc)))
        .collect()
}

fn attach_pr_change_element(
    container: &Arc<OoxmlElement>,
    change_local: &str,
    snapshot_elem: Arc<OoxmlElement>,
    meta: &RevisionMeta,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Arc<OoxmlElement> {
    let chg = builder.generic_wml(
        alloc.alloc(),
        change_local,
        meta.attrs(builder),
        vec![OoxmlNode::Element(snapshot_elem)],
    );
    let mut children: Vec<OoxmlNode> = container
        .children
        .iter()
        .filter(|n| n.as_element().is_none_or(|e| !e.is_wml(change_local)))
        .cloned()
        .collect();
    children.push(OoxmlNode::Element(chg));
    let sorted = sort_property_children(&container.local_name, children);
    container.with_children(sorted)
}

fn apply_set_table_properties_tracked(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target_part: &PartId,
    table_id: NodeId,
    spec: &TrackedTablePropertiesSpec,
    rev: (i64, &RevisionMeta),
    alloc: &mut NodeIdAllocator,
) -> Result<AppliedOpSummary, StoreRejection> {
    let (base_rev_id, meta) = rev;
    let args = TablePropsArgs {
        table_id,
        style_id: spec.style_id.as_ref(),
        alignment: spec.alignment,
        width_twips: spec.width_twips,
        borders: spec.borders.as_deref(),
        header_row_count: spec.header_row_count,
    };
    validate_table_props_args(&args)?;

    let part = pkg
        .part(target_part)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    let tbl = require_table_editable_for_tracked(
        &part,
        index,
        table_id,
        spec.header_row_count.is_some(),
    )?
    .clone();
    let matrix = TableMatrix::from_table(&tbl)?;
    if let Some(count) = spec.header_row_count
        && count > matrix.rows.len()
    {
        return Err(StoreRejection::InvalidArgs(format!(
            "header_row_count {count} exceeds table row count {}",
            matrix.rows.len()
        )));
    }

    let builder = WmlBuilder::for_part(&part);
    let track_fmt = !read_tracking_settings(pkg).do_not_track_formatting;
    let prior_tbl_pr = find_tbl_pr(&tbl).cloned();
    let mut updated_tbl = mutate_tbl_pr_for_args(&tbl, &args, &builder, alloc);

    let mut next_offset = 0i64;
    if track_fmt {
        let tbl_meta = sequential_meta(base_rev_id, next_offset, meta);
        next_offset += 1;
        let snap_children = prior_tbl_pr.as_ref().map_or_else(Vec::new, |p| {
            clean_tbl_or_tr_snapshot_children(p, &["tblPrChange"], alloc)
        });
        let snap_pr = builder.elem(
            alloc.alloc(),
            NodeKind::TableProperties,
            "tblPr",
            Vec::new(),
            snap_children,
        );
        let live_pr = find_tbl_pr(&updated_tbl).cloned().unwrap_or_else(|| {
            builder.elem(
                alloc.alloc(),
                NodeKind::TableProperties,
                "tblPr",
                Vec::new(),
                Vec::new(),
            )
        });
        let tracked_pr =
            attach_pr_change_element(&live_pr, "tblPrChange", snap_pr, &tbl_meta, &builder, alloc);
        let mut next_children: Vec<OoxmlNode> = vec![OoxmlNode::Element(tracked_pr)];
        for child in &updated_tbl.children {
            if child
                .as_element()
                .is_none_or(|e| e.kind != NodeKind::TableProperties && !e.is_wml("tblPr"))
            {
                next_children.push(child.clone());
            }
        }
        updated_tbl = updated_tbl.with_children(next_children);
    }

    if let Some(count) = spec.header_row_count {
        let mut row_idx = 0usize;
        let next_children: Vec<OoxmlNode> = updated_tbl
            .children
            .iter()
            .map(|child| {
                let Some(tr) = child.as_element() else {
                    return child.clone();
                };
                if tr.kind != NodeKind::TableRow {
                    return child.clone();
                }
                let is_header = row_idx < count;
                row_idx += 1;
                let prior_tr_pr = find_tr_pr(tr).cloned();
                let mut next_tr = update_tr_pr(
                    tr,
                    |pr_children, alloc| {
                        let mut filtered: Vec<OoxmlNode> = pr_children
                            .into_iter()
                            .filter(|n| n.as_element().is_none_or(|e| !e.is_wml("tblHeader")))
                            .collect();
                        if is_header {
                            filtered.push(OoxmlNode::Element(builder.generic_wml(
                                alloc.alloc(),
                                "tblHeader",
                                Vec::new(),
                                Vec::new(),
                            )));
                        }
                        filtered
                    },
                    &builder,
                    alloc,
                );
                if track_fmt {
                    let tr_meta = sequential_meta(base_rev_id, next_offset, meta);
                    next_offset += 1;
                    next_tr = attach_tr_pr_change(&next_tr, prior_tr_pr.as_ref(), &tr_meta, &builder, alloc);
                }
                OoxmlNode::Element(next_tr)
            })
            .collect();
        updated_tbl = updated_tbl.with_children(next_children);
    }

    let updated_part = replace_element_in_part(&part, index, table_id, updated_tbl)?;
    commit_part_to_package(pkg, index, updated_part);

    Ok(AppliedOpSummary {
        impact: ImpactClass::FlowStructural,
        dirty_nodes: vec![table_id],
        created_nodes: Vec::new(),
        deleted_nodes: Vec::new(),
        touched_parts: vec![target_part.clone()],
    })
}

fn attach_tr_pr_change(
    tr: &Arc<OoxmlElement>,
    prior_tr_pr: Option<&Arc<OoxmlElement>>,
    meta: &RevisionMeta,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Arc<OoxmlElement> {
    let snap_children = prior_tr_pr.map_or_else(Vec::new, |p| {
        clean_tbl_or_tr_snapshot_children(p, &["trPrChange", "ins", "del"], alloc)
    });
    let snap = builder.generic_wml(alloc.alloc(), "trPr", Vec::new(), snap_children);
    let live_tr_pr = find_tr_pr(tr).cloned().unwrap_or_else(|| {
        builder.generic_wml(alloc.alloc(), "trPr", Vec::new(), Vec::new())
    });
    let tracked =
        attach_pr_change_element(&live_tr_pr, "trPrChange", snap, meta, builder, alloc);
    let mut next_children = vec![OoxmlNode::Element(tracked)];
    for child in &tr.children {
        if child.as_element().is_none_or(|e| !e.is_wml("trPr")) {
            next_children.push(child.clone());
        }
    }
    tr.with_children(next_children)
}

fn apply_set_table_row_properties_tracked(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target_part: &PartId,
    row_ids: &[NodeId],
    spec: &TrackedTableRowPropertiesSpec,
    rev: (i64, &RevisionMeta),
    alloc: &mut NodeIdAllocator,
) -> Result<AppliedOpSummary, StoreRejection> {
    let (base_rev_id, meta) = rev;
    let args = SetTableRowPropsArgs {
        row_ids,
        height_twips: spec.height_twips,
        height_rule: spec.height_rule,
        cant_split: spec.cant_split,
        is_header: spec.is_header,
        row_alignment: spec.row_alignment,
        cell_h_align: spec.cell_h_align,
        cell_v_align: spec.cell_v_align,
    };
    validate_row_props_args(&args)?;

    let part = pkg
        .part(target_part)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    let mut unique_ids = Vec::with_capacity(row_ids.len());
    let mut seen = BTreeSet::new();
    for &rid in row_ids {
        if seen.insert(rid) {
            let row =
                find_element_indexed(&part, index, rid).ok_or(StoreRejection::NodeNotFound)?;
            if row.kind != NodeKind::TableRow {
                return Err(StoreRejection::InvalidOperation(
                    "SetTableRowPropertiesTracked target must be a table row".to_owned(),
                ));
            }
            let lock = ancestor_sdt_lock(&part, index, rid);
            if lock.content_locked || lock.data_bound {
                return Err(StoreRejection::ContentControlLocked);
            }
            unique_ids.push(rid);
        }
    }

    let builder = WmlBuilder::for_part(&part);
    let track_fmt = !read_tracking_settings(pkg).do_not_track_formatting;
    let mut updated_part = part;
    let mut working_index = index.clone();
    let mut next_offset = 0i64;
    for &rid in &unique_ids {
        let row = find_element_indexed(&updated_part, &working_index, rid)
            .ok_or(StoreRejection::NodeNotFound)?
            .clone();
        let prior_tr_pr = find_tr_pr(&row).cloned();
        let mut next_row = mutate_row_element_props(&row, &args, &builder, alloc);
        if track_fmt {
            let row_meta = sequential_meta(base_rev_id, next_offset, meta);
            next_offset += 1;
            next_row = attach_tr_pr_change(&next_row, prior_tr_pr.as_ref(), &row_meta, &builder, alloc);
        }
        updated_part = replace_element_in_part(&updated_part, &working_index, rid, next_row)?;
        working_index = PartIndex::build(&updated_part);
    }
    *index = working_index;
    Arc::make_mut(&mut pkg.parts).insert(updated_part.part_id.clone(), updated_part);

    Ok(AppliedOpSummary {
        impact: ImpactClass::FlowStructural,
        dirty_nodes: unique_ids,
        created_nodes: Vec::new(),
        deleted_nodes: Vec::new(),
        touched_parts: vec![target_part.clone()],
    })
}

fn apply_set_table_cell_properties_tracked(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target_part: &PartId,
    cell_ids: &[NodeId],
    spec: &TrackedTableCellPropertiesSpec,
    rev: (i64, &RevisionMeta),
    alloc: &mut NodeIdAllocator,
) -> Result<AppliedOpSummary, StoreRejection> {
    let (base_rev_id, meta) = rev;
    let args = SetTableCellPropsArgs {
        cell_ids,
        width: spec.width,
        margins: spec.margins,
        wrap_text: spec.wrap_text,
        v_align: spec.v_align,
        h_align: spec.h_align,
    };
    validate_cell_props_args(&args)?;
    if cell_ids.is_empty() {
        return Err(StoreRejection::InvalidArgs(
            "cell_ids cannot be empty".to_owned(),
        ));
    }

    let part = pkg
        .part(target_part)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    let mut unique_ids = Vec::with_capacity(cell_ids.len());
    let mut seen = BTreeSet::new();
    for &cid in cell_ids {
        if seen.insert(cid) {
            let cell =
                find_element_indexed(&part, index, cid).ok_or(StoreRejection::NodeNotFound)?;
            if cell.kind != NodeKind::TableCell {
                return Err(StoreRejection::InvalidOperation(
                    "SetTableCellPropertiesTracked target must be a table cell".to_owned(),
                ));
            }
            let lock = ancestor_sdt_lock(&part, index, cid);
            if lock.content_locked || lock.data_bound {
                return Err(StoreRejection::ContentControlLocked);
            }
            unique_ids.push(cid);
        }
    }

    let builder = WmlBuilder::for_part(&part);
    let track_fmt = !read_tracking_settings(pkg).do_not_track_formatting;
    let mut updated_part = part;
    let mut working_index = index.clone();
    let mut next_offset = 0i64;
    for &cid in &unique_ids {
        let cell = find_element_indexed(&updated_part, &working_index, cid)
            .ok_or(StoreRejection::NodeNotFound)?
            .clone();
        let prior_tc_pr = find_tc_pr(&cell).cloned();
        let mut next_cell = mutate_single_cell_props(&cell, &args, &builder, alloc);
        if track_fmt {
            let cell_meta = sequential_meta(base_rev_id, next_offset, meta);
            next_offset += 1;
            next_cell =
                attach_tc_pr_change(&next_cell, prior_tc_pr.as_ref(), &cell_meta, &builder, alloc);
        }
        updated_part = replace_element_in_part(&updated_part, &working_index, cid, next_cell)?;
        working_index = PartIndex::build(&updated_part);
    }
    *index = working_index;
    Arc::make_mut(&mut pkg.parts).insert(updated_part.part_id.clone(), updated_part);

    Ok(AppliedOpSummary {
        impact: ImpactClass::FlowStructural,
        dirty_nodes: unique_ids,
        created_nodes: Vec::new(),
        deleted_nodes: Vec::new(),
        touched_parts: vec![target_part.clone()],
    })
}

fn apply_set_table_column_widths_tracked(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target_part: &PartId,
    table_id: NodeId,
    widths_twips: &[i32],
    rev: (i64, &RevisionMeta),
    alloc: &mut NodeIdAllocator,
) -> Result<AppliedOpSummary, StoreRejection> {
    let (base_rev_id, meta) = rev;
    let part = pkg
        .part(target_part)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    let tbl = require_table_editable_for_tracked(&part, index, table_id, true)?.clone();
    let matrix = TableMatrix::from_table(&tbl)?;
    if widths_twips.len() != matrix.num_cols {
        return Err(StoreRejection::InvalidArgs(format!(
            "widths_twips length {} must match table column count {}",
            widths_twips.len(),
            matrix.num_cols
        )));
    }
    for &w in widths_twips {
        if !(1..=MAX_PAGE_SIZE_TWIPS).contains(&w) {
            return Err(StoreRejection::InvalidArgs(format!(
                "column width {w} must be in 1..={MAX_PAGE_SIZE_TWIPS}"
            )));
        }
    }

    let builder = WmlBuilder::for_part(&part);
    let track_fmt = !read_tracking_settings(pkg).do_not_track_formatting;
    let prior_grid = find_tbl_grid(&tbl).cloned();
    let mut next_offset = 0i64;

    let mut next_rows = Vec::with_capacity(matrix.rows.len());
    for row in &matrix.rows {
        let next_cells: Vec<Arc<OoxmlElement>> = row
            .cells
            .iter()
            .map(|cell| {
                let prior_tc_pr = find_tc_pr(&cell.elem).cloned();
                let w = sum_grid_width(widths_twips, cell.col_start, cell.col_span);
                let mut updated_cell =
                    with_tc_w_and_span(&cell.elem, Some(w), None, None, &builder, alloc);
                if track_fmt {
                    let c_meta = sequential_meta(base_rev_id, next_offset, meta);
                    next_offset += 1;
                    updated_cell = attach_tc_pr_change(
                        &updated_cell,
                        prior_tc_pr.as_ref(),
                        &c_meta,
                        &builder,
                        alloc,
                    );
                }
                updated_cell
            })
            .collect();
        next_rows.push(replace_cells_in_tr(&row.elem, next_cells));
    }

    let mut row_iter = next_rows.into_iter();
    let mut next_tbl_children = Vec::with_capacity(tbl.children.len());
    for child in &tbl.children {
        if child
            .as_element()
            .is_some_and(|e| e.kind == NodeKind::TableRow)
        {
            if let Some(r_elem) = row_iter.next() {
                next_tbl_children.push(OoxmlNode::Element(r_elem));
            }
        } else {
            next_tbl_children.push(child.clone());
        }
    }
    let mut updated_tbl = replace_tbl_grid(&tbl.with_children(next_tbl_children), widths_twips, &builder, alloc);

    if track_fmt && let Some(live_grid) = find_tbl_grid(&updated_tbl).cloned() {
        let grid_meta = sequential_meta(base_rev_id, next_offset, meta);
        let snap_cols = prior_grid.as_ref().map_or_else(Vec::new, |g| {
            clean_tbl_or_tr_snapshot_children(g, &["tblGridChange"], alloc)
        });
        let snap_grid = builder.elem(
            alloc.alloc(),
            NodeKind::TableGrid,
            "tblGrid",
            Vec::new(),
            snap_cols,
        );
        let tracked_grid = attach_pr_change_element(
            &live_grid,
            "tblGridChange",
            snap_grid,
            &grid_meta,
            &builder,
            alloc,
        );
        let next_children: Vec<OoxmlNode> = updated_tbl
            .children
            .iter()
            .map(|c| match c {
                OoxmlNode::Element(ce) if ce.kind == NodeKind::TableGrid || ce.is_wml("tblGrid") => {
                    OoxmlNode::Element(Arc::clone(&tracked_grid))
                }
                _ => c.clone(),
            })
            .collect();
        updated_tbl = updated_tbl.with_children(next_children);
    }

    let updated_part = replace_element_in_part(&part, index, table_id, updated_tbl)?;
    commit_part_to_package(pkg, index, updated_part);

    Ok(AppliedOpSummary {
        impact: ImpactClass::FlowStructural,
        dirty_nodes: vec![table_id],
        created_nodes: Vec::new(),
        deleted_nodes: Vec::new(),
        touched_parts: vec![target_part.clone()],
    })
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use rocx_contracts::ResourceLimits;

    use crate::errors::StoreRejection;
    use crate::namespaces::{OPC_CONTENT_TYPES_NS, OPC_RELS_NS, WML_NS};
    use crate::opc::{
        CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_RELS, CONTENT_TYPE_STYLES,
        REL_TYPE_OFFICE_DOCUMENT, REL_TYPE_STYLES, write_zip_deterministic,
    };
    use crate::ops::{OoxmlProperty, TreeDocOp, find_element_in_part};
    use crate::package::OoxmlPackage;
    use crate::revision_view::project_final_paragraph_text;
    use crate::store::TreeDocumentStore;
    use crate::tree::{NodeKind, OoxmlNode};

    fn minimal_store(body_xml: &str) -> TreeDocumentStore {
        let ct = format!(
            r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/></Types>"#
        );
        let root_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
        );
        let doc_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/></Relationships>"#
        );
        let doc_xml =
            format!(r#"<w:document xmlns:w="{WML_NS}"><w:body>{body_xml}</w:body></w:document>"#);
        let styles = format!(
            r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style></w:styles>"#
        );
        let bytes = write_zip_deterministic(&[
            ("[Content_Types].xml".to_owned(), ct.as_bytes()),
            ("_rels/.rels".to_owned(), root_rels.as_bytes()),
            (
                "word/_rels/document.xml.rels".to_owned(),
                doc_rels.as_bytes(),
            ),
            ("word/document.xml".to_owned(), doc_xml.as_bytes()),
            ("word/styles.xml".to_owned(), styles.as_bytes()),
        ])
        .unwrap();
        let (pkg, _) = OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT).unwrap();
        TreeDocumentStore::new(pkg)
    }

    fn has_nested_del_inside_ins(elem: &crate::tree::OoxmlElement) -> bool {
        fn walk(node: &crate::tree::OoxmlElement, in_ins: bool) -> bool {
            let now_in_ins = in_ins || node.is_wml("ins");
            if in_ins && (node.is_wml("del") || node.is_wml("delText")) {
                return true;
            }
            node.children.iter().any(|c| match c {
                OoxmlNode::Element(e) => walk(e, now_in_ins),
                OoxmlNode::Text(_) => false,
            })
        }
        walk(elem, false)
    }

    fn subtree_has_del_by(elem: &crate::tree::OoxmlElement, author: &str) -> bool {
        if elem.kind == NodeKind::RevisionDelete && elem.wml_attr("author") == Some(author) {
            return true;
        }
        elem.children.iter().any(|c| match c {
            OoxmlNode::Element(e) => subtree_has_del_by(e, author),
            OoxmlNode::Text(_) => false,
        })
    }

    #[test]
    fn tracked_insert_and_same_author_delete_avoid_nested_del_inside_ins() {
        let mut store = minimal_store("<w:p><w:r><w:t/></w:r></w:p>");
        let p_id = store.package().main_part().root.children[0]
            .as_element()
            .unwrap()
            .children[0]
            .as_element()
            .unwrap()
            .id;

        store
            .transact([TreeDocOp::InsertTrackedText {
                paragraph_id: p_id,
                offset: 0,
                text: "hello world".to_owned(),
                revision_id: 1,
                author: "Alice".to_owned(),
                date: "2026-11-22T10:00:00Z".to_owned(),
            }])
            .unwrap();

        let p_after_ins = find_element_in_part(store.package().main_part(), p_id).unwrap();
        assert_eq!(project_final_paragraph_text(p_after_ins), "hello world");

        store
            .transact([TreeDocOp::DeleteTrackedRange {
                paragraph_id: p_id,
                start: 6,
                end: 11,
                revision_id: 2,
                author: "Alice".to_owned(),
                date: "2026-11-22T10:01:00Z".to_owned(),
            }])
            .unwrap();

        let p_after_alice_del = find_element_in_part(store.package().main_part(), p_id).unwrap();
        assert_eq!(project_final_paragraph_text(p_after_alice_del), "hello ");
        assert!(!has_nested_del_inside_ins(p_after_alice_del));

        store
            .transact([TreeDocOp::DeleteTrackedRange {
                paragraph_id: p_id,
                start: 0,
                end: 5,
                revision_id: 3,
                author: "Bob".to_owned(),
                date: "2026-11-22T10:02:00Z".to_owned(),
            }])
            .unwrap();

        let p_after_bob_del = find_element_in_part(store.package().main_part(), p_id).unwrap();
        assert_eq!(project_final_paragraph_text(p_after_bob_del), " ");
        assert!(subtree_has_del_by(p_after_bob_del, "Bob"));

        // Verify saving & reopening preserves the nested deletion cleanly and Bob's del resolves cleanly.
        let saved = store.package().to_bytes().unwrap();
        let (reopened, _) = OoxmlPackage::from_bytes(&saved, &ResourceLimits::DEFAULT).unwrap();
        let mut r_store = TreeDocumentStore::new(reopened);
        r_store
            .transact([TreeDocOp::AcceptRevisionIds {
                revision_ids: BTreeSet::from(["3".to_owned()]),
            }])
            .unwrap();
        let p_final = find_element_in_part(r_store.package().main_part(), p_id).unwrap();
        assert_eq!(project_final_paragraph_text(p_final), " ");
        assert!(!subtree_has_del_by(p_final, "Bob"));
    }

    #[test]
    fn tracked_formatting_and_accept_reject_round_trip() {
        let mut store = minimal_store(
            r#"<w:p><w:pPr><w:jc w:val="left"/></w:pPr><w:r><w:rPr><w:i/></w:rPr><w:t>Body</w:t></w:r></w:p>"#,
        );
        let p_id = store.package().main_part().root.children[0]
            .as_element()
            .unwrap()
            .children[0]
            .as_element()
            .unwrap()
            .id;

        store
            .transact([
                TreeDocOp::SetRunPropertiesTracked {
                    paragraph_id: p_id,
                    start: 0,
                    end: 4,
                    properties: vec![OoxmlProperty::flag("b")],
                    revision_id: 10,
                    author: "Alice".to_owned(),
                    date: "2026-11-22T10:05:00Z".to_owned(),
                },
                TreeDocOp::SetParagraphPropertiesTracked {
                    paragraph_id: p_id,
                    properties: vec![OoxmlProperty::val("jc", "center")],
                    suppress_line_numbers: None,
                    revision_id: 11,
                    author: "Alice".to_owned(),
                    date: "2026-11-22T10:05:00Z".to_owned(),
                },
            ])
            .unwrap();

        let p = find_element_in_part(store.package().main_part(), p_id).unwrap();
        let ppr = p
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|c| c.kind == NodeKind::ParagraphProperties)
            .unwrap();
        assert_eq!(
            ppr.children
                .last()
                .and_then(OoxmlNode::as_element)
                .map(|e| e.local_name.as_ref()),
            Some("pPrChange")
        );

        store
            .transact([TreeDocOp::RejectRevisionIds {
                revision_ids: BTreeSet::from(["10".to_owned(), "11".to_owned()]),
            }])
            .unwrap();
        let p_rejected = find_element_in_part(store.package().main_part(), p_id).unwrap();
        let ppr_rej = p_rejected
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|c| c.kind == NodeKind::ParagraphProperties)
            .unwrap();
        assert_eq!(
            ppr_rej
                .children
                .iter()
                .filter_map(OoxmlNode::as_element)
                .find(|c| c.is_wml("jc"))
                .and_then(|c| c.wml_attr("val")),
            Some("left")
        );

        store.undo().unwrap();
        store
            .transact([TreeDocOp::AcceptRevisionIds {
                revision_ids: BTreeSet::from(["10".to_owned(), "11".to_owned()]),
            }])
            .unwrap();
        let p_accepted = find_element_in_part(store.package().main_part(), p_id).unwrap();
        let ppr_acc = p_accepted
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|c| c.kind == NodeKind::ParagraphProperties)
            .unwrap();
        assert!(
            !ppr_acc
                .children
                .iter()
                .filter_map(OoxmlNode::as_element)
                .any(|c| c.is_wml("pPrChange"))
        );
        assert_eq!(
            ppr_acc
                .children
                .iter()
                .filter_map(OoxmlNode::as_element)
                .find(|c| c.is_wml("jc"))
                .and_then(|c| c.wml_attr("val")),
            Some("center")
        );
    }

    #[test]
    fn tracked_split_join_merge_and_table_row_revisions_enforce_adjacency_and_vmerge() {
        let mut store = minimal_store(
            r#"<w:p><w:r><w:t>FirstSecond</w:t></w:r></w:p><w:tbl><w:tblGrid><w:gridCol w:w="2400"/></w:tblGrid><w:tr><w:tc><w:tcPr><w:vMerge w:val="restart"/></w:tcPr><w:p><w:r><w:t>Row1</w:t></w:r></w:p></w:tc></w:tr><w:tr><w:trPr><w:del w:id="99" w:author="Alice"/></w:trPr><w:tc><w:tcPr><w:vMerge/></w:tcPr><w:p/></w:tc></w:tr></w:tbl>"#,
        );
        let p1_id = store.package().main_part().root.children[0]
            .as_element()
            .unwrap()
            .children[0]
            .as_element()
            .unwrap()
            .id;

        store
            .transact([TreeDocOp::SplitParagraphTracked {
                paragraph_id: p1_id,
                offset: 5,
                revision_id: 21,
                author: "Alice".to_owned(),
                date: "2026-11-22T10:10:00Z".to_owned(),
            }])
            .unwrap();

        let body = store.package().main_part().root.children[0]
            .as_element()
            .unwrap();
        let p2_id = body.children[1].as_element().unwrap().id;
        assert_eq!(
            project_final_paragraph_text(
                find_element_in_part(store.package().main_part(), p1_id).unwrap()
            ),
            "First"
        );
        assert_eq!(
            project_final_paragraph_text(
                find_element_in_part(store.package().main_part(), p2_id).unwrap()
            ),
            "Second"
        );

        // Rejecting the tracked paragraph mark <w:ins/> merges p1 and p2 back cleanly.
        store
            .transact([TreeDocOp::RejectRevisionIds {
                revision_ids: BTreeSet::from(["21".to_owned()]),
            }])
            .unwrap();
        assert_eq!(
            project_final_paragraph_text(
                find_element_in_part(store.package().main_part(), p1_id).unwrap()
            ),
            "FirstSecond"
        );

        // Joining across non-adjacent paragraph and table is rejected cleanly when accepted.
        let mut store2 = minimal_store(
            r#"<w:p><w:pPr><w:rPr><w:del w:id="77" w:author="Bob"/></w:rPr></w:pPr><w:r><w:t>Only</w:t></w:r></w:p><w:tbl><w:tblGrid><w:gridCol w:w="2400"/></w:tblGrid><w:tr><w:tc><w:p><w:r><w:t>Cell</w:t></w:r></w:p></w:tc></w:tr></w:tbl>"#,
        );
        let err = store2
            .transact([TreeDocOp::AcceptRevisionIds {
                revision_ids: BTreeSet::from(["77".to_owned()]),
            }])
            .unwrap_err();
        assert_eq!(err, StoreRejection::NotAdjacentSiblings);

        // Accepting <w:trPr><w:del w:id="99"/> deletes the second row and cleans up vMerge on row 1.
        store
            .transact([TreeDocOp::AcceptRevisionIds {
                revision_ids: BTreeSet::from(["99".to_owned()]),
            }])
            .unwrap();
        let body_after = store.package().main_part().root.children[0]
            .as_element()
            .unwrap();
        let tbl = body_after.children[1].as_element().unwrap();
        let rows: Vec<_> = tbl
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .filter(|e| e.kind == NodeKind::TableRow)
            .collect();
        assert_eq!(rows.len(), 1);
    }

    #[test]
    fn mixed_run_partial_delete_surrogates_phase1_continuity_and_round_trip() {
        let mut store = minimal_store(
            r#"<w:p><w:r><w:t>Start</w:t></w:r><w:ins w:id="1" w:author="Alice"><w:r><w:t>mid</w:t></w:r></w:ins><w:r><w:t>end 😀</w:t></w:r></w:p>"#,
        );
        let p_id = store.package().main_part().root.children[0]
            .as_element()
            .unwrap()
            .children[0]
            .as_element()
            .unwrap()
            .id;

        // "Startmidend 😀" -> delete "rtmide" [3, 9) as Alice.
        store
            .transact([TreeDocOp::DeleteTrackedRange {
                paragraph_id: p_id,
                start: 3,
                end: 9,
                revision_id: 2,
                author: "Alice".to_owned(),
                date: "2026-11-22T10:20:00Z".to_owned(),
            }])
            .unwrap();
        let p_mixed = find_element_in_part(store.package().main_part(), p_id).unwrap();
        assert_eq!(project_final_paragraph_text(p_mixed), "Stand 😀");
        assert!(!has_nested_del_inside_ins(p_mixed));

        // Surrogate mid-split must reject cleanly; valid end after emoji works cleanly.
        let emoji_start = project_final_paragraph_text(p_mixed).encode_utf16().count() - 2;
        assert_eq!(
            store
                .transact([TreeDocOp::InsertTrackedText {
                    paragraph_id: p_id,
                    offset: emoji_start + 1,
                    text: "X".to_owned(),
                    revision_id: 3,
                    author: "Alice".to_owned(),
                    date: "2026-11-22T10:21:00Z".to_owned(),
                }])
                .unwrap_err(),
            StoreRejection::SplitsSurrogatePair
        );

        // Enabling trackRevisions preserves Phase 1 refusal on untracked ops while Phase 2 tracked ops succeed.
        store
            .transact([TreeDocOp::SetTrackRevisions { enabled: true }])
            .unwrap();
        assert!(crate::revision_view::read_tracking_settings(store.package()).track_revisions);
        assert_eq!(
            store
                .transact([TreeDocOp::InsertText {
                    paragraph_id: p_id,
                    offset: 0,
                    text: "No".to_owned(),
                }])
                .unwrap_err(),
            StoreRejection::TrackedChangesUnsupported
        );
        store
            .transact([TreeDocOp::InsertTrackedText {
                paragraph_id: p_id,
                offset: emoji_start + 2,
                text: "!".to_owned(),
                revision_id: 3,
                author: "Alice".to_owned(),
                date: "2026-11-22T10:22:00Z".to_owned(),
            }])
            .unwrap();
        crate::package_edit::validate_package_invariants(store.package()).unwrap();

        let bytes = store.package().to_bytes().unwrap();
        let (reopened, _) = OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT).unwrap();
        assert_eq!(
            crate::oracle::canonical_ooxml_fingerprint(reopened.main_part()),
            crate::oracle::canonical_ooxml_fingerprint(store.package().main_part())
        );

        // Deleting last remaining row via trPr del acceptance enforces BlockRequired.
        let mut last_row_store = minimal_store(
            r#"<w:tbl><w:tblGrid><w:gridCol w:w="2400"/></w:tblGrid><w:tr><w:trPr><w:del w:id="5" w:author="Bob"/></w:trPr><w:tc><w:p><w:r><w:t>OnlyRow</w:t></w:r></w:p></w:tc></w:tr></w:tbl>"#,
        );
        assert_eq!(
            last_row_store
                .transact([TreeDocOp::AcceptRevisionIds {
                    revision_ids: BTreeSet::from(["5".to_owned()]),
                }])
                .unwrap_err(),
            StoreRejection::BlockRequired
        );
    }

    #[test]
    fn accept_and_reject_non_matching_ids_preserve_untouched_empty_property_containers() {
        let mut store = minimal_store(
            r#"<w:p><w:pPr/><w:r><w:rPr/><w:t>Untouched</w:t></w:r></w:p><w:tbl><w:tblPr/><w:tblGrid><w:gridCol w:w="2400"/></w:tblGrid><w:tr><w:trPr/><w:tc><w:tcPr/><w:p><w:pPr/><w:r><w:rPr/><w:t>Cell</w:t></w:r></w:p></w:tc></w:tr></w:tbl>"#,
        );
        let fp_before = crate::oracle::canonical_ooxml_fingerprint(store.package().main_part());

        let acc_change = store
            .transact([TreeDocOp::AcceptRevisionIds {
                revision_ids: BTreeSet::from(["999".to_owned()]),
            }])
            .unwrap();
        assert!(acc_change.touched_parts.is_empty());
        assert!(!store.can_undo());
        assert_eq!(
            crate::oracle::canonical_ooxml_fingerprint(store.package().main_part()),
            fp_before
        );

        let rej_change = store
            .transact([TreeDocOp::RejectRevisionIds {
                revision_ids: BTreeSet::from(["999".to_owned()]),
            }])
            .unwrap();
        assert!(rej_change.touched_parts.is_empty());
        assert!(!store.can_undo());
        assert_eq!(
            crate::oracle::canonical_ooxml_fingerprint(store.package().main_part()),
            fp_before
        );

        let body = store.package().main_part().root.children[0]
            .as_element()
            .unwrap();
        let p = body.children[0].as_element().unwrap();
        assert!(
            p.children
                .iter()
                .filter_map(OoxmlNode::as_element)
                .any(|e| e.is_wml("pPr"))
        );
        let r = p
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|e| e.kind == NodeKind::Run)
            .unwrap();
        assert!(
            r.children
                .iter()
                .filter_map(OoxmlNode::as_element)
                .any(|e| e.is_wml("rPr"))
        );
    }

    #[test]
    fn reject_ppr_change_with_live_mark_rpr_avoids_duplicate_rpr_in_ppr() {
        let mut store = minimal_store(
            r#"<w:p><w:pPr><w:jc w:val="left"/><w:rPr><w:i/></w:rPr></w:pPr><w:r><w:t>FirstSecond</w:t></w:r></w:p>"#,
        );
        let p_id = store.package().main_part().root.children[0]
            .as_element()
            .unwrap()
            .children[0]
            .as_element()
            .unwrap()
            .id;

        store
            .transact([TreeDocOp::SplitParagraphTracked {
                paragraph_id: p_id,
                offset: 5,
                revision_id: 21,
                author: "Alice".to_owned(),
                date: "2026-11-22T10:30:00Z".to_owned(),
            }])
            .unwrap();
        store
            .transact([TreeDocOp::SetParagraphPropertiesTracked {
                paragraph_id: p_id,
                properties: vec![OoxmlProperty::val("jc", "center")],
                suppress_line_numbers: None,
                revision_id: 22,
                author: "Alice".to_owned(),
                date: "2026-11-22T10:31:00Z".to_owned(),
            }])
            .unwrap();

        // Rejecting pPrChange 22 must preserve mark ins 21 AND keep at most one <w:rPr> inside <w:pPr>.
        store
            .transact([TreeDocOp::RejectRevisionIds {
                revision_ids: BTreeSet::from(["22".to_owned()]),
            }])
            .unwrap();

        let p = find_element_in_part(store.package().main_part(), p_id).unwrap();
        let ppr = p
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|e| e.kind == NodeKind::ParagraphProperties)
            .unwrap();
        let rpr_nodes: Vec<_> = ppr
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .filter(|e| e.kind == NodeKind::RunProperties || e.is_wml("rPr"))
            .collect();
        assert_eq!(rpr_nodes.len(), 1);
        assert!(
            rpr_nodes[0]
                .children
                .iter()
                .filter_map(OoxmlNode::as_element)
                .any(|e| e.is_wml("ins") && e.wml_attr("id") == Some("21"))
        );
        assert!(
            rpr_nodes[0]
                .children
                .iter()
                .filter_map(OoxmlNode::as_element)
                .any(|e| e.is_wml("i"))
        );
        assert_eq!(
            ppr.children
                .iter()
                .filter_map(OoxmlNode::as_element)
                .find(|e| e.is_wml("jc"))
                .and_then(|e| e.wml_attr("val")),
            Some("left")
        );
        crate::package_edit::validate_package_invariants(store.package()).unwrap();
        let saved = store.package().to_bytes().unwrap();
        OoxmlPackage::from_bytes(&saved, &ResourceLimits::DEFAULT).unwrap();
    }

    #[test]
    fn join_paragraphs_tracked_marks_break_refuses_non_adjacent_or_locked_and_resolves_cleanly() {
        let mut store = minimal_store(
            r#"<w:p><w:r><w:t>First</w:t></w:r></w:p><w:p><w:r><w:t>Second</w:t></w:r></w:p><w:p><w:r><w:t>Third</w:t></w:r></w:p>"#,
        );
        let body = store.package().main_part().root.children[0]
            .as_element()
            .unwrap();
        let p1 = body.children[0].as_element().unwrap().id;
        let p2 = body.children[1].as_element().unwrap().id;
        let p3 = body.children[2].as_element().unwrap().id;

        // Non-adjacent or identical paragraph IDs refuse cleanly.
        assert_eq!(
            store
                .transact([TreeDocOp::JoinParagraphsTracked {
                    first_paragraph_id: p1,
                    second_paragraph_id: p3,
                    revision_id: 30,
                    author: "Alice".to_owned(),
                    date: "2026-11-22T10:35:00Z".to_owned(),
                }])
                .unwrap_err(),
            StoreRejection::NotAdjacentSiblings
        );
        assert_eq!(
            store
                .transact([TreeDocOp::JoinParagraphsTracked {
                    first_paragraph_id: p1,
                    second_paragraph_id: p1,
                    revision_id: 30,
                    author: "Alice".to_owned(),
                    date: "2026-11-22T10:35:00Z".to_owned(),
                }])
                .unwrap_err(),
            StoreRejection::NotAdjacentSiblings
        );

        // Happy path attaches <w:pPr><w:rPr><w:del/> on p1 while keeping both paragraphs separate.
        store
            .transact([TreeDocOp::JoinParagraphsTracked {
                first_paragraph_id: p1,
                second_paragraph_id: p2,
                revision_id: 31,
                author: "Alice".to_owned(),
                date: "2026-11-22T10:35:00Z".to_owned(),
            }])
            .unwrap();
        let p1_marked = find_element_in_part(store.package().main_part(), p1).unwrap();
        let has_mark_del = p1_marked
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|e| e.kind == NodeKind::ParagraphProperties)
            .and_then(|ppr| {
                ppr.children
                    .iter()
                    .filter_map(OoxmlNode::as_element)
                    .find(|e| e.kind == NodeKind::RunProperties)
            })
            .is_some_and(|rpr| {
                rpr.children
                    .iter()
                    .filter_map(OoxmlNode::as_element)
                    .any(|e| e.is_wml("del") && e.wml_attr("id") == Some("31"))
            });
        assert!(has_mark_del);
        assert!(find_element_in_part(store.package().main_part(), p2).is_some());

        // Rejecting keeps two separate paragraphs and removes <w:del/>.
        store
            .transact([TreeDocOp::RejectRevisionIds {
                revision_ids: BTreeSet::from(["31".to_owned()]),
            }])
            .unwrap();
        assert_eq!(
            project_final_paragraph_text(
                find_element_in_part(store.package().main_part(), p1).unwrap()
            ),
            "First"
        );
        assert_eq!(
            project_final_paragraph_text(
                find_element_in_part(store.package().main_part(), p2).unwrap()
            ),
            "Second"
        );

        // Undo reject -> Accept merges p1 and p2 into "FirstSecond".
        store.undo().unwrap();
        store
            .transact([TreeDocOp::AcceptRevisionIds {
                revision_ids: BTreeSet::from(["31".to_owned()]),
            }])
            .unwrap();
        assert_eq!(
            project_final_paragraph_text(
                find_element_in_part(store.package().main_part(), p1).unwrap()
            ),
            "FirstSecond"
        );
        assert!(find_element_in_part(store.package().main_part(), p2).is_none());

        // ContentControlLocked blocks JoinParagraphsTracked.
        let mut locked_store = minimal_store(
            r#"<w:sdt><w:sdtPr><w:lock w:val="contentLocked"/></w:sdtPr><w:sdtContent><w:p><w:r><w:t>L1</w:t></w:r></w:p><w:p><w:r><w:t>L2</w:t></w:r></w:p></w:sdtContent></w:sdt>"#,
        );
        let sdt_content = locked_store.package().main_part().root.children[0]
            .as_element()
            .unwrap()
            .children[0]
            .as_element()
            .unwrap()
            .children[1]
            .as_element()
            .unwrap();
        let lp1 = sdt_content.children[0].as_element().unwrap().id;
        let lp2 = sdt_content.children[1].as_element().unwrap().id;
        assert_eq!(
            locked_store
                .transact([TreeDocOp::JoinParagraphsTracked {
                    first_paragraph_id: lp1,
                    second_paragraph_id: lp2,
                    revision_id: 32,
                    author: "Alice".to_owned(),
                    date: "2026-11-22T10:36:00Z".to_owned(),
                }])
                .unwrap_err(),
            StoreRejection::ContentControlLocked
        );
    }

    fn protected_store(body_xml: &str, settings_xml: &str) -> TreeDocumentStore {
        use crate::opc::{CONTENT_TYPE_SETTINGS, REL_TYPE_SETTINGS};

        let ct = format!(
            r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/></Types>"#
        );
        let root_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
        );
        let doc_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="rId2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/></Relationships>"#
        );
        let doc_xml =
            format!(r#"<w:document xmlns:w="{WML_NS}"><w:body>{body_xml}</w:body></w:document>"#);
        let styles = format!(
            r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style></w:styles>"#
        );
        let settings = format!(r#"<w:settings xmlns:w="{WML_NS}">{settings_xml}</w:settings>"#);
        let bytes = write_zip_deterministic(&[
            ("[Content_Types].xml".to_owned(), ct.as_bytes()),
            ("_rels/.rels".to_owned(), root_rels.as_bytes()),
            (
                "word/_rels/document.xml.rels".to_owned(),
                doc_rels.as_bytes(),
            ),
            ("word/document.xml".to_owned(), doc_xml.as_bytes()),
            ("word/styles.xml".to_owned(), styles.as_bytes()),
            ("word/settings.xml".to_owned(), settings.as_bytes()),
        ])
        .unwrap();
        let (pkg, _) = OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT).unwrap();
        TreeDocumentStore::new(pkg)
    }

    #[test]
    fn phase2_document_protection_enforces_comments_tracked_changes_readonly_and_forms() {
        // 1) ReadOnly blocks comments and tracked edits.
        let mut ro_store = protected_store(
            "<w:p><w:r><w:t>Hello</w:t></w:r></w:p>",
            r#"<w:documentProtection w:edit="readOnly" w:enforcement="1"/>"#,
        );
        let ro_p = ro_store.package().main_part().root.children[0]
            .as_element()
            .unwrap()
            .children[0]
            .as_element()
            .unwrap()
            .id;
        assert_eq!(
            ro_store
                .transact([TreeDocOp::CreateComment {
                    comment_id: "1".to_owned(),
                    para_id: "00000010".to_owned(),
                    author: "A".to_owned(),
                    initials: "A".to_owned(),
                    date: "2026-11-22T10:00:00Z".to_owned(),
                    text: "C".to_owned(),
                    anchor_paragraph_id: ro_p,
                    start: 0,
                    end: 5,
                }])
                .unwrap_err(),
            StoreRejection::DocumentProtected
        );
        assert_eq!(
            ro_store
                .transact([TreeDocOp::InsertTrackedText {
                    paragraph_id: ro_p,
                    offset: 0,
                    text: "X".to_owned(),
                    revision_id: 1,
                    author: "A".to_owned(),
                    date: "2026-11-22T10:00:00Z".to_owned(),
                }])
                .unwrap_err(),
            StoreRejection::DocumentProtected
        );

        // 2) Comments allows comment CRUD while blocking tracked ops and SetTrackRevisions.
        let mut c_store = protected_store(
            "<w:p><w:r><w:t>Hello</w:t></w:r></w:p>",
            r#"<w:documentProtection w:edit="comments" w:enforcement="1"/>"#,
        );
        let c_p = c_store.package().main_part().root.children[0]
            .as_element()
            .unwrap()
            .children[0]
            .as_element()
            .unwrap()
            .id;
        c_store
            .transact([TreeDocOp::CreateComment {
                comment_id: "1".to_owned(),
                para_id: "00000010".to_owned(),
                author: "A".to_owned(),
                initials: "A".to_owned(),
                date: "2026-11-22T10:00:00Z".to_owned(),
                text: "C".to_owned(),
                anchor_paragraph_id: c_p,
                start: 0,
                end: 5,
            }])
            .unwrap();
        assert_eq!(
            c_store
                .transact([TreeDocOp::InsertTrackedText {
                    paragraph_id: c_p,
                    offset: 0,
                    text: "X".to_owned(),
                    revision_id: 1,
                    author: "A".to_owned(),
                    date: "2026-11-22T10:00:00Z".to_owned(),
                }])
                .unwrap_err(),
            StoreRejection::DocumentProtected
        );

        // 3) TrackedChanges allows tracked authoring, comments, and enabling tracking;
        //    blocks disabling tracking and Accept/Reject; keeps Phase 1 TrackedChangesUnsupported.
        let mut tc_store = protected_store(
            "<w:p><w:r><w:t>Hello</w:t></w:r></w:p>",
            r#"<w:trackRevisions/><w:documentProtection w:edit="trackedChanges" w:enforcement="1"/>"#,
        );
        let tc_p = tc_store.package().main_part().root.children[0]
            .as_element()
            .unwrap()
            .children[0]
            .as_element()
            .unwrap()
            .id;
        assert_eq!(
            tc_store
                .transact([TreeDocOp::InsertText {
                    paragraph_id: tc_p,
                    offset: 0,
                    text: "No".to_owned(),
                }])
                .unwrap_err(),
            StoreRejection::TrackedChangesUnsupported
        );
        tc_store
            .transact([
                TreeDocOp::InsertTrackedText {
                    paragraph_id: tc_p,
                    offset: 5,
                    text: "!".to_owned(),
                    revision_id: 1,
                    author: "A".to_owned(),
                    date: "2026-11-22T10:00:00Z".to_owned(),
                },
                TreeDocOp::CreateComment {
                    comment_id: "1".to_owned(),
                    para_id: "00000010".to_owned(),
                    author: "A".to_owned(),
                    initials: "A".to_owned(),
                    date: "2026-11-22T10:00:00Z".to_owned(),
                    text: "Note".to_owned(),
                    anchor_paragraph_id: tc_p,
                    start: 0,
                    end: 5,
                },
                TreeDocOp::SetTrackRevisions { enabled: true },
            ])
            .unwrap();
        assert_eq!(
            tc_store
                .transact([TreeDocOp::SetTrackRevisions { enabled: false }])
                .unwrap_err(),
            StoreRejection::DocumentProtected
        );
        assert_eq!(
            tc_store
                .transact([TreeDocOp::AcceptRevisionIds {
                    revision_ids: BTreeSet::from(["1".to_owned()]),
                }])
                .unwrap_err(),
            StoreRejection::DocumentProtected
        );
        assert_eq!(
            tc_store
                .transact([TreeDocOp::RejectRevisionIds {
                    revision_ids: BTreeSet::from(["1".to_owned()]),
                }])
                .unwrap_err(),
            StoreRejection::DocumentProtected
        );

        // 4) Forms enforces per-section formProt boundaries on Phase 2 paragraph-targeted ops.
        let mut f_store = protected_store(
            r#"<w:p><w:pPr><w:sectPr><w:formProt w:val="0"/></w:sectPr></w:pPr><w:r><w:t>Free</w:t></w:r></w:p><w:p><w:r><w:t>Locked</w:t></w:r></w:p><w:sectPr><w:formProt w:val="1"/></w:sectPr>"#,
            r#"<w:documentProtection w:edit="forms" w:enforcement="1"/>"#,
        );
        let f_body = f_store.package().main_part().root.children[0]
            .as_element()
            .unwrap();
        let free_p = f_body.children[0].as_element().unwrap().id;
        let locked_p = f_body.children[1].as_element().unwrap().id;
        f_store
            .transact([TreeDocOp::InsertTrackedText {
                paragraph_id: free_p,
                offset: 4,
                text: "!".to_owned(),
                revision_id: 2,
                author: "A".to_owned(),
                date: "2026-11-22T10:00:00Z".to_owned(),
            }])
            .unwrap();
        assert_eq!(
            f_store
                .transact([TreeDocOp::InsertTrackedText {
                    paragraph_id: locked_p,
                    offset: 0,
                    text: "X".to_owned(),
                    revision_id: 3,
                    author: "A".to_owned(),
                    date: "2026-11-22T10:00:00Z".to_owned(),
                }])
                .unwrap_err(),
            StoreRejection::DocumentProtected
        );
    }

    #[test]
    fn do_not_track_formatting_skips_pr_change_while_preserving_existing_revisions_and_ins_runs() {
        let mut store = protected_store(
            r#"<w:p><w:pPr><w:jc w:val="left"/><w:pPrChange w:id="1" w:author="Bob"><w:pPr/></w:pPrChange></w:pPr><w:r><w:rPr><w:rPrChange w:id="2" w:author="Bob"><w:rPr/></w:rPrChange></w:rPr><w:t>Keep</w:t></w:r><w:ins w:id="3" w:author="Alice"><w:r><w:t>Ins</w:t></w:r></w:ins></w:p>"#,
            r#"<w:trackRevisions/><w:doNotTrackFormatting/><w:documentProtection w:edit="trackedChanges" w:enforcement="1"/>"#,
        );
        let p_id = store.package().main_part().root.children[0]
            .as_element()
            .unwrap()
            .children[0]
            .as_element()
            .unwrap()
            .id;

        store
            .transact([
                TreeDocOp::SetRunPropertiesTracked {
                    paragraph_id: p_id,
                    start: 0,
                    end: 7,
                    properties: vec![OoxmlProperty::flag("b")],
                    revision_id: 4,
                    author: "Alice".to_owned(),
                    date: "2026-11-22T10:00:00Z".to_owned(),
                },
                TreeDocOp::SetParagraphPropertiesTracked {
                    paragraph_id: p_id,
                    properties: vec![OoxmlProperty::val("jc", "center")],
                    suppress_line_numbers: None,
                    revision_id: 5,
                    author: "Alice".to_owned(),
                    date: "2026-11-22T10:00:00Z".to_owned(),
                },
            ])
            .unwrap();

        let p = find_element_in_part(store.package().main_part(), p_id).unwrap();
        let ppr = p
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|c| c.kind == NodeKind::ParagraphProperties)
            .unwrap();
        let ppr_changes: Vec<_> = ppr
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .filter(|c| c.is_wml("pPrChange"))
            .collect();
        assert_eq!(ppr_changes.len(), 1);
        assert_eq!(ppr_changes[0].wml_attr("id"), Some("1"));
        assert_eq!(
            ppr.children
                .iter()
                .filter_map(OoxmlNode::as_element)
                .find(|c| c.is_wml("jc"))
                .and_then(|c| c.wml_attr("val")),
            Some("center")
        );

        let first_run = p
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|c| c.kind == NodeKind::Run)
            .unwrap();
        let first_rpr = first_run
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|c| c.kind == NodeKind::RunProperties)
            .unwrap();
        let first_rpr_changes: Vec<_> = first_rpr
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .filter(|c| c.is_wml("rPrChange"))
            .collect();
        assert_eq!(first_rpr_changes.len(), 1);
        assert_eq!(first_rpr_changes[0].wml_attr("id"), Some("2"));
        assert!(
            first_rpr
                .children
                .iter()
                .filter_map(OoxmlNode::as_element)
                .any(|c| c.is_wml("b"))
        );

        let ins = p
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|c| c.kind == NodeKind::RevisionInsert)
            .unwrap();
        let ins_run = ins.children[0].as_element().unwrap();
        let ins_rpr = ins_run
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|c| c.kind == NodeKind::RunProperties)
            .unwrap();
        assert!(
            ins_rpr
                .children
                .iter()
                .filter_map(OoxmlNode::as_element)
                .any(|c| c.is_wml("b"))
        );
        assert!(
            !ins_rpr
                .children
                .iter()
                .filter_map(OoxmlNode::as_element)
                .any(|c| c.is_wml("rPrChange"))
        );
    }

    #[test]
    fn accept_and_reject_mid_body_ppr_sect_pr_change() {
        let xml = r#"<w:p><w:pPr><w:sectPr><w:pgSz w:w="15840" w:h="12240"/><w:sectPrChange w:id="12" w:author="Bob" w:date="2025-01-01T00:00:00Z"><w:sectPr><w:pgSz w:w="12240" w:h="15840"/></w:sectPr></w:sectPrChange></w:sectPr></w:pPr><w:r><w:t>Sec1</w:t></w:r></w:p>"#;

        let mut accept_store = minimal_store(xml);
        accept_store
            .transact([TreeDocOp::AcceptRevisionIds {
                revision_ids: BTreeSet::from(["12".to_owned()]),
            }])
            .unwrap();
        let body_acc = accept_store.package().main_part().root.children[0]
            .as_element()
            .unwrap();
        let sect_acc = body_acc.children[0].as_element().unwrap().children[0]
            .as_element()
            .unwrap()
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|e| e.is_wml("sectPr"))
            .unwrap();
        assert!(
            !sect_acc
                .children
                .iter()
                .filter_map(OoxmlNode::as_element)
                .any(|e| e.is_wml("sectPrChange"))
        );
        let pg_sz_acc = sect_acc
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|e| e.is_wml("pgSz"))
            .unwrap();
        assert_eq!(pg_sz_acc.wml_attr("w"), Some("15840"));

        let mut reject_store = minimal_store(xml);
        reject_store
            .transact([TreeDocOp::RejectRevisionIds {
                revision_ids: BTreeSet::from(["12".to_owned()]),
            }])
            .unwrap();
        let body_rej = reject_store.package().main_part().root.children[0]
            .as_element()
            .unwrap();
        let sect_rej = body_rej.children[0].as_element().unwrap().children[0]
            .as_element()
            .unwrap()
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|e| e.is_wml("sectPr"))
            .unwrap();
        assert!(
            !sect_rej
                .children
                .iter()
                .filter_map(OoxmlNode::as_element)
                .any(|e| e.is_wml("sectPrChange"))
        );
        let pg_sz_rej = sect_rej
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|e| e.is_wml("pgSz"))
            .unwrap();
        assert_eq!(pg_sz_rej.wml_attr("w"), Some("12240"));
    }

    #[test]
    fn accept_reject_resolves_numbering_custom_xml_cell_revisions_del_instr_and_comments() {
        use rocx_contracts::PartId;
        use crate::opc::{
            CONTENT_TYPE_COMMENTS, CONTENT_TYPE_SETTINGS, REL_TYPE_COMMENTS, REL_TYPE_SETTINGS,
        };
        use crate::{StoryScope, TransactionOptions, TreePackageStore};

        let ct = format!(
            r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/><Override PartName="/word/comments.xml" ContentType="{CONTENT_TYPE_COMMENTS}"/></Types>"#
        );
        let root_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
        );
        let doc_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/><Relationship Id="rId2" Type="{REL_TYPE_COMMENTS}" Target="comments.xml"/></Relationships>"#
        );
        let doc = format!(
            r#"<w:document xmlns:w="{WML_NS}"><w:body>
              <w:p>
                <w:pPr><w:numPr><w:numId w:val="7"/><w:numberingChange w:id="1" w:author="Alice" w:original="%1."/></w:numPr></w:pPr>
                <w:customXmlInsRangeStart w:id="2" w:author="Alice" w:displacedByCustomXml="next"/>
                <w:del w:id="7" w:author="Bob"><w:r><w:delInstrText>DATE</w:delInstrText></w:r></w:del>
                <w:r><w:t xml:space="preserve">Keep</w:t></w:r>
                <w:customXmlInsRangeEnd w:id="2" w:displacedByCustomXml="prev"/>
              </w:p>
              <w:tbl>
                <w:tblGrid><w:gridCol w:w="2400"/><w:gridCol w:w="2400"/></w:tblGrid>
                <w:tr>
                  <w:tc><w:tcPr><w:cellIns w:id="3" w:author="Alice"/><w:cellMerge w:id="4" w:author="Alice" w:vMerge="rest" w:vMergeOrig="cont"/><w:vMerge w:val="restart"/></w:tcPr><w:p><w:r><w:t>A</w:t></w:r></w:p></w:tc>
                  <w:tc><w:tcPr><w:cellDel w:id="5" w:author="Bob"/></w:tcPr><w:p><w:r><w:delText xml:space="preserve">B</w:delText></w:r></w:p></w:tc>
                </w:tr>
              </w:tbl>
            </w:body></w:document>"#
        );
        let comments = format!(
            r#"<w:comments xmlns:w="{WML_NS}"><w:comment w:id="10" w:author="Alice"><w:p><w:ins w:id="6" w:author="Alice"><w:r><w:t>Note</w:t></w:r></w:ins></w:p></w:comment></w:comments>"#
        );
        let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"><w:trackRevisions/></w:settings>"#);
        let bytes = write_zip_deterministic(&[
            ("[Content_Types].xml".to_owned(), ct.as_bytes()),
            ("_rels/.rels".to_owned(), root_rels.as_bytes()),
            (
                "word/_rels/document.xml.rels".to_owned(),
                doc_rels.as_bytes(),
            ),
            ("word/document.xml".to_owned(), doc.as_bytes()),
            ("word/settings.xml".to_owned(), settings.as_bytes()),
            ("word/comments.xml".to_owned(), comments.as_bytes()),
        ])
        .unwrap();
        let (pkg, _) = OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT).unwrap();

        let all_ids: BTreeSet<String> = ["1", "2", "3", "4", "5", "6", "7"]
            .into_iter()
            .map(str::to_owned)
            .collect();

        // Accept all
        let mut acc_store = TreePackageStore::new(pkg.clone());
        acc_store
            .transact_story(
                StoryScope::Body,
                [TreeDocOp::AcceptRevisionIds {
                    revision_ids: all_ids.clone(),
                }],
                TransactionOptions::default(),
            )
            .unwrap();
        let acc_main = acc_store.package().main_part();
        let acc_body = acc_main.root.children[0].as_element().unwrap();
        let acc_tbl = acc_body.children[1].as_element().unwrap();
        let acc_tr = acc_tbl
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|e| e.is_wml("tr"))
            .unwrap();
        let acc_cells: Vec<_> = acc_tr
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .filter(|e| e.is_wml("tc"))
            .collect();
        assert_eq!(acc_cells.len(), 1, "cellDel cell removed on accept");
        let acc_comments = acc_store
            .package()
            .part(&PartId::new("word/comments.xml").unwrap())
            .unwrap();
        let acc_comment_p = acc_comments.root.children[0]
            .as_element()
            .unwrap()
            .children[0]
            .as_element()
            .unwrap();
        assert_eq!(
            crate::revision_view::project_final_paragraph_text(acc_comment_p),
            "Note"
        );
        assert!(!crate::revision_view::paragraph_has_revision_markup(
            acc_comment_p
        ));
        assert!(acc_store.undo().is_some());

        // Reject all
        let mut rej_store = TreePackageStore::new(pkg);
        rej_store
            .transact_story(
                StoryScope::Body,
                [TreeDocOp::RejectRevisionIds {
                    revision_ids: all_ids,
                }],
                TransactionOptions::default(),
            )
            .unwrap();
        let rej_body = rej_store.package().main_part().root.children[0]
            .as_element()
            .unwrap();
        let rej_p = rej_body.children[0].as_element().unwrap();
        assert_eq!(crate::revision_view::project_final_paragraph_text(rej_p), "Keep");
        assert!(!crate::revision_view::paragraph_has_revision_markup(rej_p));
        let rej_tbl = rej_body.children[1].as_element().unwrap();
        let rej_tr = rej_tbl
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|e| e.is_wml("tr"))
            .unwrap();
        let rej_cells: Vec<_> = rej_tr
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .filter(|e| e.is_wml("tc"))
            .collect();
        // cellIns removed, cellDel restored
        assert_eq!(rej_cells.len(), 1);
        let restored_p = rej_cells[0]
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|e| e.is_wml("p"))
            .unwrap();
        assert_eq!(
            crate::revision_view::project_final_paragraph_text(restored_p),
            "B"
        );
    }

    type CellGridSnapshot = Vec<Vec<(usize, Option<String>, String)>>;

    fn collect_tbl_cell_grid_and_text(pkg: &OoxmlPackage) -> (CellGridSnapshot, Vec<i32>) {
        let body = pkg.main_part().root.children[0].as_element().unwrap();
        let tbl = body
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|e| e.kind == NodeKind::Table)
            .unwrap();
        let matrix = crate::ops::table::TableMatrix::from_table(tbl).unwrap();
        let rows = matrix
            .rows
            .iter()
            .map(|r| {
                r.cells
                    .iter()
                    .map(|c| {
                        let vmerge_s = c.vmerge.map(|v| format!("{v:?}"));
                        let txt: String = c
                            .elem
                            .children
                            .iter()
                            .filter_map(OoxmlNode::as_element)
                            .filter(|e| e.kind == NodeKind::Paragraph)
                            .map(|p| crate::revision_view::project_final_paragraph_text(p))
                            .collect::<Vec<_>>()
                            .join("|");
                        (c.col_span, vmerge_s, txt)
                    })
                    .collect()
            })
            .collect();
        (rows, matrix.grid_widths)
    }

    #[test]
    fn merge_table_cells_tracked_covers_1x2_2x1_2x2_with_undo_redo_and_invariants() {
        use rocx_contracts::NodeId;
        use crate::package_edit::validate_package_invariants;
        use crate::tree::OoxmlElement;
        use crate::{StoryScope, TransactionOptions, TreePackageStore};

        let table_xml = r#"<w:tbl>
            <w:tblGrid><w:gridCol w:w="2400"/><w:gridCol w:w="2400"/></w:tblGrid>
            <w:tr>
              <w:tc><w:tcPr><w:tcW w:w="2400" w:type="dxa"/></w:tcPr><w:p><w:r><w:t>A</w:t></w:r></w:p></w:tc>
              <w:tc><w:tcPr><w:tcW w:w="2400" w:type="dxa"/></w:tcPr><w:p><w:r><w:t>B</w:t></w:r></w:p></w:tc>
            </w:tr>
            <w:tr>
              <w:tc><w:tcPr><w:tcW w:w="2400" w:type="dxa"/></w:tcPr><w:p><w:r><w:t>C</w:t></w:r></w:p></w:tc>
              <w:tc><w:tcPr><w:tcW w:w="2400" w:type="dxa"/></w:tcPr><w:p><w:r><w:t>D</w:t></w:r></w:p></w:tc>
            </w:tr>
        </w:tbl>"#;

        let run_case = |select: fn(&OoxmlElement) -> Vec<NodeId>,
                        expected_accept: CellGridSnapshot| {
            let mut store = TreePackageStore::new(minimal_store(table_xml).package().clone());
            let tbl_id = store.body().index().tables()[0];
            let tbl_el = find_element_in_part(store.package().main_part(), tbl_id).unwrap();
            let cell_ids = select(tbl_el);

            store
                .transact_story(
                    StoryScope::Body,
                    [TreeDocOp::MergeTableCellsTracked {
                        table_id: tbl_id,
                        cell_ids,
                        revision_id: 10,
                        author: "Alice".to_owned(),
                        date: "2026-12-15T00:00:00Z".to_owned(),
                    }],
                    TransactionOptions::default(),
                )
                .unwrap();
            validate_package_invariants(store.package()).expect("merged invariants");

            // Reject restores exact 2x2 grid & exact A/B/C/D cell contents.
            let mut rej_store = store.clone();
            rej_store
                .transact_story(
                    StoryScope::Body,
                    [TreeDocOp::RejectRevisionIds {
                        revision_ids: BTreeSet::from(["10".to_owned()]),
                    }],
                    TransactionOptions::default(),
                )
                .unwrap();
            validate_package_invariants(rej_store.package()).expect("rejected invariants");
            let (rej_rows, rej_grid) = collect_tbl_cell_grid_and_text(rej_store.package());
            assert_eq!(rej_grid, vec![2400, 2400]);
            assert_eq!(
                rej_rows,
                vec![
                    vec![
                        (1, None, "A".to_owned()),
                        (1, None, "B".to_owned())
                    ],
                    vec![
                        (1, None, "C".to_owned()),
                        (1, None, "D".to_owned())
                    ],
                ]
            );
            assert!(rej_store.undo().is_some());
            assert!(rej_store.redo().is_some());
            assert_eq!(collect_tbl_cell_grid_and_text(rej_store.package()).0, rej_rows);

            // Accept yields expected merged grid & content cleanly.
            store
                .transact_story(
                    StoryScope::Body,
                    [TreeDocOp::AcceptRevisionIds {
                        revision_ids: BTreeSet::from(["10".to_owned()]),
                    }],
                    TransactionOptions::default(),
                )
                .unwrap();
            validate_package_invariants(store.package()).expect("accepted invariants");
            assert_eq!(collect_tbl_cell_grid_and_text(store.package()).0, expected_accept);
            assert!(store.undo().is_some());
            assert!(store.redo().is_some());
            assert_eq!(collect_tbl_cell_grid_and_text(store.package()).0, expected_accept);
        };

        fn all_rows(tbl: &OoxmlElement) -> Vec<Vec<NodeId>> {
            tbl.children
                .iter()
                .filter_map(OoxmlNode::as_element)
                .filter(|e| e.kind == NodeKind::TableRow)
                .map(|r| {
                    r.children
                        .iter()
                        .filter_map(OoxmlNode::as_element)
                        .filter(|c| c.kind == NodeKind::TableCell)
                        .map(|c| c.id)
                        .collect()
                })
                .collect()
        }

        // 1x2 horizontal
        run_case(
            |tbl| {
                let r = all_rows(tbl);
                vec![r[0][0], r[0][1]]
            },
            vec![
                vec![(2, None, "A|B".to_owned())],
                vec![(1, None, "C".to_owned()), (1, None, "D".to_owned())],
            ],
        );

        // 2x1 vertical
        run_case(
            |tbl| {
                let r = all_rows(tbl);
                vec![r[0][0], r[1][0]]
            },
            vec![
                vec![
                    (1, Some("Restart".to_owned()), "A|C".to_owned()),
                    (1, None, "B".to_owned()),
                ],
                vec![
                    (1, Some("Continue".to_owned()), String::new()),
                    (1, None, "D".to_owned()),
                ],
            ],
        );

        // 2x2 multi-row + multi-col
        run_case(
            |tbl| all_rows(tbl).into_iter().flatten().collect(),
            vec![
                vec![(2, Some("Restart".to_owned()), "A|B|C|D".to_owned())],
                vec![(2, Some("Continue".to_owned()), String::new())],
            ],
        );
    }

    #[test]
    fn custom_xml_move_ranges_unwrap_custom_xml_and_table_sdt_locks_enforce_content_locked() {
        use crate::package_edit::validate_package_invariants;
        use crate::{StoryScope, TransactionOptions, TrackedTablePropertiesSpec, TreePackageStore};

        let xml = r#"
            <w:p>
              <w:bookmarkStart w:id="0" w:name="bm"/>
              <w:customXmlMoveFromRangeStart w:id="1" w:author="Alice" w:displacedByCustomXml="next"/>
              <w:customXml w:element="tag"><w:r><w:t>MovedXml</w:t></w:r></w:customXml>
              <w:customXmlMoveFromRangeEnd w:id="1"/>
              <w:bookmarkEnd w:id="0"/>
              <w:customXmlMoveToRangeStart w:id="2" w:author="Alice"/>
              <w:customXml w:element="tag2"><w:r><w:t>TargetXml</w:t></w:r></w:customXml>
              <w:customXmlMoveToRangeEnd w:id="2"/>
            </w:p>
            <w:tbl>
              <w:tblGrid><w:gridCol w:w="2400"/><w:gridCol w:w="2400"/></w:tblGrid>
              <w:tr><w:tc><w:sdt><w:sdtPr><w:lock w:val="contentLocked"/></w:sdtPr><w:sdtContent><w:p><w:r><w:t>Locked</w:t></w:r></w:p></w:sdtContent></w:sdt></w:tc><w:tc><w:p/></w:tc></w:tr>
            </w:tbl>
        "#;
        let mut store = TreePackageStore::new(minimal_store(xml).package().clone());
        let tbl_id = store.body().index().tables()[0];

        // SDT lock enforced for SetTablePropertiesTracked with header_row_count and SetTableColumnWidthsTracked
        assert_eq!(
            store
                .transact_story(
                    StoryScope::Body,
                    [TreeDocOp::SetTablePropertiesTracked {
                        table_id: tbl_id,
                        spec: TrackedTablePropertiesSpec {
                            header_row_count: Some(1),
                            ..TrackedTablePropertiesSpec::default()
                        },
                        revision_id: 10,
                        author: "Alice".to_owned(),
                        date: "2026-12-15T00:00:00Z".to_owned(),
                    }],
                    TransactionOptions::default(),
                )
                .unwrap_err(),
            StoreRejection::ContentControlLocked
        );
        assert_eq!(
            store
                .transact_story(
                    StoryScope::Body,
                    [TreeDocOp::SetTableColumnWidthsTracked {
                        table_id: tbl_id,
                        widths_twips: vec![2000, 2800],
                        revision_id: 11,
                        author: "Alice".to_owned(),
                        date: "2026-12-15T00:00:00Z".to_owned(),
                    }],
                    TransactionOptions::default(),
                )
                .unwrap_err(),
            StoreRejection::ContentControlLocked
        );

        // Accept customXmlMoveFrom (1) unwraps MovedXml customXml and accept customXmlMoveTo (2) keeps TargetXml customXml.
        store
            .transact_story(
                StoryScope::Body,
                [TreeDocOp::AcceptRevisionIds {
                    revision_ids: BTreeSet::from(["1".to_owned(), "2".to_owned()]),
                }],
                TransactionOptions::default(),
            )
            .unwrap();
        validate_package_invariants(store.package()).expect("customXml resolved invariants");
        let p0 = store.package().main_part().root.children[0]
            .as_element()
            .unwrap()
            .children[0]
            .as_element()
            .unwrap();
        assert!(!crate::revision_view::paragraph_has_revision_markup(p0));
        let custom_xml_count = p0
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .filter(|e| e.is_wml("customXml"))
            .count();
        assert_eq!(custom_xml_count, 1, "accepted MoveFrom unwrapped tag, kept tag2");
        assert_eq!(
            crate::revision_view::project_final_paragraph_text(p0),
            "MovedXmlTargetXml"
        );
    }

    #[test]
    fn tracked_revision_authoring_and_resolution_sync_and_prune_people_part() {
        use crate::namespaces::XmlNamespace;
        use crate::package_edit::validate_package_invariants;
        use rocx_contracts::PartId;

        let mut store = minimal_store("<w:p><w:r><w:t>Hello world</w:t></w:r></w:p>");
        let p0 = store.package().main_part().root.children[0]
            .as_element()
            .unwrap()
            .children[0]
            .as_element()
            .unwrap()
            .id;

        store
            .transact([TreeDocOp::InsertTrackedText {
                paragraph_id: p0,
                offset: 5,
                text: " dear".to_owned(),
                revision_id: 1,
                author: "Alice Reviewer".to_owned(),
                date: "2026-12-01T09:00:00Z".to_owned(),
            }])
            .unwrap();
        validate_package_invariants(store.package()).expect("people synced after tracked insert");

        let people_id = PartId::new("word/people.xml").unwrap();
        let people_part = store
            .package()
            .part(&people_id)
            .expect("people.xml created for tracked author");
        let authors: Vec<String> = people_part
            .root
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .filter(|e| e.local_name.as_ref() == "person")
            .filter_map(|e| e.attr(&XmlNamespace::W15, "author").map(str::to_owned))
            .collect();
        assert_eq!(authors, vec!["Alice Reviewer".to_owned()]);

        store
            .transact([TreeDocOp::AcceptRevisionIds {
                revision_ids: BTreeSet::from(["1".to_owned()]),
            }])
            .unwrap();
        validate_package_invariants(store.package()).expect("people pruned after accept");
        let remaining_authors: usize = store.package().part(&people_id).map_or(0, |part| {
            part.root
                .children
                .iter()
                .filter_map(OoxmlNode::as_element)
                .filter(|e| e.local_name.as_ref() == "person")
                .count()
        });
        assert_eq!(remaining_authors, 0);
    }

    #[test]
    fn tracked_revision_package_store_undo_and_redo_restore_people_part() {
        use crate::package_edit::validate_package_invariants;
        use crate::store::{StoryScope, TransactionOptions, TreePackageStore};
        use rocx_contracts::PartId;

        let pkg = minimal_store("<w:p><w:r><w:t>Hello world</w:t></w:r></w:p>").snapshot();
        let mut store = TreePackageStore::new(pkg);
        let p0 = store.body().index().paragraphs()[0];
        let people_id = PartId::new("word/people.xml").unwrap();
        assert!(store.package().part(&people_id).is_none());

        store
            .transact_story(
                StoryScope::Body,
                [TreeDocOp::InsertTrackedText {
                    paragraph_id: p0,
                    offset: 5,
                    text: " brave".to_owned(),
                    revision_id: 1,
                    author: "Bob Reviewer".to_owned(),
                    date: "2026-12-01T11:00:00Z".to_owned(),
                }],
                TransactionOptions::interactive(),
            )
            .unwrap();
        assert!(store.package().part(&people_id).is_some());
        validate_package_invariants(store.package()).expect("after tracked insert");

        assert!(store.undo().is_some());
        assert!(
            store.package().part(&people_id).is_none(),
            "undoing the tracked insert must roll back word/people.xml"
        );
        validate_package_invariants(store.package()).expect("after undo");

        assert!(store.redo().is_some());
        assert!(
            store.package().part(&people_id).is_some(),
            "redoing the tracked insert must restore word/people.xml"
        );
        validate_package_invariants(store.package()).expect("after redo");
    }
}
