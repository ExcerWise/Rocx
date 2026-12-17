use super::{
    AppliedOpSummary, Arc, BTreeSet, CONTENT_TYPE_COMMENTS, CONTENT_TYPE_COMMENTS_EXTENDED,
    CommentAnchorRange, CommentCreateInput, CommentReplyInput, ElementMeta, MAX_COMMENT_DEPTH,
    NamespaceBinding, NodeId, NodeIdAllocator, NodeKind, OoxmlAttribute, OoxmlElement, OoxmlNode,
    OoxmlPackage, OoxmlPart, PartId, PartIndex, PrefixTag, REL_TYPE_COMMENTS,
    REL_TYPE_COMMENTS_EXTENDED, RichCreateInput, RichReplyInput, StoreRejection, TargetMode,
    TreeDocOp, WmlBuilder, XmlNamespace, add_relationship, apply_add_comment_reaction,
    apply_create_comment, apply_create_rich_comment, apply_delete_comment_thread,
    apply_edit_comment_text, apply_edit_rich_comment, apply_remove_comment_reaction,
    apply_reply_to_comment, apply_reply_to_rich_comment, apply_set_comment_done,
    apply_set_comment_task, commit_part_to_package, elem_utf16_len, ensure_ns_bindings_if_absent,
    ensure_part, is_ppr, is_skipped_inline, is_transparent_inline_wrapper, is_valid_xml_text,
    part_name_key, replace_element_in_part, require_paragraph_editable_with_revisions,
    sdt_content_index, split_paragraph_runs_at_tracked, validate_non_empty_xml,
};

/// Applies one comment [`TreeDocOp`].
pub(crate) fn apply_comment_op(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    part_id: &PartId,
    op: &TreeDocOp,
    alloc: &mut NodeIdAllocator,
) -> Result<AppliedOpSummary, StoreRejection> {
    match op {
        TreeDocOp::CreateComment {
            comment_id,
            para_id,
            author,
            initials,
            date,
            text,
            anchor_paragraph_id,
            start,
            end,
        } => {
            let input = CommentCreateInput {
                comment_id,
                para_id,
                author,
                initials,
                date,
                text,
            };
            let anchor = CommentAnchorRange {
                part_id,
                paragraph_id: *anchor_paragraph_id,
                start: *start,
                end: *end,
            };
            apply_create_comment(pkg, index, &anchor, &input, alloc)
        }
        TreeDocOp::ReplyToComment {
            comment_id,
            para_id,
            parent_para_id,
            author,
            initials,
            date,
            text,
        } => apply_reply_to_comment(
            pkg,
            &CommentReplyInput {
                comment_id,
                para_id,
                parent_para_id,
                author,
                initials,
                date,
                text,
            },
        ),
        TreeDocOp::EditCommentText { comment_id, text } => {
            apply_edit_comment_text(pkg, comment_id, text)
        }
        TreeDocOp::SetCommentDone { para_id, done } => apply_set_comment_done(pkg, para_id, *done),
        TreeDocOp::DeleteCommentThread { comment_ids } => {
            apply_delete_comment_thread(pkg, index, part_id, comment_ids)
        }
        TreeDocOp::CreateRichComment {
            comment_id,
            para_id,
            author,
            initials,
            date,
            paragraphs,
            mentions,
            task,
            anchor_paragraph_id,
            start,
            end,
        } => {
            let anchor = CommentAnchorRange {
                part_id,
                paragraph_id: *anchor_paragraph_id,
                start: *start,
                end: *end,
            };
            apply_create_rich_comment(
                pkg,
                index,
                &anchor,
                &RichCreateInput {
                    comment_id,
                    para_id,
                    author,
                    initials,
                    date,
                    paragraphs,
                    mentions,
                    task: task.as_ref(),
                },
                alloc,
            )
        }
        TreeDocOp::ReplyToRichComment {
            comment_id,
            para_id,
            parent_para_id,
            author,
            initials,
            date,
            paragraphs,
            mentions,
            task,
        } => apply_reply_to_rich_comment(
            pkg,
            &RichReplyInput {
                comment_id,
                para_id,
                parent_para_id,
                author,
                initials,
                date,
                paragraphs,
                mentions,
                task: task.as_ref(),
            },
        ),
        TreeDocOp::EditRichComment {
            comment_id,
            paragraphs,
            mentions,
        } => apply_edit_rich_comment(pkg, comment_id, paragraphs, mentions),
        TreeDocOp::SetCommentTask { para_id, task } => {
            apply_set_comment_task(pkg, para_id, task.as_ref())
        }
        TreeDocOp::AddCommentReaction { para_id, reaction } => {
            apply_add_comment_reaction(pkg, para_id, reaction)
        }
        TreeDocOp::RemoveCommentReaction {
            para_id,
            reaction_type,
            author,
        } => apply_remove_comment_reaction(pkg, para_id, reaction_type, author),
        _ => Err(StoreRejection::InvalidOperation(
            "unexpected op routed to comment handler".to_owned(),
        )),
    }
}

pub(super) fn validate_comment_id(id: &str) -> Result<(), StoreRejection> {
    validate_non_empty_xml("comment_id", id)?;
    if id.chars().any(char::is_whitespace) {
        return Err(StoreRejection::InvalidArgs(
            "comment_id must not contain whitespace".to_owned(),
        ));
    }
    Ok(())
}

pub(super) fn normalize_para_id(label: &str, raw: &str) -> Result<String, StoreRejection> {
    let trimmed = raw.trim();
    if trimmed.len() != 8 || !trimmed.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(StoreRejection::InvalidArgs(format!(
            "{label} must be 8 ASCII hexadecimal characters"
        )));
    }
    let upper = trimmed.to_ascii_uppercase();
    if upper == "00000000" {
        return Err(StoreRejection::InvalidArgs(format!(
            "{label} must not be 00000000"
        )));
    }
    Ok(upper)
}

pub(super) fn validate_comment_meta_fields(
    author: &str,
    initials: &str,
    date: &str,
    text: &str,
) -> Result<(), StoreRejection> {
    validate_non_empty_xml("author", author)?;
    for (label, val) in [("initials", initials), ("date", date)] {
        if !is_valid_xml_text(val) || val.contains(['\n', '\r', '\t']) {
            return Err(StoreRejection::InvalidArgs(format!(
                "{label} must be valid XML 1.0 text without CR/LF/TAB"
            )));
        }
    }
    if !is_valid_xml_text(text) || text.contains('\r') {
        return Err(StoreRejection::InvalidArgs(
            "comment text must be valid XML 1.0 text without CR".to_owned(),
        ));
    }
    Ok(())
}

pub(super) fn find_related_part_id(
    pkg: &OoxmlPackage,
    rel_type: &str,
    fallback_path: &str,
) -> Option<PartId> {
    let main_id = pkg.main_part_id();
    for rel in pkg.relationships().for_owner(Some(main_id)) {
        if rel.rel_type == rel_type
            && rel.target_mode == TargetMode::Internal
            && let Some(target) = &rel.resolved_target
            && pkg.part(target).is_some()
        {
            return Some(target.clone());
        }
    }
    let fallback_key = part_name_key(fallback_path);
    pkg.parts()
        .keys()
        .find(|id| part_name_key(id.as_str()) == fallback_key)
        .cloned()
}

pub(super) fn relative_target_from(owner: &PartId, target: &PartId) -> String {
    match owner.as_str().rsplit_once('/') {
        Some((owner_dir, _)) => {
            let prefix = format!("{owner_dir}/");
            if let Some(rest) = target.as_str().strip_prefix(&prefix) {
                rest.to_owned()
            } else {
                format!("/{}", target.as_str())
            }
        }
        None => target.as_str().to_owned(),
    }
}

pub(super) fn ensure_rel_to_part(
    pkg: &mut OoxmlPackage,
    rel_type: &str,
    target_id: &PartId,
    touched: &mut Vec<PartId>,
) -> Result<(), StoreRejection> {
    let main_id = pkg.main_part_id().clone();
    let has_rel = pkg
        .relationships()
        .for_owner(Some(&main_id))
        .iter()
        .any(|r| {
            r.rel_type == rel_type
                && r.target_mode == TargetMode::Internal
                && r.resolved_target
                    .as_ref()
                    .is_some_and(|t| part_name_key(t.as_str()) == part_name_key(target_id.as_str()))
        });
    if !has_rel {
        let rel_target = relative_target_from(&main_id, target_id);
        add_relationship(
            pkg,
            Some(&main_id),
            rel_type,
            &rel_target,
            TargetMode::Internal,
        )
        .map_err(|e| StoreRejection::InvalidOperation(e.to_string()))?;
        if let Ok(rels_id) = crate::opc_names::rels_part_for(Some(&main_id))
            && !touched.contains(&rels_id)
        {
            touched.push(rels_id);
        }
    }
    Ok(())
}

pub(super) fn ensure_comments_part(
    pkg: &mut OoxmlPackage,
    touched: &mut Vec<PartId>,
) -> Result<PartId, StoreRejection> {
    if let Some(existing) = find_related_part_id(pkg, REL_TYPE_COMMENTS, "word/comments.xml") {
        ensure_rel_to_part(pkg, REL_TYPE_COMMENTS, &existing, touched)?;
        return Ok(existing);
    }
    let part_id = PartId::new("word/comments.xml")
        .map_err(|e| StoreRejection::InvalidOperation(e.to_string()))?;
    let mut alloc = NodeIdAllocator::new();
    let root = Arc::new(OoxmlElement {
        id: alloc.alloc(),
        kind: NodeKind::Comments,
        prefix_tag: PrefixTag::W,
        namespace: XmlNamespace::Wml,
        local_name: Arc::from("comments"),
        meta: ElementMeta::from_parts(
            None,
            Arc::from(vec![
                NamespaceBinding {
                    prefix: "w".to_owned(),
                    namespace: XmlNamespace::Wml,
                },
                NamespaceBinding {
                    prefix: "w14".to_owned(),
                    namespace: XmlNamespace::W14,
                },
            ]),
        ),
        attributes: Box::new([]),
        children: Box::new([]),
    });
    let part = OoxmlPart {
        part_id: part_id.clone(),
        content_type: CONTENT_TYPE_COMMENTS.to_owned(),
        root,
    };
    ensure_part(pkg, part).map_err(|e| StoreRejection::InvalidOperation(e.to_string()))?;
    ensure_rel_to_part(pkg, REL_TYPE_COMMENTS, &part_id, touched)?;
    if !touched.contains(&part_id) {
        touched.push(part_id.clone());
    }
    Ok(part_id)
}

pub(super) fn ensure_comments_extended_part(
    pkg: &mut OoxmlPackage,
    touched: &mut Vec<PartId>,
) -> Result<PartId, StoreRejection> {
    if let Some(existing) =
        find_related_part_id(pkg, REL_TYPE_COMMENTS_EXTENDED, "word/commentsExtended.xml")
    {
        ensure_rel_to_part(pkg, REL_TYPE_COMMENTS_EXTENDED, &existing, touched)?;
        return Ok(existing);
    }
    let part_id = PartId::new("word/commentsExtended.xml")
        .map_err(|e| StoreRejection::InvalidOperation(e.to_string()))?;
    let mut alloc = NodeIdAllocator::new();
    let root = Arc::new(OoxmlElement {
        id: alloc.alloc(),
        kind: NodeKind::Generic,
        prefix_tag: PrefixTag::W15,
        namespace: XmlNamespace::W15,
        local_name: Arc::from("commentsEx"),
        meta: ElementMeta::from_parts(
            None,
            Arc::from(vec![NamespaceBinding {
                prefix: "w15".to_owned(),
                namespace: XmlNamespace::W15,
            }]),
        ),
        attributes: Box::new([]),
        children: Box::new([]),
    });
    let part = OoxmlPart {
        part_id: part_id.clone(),
        content_type: CONTENT_TYPE_COMMENTS_EXTENDED.to_owned(),
        root,
    };
    ensure_part(pkg, part).map_err(|e| StoreRejection::InvalidOperation(e.to_string()))?;
    ensure_rel_to_part(pkg, REL_TYPE_COMMENTS_EXTENDED, &part_id, touched)?;
    if !touched.contains(&part_id) {
        touched.push(part_id.clone());
    }
    Ok(part_id)
}

pub(super) fn collect_existing_comment_ids(comments_part: Option<&OoxmlPart>) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    let Some(part) = comments_part else {
        return out;
    };
    for child in &part.root.children {
        if let Some(elem) = child.as_element()
            && elem.kind == NodeKind::Comment
            && let Some(id) = elem.wml_attr("id")
        {
            out.insert(id.to_owned());
        }
    }
    out
}

pub(super) fn collect_existing_para_ids_upper(pkg: &OoxmlPackage) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    let mut stack = Vec::new();
    for (part_id, part) in pkg.parts() {
        if part_id.as_str().ends_with(".rels") {
            continue;
        }
        stack.push(part.root.as_ref());
        while let Some(elem) = stack.pop() {
            if let Some(p) = elem.attr(&XmlNamespace::W14, "paraId") {
                out.insert(p.to_ascii_uppercase());
            }
            if let Some(p) = elem.attr(&XmlNamespace::W15, "paraId") {
                out.insert(p.to_ascii_uppercase());
            }
            for child in &elem.children {
                if let Some(ce) = child.as_element() {
                    stack.push(ce.as_ref());
                }
            }
        }
    }
    out
}

pub(super) fn build_comment_paragraphs(
    text: &str,
    para_id: Option<&str>,
    w14_prefix: &str,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Vec<OoxmlNode> {
    let lines: Vec<&str> = text.split('\n').collect();
    let total = lines.len();
    let mut out = Vec::with_capacity(total);
    for (idx, line) in lines.into_iter().enumerate() {
        let mut p_attrs = Vec::new();
        if idx + 1 == total
            && let Some(pid) = para_id
        {
            p_attrs.push(OoxmlAttribute::new(
                XmlNamespace::W14,
                "paraId",
                Some(Arc::from(w14_prefix)),
                pid,
            ));
        }
        let mut p_children = Vec::new();
        if !line.is_empty() {
            let t = builder.text_elem(alloc, line);
            let run = builder.elem(
                alloc.alloc(),
                NodeKind::Run,
                "r",
                Vec::new(),
                vec![OoxmlNode::Element(t)],
            );
            p_children.push(OoxmlNode::Element(run));
        }
        let p = builder.elem(alloc.alloc(), NodeKind::Paragraph, "p", p_attrs, p_children);
        out.push(OoxmlNode::Element(p));
    }
    out
}

pub(super) fn resolve_ns_prefix(root: &OoxmlElement, ns: &XmlNamespace, fallback: &str) -> String {
    root.namespace_bindings()
        .iter()
        .find(|b| &b.namespace == ns && !b.prefix.is_empty())
        .map_or_else(|| fallback.to_owned(), |b| b.prefix.clone())
}

pub(super) fn append_comment_node(
    comments_part: &OoxmlPart,
    input: &CommentCreateInput<'_>,
    para_id_upper: &str,
) -> OoxmlPart {
    let builder = WmlBuilder::for_part(comments_part);
    let mut alloc = NodeIdAllocator::from_part(comments_part);
    let w14_prefix = resolve_ns_prefix(&comments_part.root, &XmlNamespace::W14, "w14");

    let mut attrs = vec![
        builder.attr("id", input.comment_id),
        builder.attr("author", input.author),
    ];
    if !input.date.is_empty() {
        attrs.push(builder.attr("date", input.date));
    }
    if !input.initials.is_empty() {
        attrs.push(builder.attr("initials", input.initials));
    }

    let p_nodes = build_comment_paragraphs(
        input.text,
        Some(para_id_upper),
        &w14_prefix,
        &builder,
        &mut alloc,
    );
    let comment_elem = builder.elem(alloc.alloc(), NodeKind::Comment, "comment", attrs, p_nodes);
    let mut next_children = comments_part.root.children.to_vec();
    next_children.push(OoxmlNode::Element(comment_elem));
    let next_root = comments_part.root.with_children(next_children);
    let root_with_ns = ensure_ns_bindings_if_absent(
        comments_part,
        next_root,
        &[(w14_prefix.as_str(), XmlNamespace::W14)],
    );
    OoxmlPart {
        part_id: comments_part.part_id.clone(),
        content_type: comments_part.content_type.clone(),
        root: root_with_ns,
    }
}

pub(super) fn build_w15_attr(prefix: &str, local: &str, val: &str) -> OoxmlAttribute {
    let pref = (!prefix.is_empty()).then(|| Arc::from(prefix));
    OoxmlAttribute::new(XmlNamespace::W15, local, pref, val)
}

pub(super) fn upsert_comment_ex_entry(
    ext_part: &OoxmlPart,
    para_id_upper: &str,
    parent_para_id_upper: Option<&str>,
    done: bool,
) -> OoxmlPart {
    let w15_prefix = resolve_ns_prefix(&ext_part.root, &XmlNamespace::W15, "w15");
    let use_pref = if ext_part.root.prefix_tag == PrefixTag::None {
        ""
    } else {
        w15_prefix.as_str()
    };
    let (prefix_tag, custom_prefix) =
        PrefixTag::from_prefix((!use_pref.is_empty()).then_some(use_pref));
    let mut alloc = NodeIdAllocator::from_part(ext_part);
    let done_str = if done { "1" } else { "0" };

    let mut replaced = false;
    let mut next_children = Vec::with_capacity(ext_part.root.children.len() + 1);
    for child in &ext_part.root.children {
        let Some(ce) = child.as_element() else {
            next_children.push(child.clone());
            continue;
        };
        if ce.namespace == XmlNamespace::W15
            && ce.local_name.as_ref() == "commentEx"
            && ce
                .attr(&XmlNamespace::W15, "paraId")
                .is_some_and(|p| p.eq_ignore_ascii_case(para_id_upper))
        {
            replaced = true;
            let mut next_attrs: Vec<OoxmlAttribute> = ce
                .attributes
                .iter()
                .filter(|a| !(a.namespace == XmlNamespace::W15 && a.local_name.as_ref() == "done"))
                .cloned()
                .collect();
            next_attrs.push(build_w15_attr(&w15_prefix, "done", done_str));
            next_children.push(OoxmlNode::Element(ce.with_attributes(next_attrs)));
        } else {
            next_children.push(child.clone());
        }
    }

    if !replaced {
        let mut attrs = vec![build_w15_attr(&w15_prefix, "paraId", para_id_upper)];
        if let Some(ppid) = parent_para_id_upper {
            attrs.push(build_w15_attr(&w15_prefix, "paraIdParent", ppid));
        }
        attrs.push(build_w15_attr(&w15_prefix, "done", done_str));
        let entry = Arc::new(OoxmlElement {
            id: alloc.alloc(),
            kind: NodeKind::Generic,
            prefix_tag,
            namespace: XmlNamespace::W15,
            local_name: Arc::from("commentEx"),
            meta: ElementMeta::from_parts(custom_prefix, Arc::from([])),
            attributes: attrs.into_boxed_slice(),
            children: Box::new([]),
        });
        next_children.push(OoxmlNode::Element(entry));
    }

    let next_root = ext_part.root.with_children(next_children);
    let root_with_ns = ensure_ns_bindings_if_absent(
        ext_part,
        next_root,
        &[(w15_prefix.as_str(), XmlNamespace::W15)],
    );
    OoxmlPart {
        part_id: ext_part.part_id.clone(),
        content_type: ext_part.content_type.clone(),
        root: root_with_ns,
    }
}

pub(super) fn is_comment_descent_wrapper(ce: &OoxmlElement) -> bool {
    matches!(
        ce.kind,
        NodeKind::Hyperlink
            | NodeKind::FldSimple
            | NodeKind::RevisionInsert
            | NodeKind::RevisionMoveTo
    ) || is_transparent_inline_wrapper(ce)
        || (ce.kind == NodeKind::Generic
            && ce.namespace == XmlNamespace::Wml
            && matches!(ce.local_name.as_ref(), "ins" | "moveTo"))
}

pub(super) fn insert_comment_markers_at(
    children: &[OoxmlNode],
    offset: usize,
    markers: &[Arc<OoxmlElement>],
    before_boundary: bool,
    depth: usize,
) -> (Vec<OoxmlNode>, bool) {
    if depth > MAX_COMMENT_DEPTH {
        return (children.to_vec(), false);
    }
    let mut cursor = 0usize;
    let mut out = Vec::with_capacity(children.len() + markers.len());
    let mut inserted = false;

    for child in children {
        let Some(ce) = child.as_element() else {
            out.push(child.clone());
            continue;
        };
        if inserted || is_ppr(ce) {
            out.push(child.clone());
            continue;
        }
        if is_skipped_inline(ce) {
            if before_boundary
                && cursor == offset
                && matches!(ce.kind, NodeKind::BookmarkEnd | NodeKind::CommentRangeEnd)
            {
                out.extend(markers.iter().cloned().map(OoxmlNode::Element));
                inserted = true;
            }
            out.push(child.clone());
            continue;
        }

        let len = elem_utf16_len(ce);
        let c_start = cursor;
        let c_end = cursor + len;

        if (before_boundary || offset == 0) && offset == c_start {
            out.extend(markers.iter().cloned().map(OoxmlNode::Element));
            out.push(child.clone());
            inserted = true;
            cursor = c_end;
            continue;
        }

        if offset > c_start && offset < c_end {
            if is_comment_descent_wrapper(ce) {
                let (nested, did) = insert_comment_markers_at(
                    &ce.children,
                    offset - c_start,
                    markers,
                    before_boundary,
                    depth + 1,
                );
                out.push(OoxmlNode::Element(ce.with_children(nested)));
                inserted = did;
                cursor = c_end;
                continue;
            } else if (ce.kind == NodeKind::ContentControl || ce.is_wml("sdt"))
                && let Some(idx) = sdt_content_index(ce)
                && let Some(content) = ce.children[idx].as_element()
            {
                let (nested, did) = insert_comment_markers_at(
                    &content.children,
                    offset - c_start,
                    markers,
                    before_boundary,
                    depth + 1,
                );
                let mut next_sdt = ce.children.to_vec();
                next_sdt[idx] = OoxmlNode::Element(content.with_children(nested));
                out.push(OoxmlNode::Element(ce.with_children(next_sdt)));
                inserted = did;
                cursor = c_end;
                continue;
            }
        }

        out.push(child.clone());
        cursor = c_end;
        if !before_boundary && cursor == offset && len > 0 {
            out.extend(markers.iter().cloned().map(OoxmlNode::Element));
            inserted = true;
        }
    }

    if !inserted && depth == 0 {
        out.extend(markers.iter().cloned().map(OoxmlNode::Element));
        inserted = true;
    }
    (out, inserted)
}

pub(super) fn anchor_comment_markers_in_story(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    anchor: &CommentAnchorRange<'_>,
    comment_id: &str,
    alloc: &mut NodeIdAllocator,
) -> Result<(Vec<NodeId>, bool), StoreRejection> {
    let part = pkg
        .part(anchor.part_id)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    let para = require_paragraph_editable_with_revisions(
        &part,
        index,
        anchor.paragraph_id,
        anchor.start,
        anchor.end,
        false,
        false,
    )?;

    let builder = WmlBuilder::for_part(&part);
    let split_s = split_paragraph_runs_at_tracked(para, anchor.start, &builder, alloc)?;
    let split_both = split_paragraph_runs_at_tracked(&split_s, anchor.end, &builder, alloc)?;

    let start_marker = builder.elem(
        alloc.alloc(),
        NodeKind::CommentRangeStart,
        "commentRangeStart",
        vec![builder.attr("id", comment_id)],
        Vec::new(),
    );
    let end_marker = builder.elem(
        alloc.alloc(),
        NodeKind::CommentRangeEnd,
        "commentRangeEnd",
        vec![builder.attr("id", comment_id)],
        Vec::new(),
    );
    let ref_leaf = builder.elem(
        alloc.alloc(),
        NodeKind::CommentReference,
        "commentReference",
        vec![builder.attr("id", comment_id)],
        Vec::new(),
    );
    let ref_run = builder.elem(
        alloc.alloc(),
        NodeKind::Run,
        "r",
        Vec::new(),
        vec![OoxmlNode::Element(ref_leaf)],
    );
    let created = vec![
        start_marker.id,
        end_marker.id,
        ref_run.id,
        ref_run.children[0].as_element().map_or(NodeId(0), |e| e.id),
    ];

    let next_children = if anchor.start == anchor.end {
        let combined = [start_marker, end_marker, ref_run];
        insert_comment_markers_at(
            &split_both.children,
            anchor.start,
            &combined,
            anchor.start == 0,
            0,
        )
        .0
    } else {
        let (with_start, _) =
            insert_comment_markers_at(&split_both.children, anchor.start, &[start_marker], true, 0);
        insert_comment_markers_at(&with_start, anchor.end, &[end_marker, ref_run], false, 0).0
    };

    let updated_para = split_both.with_children(next_children);
    let updated_part = replace_element_in_part(&part, index, anchor.paragraph_id, updated_para)?;
    commit_part_to_package(pkg, index, updated_part);
    Ok((created, true))
}
