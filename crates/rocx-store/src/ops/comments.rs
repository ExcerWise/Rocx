//! Comment creation, reply threading, edit, resolution, and deletion primitives.

use std::collections::BTreeSet;
use std::sync::Arc;

use rocx_contracts::{NodeId, PartId};

use crate::errors::StoreRejection;
use crate::namespaces::{PrefixTag, XmlNamespace};
use crate::opc::{
    CONTENT_TYPE_COMMENTS, CONTENT_TYPE_COMMENTS_EXTENDED, REL_TYPE_COMMENTS,
    REL_TYPE_COMMENTS_EXTENDED, TargetMode,
};
use crate::opc_names::part_name_key;
use crate::ops::text::{
    elem_utf16_len, is_run_like, is_skipped_inline, is_transparent_inline_wrapper,
    require_paragraph_editable_with_revisions, sdt_content_index, split_paragraph_runs_at_tracked,
};
use crate::ops::{
    AppliedOpSummary, ImpactClass, TreeDocOp, WmlBuilder, commit_part_to_package,
    ensure_ns_bindings_if_absent, is_ppr, is_rpr, replace_element_in_part, validate_non_empty_xml,
};
use crate::package::OoxmlPackage;
use crate::package_edit::{add_relationship, ensure_part, remove_part};
use crate::tree::{
    ElementMeta, NodeIdAllocator, NodeKind, OoxmlAttribute, OoxmlElement, OoxmlNode, OoxmlPart,
    PartIndex,
};
use crate::xml::NamespaceBinding;
use crate::xml_util::is_valid_xml_text;

const MAX_COMMENT_DEPTH: usize = 64;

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
        _ => Err(StoreRejection::InvalidOperation(
            "unexpected op routed to comment handler".to_owned(),
        )),
    }
}

struct CommentCreateInput<'a> {
    comment_id: &'a str,
    para_id: &'a str,
    author: &'a str,
    initials: &'a str,
    date: &'a str,
    text: &'a str,
}

struct CommentReplyInput<'a> {
    comment_id: &'a str,
    para_id: &'a str,
    parent_para_id: &'a str,
    author: &'a str,
    initials: &'a str,
    date: &'a str,
    text: &'a str,
}

struct CommentAnchorRange<'a> {
    part_id: &'a PartId,
    paragraph_id: NodeId,
    start: usize,
    end: usize,
}

fn validate_comment_id(id: &str) -> Result<(), StoreRejection> {
    validate_non_empty_xml("comment_id", id)?;
    if id.chars().any(char::is_whitespace) {
        return Err(StoreRejection::InvalidArgs(
            "comment_id must not contain whitespace".to_owned(),
        ));
    }
    Ok(())
}

fn normalize_para_id(label: &str, raw: &str) -> Result<String, StoreRejection> {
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

fn validate_comment_meta_fields(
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

fn find_related_part_id(pkg: &OoxmlPackage, rel_type: &str, fallback_path: &str) -> Option<PartId> {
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

fn relative_target_from(owner: &PartId, target: &PartId) -> String {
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

fn ensure_rel_to_part(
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

fn ensure_comments_part(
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

fn ensure_comments_extended_part(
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

fn collect_existing_comment_ids(comments_part: Option<&OoxmlPart>) -> BTreeSet<String> {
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

fn collect_existing_para_ids_upper(pkg: &OoxmlPackage) -> BTreeSet<String> {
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

fn build_comment_paragraphs(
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

fn resolve_ns_prefix(root: &OoxmlElement, ns: &XmlNamespace, fallback: &str) -> String {
    root.namespace_bindings()
        .iter()
        .find(|b| &b.namespace == ns && !b.prefix.is_empty())
        .map_or_else(|| fallback.to_owned(), |b| b.prefix.clone())
}

fn append_comment_node(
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

fn build_w15_attr(prefix: &str, local: &str, val: &str) -> OoxmlAttribute {
    let pref = (!prefix.is_empty()).then(|| Arc::from(prefix));
    OoxmlAttribute::new(XmlNamespace::W15, local, pref, val)
}

fn upsert_comment_ex_entry(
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

fn is_comment_descent_wrapper(ce: &OoxmlElement) -> bool {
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

fn insert_comment_markers_at(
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

fn anchor_comment_markers_in_story(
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

fn apply_create_comment(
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

    Ok(AppliedOpSummary {
        impact: ImpactClass::Global,
        dirty_nodes: vec![anchor.paragraph_id],
        created_nodes,
        deleted_nodes: Vec::new(),
        touched_parts,
    })
}

fn apply_reply_to_comment(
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

    Ok(AppliedOpSummary {
        impact: ImpactClass::Global,
        dirty_nodes: Vec::new(),
        created_nodes: Vec::new(),
        deleted_nodes: Vec::new(),
        touched_parts,
    })
}

fn extract_comment_para_id(comment_elem: &OoxmlElement) -> Option<String> {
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

fn apply_edit_comment_text(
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
    Arc::make_mut(&mut pkg.parts).insert(comments_id.clone(), updated_part);

    Ok(AppliedOpSummary {
        impact: ImpactClass::Global,
        dirty_nodes: Vec::new(),
        created_nodes: Vec::new(),
        deleted_nodes: Vec::new(),
        touched_parts: vec![comments_id],
    })
}

fn apply_set_comment_done(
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

    Ok(AppliedOpSummary {
        impact: ImpactClass::Global,
        dirty_nodes: Vec::new(),
        created_nodes: Vec::new(),
        deleted_nodes: Vec::new(),
        touched_parts,
    })
}

fn strip_comment_markers_from_elem(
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

fn is_story_xml_part(part: &OoxmlPart) -> bool {
    !part.part_id.as_str().ends_with(".rels")
        && part.root.namespace == XmlNamespace::Wml
        && matches!(
            part.root.local_name.as_ref(),
            "document" | "hdr" | "ftr" | "footnotes" | "endnotes"
        )
}

fn collect_deleted_comment_para_ids(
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

fn apply_delete_comment_thread(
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
                Arc::make_mut(&mut pkg.parts).insert(comments_id.clone(), updated);
            } else {
                remove_part(pkg, &comments_id)
                    .map_err(|e| StoreRejection::InvalidOperation(e.to_string()))?;
            }
            touched_parts.push(comments_id);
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

    Ok(AppliedOpSummary {
        impact: ImpactClass::Global,
        dirty_nodes: Vec::new(),
        created_nodes: Vec::new(),
        deleted_nodes: Vec::new(),
        touched_parts,
    })
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use rocx_contracts::{PartId, ResourceLimits};

    use crate::namespaces::{OPC_CONTENT_TYPES_NS, OPC_RELS_NS, WML_NS};
    use crate::opc::{
        CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_RELS, CONTENT_TYPE_STYLES,
        REL_TYPE_OFFICE_DOCUMENT, REL_TYPE_STYLES, write_zip_deterministic,
    };
    use crate::ops::{TreeDocOp, find_element_in_part};
    use crate::package::OoxmlPackage;
    use crate::package_edit::validate_package_invariants;
    use crate::revision_view::list_comments;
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

    #[test]
    fn comment_create_reply_edit_resolve_and_delete_preserve_para_id_and_clean_markers() {
        let mut store = minimal_store("<w:p><w:r><w:t>Hello world</w:t></w:r></w:p>");
        let p_id = store.package().main_part().root.children[0]
            .as_element()
            .unwrap()
            .children[0]
            .as_element()
            .unwrap()
            .id;

        store
            .transact([
                TreeDocOp::CreateComment {
                    comment_id: "1".to_owned(),
                    para_id: "00000010".to_owned(),
                    author: "Alice".to_owned(),
                    initials: "AL".to_owned(),
                    date: "2026-11-22T10:00:00Z".to_owned(),
                    text: "Root note".to_owned(),
                    anchor_paragraph_id: p_id,
                    start: 0,
                    end: 5,
                },
                TreeDocOp::ReplyToComment {
                    comment_id: "2".to_owned(),
                    para_id: "00000011".to_owned(),
                    parent_para_id: "00000010".to_owned(),
                    author: "Bob".to_owned(),
                    initials: "BB".to_owned(),
                    date: "2026-11-22T10:01:00Z".to_owned(),
                    text: "Reply note".to_owned(),
                },
                TreeDocOp::EditCommentText {
                    comment_id: "1".to_owned(),
                    text: "Updated root".to_owned(),
                },
                TreeDocOp::SetCommentDone {
                    para_id: "00000010".to_owned(),
                    done: true,
                },
            ])
            .unwrap();

        let comments = list_comments(store.package());
        assert_eq!(comments.len(), 2);
        assert_eq!(comments[0].text, "Updated root");
        assert_eq!(comments[0].para_id.as_deref(), Some("00000010"));
        assert!(comments[0].done);
        assert_eq!(comments[1].parent_comment_id.as_deref(), Some("1"));
        validate_package_invariants(store.package()).unwrap();

        store
            .transact([TreeDocOp::DeleteCommentThread {
                comment_ids: BTreeSet::from(["1".to_owned(), "2".to_owned()]),
            }])
            .unwrap();

        assert!(
            store
                .package()
                .part(&PartId::new("word/comments.xml").unwrap())
                .is_none()
        );
        assert!(
            store
                .package()
                .part(&PartId::new("word/commentsExtended.xml").unwrap())
                .is_none()
        );
        let p = find_element_in_part(store.package().main_part(), p_id).unwrap();
        let has_marker = p.children.iter().any(|c| {
            c.as_element().is_some_and(|e| {
                matches!(
                    e.kind,
                    NodeKind::CommentRangeStart | NodeKind::CommentRangeEnd
                ) || e.children.iter().any(|rc| {
                    rc.as_element()
                        .is_some_and(|re| re.kind == NodeKind::CommentReference)
                })
            })
        });
        assert!(!has_marker);
        assert_eq!(
            p.children
                .iter()
                .filter_map(OoxmlNode::as_element)
                .filter(|e| e.kind == NodeKind::Run)
                .count(),
            2
        );
        validate_package_invariants(store.package()).unwrap();
    }

    #[test]
    fn comments_anchor_in_header_and_footnotes_with_save_reopen_round_trip() {
        use crate::opc::{
            CONTENT_TYPE_FOOTNOTES, CONTENT_TYPE_HEADER, REL_TYPE_FOOTNOTES, REL_TYPE_HEADER,
        };

        let ct = format!(
            r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/header1.xml" ContentType="{CONTENT_TYPE_HEADER}"/><Override PartName="/word/footnotes.xml" ContentType="{CONTENT_TYPE_FOOTNOTES}"/></Types>"#
        );
        let root_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
        );
        let doc_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_HEADER}" Target="header1.xml"/><Relationship Id="rId2" Type="{REL_TYPE_FOOTNOTES}" Target="footnotes.xml"/></Relationships>"#
        );
        let doc = format!(
            r#"<w:document xmlns:w="{WML_NS}"><w:body><w:p><w:r><w:t>Body</w:t></w:r></w:p></w:body></w:document>"#
        );
        let hdr = format!(
            r#"<w:hdr xmlns:w="{WML_NS}"><w:p><w:r><w:t>Hdr text</w:t></w:r></w:p></w:hdr>"#
        );
        let fn_xml = format!(
            r#"<w:footnotes xmlns:w="{WML_NS}"><w:footnote w:id="1"><w:p><w:r><w:t>Fn text</w:t></w:r></w:p></w:footnote></w:footnotes>"#
        );
        let bytes = write_zip_deterministic(&[
            ("[Content_Types].xml".to_owned(), ct.as_bytes()),
            ("_rels/.rels".to_owned(), root_rels.as_bytes()),
            (
                "word/_rels/document.xml.rels".to_owned(),
                doc_rels.as_bytes(),
            ),
            ("word/document.xml".to_owned(), doc.as_bytes()),
            ("word/header1.xml".to_owned(), hdr.as_bytes()),
            ("word/footnotes.xml".to_owned(), fn_xml.as_bytes()),
        ])
        .unwrap();
        let (pkg, _) = OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT).unwrap();
        let hdr_part_id = PartId::new("word/header1.xml").unwrap();
        let fn_part_id = PartId::new("word/footnotes.xml").unwrap();
        let hdr_p_id = pkg.part(&hdr_part_id).unwrap().root.children[0]
            .as_element()
            .unwrap()
            .id;
        let fn_p_id = pkg.part(&fn_part_id).unwrap().root.children[0]
            .as_element()
            .unwrap()
            .children[0]
            .as_element()
            .unwrap()
            .id;

        let mut store = TreeDocumentStore::new(pkg);
        store
            .transact_with(Default::default(), |ctx| {
                ctx.apply_to(
                    &hdr_part_id,
                    &TreeDocOp::CreateComment {
                        comment_id: "10".to_owned(),
                        para_id: "00000100".to_owned(),
                        author: "Alice".to_owned(),
                        initials: "A".to_owned(),
                        date: "2026-11-22T12:00:00Z".to_owned(),
                        text: "Hdr note".to_owned(),
                        anchor_paragraph_id: hdr_p_id,
                        start: 0,
                        end: 3,
                    },
                )?;
                ctx.apply_to(
                    &fn_part_id,
                    &TreeDocOp::CreateComment {
                        comment_id: "11".to_owned(),
                        para_id: "00000101".to_owned(),
                        author: "Bob".to_owned(),
                        initials: "B".to_owned(),
                        date: "2026-11-22T12:01:00Z".to_owned(),
                        text: "Fn note".to_owned(),
                        anchor_paragraph_id: fn_p_id,
                        start: 0,
                        end: 2,
                    },
                )
            })
            .unwrap();

        let saved = store.package().to_bytes().unwrap();
        let (reopened, _) = OoxmlPackage::from_bytes(&saved, &ResourceLimits::DEFAULT).unwrap();
        validate_package_invariants(&reopened).unwrap();
        let comments = list_comments(&reopened);
        assert_eq!(comments.len(), 2);
        assert_eq!(comments[0].anchored_part.as_ref(), Some(&hdr_part_id));
        assert_eq!(comments[1].anchored_part.as_ref(), Some(&fn_part_id));

        let mut cleanup_store = TreeDocumentStore::new(reopened);
        cleanup_store
            .transact([TreeDocOp::DeleteCommentThread {
                comment_ids: BTreeSet::from(["10".to_owned(), "11".to_owned()]),
            }])
            .unwrap();
        assert!(list_comments(cleanup_store.package()).is_empty());
        validate_package_invariants(cleanup_store.package()).unwrap();
    }

    #[test]
    fn comments_reject_invalid_ids_cycles_missing_parents_and_support_collapsed_anchors() {
        use crate::errors::StoreRejection;

        let mut store = minimal_store("<w:p><w:r><w:t>Anchor target</w:t></w:r></w:p>");
        let p_id = store.package().main_part().root.children[0]
            .as_element()
            .unwrap()
            .children[0]
            .as_element()
            .unwrap()
            .id;

        // Invalid zero / non-hex para_id, whitespace/empty comment_id, and bad control characters reject cleanly.
        for bad_para_id in ["00000000", "ZZZZ1234", "1234"] {
            assert!(matches!(
                store.transact([TreeDocOp::CreateComment {
                    comment_id: "1".to_owned(),
                    para_id: bad_para_id.to_owned(),
                    author: "Alice".to_owned(),
                    initials: "A".to_owned(),
                    date: "2026-11-22T10:00:00Z".to_owned(),
                    text: "Note".to_owned(),
                    anchor_paragraph_id: p_id,
                    start: 0,
                    end: 0,
                }]),
                Err(StoreRejection::InvalidArgs(_))
            ));
        }
        for bad_cid in ["", "   ", "1 2"] {
            assert!(matches!(
                store.transact([TreeDocOp::CreateComment {
                    comment_id: bad_cid.to_owned(),
                    para_id: "00000010".to_owned(),
                    author: "Alice".to_owned(),
                    initials: "A".to_owned(),
                    date: "2026-11-22T10:00:00Z".to_owned(),
                    text: "Note".to_owned(),
                    anchor_paragraph_id: p_id,
                    start: 0,
                    end: 0,
                }]),
                Err(StoreRejection::InvalidArgs(_))
            ));
        }
        assert!(matches!(
            store.transact([TreeDocOp::CreateComment {
                comment_id: "1".to_owned(),
                para_id: "00000010".to_owned(),
                author: "Alice\0Bad".to_owned(),
                initials: "A".to_owned(),
                date: "2026-11-22T10:00:00Z".to_owned(),
                text: "Note".to_owned(),
                anchor_paragraph_id: p_id,
                start: 0,
                end: 0,
            }]),
            Err(StoreRejection::InvalidArgs(_))
        ));

        // Collapsed anchor [6, 6) succeeds and orders CommentRangeStart before CommentRangeEnd.
        store
            .transact([TreeDocOp::CreateComment {
                comment_id: "1".to_owned(),
                para_id: "00000010".to_owned(),
                author: "Alice".to_owned(),
                initials: "A".to_owned(),
                date: "2026-11-22T10:00:00Z".to_owned(),
                text: "Collapsed".to_owned(),
                anchor_paragraph_id: p_id,
                start: 6,
                end: 6,
            }])
            .unwrap();
        let p = find_element_in_part(store.package().main_part(), p_id).unwrap();
        let start_pos = p
            .children
            .iter()
            .position(|c| {
                c.as_element()
                    .is_some_and(|e| e.kind == NodeKind::CommentRangeStart)
            })
            .unwrap();
        let end_pos = p
            .children
            .iter()
            .position(|c| {
                c.as_element()
                    .is_some_and(|e| e.kind == NodeKind::CommentRangeEnd)
            })
            .unwrap();
        assert!(start_pos < end_pos);
        validate_package_invariants(store.package()).unwrap();
        let saved = store.package().to_bytes().unwrap();
        OoxmlPackage::from_bytes(&saved, &ResourceLimits::DEFAULT).unwrap();

        // Duplicate comment_id, duplicate para_id, self-reply cycle, and missing parent_para_id fail cleanly.
        assert!(matches!(
            store.transact([TreeDocOp::CreateComment {
                comment_id: "1".to_owned(),
                para_id: "00000011".to_owned(),
                author: "Bob".to_owned(),
                initials: "B".to_owned(),
                date: "2026-11-22T10:01:00Z".to_owned(),
                text: "Dup cid".to_owned(),
                anchor_paragraph_id: p_id,
                start: 0,
                end: 6,
            }]),
            Err(StoreRejection::InvalidArgs(_))
        ));
        assert!(matches!(
            store.transact([TreeDocOp::CreateComment {
                comment_id: "2".to_owned(),
                para_id: "00000010".to_owned(),
                author: "Bob".to_owned(),
                initials: "B".to_owned(),
                date: "2026-11-22T10:01:00Z".to_owned(),
                text: "Dup pid".to_owned(),
                anchor_paragraph_id: p_id,
                start: 0,
                end: 6,
            }]),
            Err(StoreRejection::InvalidArgs(_))
        ));
        assert!(matches!(
            store.transact([TreeDocOp::ReplyToComment {
                comment_id: "2".to_owned(),
                para_id: "00000010".to_owned(),
                parent_para_id: "00000010".to_owned(),
                author: "Bob".to_owned(),
                initials: "B".to_owned(),
                date: "2026-11-22T10:01:00Z".to_owned(),
                text: "Self cycle".to_owned(),
            }]),
            Err(StoreRejection::InvalidArgs(_))
        ));
        assert_eq!(
            store
                .transact([TreeDocOp::ReplyToComment {
                    comment_id: "2".to_owned(),
                    para_id: "00000012".to_owned(),
                    parent_para_id: "DEADBEEF".to_owned(),
                    author: "Bob".to_owned(),
                    initials: "B".to_owned(),
                    date: "2026-11-22T10:01:00Z".to_owned(),
                    text: "Missing parent".to_owned(),
                }])
                .unwrap_err(),
            StoreRejection::NodeNotFound
        );
        assert!(matches!(
            store.transact([TreeDocOp::ReplyToComment {
                comment_id: "1".to_owned(),
                para_id: "00000012".to_owned(),
                parent_para_id: "00000010".to_owned(),
                author: "Bob".to_owned(),
                initials: "B".to_owned(),
                date: "2026-11-22T10:01:00Z".to_owned(),
                text: "Dup reply cid".to_owned(),
            }]),
            Err(StoreRejection::InvalidArgs(_))
        ));
        store
            .transact([TreeDocOp::ReplyToComment {
                comment_id: "2".to_owned(),
                para_id: "00000012".to_owned(),
                parent_para_id: "00000010".to_owned(),
                author: "Bob".to_owned(),
                initials: "B".to_owned(),
                date: "2026-11-22T10:01:00Z".to_owned(),
                text: "Valid reply".to_owned(),
            }])
            .unwrap();
        assert!(matches!(
            store.transact([TreeDocOp::ReplyToComment {
                comment_id: "3".to_owned(),
                para_id: "00000012".to_owned(),
                parent_para_id: "00000010".to_owned(),
                author: "Bob".to_owned(),
                initials: "B".to_owned(),
                date: "2026-11-22T10:02:00Z".to_owned(),
                text: "Dup reply pid".to_owned(),
            }]),
            Err(StoreRejection::InvalidArgs(_))
        ));
    }
}
