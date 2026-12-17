use super::{
    AppliedOpSummary, Arc, CommentAnchorRange, CommentListKind, CommentListMarker, CommentMention,
    CommentReaction, CommentRichParagraph, CommentRichSpan, CommentTaskState, ElementMeta,
    ImpactClass, ListKind, NodeId, NodeIdAllocator, NodeKind, OoxmlAttribute, OoxmlElement,
    OoxmlNode, OoxmlPackage, OoxmlPart, PartId, PartIndex, PrefixTag, REL_TYPE_COMMENTS,
    REL_TYPE_HYPERLINK, RichCommentBuildCtx, RichCreateInput, RichParaIdAllocator, RichReplyInput,
    StoreRejection, TargetMode, WmlBuilder, XmlNamespace, add_relationship,
    anchor_comment_markers_in_story, apply_extensible_mentions_and_task,
    apply_extensible_mentions_only, build_num_pr, collect_active_package_authors,
    collect_existing_comment_ids, collect_existing_para_ids_upper, ensure_comment_list_num_id,
    ensure_comments_extended_part, ensure_comments_part, ensure_ns_bindings_if_absent,
    extract_comment_para_id, find_related_part_id, normalize_para_id, push_unique_part,
    rels_part_for, remove_empty_rels_part, remove_reaction_from_extensible, remove_relationship,
    replace_task_on_extensible, resolve_ns_prefix, sanitize_hyperlink_url,
    sync_comments_metadata_parts, sync_people_part, update_extensible_entry_for_para,
    upsert_comment_ex_entry, upsert_reaction_on_extensible, validate_comment_id,
    validate_comment_meta_fields, validate_non_empty_xml, validate_rich_comment_paragraphs,
    validate_single_line_xml, validate_task_state,
};

pub(super) fn build_rich_run_props(
    span: &CommentRichSpan,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Option<Arc<OoxmlElement>> {
    let mut children = Vec::new();
    let is_link = span.hyperlink_url.is_some() || span.hyperlink_anchor.is_some();
    if let Some(ref font) = span.style.font_family {
        children.push(OoxmlNode::Element(builder.generic_wml(
            alloc.alloc(),
            "rFonts",
            vec![
                builder.attr("ascii", font.as_str()),
                builder.attr("hAnsi", font.as_str()),
            ],
            Vec::new(),
        )));
    }
    if span.style.bold {
        children.push(OoxmlNode::Element(builder.generic_wml(
            alloc.alloc(),
            "b",
            Vec::new(),
            Vec::new(),
        )));
    }
    if span.style.italic {
        children.push(OoxmlNode::Element(builder.generic_wml(
            alloc.alloc(),
            "i",
            Vec::new(),
            Vec::new(),
        )));
    }
    if let Some(ref raw_color) = span.style.color {
        let trimmed = raw_color
            .trim()
            .strip_prefix('#')
            .unwrap_or(raw_color.trim());
        let val = if trimmed.eq_ignore_ascii_case("auto") {
            "auto".to_owned()
        } else {
            trimmed.to_ascii_uppercase()
        };
        children.push(OoxmlNode::Element(builder.generic_wml(
            alloc.alloc(),
            "color",
            vec![builder.attr("val", val)],
            Vec::new(),
        )));
    } else if is_link {
        children.push(OoxmlNode::Element(builder.generic_wml(
            alloc.alloc(),
            "color",
            vec![builder.attr("val", "0563C1")],
            Vec::new(),
        )));
    }
    if span.style.underline || is_link {
        children.push(OoxmlNode::Element(builder.generic_wml(
            alloc.alloc(),
            "u",
            vec![builder.attr("val", "single")],
            Vec::new(),
        )));
    }
    if children.is_empty() {
        return None;
    }
    Some(builder.elem(
        alloc.alloc(),
        NodeKind::RunProperties,
        "rPr",
        Vec::new(),
        children,
    ))
}

pub(super) fn build_rich_span_run(
    span: &CommentRichSpan,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Arc<OoxmlElement> {
    let mut children = Vec::new();
    if let Some(rpr) = build_rich_run_props(span, builder, alloc) {
        children.push(OoxmlNode::Element(rpr));
    }
    let parts: Vec<&str> = span.text.split('\n').collect();
    for (idx, part_text) in parts.iter().enumerate() {
        if idx > 0 {
            children.push(OoxmlNode::Element(builder.elem(
                alloc.alloc(),
                NodeKind::HardBreak,
                "br",
                Vec::new(),
                Vec::new(),
            )));
        }
        if !part_text.is_empty() || parts.len() == 1 {
            children.push(OoxmlNode::Element(builder.text_elem(alloc, part_text)));
        }
    }
    builder.elem(alloc.alloc(), NodeKind::Run, "r", Vec::new(), children)
}

pub(super) fn build_rich_para_list_ppr(
    pkg: &mut OoxmlPackage,
    marker: &CommentListMarker,
    ctx: &mut RichCommentBuildCtx<'_>,
    touched: &mut Vec<PartId>,
) -> Result<OoxmlNode, StoreRejection> {
    let list_kind = match marker.kind {
        CommentListKind::Bullet => ListKind::Bullet,
        CommentListKind::Ordered => ListKind::Ordered,
    };
    let num_id = ensure_comment_list_num_id(pkg, list_kind, marker.num_id.as_deref(), touched)?;
    let num_pr = build_num_pr(marker.ilvl, &num_id, ctx.builder, ctx.alloc);
    Ok(OoxmlNode::Element(ctx.builder.elem(
        ctx.alloc.alloc(),
        NodeKind::ParagraphProperties,
        "pPr",
        Vec::new(),
        vec![OoxmlNode::Element(num_pr)],
    )))
}

pub(super) fn build_rich_span_inline_node(
    pkg: &mut OoxmlPackage,
    span: &CommentRichSpan,
    ctx: &mut RichCommentBuildCtx<'_>,
    touched: &mut Vec<PartId>,
) -> Result<(OoxmlNode, bool), StoreRejection> {
    let run = build_rich_span_run(span, ctx.builder, ctx.alloc);
    if span.hyperlink_url.is_none() && span.hyperlink_anchor.is_none() {
        return Ok((OoxmlNode::Element(run), false));
    }
    let mut h_attrs = Vec::new();
    let mut used_rels = false;
    if let Some(ref raw_url) = span.hyperlink_url {
        let clean_url = sanitize_hyperlink_url(raw_url).ok_or_else(|| {
            StoreRejection::InvalidArgs(format!(
                "disallowed or invalid comment hyperlink URL `{raw_url}`"
            ))
        })?;
        let rid = add_relationship(
            pkg,
            Some(ctx.comments_id),
            REL_TYPE_HYPERLINK,
            &clean_url,
            TargetMode::External,
        )
        .map_err(|e| StoreRejection::InvalidOperation(e.to_string()))?;
        h_attrs.push(OoxmlAttribute::new(
            XmlNamespace::Rels,
            "id",
            Some(Arc::from("r")),
            rid,
        ));
        used_rels = true;
        if let Ok(rels_id) = rels_part_for(Some(ctx.comments_id)) {
            push_unique_part(touched, rels_id);
        }
    }
    if let Some(ref anchor) = span.hyperlink_anchor {
        h_attrs.push(ctx.builder.attr("anchor", anchor.as_str()));
    }
    let hyperlink = ctx.builder.elem(
        ctx.alloc.alloc(),
        NodeKind::Hyperlink,
        "hyperlink",
        h_attrs,
        vec![OoxmlNode::Element(run)],
    );
    Ok((OoxmlNode::Element(hyperlink), used_rels))
}

pub(super) fn build_rich_comment_paragraphs(
    pkg: &mut OoxmlPackage,
    paragraphs: &[CommentRichParagraph],
    para_id_upper: Option<&str>,
    ctx: &mut RichCommentBuildCtx<'_>,
    touched: &mut Vec<PartId>,
) -> Result<(Vec<OoxmlNode>, bool), StoreRejection> {
    if paragraphs.is_empty() {
        let attrs = para_id_upper
            .map(|pid| {
                vec![OoxmlAttribute::new(
                    XmlNamespace::W14,
                    "paraId",
                    Some(Arc::from(ctx.w14_prefix)),
                    pid,
                )]
            })
            .unwrap_or_default();
        let p = ctx.builder.elem(
            ctx.alloc.alloc(),
            NodeKind::Paragraph,
            "p",
            attrs,
            Vec::new(),
        );
        return Ok((vec![OoxmlNode::Element(p)], false));
    }

    let total = paragraphs.len();
    let mut para_id_alloc = RichParaIdAllocator::new(pkg, para_id_upper, ctx.w14_prefix);
    let mut out = Vec::with_capacity(total);
    let mut used_rels = false;

    for (idx, para) in paragraphs.iter().enumerate() {
        let p_attrs = para_id_alloc
            .resolve_attr(idx, total, para, para_id_upper)
            .into_iter()
            .collect();
        let mut p_children = Vec::new();
        if let Some(ref marker) = para.list {
            p_children.push(build_rich_para_list_ppr(pkg, marker, ctx, touched)?);
        }
        for span in &para.spans {
            let (node, span_used_rels) = build_rich_span_inline_node(pkg, span, ctx, touched)?;
            used_rels |= span_used_rels;
            p_children.push(node);
        }
        let p = ctx.builder.elem(
            ctx.alloc.alloc(),
            NodeKind::Paragraph,
            "p",
            p_attrs,
            p_children,
        );
        out.push(OoxmlNode::Element(p));
    }

    Ok((out, used_rels))
}

pub(super) fn gc_orphan_comment_hyperlinks(
    pkg: &mut OoxmlPackage,
    comments_id: &PartId,
    comments_part: &OoxmlPart,
    touched: &mut Vec<PartId>,
) -> Result<(), StoreRejection> {
    let link_rids: Vec<String> = pkg
        .relationships()
        .for_owner(Some(comments_id))
        .iter()
        .filter(|r| r.rel_type == REL_TYPE_HYPERLINK)
        .map(|r| r.id.clone())
        .collect();
    if link_rids.is_empty() {
        return Ok(());
    }
    let mut removed_any = false;
    for rid in link_rids {
        if !crate::ops::links::part_references_rel_id(&comments_part.root, &rid)
            && remove_relationship(pkg, Some(comments_id), &rid)
                .map_err(|e| StoreRejection::InvalidOperation(e.to_string()))?
                .is_some()
        {
            removed_any = true;
        }
    }
    if removed_any && let Ok(rels_id) = rels_part_for(Some(comments_id)) {
        let _ = remove_empty_rels_part(pkg, Some(comments_id))
            .map_err(|e| StoreRejection::InvalidOperation(e.to_string()))?;
        push_unique_part(touched, rels_id);
    }
    Ok(())
}

pub(super) fn append_rich_comment_node(
    pkg: &mut OoxmlPackage,
    comments_part: &OoxmlPart,
    meta: (&str, &str, &str, &str),
    paragraphs: &[CommentRichParagraph],
    para_id_upper: &str,
    touched: &mut Vec<PartId>,
) -> Result<OoxmlPart, StoreRejection> {
    let (comment_id, author, initials, date) = meta;
    let builder = WmlBuilder::for_part(comments_part);
    let mut alloc = NodeIdAllocator::from_part(comments_part);
    let w14_prefix = resolve_ns_prefix(&comments_part.root, &XmlNamespace::W14, "w14");

    let mut attrs = vec![
        builder.attr("id", comment_id),
        builder.attr("author", author),
    ];
    if !date.is_empty() {
        attrs.push(builder.attr("date", date));
    }
    if !initials.is_empty() {
        attrs.push(builder.attr("initials", initials));
    }

    let comments_id_copy = comments_part.part_id.clone();
    let mut build_ctx = RichCommentBuildCtx {
        comments_id: &comments_id_copy,
        w14_prefix: &w14_prefix,
        builder: &builder,
        alloc: &mut alloc,
    };
    let (p_nodes, used_rels) = build_rich_comment_paragraphs(
        pkg,
        paragraphs,
        Some(para_id_upper),
        &mut build_ctx,
        touched,
    )?;
    let comment_elem = builder.elem(alloc.alloc(), NodeKind::Comment, "comment", attrs, p_nodes);
    let mut next_children = comments_part.root.children.to_vec();
    next_children.push(OoxmlNode::Element(comment_elem));
    let next_root = comments_part.root.with_children(next_children);
    let mut extra_ns = vec![(w14_prefix.as_str(), XmlNamespace::W14)];
    if used_rels {
        extra_ns.push(("r", XmlNamespace::Rels));
    }
    let root_with_ns = ensure_ns_bindings_if_absent(comments_part, next_root, &extra_ns);
    Ok(OoxmlPart {
        part_id: comments_part.part_id.clone(),
        content_type: comments_part.content_type.clone(),
        root: root_with_ns,
    })
}

pub(super) fn apply_create_rich_comment(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    anchor: &CommentAnchorRange<'_>,
    input: &RichCreateInput<'_>,
    alloc: &mut NodeIdAllocator,
) -> Result<AppliedOpSummary, StoreRejection> {
    if anchor.start > anchor.end {
        return Err(StoreRejection::InvalidArgs(
            "CreateRichComment requires start <= end".to_owned(),
        ));
    }
    validate_comment_id(input.comment_id)?;
    let para_id_upper = normalize_para_id("para_id", input.para_id)?;
    validate_comment_meta_fields(input.author, input.initials, input.date, "")?;
    validate_rich_comment_paragraphs(input.paragraphs, input.mentions)?;
    if let Some(task) = input.task {
        validate_task_state(task)?;
    }

    let existing_comments_part = find_related_part_id(pkg, REL_TYPE_COMMENTS, "word/comments.xml")
        .and_then(|id| pkg.part(&id));
    if collect_existing_comment_ids(existing_comments_part).contains(input.comment_id) {
        return Err(StoreRejection::InvalidArgs(format!(
            "duplicate comment_id `{}`",
            input.comment_id
        )));
    }
    if collect_existing_para_ids_upper(pkg).contains(&para_id_upper) {
        return Err(StoreRejection::InvalidArgs(format!(
            "duplicate para_id `{para_id_upper}`"
        )));
    }

    let (created_nodes, _) =
        anchor_comment_markers_in_story(pkg, index, anchor, input.comment_id, alloc)?;

    let mut touched_parts = vec![anchor.part_id.clone()];
    let comments_id = ensure_comments_part(pkg, &mut touched_parts)?;
    let comments_part = pkg
        .part(&comments_id)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    let updated_comments = append_rich_comment_node(
        pkg,
        &comments_part,
        (input.comment_id, input.author, input.initials, input.date),
        input.paragraphs,
        &para_id_upper,
        &mut touched_parts,
    )?;
    Arc::make_mut(&mut pkg.parts).insert(comments_id.clone(), updated_comments);
    push_unique_part(&mut touched_parts, comments_id);

    let ext_id = ensure_comments_extended_part(pkg, &mut touched_parts)?;
    let ext_part = pkg
        .part(&ext_id)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    let updated_ext = upsert_comment_ex_entry(&ext_part, &para_id_upper, None, false);
    Arc::make_mut(&mut pkg.parts).insert(ext_id.clone(), updated_ext);
    push_unique_part(&mut touched_parts, ext_id);

    sync_comments_metadata_parts(pkg, &mut touched_parts)?;
    apply_extensible_mentions_and_task(
        pkg,
        &para_id_upper,
        input.mentions,
        input.task,
        &mut touched_parts,
    )?;

    Ok(AppliedOpSummary {
        impact: ImpactClass::Global,
        dirty_nodes: vec![anchor.paragraph_id],
        created_nodes,
        deleted_nodes: Vec::new(),
        touched_parts,
    })
}

pub(super) fn apply_reply_to_rich_comment(
    pkg: &mut OoxmlPackage,
    input: &RichReplyInput<'_>,
) -> Result<AppliedOpSummary, StoreRejection> {
    validate_comment_id(input.comment_id)?;
    let para_id_upper = normalize_para_id("para_id", input.para_id)?;
    let parent_upper = normalize_para_id("parent_para_id", input.parent_para_id)?;
    validate_comment_meta_fields(input.author, input.initials, input.date, "")?;
    validate_rich_comment_paragraphs(input.paragraphs, input.mentions)?;
    if let Some(task) = input.task {
        validate_task_state(task)?;
    }
    if para_id_upper == parent_upper {
        return Err(StoreRejection::InvalidArgs(
            "reply para_id cannot equal parent_para_id".to_owned(),
        ));
    }

    let comments_id = find_related_part_id(pkg, REL_TYPE_COMMENTS, "word/comments.xml")
        .ok_or(StoreRejection::NodeNotFound)?;
    let comments_part = pkg
        .part(&comments_id)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    if collect_existing_comment_ids(Some(&comments_part)).contains(input.comment_id) {
        return Err(StoreRejection::InvalidArgs(format!(
            "duplicate comment_id `{}`",
            input.comment_id
        )));
    }
    let existing_para_ids = collect_existing_para_ids_upper(pkg);
    if !existing_para_ids.contains(&parent_upper) {
        return Err(StoreRejection::NodeNotFound);
    }
    if existing_para_ids.contains(&para_id_upper) {
        return Err(StoreRejection::InvalidArgs(format!(
            "duplicate para_id `{para_id_upper}`"
        )));
    }

    let mut touched_parts = vec![comments_id.clone()];
    let updated_comments = append_rich_comment_node(
        pkg,
        &comments_part,
        (input.comment_id, input.author, input.initials, input.date),
        input.paragraphs,
        &para_id_upper,
        &mut touched_parts,
    )?;
    Arc::make_mut(&mut pkg.parts).insert(comments_id, updated_comments);

    let ext_id = ensure_comments_extended_part(pkg, &mut touched_parts)?;
    let ext_part = pkg
        .part(&ext_id)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    let updated_ext =
        upsert_comment_ex_entry(&ext_part, &para_id_upper, Some(&parent_upper), false);
    Arc::make_mut(&mut pkg.parts).insert(ext_id.clone(), updated_ext);
    push_unique_part(&mut touched_parts, ext_id);

    sync_comments_metadata_parts(pkg, &mut touched_parts)?;
    apply_extensible_mentions_and_task(
        pkg,
        &para_id_upper,
        input.mentions,
        input.task,
        &mut touched_parts,
    )?;

    Ok(AppliedOpSummary {
        impact: ImpactClass::Global,
        dirty_nodes: Vec::new(),
        created_nodes: Vec::new(),
        deleted_nodes: Vec::new(),
        touched_parts,
    })
}

pub(super) fn apply_edit_rich_comment(
    pkg: &mut OoxmlPackage,
    comment_id: &str,
    paragraphs: &[CommentRichParagraph],
    mentions: &[CommentMention],
) -> Result<AppliedOpSummary, StoreRejection> {
    validate_comment_id(comment_id)?;
    validate_rich_comment_paragraphs(paragraphs, mentions)?;

    let comments_id = find_related_part_id(pkg, REL_TYPE_COMMENTS, "word/comments.xml")
        .ok_or(StoreRejection::NodeNotFound)?;
    let comments_part = pkg
        .part(&comments_id)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();

    let builder = WmlBuilder::for_part(&comments_part);
    let mut alloc = NodeIdAllocator::from_part(&comments_part);
    let w14_prefix = resolve_ns_prefix(&comments_part.root, &XmlNamespace::W14, "w14");
    let mut found_para_id: Option<String> = None;
    let mut used_rels = false;
    let mut touched_parts = vec![comments_id.clone()];
    let mut next_children = Vec::with_capacity(comments_part.root.children.len());

    for child in &comments_part.root.children {
        let Some(ce) = child.as_element() else {
            next_children.push(child.clone());
            continue;
        };
        if ce.kind == NodeKind::Comment && ce.wml_attr("id") == Some(comment_id) {
            let preserved_para_id = extract_comment_para_id(ce).map(|p| p.to_ascii_uppercase());
            found_para_id = Some(preserved_para_id.clone().unwrap_or_default());
            let mut comment_children: Vec<OoxmlNode> = ce
                .children
                .iter()
                .filter(|n| n.as_element().is_none_or(|e| e.kind != NodeKind::Paragraph))
                .cloned()
                .collect();
            let mut build_ctx = RichCommentBuildCtx {
                comments_id: &comments_id,
                w14_prefix: &w14_prefix,
                builder: &builder,
                alloc: &mut alloc,
            };
            let (p_nodes, link_used) = build_rich_comment_paragraphs(
                pkg,
                paragraphs,
                preserved_para_id.as_deref(),
                &mut build_ctx,
                &mut touched_parts,
            )?;
            used_rels |= link_used;
            comment_children.extend(p_nodes);
            next_children.push(OoxmlNode::Element(ce.with_children(comment_children)));
        } else {
            next_children.push(child.clone());
        }
    }
    let Some(para_id_upper) = found_para_id else {
        return Err(StoreRejection::NodeNotFound);
    };

    let next_root = comments_part.root.with_children(next_children);
    let mut extra_ns = vec![(w14_prefix.as_str(), XmlNamespace::W14)];
    if used_rels {
        extra_ns.push(("r", XmlNamespace::Rels));
    }
    let root_with_ns = ensure_ns_bindings_if_absent(&comments_part, next_root, &extra_ns);
    let updated_part = OoxmlPart {
        part_id: comments_part.part_id,
        content_type: comments_part.content_type,
        root: root_with_ns,
    };
    Arc::make_mut(&mut pkg.parts).insert(comments_id.clone(), updated_part.clone());
    gc_orphan_comment_hyperlinks(pkg, &comments_id, &updated_part, &mut touched_parts)?;
    sync_comments_metadata_parts(pkg, &mut touched_parts)?;

    if !para_id_upper.is_empty() {
        apply_extensible_mentions_only(pkg, &para_id_upper, mentions, &mut touched_parts)?;
    }

    Ok(AppliedOpSummary {
        impact: ImpactClass::Global,
        dirty_nodes: Vec::new(),
        created_nodes: Vec::new(),
        deleted_nodes: Vec::new(),
        touched_parts,
    })
}

pub(super) fn apply_set_comment_task(
    pkg: &mut OoxmlPackage,
    para_id: &str,
    task: Option<&CommentTaskState>,
) -> Result<AppliedOpSummary, StoreRejection> {
    let para_id_upper = normalize_para_id("para_id", para_id)?;
    if let Some(t) = task {
        validate_task_state(t)?;
    }
    if !comment_para_id_exists(pkg, &para_id_upper) {
        return Err(StoreRejection::NodeNotFound);
    }

    let mut touched_parts = Vec::new();
    sync_comments_metadata_parts(pkg, &mut touched_parts)?;
    update_extensible_entry_for_para(pkg, &para_id_upper, &mut touched_parts, |elem, alloc| {
        replace_task_on_extensible(elem, task, alloc)
    })?;
    let active_authors = collect_active_package_authors(pkg);
    sync_people_part(pkg, &active_authors, true, &mut touched_parts)?;

    Ok(AppliedOpSummary {
        impact: ImpactClass::Global,
        dirty_nodes: Vec::new(),
        created_nodes: Vec::new(),
        deleted_nodes: Vec::new(),
        touched_parts,
    })
}

pub(super) fn apply_add_comment_reaction(
    pkg: &mut OoxmlPackage,
    para_id: &str,
    reaction: &CommentReaction,
) -> Result<AppliedOpSummary, StoreRejection> {
    let para_id_upper = normalize_para_id("para_id", para_id)?;
    validate_non_empty_xml("reaction_type", &reaction.reaction_type)?;
    validate_single_line_xml("reaction_type", &reaction.reaction_type)?;
    validate_non_empty_xml("reaction.author", &reaction.author)?;
    validate_single_line_xml("reaction.author", &reaction.author)?;
    if let Some(ref uid) = reaction.user_id {
        validate_non_empty_xml("reaction.user_id", uid)?;
        validate_single_line_xml("reaction.user_id", uid)?;
    }
    if let Some(ref pid) = reaction.provider_id {
        validate_non_empty_xml("reaction.provider_id", pid)?;
        validate_single_line_xml("reaction.provider_id", pid)?;
    }
    if let Some(ref dt) = reaction.date_utc {
        validate_single_line_xml("reaction.date_utc", dt)?;
    }
    if !comment_para_id_exists(pkg, &para_id_upper) {
        return Err(StoreRejection::NodeNotFound);
    }

    let mut touched_parts = Vec::new();
    sync_comments_metadata_parts(pkg, &mut touched_parts)?;
    update_extensible_entry_for_para(pkg, &para_id_upper, &mut touched_parts, |elem, alloc| {
        upsert_reaction_on_extensible(elem, reaction, alloc)
    })?;
    let active_authors = collect_active_package_authors(pkg);
    sync_people_part(pkg, &active_authors, false, &mut touched_parts)?;

    Ok(AppliedOpSummary {
        impact: ImpactClass::Global,
        dirty_nodes: Vec::new(),
        created_nodes: Vec::new(),
        deleted_nodes: Vec::new(),
        touched_parts,
    })
}

pub(super) fn apply_remove_comment_reaction(
    pkg: &mut OoxmlPackage,
    para_id: &str,
    reaction_type: &str,
    author: &str,
) -> Result<AppliedOpSummary, StoreRejection> {
    let para_id_upper = normalize_para_id("para_id", para_id)?;
    validate_non_empty_xml("reaction_type", reaction_type)?;
    validate_non_empty_xml("author", author)?;
    if !comment_para_id_exists(pkg, &para_id_upper) {
        return Err(StoreRejection::NodeNotFound);
    }

    let mut touched_parts = Vec::new();
    update_extensible_entry_for_para(pkg, &para_id_upper, &mut touched_parts, |elem, _| {
        remove_reaction_from_extensible(elem, reaction_type, author)
    })?;
    sync_comments_metadata_parts(pkg, &mut touched_parts)?;

    Ok(AppliedOpSummary {
        impact: ImpactClass::Global,
        dirty_nodes: Vec::new(),
        created_nodes: Vec::new(),
        deleted_nodes: Vec::new(),
        touched_parts,
    })
}

pub(super) fn comment_para_id_exists(pkg: &OoxmlPackage, para_id_upper: &str) -> bool {
    let Some(comments_id) = find_related_part_id(pkg, REL_TYPE_COMMENTS, "word/comments.xml")
    else {
        return false;
    };
    let Some(part) = pkg.part(&comments_id) else {
        return false;
    };
    part.root.children.iter().any(|c| {
        c.as_element().is_some_and(|ce| {
            ce.kind == NodeKind::Comment
                && extract_comment_para_id(ce)
                    .is_some_and(|p| p.eq_ignore_ascii_case(para_id_upper))
        })
    })
}

pub(super) fn make_custom_elem(
    id: NodeId,
    ns: XmlNamespace,
    prefix: &str,
    local: &str,
    attrs: Vec<OoxmlAttribute>,
    children: Vec<OoxmlNode>,
) -> Arc<OoxmlElement> {
    let (prefix_tag, custom_prefix) =
        PrefixTag::from_prefix((!prefix.is_empty()).then_some(prefix));
    Arc::new(OoxmlElement {
        id,
        kind: NodeKind::Generic,
        prefix_tag,
        namespace: ns,
        local_name: Arc::from(local),
        meta: ElementMeta::from_parts(custom_prefix, Arc::from([])),
        attributes: attrs.into_boxed_slice(),
        children: children.into_boxed_slice(),
    })
}

pub(super) fn custom_attr(
    ns: XmlNamespace,
    prefix: &str,
    local: &str,
    val: impl Into<Box<str>>,
) -> OoxmlAttribute {
    OoxmlAttribute::new(
        ns,
        local,
        (!prefix.is_empty()).then(|| Arc::from(prefix)),
        val,
    )
}

pub(super) fn attr_by_local<'a>(elem: &'a OoxmlElement, local: &str) -> Option<&'a str> {
    elem.attributes
        .iter()
        .find(|a| a.local_name.as_ref() == local)
        .map(|a| a.value.as_ref())
}
