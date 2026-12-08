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
use crate::ops::table::remove_rows_from_table;
use crate::ops::text::{
    elem_utf16_len, is_run_like, is_skipped_inline, is_transparent_inline_wrapper,
    merge_joined_ppr, require_paragraph_editable_with_revisions, sdt_content_index,
    split_container_at_mode, split_inline_sdt_mode, split_paragraph_runs_at_tracked,
    split_run_node, validate_inline_plain_text,
};
use crate::ops::{
    ACCEPTED_PARAGRAPH_PROPERTIES, ACCEPTED_RUN_PROPERTIES, ADDITIVE_RUN_PROPERTIES,
    AppliedOpSummary, ImpactClass, OoxmlProperty, TreeDocOp, WmlBuilder, ancestor_sdt_lock,
    clone_ppr_without_sect_pr, clone_subtree_fresh_ids, collect_subtree_ids,
    commit_part_to_package, find_element_indexed, find_ppr, find_rpr, is_ppr, is_rpr,
    replace_element_in_part, validate_non_empty_xml,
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

struct InsertInsCtx<'a> {
    builder: &'a WmlBuilder,
    alloc: &'a mut NodeIdAllocator,
    ins_node: &'a Arc<OoxmlElement>,
}

fn insert_ins_into_container(
    ce: &Arc<OoxmlElement>,
    local_offset: usize,
    field_depth: usize,
    ctx: &mut InsertInsCtx<'_>,
    depth: usize,
) -> Result<Option<(Vec<OoxmlNode>, bool)>, StoreRejection> {
    if is_ins_or_moveto_wrapper(ce) {
        let (left, right) =
            split_container_at_mode(ce, local_offset, true, ctx.builder, ctx.alloc)?;
        let mut split_out = Vec::with_capacity(3);
        if let Some(l) = left {
            split_out.push(OoxmlNode::Element(l));
        }
        split_out.push(OoxmlNode::Element(Arc::clone(ctx.ins_node)));
        if let Some(r) = right {
            split_out.push(OoxmlNode::Element(r));
        }
        return Ok(Some((split_out, true)));
    }
    if ce.kind == NodeKind::Hyperlink
        || ce.kind == NodeKind::FldSimple
        || is_transparent_inline_wrapper(ce)
    {
        let (nested, did) = insert_ins_into_children(&ce.children, local_offset, ctx, depth + 1)?;
        return Ok(Some((
            vec![OoxmlNode::Element(ce.with_children(nested))],
            did,
        )));
    }
    if (ce.kind == NodeKind::ContentControl || ce.is_wml("sdt"))
        && field_depth == 0
        && let Some(idx) = sdt_content_index(ce)
        && let Some(content) = ce.children[idx].as_element()
    {
        let (nested, did) =
            insert_ins_into_children(&content.children, local_offset, ctx, depth + 1)?;
        let mut next_sdt = ce.children.to_vec();
        next_sdt[idx] = OoxmlNode::Element(content.with_children(nested));
        return Ok(Some((
            vec![OoxmlNode::Element(ce.with_children(next_sdt))],
            did,
        )));
    }
    Ok(None)
}

fn insert_ins_into_children(
    children: &[OoxmlNode],
    offset: usize,
    ctx: &mut InsertInsCtx<'_>,
    depth: usize,
) -> Result<(Vec<OoxmlNode>, bool), StoreRejection> {
    if depth > MAX_REVIEW_DEPTH {
        return Ok((children.to_vec(), false));
    }
    let mut cursor = 0usize;
    let mut out = Vec::with_capacity(children.len() + 2);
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
                out.push(OoxmlNode::Element(Arc::clone(ctx.ins_node)));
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

        if offset > c_start
            && offset < c_end
            && let Some((nodes, did)) =
                insert_ins_into_container(ce, offset - c_start, field_depth, ctx, depth)?
        {
            out.extend(nodes);
            inserted = did;
            continue;
        }

        out.push(child.clone());
        if field_depth == 0 && offset == c_end {
            insert_pos = Some(out.len());
        }
    }

    if !inserted && (depth == 0 || offset <= cursor) {
        let pos = insert_pos.unwrap_or(out.len());
        out.insert(pos, OoxmlNode::Element(Arc::clone(ctx.ins_node)));
        inserted = true;
    }
    Ok((out, inserted))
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

    let mut ctx = InsertInsCtx {
        builder: &builder,
        alloc,
        ins_node: &ins_elem,
    };
    let (next_children, _) =
        insert_ins_into_children(&split_para.children, target.start, &mut ctx, 0)?;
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
            let txt = clone_text_children(ce, alloc, created);
            let dt_id = alloc.alloc();
            created.push(dt_id);
            children.push(OoxmlNode::Element(builder.elem(
                dt_id,
                NodeKind::DeletedText,
                "delText",
                Vec::new(),
                txt,
            )));
        } else if ce.kind == NodeKind::InstrText
            || (ce.kind == NodeKind::Generic && ce.is_wml("instrText"))
        {
            let txt = clone_text_children(ce, alloc, created);
            let di_id = alloc.alloc();
            created.push(di_id);
            children.push(OoxmlNode::Element(builder.generic_wml(
                di_id,
                "delInstrText",
                Vec::new(),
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
        let mut dummy = Vec::new();
        let text_children = clone_text_children(elem, alloc, &mut dummy);
        return OoxmlNode::Element(builder.elem(
            alloc.alloc(),
            NodeKind::Text,
            "t",
            Vec::new(),
            text_children,
        ));
    }
    if elem.kind == NodeKind::Generic && elem.is_wml("delInstrText") {
        let mut dummy = Vec::new();
        let text_children = clone_text_children(elem, alloc, &mut dummy);
        return OoxmlNode::Element(builder.elem(
            alloc.alloc(),
            NodeKind::InstrText,
            "instrText",
            Vec::new(),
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

fn resolve_tr_pr_node(
    trpr: &Arc<OoxmlElement>,
    target_ids: RevisionSelection<'_>,
    accept: bool,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> (Option<Arc<OoxmlElement>>, bool, bool) {
    let mut changed = false;
    let mut delete_row = false;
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
    (resolved, chg2, delete_row)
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

fn unwrap_wrapper_children(
    wrapper: &OoxmlElement,
    cfg: ResolveRevisionsCfg<'_>,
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
        let resolved = resolve_element_revisions(ce, cfg, builder, alloc)?;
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
}

fn is_property_container_local(elem: &OoxmlElement) -> Option<&'static str> {
    if elem.namespace != XmlNamespace::Wml {
        return None;
    }
    match elem.local_name.as_ref() {
        "rPr" => Some("rPr"),
        "tblPr" => Some("tblPr"),
        "tblPrEx" => Some("tblPrEx"),
        "tcPr" => Some("tcPr"),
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

fn resolve_inline_leaf_revision(
    elem: &Arc<OoxmlElement>,
    cfg: ResolveRevisionsCfg<'_>,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Result<Option<ElementResolveOut>, StoreRejection> {
    if is_range_marker_elem(elem) && is_matching_id(elem, cfg.target_ids) {
        return Ok(Some(ElementResolveOut {
            nodes: Vec::new(),
            changed: true,
            merge_with_next: false,
            delete_row: false,
        }));
    }
    if is_ins_or_moveto_wrapper(elem) && is_matching_id(elem, cfg.target_ids) {
        let nodes = if cfg.accept {
            unwrap_wrapper_children(elem, cfg, false, builder, alloc)?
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
        }));
    }
    if is_del_or_movefrom_wrapper(elem) && is_matching_id(elem, cfg.target_ids) {
        let nodes = if cfg.accept {
            let mut hoisted = Vec::new();
            collect_hoisted_comment_markers(elem, &mut hoisted);
            hoisted
        } else {
            unwrap_wrapper_children(elem, cfg, true, builder, alloc)?
        };
        return Ok(Some(ElementResolveOut {
            nodes,
            changed: true,
            merge_with_next: false,
            delete_row: false,
        }));
    }
    Ok(None)
}

fn resolve_element_revisions(
    elem: &Arc<OoxmlElement>,
    cfg: ResolveRevisionsCfg<'_>,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Result<ElementResolveOut, StoreRejection> {
    if elem.kind == NodeKind::Table {
        return resolve_table_revisions(elem, cfg, builder, alloc);
    }
    if let Some(leaf_out) = resolve_inline_leaf_revision(elem, cfg, builder, alloc)? {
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
        });
    }
    if elem.is_wml("trPr") {
        let (resolved, changed, delete_row) =
            resolve_tr_pr_node(elem, cfg.target_ids, cfg.accept, builder, alloc);
        return Ok(ElementResolveOut {
            nodes: resolved.into_iter().map(OoxmlNode::Element).collect(),
            changed,
            merge_with_next: false,
            delete_row,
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
        });
    }

    let mut changed = false;
    let mut merge_self = false;
    let mut delete_self_row = false;
    let mut resolved_items: Vec<(OoxmlNode, bool)> = Vec::with_capacity(elem.children.len());
    for child in &elem.children {
        let Some(ce) = child.as_element() else {
            resolved_items.push((child.clone(), false));
            continue;
        };
        let sub = resolve_element_revisions(ce, cfg, builder, alloc)?;
        if sub.changed {
            changed = true;
        }
        if elem.kind == NodeKind::Paragraph && sub.merge_with_next {
            merge_self = true;
        }
        if elem.kind == NodeKind::TableRow && sub.delete_row {
            delete_self_row = true;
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

    let merged_nodes = merge_sibling_paragraphs_in_resolved(
        resolved_items,
        cfg.merge_mode,
        builder,
        alloc,
        &mut changed,
    )?;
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
    })
}

fn resolve_table_revisions(
    elem: &Arc<OoxmlElement>,
    cfg: ResolveRevisionsCfg<'_>,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Result<ElementResolveOut, StoreRejection> {
    let mut changed = false;
    let mut del_row_ids = BTreeSet::new();
    let mut next_children = Vec::with_capacity(elem.children.len());
    for child in &elem.children {
        let Some(ce) = child.as_element() else {
            next_children.push(child.clone());
            continue;
        };
        let sub = resolve_element_revisions(ce, cfg, builder, alloc)?;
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
    Ok(ElementResolveOut {
        nodes: vec![OoxmlNode::Element(tbl_elem)],
        changed,
        merge_with_next: false,
        delete_row: false,
    })
}

fn is_story_xml_part(part: &OoxmlPart) -> bool {
    !part.part_id.as_str().ends_with(".rels")
        && part.root.namespace == XmlNamespace::Wml
        && matches!(
            part.root.local_name.as_ref(),
            "document" | "hdr" | "ftr" | "footnotes" | "endnotes"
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
        let out = resolve_element_revisions(
            &part.root,
            ResolveRevisionsCfg {
                target_ids: RevisionSelection::Ids(revision_ids),
                accept,
                merge_mode: MergeMode::Strict,
            },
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
    let out = resolve_element_revisions(
        &part.root,
        ResolveRevisionsCfg {
            target_ids: RevisionSelection::All,
            accept: true,
            merge_mode: MergeMode::StripUnmergeable,
        },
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
}
