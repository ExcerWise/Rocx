use super::{
    AppliedOpSummary, Arc, DropCapMode, DropCapSpec, DropCapTxCtx, ImpactClass, NodeId,
    NodeIdAllocator, NodeKind, OoxmlElement, OoxmlNode, OoxmlPackage, PartId, PartIndex,
    StoreRejection, WmlBuilder, apply_font_family_to_nodes, build_frame_ppr_from_body,
    check_drop_cap_para_editable, commit_part_to_package, contains_section_mark, count_graphemes,
    elem_utf16_len, extract_run_font_family, find_element_indexed, is_ppr,
    is_transparent_inline_wrapper, nth_grapheme_utf16_offset, project_final_paragraph_text,
    replace_element_in_part, resolve_drop_cap_pair, set_paragraph_frame_pr,
    split_paragraph_runs_at, validate_non_empty_xml,
};

pub(super) fn partition_inline_children_at(
    children: &[OoxmlNode],
    split_utf16: usize,
) -> (Option<Arc<OoxmlElement>>, Vec<OoxmlNode>, Vec<OoxmlNode>) {
    let mut ppr = None;
    let mut left = Vec::new();
    let mut right = Vec::new();
    let mut consumed = 0usize;

    for child in children {
        if let Some(el) = child.as_element()
            && is_ppr(el)
        {
            ppr = Some(Arc::clone(el));
            continue;
        }
        let len = child.as_element().map_or(0, |e| elem_utf16_len(e));
        if len == 0 {
            right.push(child.clone());
        } else if consumed < split_utf16 {
            left.push(child.clone());
            consumed += len;
        } else {
            right.push(child.clone());
        }
    }
    (ppr, left, right)
}

pub(super) fn rebuild_paragraph_children(
    ppr: Option<Arc<OoxmlElement>>,
    inline: Vec<OoxmlNode>,
) -> Vec<OoxmlNode> {
    let mut out = Vec::with_capacity(inline.len() + usize::from(ppr.is_some()));
    if let Some(p) = ppr {
        out.push(OoxmlNode::Element(p));
    }
    out.extend(inline);
    out
}

pub(super) fn first_run_in_node(elem: &Arc<OoxmlElement>) -> Option<&Arc<OoxmlElement>> {
    if elem.is_wml("r") {
        return Some(elem);
    }
    if is_transparent_inline_wrapper(elem) {
        return elem
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find_map(first_run_in_node);
    }
    None
}

pub(super) fn first_inline_font_family(nodes: &[OoxmlNode]) -> Option<String> {
    nodes
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find_map(first_run_in_node)
        .and_then(extract_run_font_family)
}

pub(super) fn apply_remove_drop_cap(
    ctx: DropCapTxCtx<'_>,
    frame: (usize, &Arc<OoxmlElement>),
    body: Option<(usize, &Arc<OoxmlElement>)>,
) -> Result<AppliedOpSummary, StoreRejection> {
    let builder = WmlBuilder::for_part(ctx.part);
    let (frame_idx, frame_p) = frame;
    let Some((body_idx, body_p)) = body else {
        let (ppr, runs, _) = partition_inline_children_at(&frame_p.children, usize::MAX);
        let cleaned_runs = apply_font_family_to_nodes(runs, None, true, &builder, ctx.alloc);
        let rebuilt = frame_p.with_children(rebuild_paragraph_children(ppr, cleaned_runs));
        let updated_frame = set_paragraph_frame_pr(&rebuilt, None, &builder, ctx.alloc);
        let updated_part = replace_element_in_part(ctx.part, ctx.index, frame_p.id, updated_frame)?;
        commit_part_to_package(ctx.pkg, ctx.index, updated_part);
        return Ok(AppliedOpSummary {
            impact: ImpactClass::FlowStructural,
            dirty_nodes: vec![frame_p.id],
            created_nodes: Vec::new(),
            deleted_nodes: Vec::new(),
            touched_parts: vec![ctx.target_part.clone()],
        });
    };
    if contains_section_mark(frame_p) {
        return Err(StoreRejection::InvalidOperation(
            "cannot merge drop cap paragraph containing section mark".to_owned(),
        ));
    }
    let frame_inline: Vec<OoxmlNode> = frame_p
        .children
        .iter()
        .filter(|n| n.as_element().is_none_or(|e| !is_ppr(e)))
        .cloned()
        .collect();
    let (body_ppr, body_inline, _) = partition_inline_children_at(&body_p.children, usize::MAX);
    let body_font = first_inline_font_family(&body_inline);
    let cleaned_frame_inline = apply_font_family_to_nodes(
        frame_inline,
        body_font.as_deref(),
        true,
        &builder,
        ctx.alloc,
    );
    let mut merged_inline = Vec::with_capacity(cleaned_frame_inline.len() + body_inline.len());
    merged_inline.extend(cleaned_frame_inline);
    merged_inline.extend(body_inline);
    let merged_body = body_p.with_children(rebuild_paragraph_children(body_ppr, merged_inline));

    let mut parent_children = ctx.parent.children.to_vec();
    parent_children[body_idx] = OoxmlNode::Element(merged_body);
    parent_children.remove(frame_idx);
    let updated_parent = ctx.parent.with_children(parent_children);
    let updated_part = replace_element_in_part(ctx.part, ctx.index, ctx.parent.id, updated_parent)?;
    commit_part_to_package(ctx.pkg, ctx.index, updated_part);
    Ok(AppliedOpSummary {
        impact: ImpactClass::FlowStructural,
        dirty_nodes: vec![ctx.parent.id],
        created_nodes: Vec::new(),
        deleted_nodes: vec![frame_p.id],
        touched_parts: vec![ctx.target_part.clone()],
    })
}

pub(super) fn resplit_paired_drop_cap_runs(
    frame_p: &Arc<OoxmlElement>,
    body_p: &Arc<OoxmlElement>,
    split_u16: usize,
    u16_f: usize,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Result<(Vec<OoxmlNode>, Vec<OoxmlNode>), StoreRejection> {
    let (_, frame_orig, _) = partition_inline_children_at(&frame_p.children, usize::MAX);
    let (_, body_orig, _) = partition_inline_children_at(&body_p.children, usize::MAX);
    if split_u16 == u16_f {
        return Ok((frame_orig, body_orig));
    }
    if split_u16 > u16_f {
        let delta = split_u16 - u16_f;
        let split_b = split_paragraph_runs_at(body_p, delta, builder, alloc)?;
        let (_, moved_to_frame, remaining_body) =
            partition_inline_children_at(&split_b.children, delta);
        let mut new_frame = frame_orig;
        new_frame.extend(moved_to_frame);
        return Ok((new_frame, remaining_body));
    }
    let split_f = split_paragraph_runs_at(frame_p, split_u16, builder, alloc)?;
    let (_, kept_frame, moved_to_body) = partition_inline_children_at(&split_f.children, split_u16);
    let body_font = first_inline_font_family(&body_orig);
    let cleaned_moved_to_body =
        apply_font_family_to_nodes(moved_to_body, body_font.as_deref(), true, builder, alloc);
    let mut new_body = cleaned_moved_to_body;
    new_body.extend(body_orig);
    Ok((kept_frame, new_body))
}

pub(super) fn apply_update_standalone_drop_cap(
    ctx: DropCapTxCtx<'_>,
    frame: (usize, &Arc<OoxmlElement>),
    spec: &DropCapSpec,
) -> Result<AppliedOpSummary, StoreRejection> {
    let builder = WmlBuilder::for_part(ctx.part);
    let (frame_idx, frame_p) = frame;
    let text = project_final_paragraph_text(frame_p);
    if count_graphemes(&text) == 0 {
        return Err(StoreRejection::InvalidOperation(
            "cannot apply drop cap to an empty paragraph".to_owned(),
        ));
    }
    let split_u16 = nth_grapheme_utf16_offset(&text, usize::from(spec.char_count));
    let total_u16 = text.encode_utf16().count();
    if split_u16 == 0 || split_u16 >= total_u16 {
        let (ppr, runs, _) = partition_inline_children_at(&frame_p.children, usize::MAX);
        let styled_runs = apply_font_family_to_nodes(
            runs,
            spec.font_family.as_deref(),
            true,
            &builder,
            ctx.alloc,
        );
        let rebuilt = frame_p.with_children(rebuild_paragraph_children(ppr, styled_runs));
        let updated = set_paragraph_frame_pr(&rebuilt, Some(spec), &builder, ctx.alloc);
        let updated_part = replace_element_in_part(ctx.part, ctx.index, frame_p.id, updated)?;
        commit_part_to_package(ctx.pkg, ctx.index, updated_part);
        return Ok(AppliedOpSummary {
            impact: ImpactClass::FlowStructural,
            dirty_nodes: vec![frame_p.id],
            created_nodes: Vec::new(),
            deleted_nodes: Vec::new(),
            touched_parts: vec![ctx.target_part.clone()],
        });
    }
    let split_p = split_paragraph_runs_at(frame_p, split_u16, &builder, ctx.alloc)?;
    let (frame_ppr, frame_runs, body_runs) =
        partition_inline_children_at(&split_p.children, split_u16);
    let styled_frame = apply_font_family_to_nodes(
        frame_runs,
        spec.font_family.as_deref(),
        true,
        &builder,
        ctx.alloc,
    );
    let updated_frame = set_paragraph_frame_pr(
        &frame_p.with_children(rebuild_paragraph_children(frame_ppr, styled_frame)),
        Some(spec),
        &builder,
        ctx.alloc,
    );
    let body_id = ctx.alloc.alloc();
    let new_body = builder.elem(body_id, NodeKind::Paragraph, "p", Vec::new(), body_runs);
    let mut parent_children = ctx.parent.children.to_vec();
    parent_children[frame_idx] = OoxmlNode::Element(updated_frame);
    parent_children.insert(frame_idx + 1, OoxmlNode::Element(new_body));
    let updated_parent = ctx.parent.with_children(parent_children);
    let updated_part = replace_element_in_part(ctx.part, ctx.index, ctx.parent.id, updated_parent)?;
    commit_part_to_package(ctx.pkg, ctx.index, updated_part);
    Ok(AppliedOpSummary {
        impact: ImpactClass::FlowStructural,
        dirty_nodes: vec![ctx.parent.id],
        created_nodes: vec![body_id],
        deleted_nodes: Vec::new(),
        touched_parts: vec![ctx.target_part.clone()],
    })
}

pub(super) fn apply_update_existing_drop_cap(
    ctx: DropCapTxCtx<'_>,
    frame: (usize, &Arc<OoxmlElement>),
    body: Option<(usize, &Arc<OoxmlElement>)>,
    spec: &DropCapSpec,
) -> Result<AppliedOpSummary, StoreRejection> {
    let Some((body_idx, body_p)) = body else {
        return apply_update_standalone_drop_cap(ctx, frame, spec);
    };
    let builder = WmlBuilder::for_part(ctx.part);
    let (frame_idx, frame_p) = frame;
    let text_f = project_final_paragraph_text(frame_p);
    let text_b = project_final_paragraph_text(body_p);
    let combined = format!("{text_f}{text_b}");
    if count_graphemes(&combined) == 0 {
        return Err(StoreRejection::InvalidOperation(
            "cannot apply drop cap to an empty paragraph".to_owned(),
        ));
    }
    let u16_f = text_f.encode_utf16().count();
    let u16_b = text_b.encode_utf16().count();
    let split_u16 = nth_grapheme_utf16_offset(&combined, usize::from(spec.char_count));
    if split_u16 == 0 || split_u16 >= u16_f + u16_b {
        return Err(StoreRejection::InvalidOperation(
            "drop cap char_count leaves no remaining body text".to_owned(),
        ));
    }
    let (new_frame_runs, new_body_runs) =
        resplit_paired_drop_cap_runs(frame_p, body_p, split_u16, u16_f, &builder, ctx.alloc)?;
    let styled_frame_runs = apply_font_family_to_nodes(
        new_frame_runs,
        spec.font_family.as_deref(),
        true,
        &builder,
        ctx.alloc,
    );
    let (frame_ppr, _, _) = partition_inline_children_at(&frame_p.children, 0);
    let (body_ppr, _, _) = partition_inline_children_at(&body_p.children, 0);
    let rebuilt_frame = set_paragraph_frame_pr(
        &frame_p.with_children(rebuild_paragraph_children(frame_ppr, styled_frame_runs)),
        Some(spec),
        &builder,
        ctx.alloc,
    );
    let rebuilt_body = body_p.with_children(rebuild_paragraph_children(body_ppr, new_body_runs));
    let mut parent_children = ctx.parent.children.to_vec();
    parent_children[frame_idx] = OoxmlNode::Element(rebuilt_frame);
    parent_children[body_idx] = OoxmlNode::Element(rebuilt_body);
    let updated_parent = ctx.parent.with_children(parent_children);
    let updated_part = replace_element_in_part(ctx.part, ctx.index, ctx.parent.id, updated_parent)?;
    commit_part_to_package(ctx.pkg, ctx.index, updated_part);
    Ok(AppliedOpSummary {
        impact: ImpactClass::FlowStructural,
        dirty_nodes: vec![ctx.parent.id],
        created_nodes: Vec::new(),
        deleted_nodes: Vec::new(),
        touched_parts: vec![ctx.target_part.clone()],
    })
}

pub(super) fn apply_create_drop_cap(
    ctx: DropCapTxCtx<'_>,
    body: (usize, &Arc<OoxmlElement>),
    spec: &DropCapSpec,
) -> Result<AppliedOpSummary, StoreRejection> {
    let (body_idx, body_p) = body;
    let text = project_final_paragraph_text(body_p);
    if count_graphemes(&text) == 0 {
        return Err(StoreRejection::InvalidOperation(
            "cannot apply drop cap to an empty paragraph".to_owned(),
        ));
    }
    let builder = WmlBuilder::for_part(ctx.part);
    let total_u16 = text.encode_utf16().count();
    let split_u16 = nth_grapheme_utf16_offset(&text, usize::from(spec.char_count));
    if split_u16 >= total_u16 {
        let (ppr, runs, _) = partition_inline_children_at(&body_p.children, usize::MAX);
        let styled_runs = apply_font_family_to_nodes(
            runs,
            spec.font_family.as_deref(),
            false,
            &builder,
            ctx.alloc,
        );
        let rebuilt = body_p.with_children(rebuild_paragraph_children(ppr, styled_runs));
        let updated = set_paragraph_frame_pr(&rebuilt, Some(spec), &builder, ctx.alloc);
        let updated_part = replace_element_in_part(ctx.part, ctx.index, body_p.id, updated)?;
        commit_part_to_package(ctx.pkg, ctx.index, updated_part);
        return Ok(AppliedOpSummary {
            impact: ImpactClass::FlowStructural,
            dirty_nodes: vec![body_p.id],
            created_nodes: Vec::new(),
            deleted_nodes: Vec::new(),
            touched_parts: vec![ctx.target_part.clone()],
        });
    }

    let split_p = split_paragraph_runs_at(body_p, split_u16, &builder, ctx.alloc)?;
    let (body_ppr, frame_runs, body_runs) =
        partition_inline_children_at(&split_p.children, split_u16);
    if frame_runs.is_empty() || body_runs.is_empty() {
        return Err(StoreRejection::InvalidOperation(
            "cannot split drop cap text across complex inline boundary".to_owned(),
        ));
    }
    let frame_ppr = build_frame_ppr_from_body(body_ppr.as_ref(), spec, &builder, ctx.alloc);
    let styled_frame_runs = apply_font_family_to_nodes(
        frame_runs,
        spec.font_family.as_deref(),
        false,
        &builder,
        ctx.alloc,
    );
    let frame_id = ctx.alloc.alloc();
    let frame_para = builder.elem(
        frame_id,
        NodeKind::Paragraph,
        "p",
        Vec::new(),
        rebuild_paragraph_children(Some(frame_ppr), styled_frame_runs),
    );
    let updated_body = body_p.with_children(rebuild_paragraph_children(body_ppr, body_runs));

    let mut parent_children = ctx.parent.children.to_vec();
    parent_children[body_idx] = OoxmlNode::Element(updated_body);
    parent_children.insert(body_idx, OoxmlNode::Element(frame_para));
    let updated_parent = ctx.parent.with_children(parent_children);
    let updated_part = replace_element_in_part(ctx.part, ctx.index, ctx.parent.id, updated_parent)?;
    commit_part_to_package(ctx.pkg, ctx.index, updated_part);
    Ok(AppliedOpSummary {
        impact: ImpactClass::FlowStructural,
        dirty_nodes: vec![ctx.parent.id],
        created_nodes: vec![frame_id],
        deleted_nodes: Vec::new(),
        touched_parts: vec![ctx.target_part.clone()],
    })
}

pub(super) fn apply_set_drop_cap(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target_part: &PartId,
    paragraph_id: NodeId,
    spec: &DropCapSpec,
    alloc: &mut NodeIdAllocator,
) -> Result<AppliedOpSummary, StoreRejection> {
    spec.validate()
        .map_err(|e| StoreRejection::InvalidArgs(e.to_string()))?;
    if let Some(ref fam) = spec.font_family {
        validate_non_empty_xml("font_family", fam)?;
    }
    let part = pkg
        .part(target_part)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    let loc = index
        .location(paragraph_id)
        .ok_or(StoreRejection::NodeNotFound)?;
    let target =
        find_element_indexed(&part, index, paragraph_id).ok_or(StoreRejection::NodeNotFound)?;
    if target.kind != NodeKind::Paragraph && !target.is_wml("p") {
        return Err(StoreRejection::InvalidOperation(
            "SetDropCap target must be a paragraph".to_owned(),
        ));
    }
    let parent_id = loc.parent.ok_or(StoreRejection::InvalidOperation(
        "cannot apply drop cap on part root".to_owned(),
    ))?;
    let parent =
        find_element_indexed(&part, index, parent_id).ok_or(StoreRejection::NodeNotFound)?;
    let (frame_pair, body_pair) = resolve_drop_cap_pair(&parent.children, loc.child_index, target);
    if let Some((_, fp)) = frame_pair {
        check_drop_cap_para_editable(&part, index, fp.id, fp)?;
    }
    if let Some((_, bp)) = body_pair {
        check_drop_cap_para_editable(&part, index, bp.id, bp)?;
    }
    let ctx = DropCapTxCtx {
        pkg,
        index,
        target_part,
        part: &part,
        parent,
        alloc,
    };

    match (spec.mode, frame_pair, body_pair) {
        (DropCapMode::None, None, _) => Ok(AppliedOpSummary {
            impact: ImpactClass::ParagraphLocal,
            dirty_nodes: vec![paragraph_id],
            created_nodes: Vec::new(),
            deleted_nodes: Vec::new(),
            touched_parts: vec![target_part.clone()],
        }),
        (DropCapMode::None, Some(frame), body) => apply_remove_drop_cap(ctx, frame, body),
        (_, Some(frame), body) => apply_update_existing_drop_cap(ctx, frame, body, spec),
        (_, None, Some(body)) => apply_create_drop_cap(ctx, body, spec),
        (_, None, None) => Err(StoreRejection::NodeNotFound),
    }
}
