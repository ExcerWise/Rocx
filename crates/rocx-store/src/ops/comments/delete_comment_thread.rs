use super::{
    AppliedOpSummary, Arc, BTreeSet, CommentAnchorRange, CommentCreateInput, CommentListMarker,
    CommentMention, CommentReplyInput, CommentRichParagraph, CommentRichSpan, CommentTaskState,
    ImpactClass, MAX_RICH_COMMENT_PARAGRAPHS, MAX_RICH_COMMENT_SPANS, NodeIdAllocator, NodeKind,
    OoxmlElement, OoxmlNode, OoxmlPackage, OoxmlPart, PartId, PartIndex, REL_TYPE_COMMENTS,
    REL_TYPE_COMMENTS_EXTENDED, StoreRejection, WmlBuilder, XmlNamespace,
    anchor_comment_markers_in_story, append_comment_node, build_comment_paragraphs,
    collect_existing_comment_ids, collect_existing_para_ids_upper, commit_part_to_package,
    ensure_comments_extended_part, ensure_comments_part, ensure_ns_bindings_if_absent,
    find_related_part_id, gc_orphan_comment_hyperlinks, is_rpr, is_run_like, is_valid_xml_text,
    normalize_para_id, push_unique_part, remove_part, resolve_ns_prefix, sanitize_hyperlink_url,
    sync_comments_metadata_parts, upsert_comment_ex_entry, validate_comment_id,
    validate_comment_meta_fields, validate_non_empty_xml,
};

pub(super) fn apply_create_comment(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    anchor: &CommentAnchorRange<'_>,
    input: &CommentCreateInput<'_>,
    alloc: &mut NodeIdAllocator,
) -> Result<AppliedOpSummary, StoreRejection> {
    if anchor.start > anchor.end {
        return Err(StoreRejection::InvalidArgs(
            "CreateComment requires start <= end".to_owned(),
        ));
    }
    validate_comment_id(input.comment_id)?;
    let para_id_upper = normalize_para_id("para_id", input.para_id)?;
    validate_comment_meta_fields(input.author, input.initials, input.date, input.text)?;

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
    let updated_comments = append_comment_node(&comments_part, input, &para_id_upper);
    Arc::make_mut(&mut pkg.parts).insert(comments_id.clone(), updated_comments);
    if !touched_parts.contains(&comments_id) {
        touched_parts.push(comments_id);
    }

    let ext_id = ensure_comments_extended_part(pkg, &mut touched_parts)?;
    let ext_part = pkg
        .part(&ext_id)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    let updated_ext = upsert_comment_ex_entry(&ext_part, &para_id_upper, None, false);
    Arc::make_mut(&mut pkg.parts).insert(ext_id.clone(), updated_ext);
    if !touched_parts.contains(&ext_id) {
        touched_parts.push(ext_id);
    }
    sync_comments_metadata_parts(pkg, &mut touched_parts)?;

    Ok(AppliedOpSummary {
        impact: ImpactClass::Global,
        dirty_nodes: vec![anchor.paragraph_id],
        created_nodes,
        deleted_nodes: Vec::new(),
        touched_parts,
    })
}

pub(super) fn apply_reply_to_comment(
    pkg: &mut OoxmlPackage,
    input: &CommentReplyInput<'_>,
) -> Result<AppliedOpSummary, StoreRejection> {
    validate_comment_id(input.comment_id)?;
    let para_id_upper = normalize_para_id("para_id", input.para_id)?;
    let parent_upper = normalize_para_id("parent_para_id", input.parent_para_id)?;
    validate_comment_meta_fields(input.author, input.initials, input.date, input.text)?;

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

    let create_like = CommentCreateInput {
        comment_id: input.comment_id,
        para_id: input.para_id,
        author: input.author,
        initials: input.initials,
        date: input.date,
        text: input.text,
    };
    let updated_comments = append_comment_node(&comments_part, &create_like, &para_id_upper);
    Arc::make_mut(&mut pkg.parts).insert(comments_id.clone(), updated_comments);

    let mut touched_parts = vec![comments_id];
    let ext_id = ensure_comments_extended_part(pkg, &mut touched_parts)?;
    let ext_part = pkg
        .part(&ext_id)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    let updated_ext =
        upsert_comment_ex_entry(&ext_part, &para_id_upper, Some(&parent_upper), false);
    Arc::make_mut(&mut pkg.parts).insert(ext_id.clone(), updated_ext);
    if !touched_parts.contains(&ext_id) {
        touched_parts.push(ext_id);
    }
    sync_comments_metadata_parts(pkg, &mut touched_parts)?;

    Ok(AppliedOpSummary {
        impact: ImpactClass::Global,
        dirty_nodes: Vec::new(),
        created_nodes: Vec::new(),
        deleted_nodes: Vec::new(),
        touched_parts,
    })
}

pub(super) fn extract_comment_para_id(comment_elem: &OoxmlElement) -> Option<String> {
    let mut found = None;
    for inner in &comment_elem.children {
        if let Some(p) = inner.as_element()
            && p.kind == NodeKind::Paragraph
            && let Some(pid) = p.attr(&XmlNamespace::W14, "paraId")
        {
            found = Some(pid.to_owned());
        }
    }
    found
}

pub(super) fn apply_edit_comment_text(
    pkg: &mut OoxmlPackage,
    comment_id: &str,
    text: &str,
) -> Result<AppliedOpSummary, StoreRejection> {
    validate_comment_id(comment_id)?;
    if !is_valid_xml_text(text) || text.contains('\r') {
        return Err(StoreRejection::InvalidArgs(
            "comment text must be valid XML 1.0 text without CR".to_owned(),
        ));
    }
    let comments_id = find_related_part_id(pkg, REL_TYPE_COMMENTS, "word/comments.xml")
        .ok_or(StoreRejection::NodeNotFound)?;
    let comments_part = pkg
        .part(&comments_id)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();

    let builder = WmlBuilder::for_part(&comments_part);
    let mut alloc = NodeIdAllocator::from_part(&comments_part);
    let w14_prefix = resolve_ns_prefix(&comments_part.root, &XmlNamespace::W14, "w14");
    let mut found = false;
    let mut next_children = Vec::with_capacity(comments_part.root.children.len());

    for child in &comments_part.root.children {
        let Some(ce) = child.as_element() else {
            next_children.push(child.clone());
            continue;
        };
        if ce.kind == NodeKind::Comment && ce.wml_attr("id") == Some(comment_id) {
            found = true;
            let preserved_para_id = extract_comment_para_id(ce);
            let mut comment_children: Vec<OoxmlNode> = ce
                .children
                .iter()
                .filter(|n| n.as_element().is_none_or(|e| e.kind != NodeKind::Paragraph))
                .cloned()
                .collect();
            comment_children.extend(build_comment_paragraphs(
                text,
                preserved_para_id.as_deref(),
                &w14_prefix,
                &builder,
                &mut alloc,
            ));
            next_children.push(OoxmlNode::Element(ce.with_children(comment_children)));
        } else {
            next_children.push(child.clone());
        }
    }
    if !found {
        return Err(StoreRejection::NodeNotFound);
    }

    let next_root = comments_part.root.with_children(next_children);
    let root_with_ns = ensure_ns_bindings_if_absent(
        &comments_part,
        next_root,
        &[(w14_prefix.as_str(), XmlNamespace::W14)],
    );
    let updated_part = OoxmlPart {
        part_id: comments_part.part_id,
        content_type: comments_part.content_type,
        root: root_with_ns,
    };
    Arc::make_mut(&mut pkg.parts).insert(comments_id.clone(), updated_part.clone());
    let mut touched_parts = vec![comments_id.clone()];
    gc_orphan_comment_hyperlinks(pkg, &comments_id, &updated_part, &mut touched_parts)?;
    sync_comments_metadata_parts(pkg, &mut touched_parts)?;

    Ok(AppliedOpSummary {
        impact: ImpactClass::Global,
        dirty_nodes: Vec::new(),
        created_nodes: Vec::new(),
        deleted_nodes: Vec::new(),
        touched_parts,
    })
}

pub(super) fn apply_set_comment_done(
    pkg: &mut OoxmlPackage,
    para_id: &str,
    done: bool,
) -> Result<AppliedOpSummary, StoreRejection> {
    let para_id_upper = normalize_para_id("para_id", para_id)?;
    let exists = collect_existing_para_ids_upper(pkg).contains(&para_id_upper);
    if !exists {
        return Err(StoreRejection::NodeNotFound);
    }

    let mut touched_parts = Vec::new();
    let ext_id = ensure_comments_extended_part(pkg, &mut touched_parts)?;
    let ext_part = pkg
        .part(&ext_id)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    let updated_ext = upsert_comment_ex_entry(&ext_part, &para_id_upper, None, done);
    Arc::make_mut(&mut pkg.parts).insert(ext_id.clone(), updated_ext);
    if !touched_parts.contains(&ext_id) {
        touched_parts.push(ext_id);
    }
    sync_comments_metadata_parts(pkg, &mut touched_parts)?;

    Ok(AppliedOpSummary {
        impact: ImpactClass::Global,
        dirty_nodes: Vec::new(),
        created_nodes: Vec::new(),
        deleted_nodes: Vec::new(),
        touched_parts,
    })
}

pub(super) fn strip_comment_markers_from_elem(
    elem: &Arc<OoxmlElement>,
    comment_ids: &BTreeSet<String>,
) -> (Option<Arc<OoxmlElement>>, bool, bool) {
    if matches!(
        elem.kind,
        NodeKind::CommentRangeStart | NodeKind::CommentRangeEnd | NodeKind::CommentReference
    ) && elem
        .wml_attr("id")
        .is_some_and(|id| comment_ids.contains(id))
    {
        return (None, true, elem.kind == NodeKind::CommentReference);
    }

    let mut changed = false;
    let mut lost_comment_ref = false;
    let mut next_children = Vec::with_capacity(elem.children.len());
    for child in &elem.children {
        let Some(ce) = child.as_element() else {
            next_children.push(child.clone());
            continue;
        };
        let (kept, sub_changed, sub_lost_ref) = strip_comment_markers_from_elem(ce, comment_ids);
        if sub_changed {
            changed = true;
        }
        if sub_lost_ref {
            lost_comment_ref = true;
        }
        if let Some(k) = kept {
            next_children.push(OoxmlNode::Element(k));
        }
    }

    if !changed {
        return (Some(Arc::clone(elem)), false, false);
    }
    if lost_comment_ref
        && is_run_like(elem)
        && !next_children
            .iter()
            .any(|c| c.as_element().is_some_and(|e| !is_rpr(e)) || c.is_text())
    {
        return (None, true, false);
    }
    (Some(elem.with_children(next_children)), true, false)
}

pub(super) fn is_story_xml_part(part: &OoxmlPart) -> bool {
    !part.part_id.as_str().ends_with(".rels")
        && part.root.namespace == XmlNamespace::Wml
        && matches!(
            part.root.local_name.as_ref(),
            "document" | "hdr" | "ftr" | "footnotes" | "endnotes"
        )
}

pub(super) fn collect_deleted_comment_para_ids(
    comments_part: &OoxmlPart,
    comment_ids: &BTreeSet<String>,
) -> (BTreeSet<String>, Vec<OoxmlNode>, bool) {
    let mut removed_para_ids = BTreeSet::new();
    let mut remaining = Vec::with_capacity(comments_part.root.children.len());
    let mut changed = false;
    for child in &comments_part.root.children {
        if let Some(ce) = child.as_element()
            && ce.kind == NodeKind::Comment
            && ce.wml_attr("id").is_some_and(|id| comment_ids.contains(id))
        {
            changed = true;
            if let Some(pid) = extract_comment_para_id(ce) {
                removed_para_ids.insert(pid.to_ascii_uppercase());
            }
            continue;
        }
        remaining.push(child.clone());
    }
    (removed_para_ids, remaining, changed)
}

pub(super) fn apply_delete_comment_thread(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target_part: &PartId,
    comment_ids: &BTreeSet<String>,
) -> Result<AppliedOpSummary, StoreRejection> {
    if comment_ids.is_empty() {
        return Ok(AppliedOpSummary {
            impact: ImpactClass::TextLocal,
            dirty_nodes: Vec::new(),
            created_nodes: Vec::new(),
            deleted_nodes: Vec::new(),
            touched_parts: Vec::new(),
        });
    }
    for id in comment_ids {
        validate_comment_id(id)?;
    }

    let mut touched_parts = Vec::new();
    let mut removed_para_ids = BTreeSet::new();

    if let Some(comments_id) = find_related_part_id(pkg, REL_TYPE_COMMENTS, "word/comments.xml")
        && let Some(comments_part) = pkg.part(&comments_id).cloned()
    {
        let (collected_pids, remaining, changed) =
            collect_deleted_comment_para_ids(&comments_part, comment_ids);
        removed_para_ids = collected_pids;
        if changed {
            let has_comments = remaining
                .iter()
                .any(|n| n.as_element().is_some_and(|e| e.kind == NodeKind::Comment));
            if has_comments {
                let updated = OoxmlPart {
                    part_id: comments_part.part_id,
                    content_type: comments_part.content_type,
                    root: comments_part.root.with_children(remaining),
                };
                Arc::make_mut(&mut pkg.parts).insert(comments_id.clone(), updated.clone());
                gc_orphan_comment_hyperlinks(pkg, &comments_id, &updated, &mut touched_parts)?;
            } else {
                remove_part(pkg, &comments_id)
                    .map_err(|e| StoreRejection::InvalidOperation(e.to_string()))?;
            }
            push_unique_part(&mut touched_parts, comments_id);
        }
    }

    if !removed_para_ids.is_empty()
        && let Some(ext_id) =
            find_related_part_id(pkg, REL_TYPE_COMMENTS_EXTENDED, "word/commentsExtended.xml")
        && let Some(ext_part) = pkg.part(&ext_id).cloned()
    {
        let mut ext_changed = false;
        let mut remaining_ext = Vec::with_capacity(ext_part.root.children.len());
        for child in &ext_part.root.children {
            if let Some(ce) = child.as_element()
                && ce.namespace == XmlNamespace::W15
                && ce.local_name.as_ref() == "commentEx"
                && ce
                    .attr(&XmlNamespace::W15, "paraId")
                    .is_some_and(|p| removed_para_ids.contains(&p.to_ascii_uppercase()))
            {
                ext_changed = true;
                continue;
            }
            remaining_ext.push(child.clone());
        }
        if ext_changed {
            let has_entries = remaining_ext.iter().any(|n| {
                n.as_element().is_some_and(|e| {
                    e.namespace == XmlNamespace::W15 && e.local_name.as_ref() == "commentEx"
                })
            });
            if has_entries {
                let updated = OoxmlPart {
                    part_id: ext_part.part_id,
                    content_type: ext_part.content_type,
                    root: ext_part.root.with_children(remaining_ext),
                };
                Arc::make_mut(&mut pkg.parts).insert(ext_id.clone(), updated);
            } else {
                remove_part(pkg, &ext_id)
                    .map_err(|e| StoreRejection::InvalidOperation(e.to_string()))?;
            }
            touched_parts.push(ext_id);
        }
    }

    let story_part_ids: Vec<PartId> = pkg
        .parts()
        .values()
        .filter(|p| is_story_xml_part(p))
        .map(|p| p.part_id.clone())
        .collect();
    for pid in story_part_ids {
        let Some(part) = pkg.part(&pid).cloned() else {
            continue;
        };
        let (next_root, changed, _) = strip_comment_markers_from_elem(&part.root, comment_ids);
        if !changed {
            continue;
        }
        let updated_root = next_root
            .ok_or_else(|| StoreRejection::InvalidOperation("missing story root".to_owned()))?;
        let updated_part = OoxmlPart {
            part_id: part.part_id,
            content_type: part.content_type,
            root: updated_root,
        };
        if &pid == target_part {
            commit_part_to_package(pkg, index, updated_part);
        } else {
            Arc::make_mut(&mut pkg.parts).insert(pid.clone(), updated_part);
        }
        if !touched_parts.contains(&pid) {
            touched_parts.push(pid);
        }
    }

    sync_comments_metadata_parts(pkg, &mut touched_parts)?;

    Ok(AppliedOpSummary {
        impact: ImpactClass::Global,
        dirty_nodes: Vec::new(),
        created_nodes: Vec::new(),
        deleted_nodes: Vec::new(),
        touched_parts,
    })
}

pub(super) fn validate_single_line_xml(label: &str, val: &str) -> Result<(), StoreRejection> {
    if !is_valid_xml_text(val) || val.contains(['\n', '\r', '\t']) {
        return Err(StoreRejection::InvalidArgs(format!(
            "{label} must be valid XML 1.0 text without CR/LF/TAB"
        )));
    }
    Ok(())
}

pub(super) fn validate_rich_list_marker(marker: &CommentListMarker) -> Result<(), StoreRejection> {
    if marker.ilvl > 8 {
        return Err(StoreRejection::InvalidArgs(format!(
            "comment list ilvl {} must be 0..=8",
            marker.ilvl
        )));
    }
    if let Some(ref nid) = marker.num_id {
        validate_non_empty_xml("num_id", nid)?;
    }
    Ok(())
}

pub(super) fn validate_rich_span(
    span: &CommentRichSpan,
    total_spans: &mut usize,
) -> Result<(), StoreRejection> {
    *total_spans += 1;
    if *total_spans > MAX_RICH_COMMENT_SPANS {
        return Err(StoreRejection::InvalidArgs(format!(
            "comment span count exceeds {MAX_RICH_COMMENT_SPANS}"
        )));
    }
    if !is_valid_xml_text(&span.text) || span.text.contains('\r') {
        return Err(StoreRejection::InvalidArgs(
            "comment span text must be valid XML 1.0 text without CR".to_owned(),
        ));
    }
    if let Some(ref color) = span.style.color {
        let trimmed = color.trim().strip_prefix('#').unwrap_or(color.trim());
        let valid = trimmed.eq_ignore_ascii_case("auto")
            || (trimmed.len() == 6 && trimmed.bytes().all(|b| b.is_ascii_hexdigit()));
        if !valid {
            return Err(StoreRejection::InvalidArgs(format!(
                "invalid comment run color `{color}`"
            )));
        }
    }
    if let Some(ref font) = span.style.font_family {
        validate_non_empty_xml("font_family", font)?;
        validate_single_line_xml("font_family", font)?;
    }
    if let Some(ref url) = span.hyperlink_url
        && sanitize_hyperlink_url(url).is_none()
    {
        return Err(StoreRejection::InvalidArgs(format!(
            "disallowed or invalid comment hyperlink URL `{url}`"
        )));
    }
    if let Some(ref anchor) = span.hyperlink_anchor {
        validate_non_empty_xml("hyperlink_anchor", anchor)?;
    }
    Ok(())
}

pub(super) fn validate_comment_mention(m: &CommentMention) -> Result<(), StoreRejection> {
    validate_non_empty_xml("mention.display", &m.display)?;
    validate_single_line_xml("mention.display", &m.display)?;
    if let Some(ref handle) = m.handle {
        validate_non_empty_xml("mention.handle", handle)?;
        validate_single_line_xml("mention.handle", handle)?;
        if handle.contains(':') && sanitize_hyperlink_url(handle).is_none() {
            return Err(StoreRejection::InvalidArgs(format!(
                "disallowed or invalid mention handle URL `{handle}`"
            )));
        }
    }
    if let Some(ref uid) = m.user_id {
        validate_non_empty_xml("mention.user_id", uid)?;
        validate_single_line_xml("mention.user_id", uid)?;
    }
    Ok(())
}

pub(super) fn validate_rich_comment_paragraphs(
    paragraphs: &[CommentRichParagraph],
    mentions: &[CommentMention],
) -> Result<(), StoreRejection> {
    if paragraphs.len() > MAX_RICH_COMMENT_PARAGRAPHS {
        return Err(StoreRejection::InvalidArgs(format!(
            "comment paragraph count exceeds {MAX_RICH_COMMENT_PARAGRAPHS}"
        )));
    }
    let mut total_spans = 0usize;
    for p in paragraphs {
        if let Some(ref marker) = p.list {
            validate_rich_list_marker(marker)?;
        }
        for span in &p.spans {
            validate_rich_span(span, &mut total_spans)?;
        }
    }
    for m in mentions {
        validate_comment_mention(m)?;
    }
    Ok(())
}

pub(super) fn validate_task_state(task: &CommentTaskState) -> Result<(), StoreRejection> {
    if let Some(ref assignee) = task.assignee {
        validate_non_empty_xml("task.assignee", assignee)?;
        validate_single_line_xml("task.assignee", assignee)?;
    }
    if let Some(ref uid) = task.assignee_user_id {
        validate_non_empty_xml("task.assignee_user_id", uid)?;
        validate_single_line_xml("task.assignee_user_id", uid)?;
    }
    if let Some(ref pid) = task.provider_id {
        validate_non_empty_xml("task.provider_id", pid)?;
        validate_single_line_xml("task.provider_id", pid)?;
    }
    if let Some(ref title) = task.title {
        validate_non_empty_xml("task.title", title)?;
        validate_single_line_xml("task.title", title)?;
    }
    Ok(())
}
