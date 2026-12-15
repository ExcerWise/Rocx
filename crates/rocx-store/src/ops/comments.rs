//! Comment creation, reply threading, edit, resolution, and deletion primitives.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use rocx_contracts::{NodeId, PartId, sanitize_hyperlink_url};

use crate::errors::StoreRejection;
use crate::namespaces::{PrefixTag, W16CEX_NS, W16CID_NS, W16SE_NS, XmlNamespace};
use crate::opc::{
    CONTENT_TYPE_COMMENTS, CONTENT_TYPE_COMMENTS_EXTENDED, CONTENT_TYPE_COMMENTS_EXTENSIBLE,
    CONTENT_TYPE_COMMENTS_IDS, CONTENT_TYPE_PEOPLE, REL_TYPE_COMMENTS,
    REL_TYPE_COMMENTS_EXTENDED, REL_TYPE_COMMENTS_EXTENSIBLE, REL_TYPE_COMMENTS_IDS,
    REL_TYPE_HYPERLINK, REL_TYPE_PEOPLE, TargetMode,
};
use crate::opc_names::{part_name_key, rels_part_for};
use crate::ops::formatting::{build_num_pr, ensure_comment_list_num_id};
use crate::ops::text::{
    elem_utf16_len, is_run_like, is_skipped_inline, is_transparent_inline_wrapper,
    require_paragraph_editable_with_revisions, sdt_content_index, split_paragraph_runs_at_tracked,
};
use crate::ops::{
    AppliedOpSummary, ImpactClass, ListKind, TreeDocOp, WmlBuilder, commit_part_to_package,
    ensure_ns_bindings_if_absent, is_ppr, is_rpr, push_unique_part, replace_element_in_part,
    validate_non_empty_xml,
};
use crate::package::OoxmlPackage;
use crate::package_edit::{
    add_relationship, ensure_part, remove_empty_rels_part, remove_part, remove_relationship,
};
use crate::revision_view::{
    CommentListKind, CommentListMarker, CommentMention, CommentReaction, CommentRichParagraph,
    CommentRichSpan, CommentTaskState,
};
use crate::serialize::normalize_iso8601_datetime;
use crate::tree::{
    ElementMeta, NodeIdAllocator, NodeKind, OoxmlAttribute, OoxmlElement, OoxmlNode, OoxmlPart,
    PartIndex,
};
use crate::xml::NamespaceBinding;
use crate::xml_util::is_valid_xml_text;

const MAX_COMMENT_DEPTH: usize = 64;
const MAX_RICH_COMMENT_PARAGRAPHS: usize = 1_024;
const MAX_RICH_COMMENT_SPANS: usize = 4_096;
const MAX_ACTIVE_SCAN_NODES: usize = 100_000;
const MAX_VALID_HEX_ID: u32 = 0x7FFF_FFFE;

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
    sync_comments_metadata_parts(pkg, &mut touched_parts)?;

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
    sync_comments_metadata_parts(pkg, &mut touched_parts)?;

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
    sync_comments_metadata_parts(pkg, &mut touched_parts)?;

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

struct RichCreateInput<'a> {
    comment_id: &'a str,
    para_id: &'a str,
    author: &'a str,
    initials: &'a str,
    date: &'a str,
    paragraphs: &'a [CommentRichParagraph],
    mentions: &'a [CommentMention],
    task: Option<&'a CommentTaskState>,
}

struct RichReplyInput<'a> {
    comment_id: &'a str,
    para_id: &'a str,
    parent_para_id: &'a str,
    author: &'a str,
    initials: &'a str,
    date: &'a str,
    paragraphs: &'a [CommentRichParagraph],
    mentions: &'a [CommentMention],
    task: Option<&'a CommentTaskState>,
}

fn validate_single_line_xml(label: &str, val: &str) -> Result<(), StoreRejection> {
    if !is_valid_xml_text(val) || val.contains(['\n', '\r', '\t']) {
        return Err(StoreRejection::InvalidArgs(format!(
            "{label} must be valid XML 1.0 text without CR/LF/TAB"
        )));
    }
    Ok(())
}

fn validate_rich_list_marker(marker: &CommentListMarker) -> Result<(), StoreRejection> {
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

fn validate_rich_span(span: &CommentRichSpan, total_spans: &mut usize) -> Result<(), StoreRejection> {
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

fn validate_comment_mention(m: &CommentMention) -> Result<(), StoreRejection> {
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

fn validate_rich_comment_paragraphs(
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

fn validate_task_state(task: &CommentTaskState) -> Result<(), StoreRejection> {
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

fn build_rich_run_props(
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
        let trimmed = raw_color.trim().strip_prefix('#').unwrap_or(raw_color.trim());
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

fn build_rich_span_run(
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

struct RichCommentBuildCtx<'a> {
    comments_id: &'a PartId,
    w14_prefix: &'a str,
    builder: &'a WmlBuilder,
    alloc: &'a mut NodeIdAllocator,
}

struct RichParaIdAllocator<'a> {
    used_para_ids: BTreeSet<String>,
    next_hint: u32,
    w14_prefix: &'a str,
}

impl<'a> RichParaIdAllocator<'a> {
    fn new(pkg: &OoxmlPackage, canonical_last: Option<&str>, w14_prefix: &'a str) -> Self {
        let mut used_para_ids = collect_existing_para_ids_upper(pkg);
        if let Some(pid) = canonical_last {
            used_para_ids.insert(pid.to_owned());
        }
        Self {
            used_para_ids,
            next_hint: 1,
            w14_prefix,
        }
    }

    fn resolve_attr(
        &mut self,
        idx: usize,
        total: usize,
        para: &CommentRichParagraph,
        canonical_last: Option<&str>,
    ) -> Option<OoxmlAttribute> {
        let chosen = if idx + 1 == total {
            canonical_last.map(str::to_owned)
        } else if let Some(ref pid) = para.para_id
            && let Ok(norm) = normalize_para_id("para.para_id", pid)
        {
            if self.used_para_ids.insert(norm.clone()) {
                Some(norm)
            } else {
                Some(allocate_unique_hex_id(
                    &mut self.used_para_ids,
                    &mut self.next_hint,
                ))
            }
        } else {
            None
        };
        chosen.map(|val| {
            OoxmlAttribute::new(
                XmlNamespace::W14,
                "paraId",
                Some(Arc::from(self.w14_prefix)),
                val,
            )
        })
    }
}

fn build_rich_para_list_ppr(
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

fn build_rich_span_inline_node(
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

fn build_rich_comment_paragraphs(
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
        let p = ctx
            .builder
            .elem(ctx.alloc.alloc(), NodeKind::Paragraph, "p", attrs, Vec::new());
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

fn gc_orphan_comment_hyperlinks(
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

fn append_rich_comment_node(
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

fn apply_create_rich_comment(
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

fn apply_reply_to_rich_comment(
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

fn apply_edit_rich_comment(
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

fn apply_set_comment_task(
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

fn apply_add_comment_reaction(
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

fn apply_remove_comment_reaction(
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

fn comment_para_id_exists(pkg: &OoxmlPackage, para_id_upper: &str) -> bool {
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

fn make_custom_elem(
    id: NodeId,
    ns: XmlNamespace,
    prefix: &str,
    local: &str,
    attrs: Vec<OoxmlAttribute>,
    children: Vec<OoxmlNode>,
) -> Arc<OoxmlElement> {
    let (prefix_tag, custom_prefix) = PrefixTag::from_prefix((!prefix.is_empty()).then_some(prefix));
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

fn custom_attr(ns: XmlNamespace, prefix: &str, local: &str, val: impl Into<Box<str>>) -> OoxmlAttribute {
    OoxmlAttribute::new(
        ns,
        local,
        (!prefix.is_empty()).then(|| Arc::from(prefix)),
        val,
    )
}

fn attr_by_local<'a>(elem: &'a OoxmlElement, local: &str) -> Option<&'a str> {
    elem.attributes
        .iter()
        .find(|a| a.local_name.as_ref() == local)
        .map(|a| a.value.as_ref())
}

fn collect_active_comments_meta(pkg: &OoxmlPackage) -> Vec<(String, Option<String>)> {
    let Some(comments_id) = find_related_part_id(pkg, REL_TYPE_COMMENTS, "word/comments.xml")
    else {
        return Vec::new();
    };
    let Some(comments_part) = pkg.part(&comments_id) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for child in &comments_part.root.children {
        let Some(ce) = child.as_element() else {
            continue;
        };
        if ce.kind != NodeKind::Comment {
            continue;
        }
        if let Some(pid) = extract_comment_para_id(ce) {
            let date = ce.wml_attr("date").map(str::to_owned);
            out.push((pid.to_ascii_uppercase(), date));
        }
    }
    out
}

fn allocate_unique_hex_id(used: &mut BTreeSet<String>, hint: &mut u32) -> String {
    loop {
        if *hint == 0 || *hint > MAX_VALID_HEX_ID {
            *hint = 1;
        }
        let cand = format!("{:08X}", *hint);
        *hint = hint.saturating_add(1);
        if used.insert(cand.clone()) {
            return cand;
        }
    }
}

fn build_empty_sidecar_part(
    part_id: PartId,
    content_type: &str,
    ns: XmlNamespace,
    prefix: &str,
    local: &str,
) -> OoxmlPart {
    let mut alloc = NodeIdAllocator::new();
    let (prefix_tag, custom_prefix) = PrefixTag::from_prefix(Some(prefix));
    let root = Arc::new(OoxmlElement {
        id: alloc.alloc(),
        kind: NodeKind::Generic,
        prefix_tag,
        namespace: ns.clone(),
        local_name: Arc::from(local),
        meta: ElementMeta::from_parts(
            custom_prefix,
            Arc::from(vec![NamespaceBinding {
                prefix: prefix.to_owned(),
                namespace: ns,
            }]),
        ),
        attributes: Box::new([]),
        children: Box::new([]),
    });
    OoxmlPart {
        part_id,
        content_type: content_type.to_owned(),
        root,
    }
}

fn remove_sidecar_if_present(
    pkg: &mut OoxmlPackage,
    rel_type: &str,
    fallback_path: &str,
    touched: &mut Vec<PartId>,
) -> Result<(), StoreRejection> {
    let main_id = pkg.main_part_id().clone();
    if let Some(part_id) = find_related_part_id(pkg, rel_type, fallback_path)
        && remove_part(pkg, &part_id).map_err(|e| StoreRejection::InvalidOperation(e.to_string()))?
    {
        push_unique_part(touched, part_id);
        if let Ok(rels_id) = rels_part_for(Some(&main_id)) {
            push_unique_part(touched, rels_id);
        }
    }
    Ok(())
}

fn sync_comments_ids_part(
    pkg: &mut OoxmlPackage,
    active_comments: &[(String, Option<String>)],
    touched: &mut Vec<PartId>,
) -> Result<Vec<(String, String, Option<String>)>, StoreRejection> {
    if active_comments.is_empty() {
        remove_sidecar_if_present(pkg, REL_TYPE_COMMENTS_IDS, "word/commentsIds.xml", touched)?;
        return Ok(Vec::new());
    }

    let w16cid_ns = XmlNamespace::from_uri(W16CID_NS);
    let existing_part_id = find_related_part_id(pkg, REL_TYPE_COMMENTS_IDS, "word/commentsIds.xml");
    let part = match existing_part_id.as_ref().and_then(|id| pkg.part(id)) {
        Some(p) => p.clone(),
        None => {
            let pid = PartId::new("word/commentsIds.xml")
                .map_err(|e| StoreRejection::InvalidOperation(e.to_string()))?;
            build_empty_sidecar_part(
                pid,
                CONTENT_TYPE_COMMENTS_IDS,
                w16cid_ns.clone(),
                "w16cid",
                "commentsIds",
            )
        }
    };

    let w16cid_prefix = resolve_ns_prefix(&part.root, &w16cid_ns, "w16cid");
    let mut existing_by_para: BTreeMap<String, Arc<OoxmlElement>> = BTreeMap::new();
    let mut used_ids = collect_existing_para_ids_upper(pkg);
    let mut max_small_did = 0u32;

    let mut record_used_durable_id = |did: &str| {
        let did_upper = did.to_ascii_uppercase();
        if let Ok(parsed) = u32::from_str_radix(&did_upper, 16)
            && parsed <= MAX_VALID_HEX_ID
        {
            max_small_did = max_small_did.max(parsed);
        }
        used_ids.insert(did_upper);
    };

    for child in &part.root.children {
        if let Some(ce) = child.as_element()
            && ce.local_name.as_ref() == "commentId"
            && let Some(pid) = attr_by_local(ce, "paraId")
        {
            let pid_upper = pid.to_ascii_uppercase();
            if let Some(did) = attr_by_local(ce, "durableId") {
                record_used_durable_id(did);
            }
            existing_by_para.entry(pid_upper).or_insert_with(|| Arc::clone(ce));
        }
    }
    if let Some(cex_id) =
        find_related_part_id(pkg, REL_TYPE_COMMENTS_EXTENSIBLE, "word/commentsExtensible.xml")
        && let Some(cex_part) = pkg.part(&cex_id)
    {
        for child in &cex_part.root.children {
            if let Some(ce) = child.as_element()
                && ce.local_name.as_ref() == "commentExtensible"
                && let Some(did) = attr_by_local(ce, "durableId")
            {
                record_used_durable_id(did);
            }
        }
    }

    let mut next_hint = max_small_did.saturating_add(1);
    let mut alloc = NodeIdAllocator::from_part(&part);
    let mut next_children = Vec::with_capacity(active_comments.len());
    let mut mapped = Vec::with_capacity(active_comments.len());
    let mut needs_write = existing_part_id.is_none() || existing_by_para.len() != active_comments.len();

    for (para_id_upper, date_opt) in active_comments {
        if let Some(existing) = existing_by_para.get(para_id_upper)
            && let Some(did) = attr_by_local(existing, "durableId")
        {
            next_children.push(OoxmlNode::Element(Arc::clone(existing)));
            mapped.push((
                para_id_upper.clone(),
                did.to_ascii_uppercase(),
                date_opt.clone(),
            ));
        } else {
            needs_write = true;
            let did = allocate_unique_hex_id(&mut used_ids, &mut next_hint);
            let elem = make_custom_elem(
                alloc.alloc(),
                w16cid_ns.clone(),
                &w16cid_prefix,
                "commentId",
                vec![
                    custom_attr(w16cid_ns.clone(), &w16cid_prefix, "paraId", para_id_upper.as_str()),
                    custom_attr(w16cid_ns.clone(), &w16cid_prefix, "durableId", did.as_str()),
                ],
                Vec::new(),
            );
            next_children.push(OoxmlNode::Element(elem));
            mapped.push((para_id_upper.clone(), did, date_opt.clone()));
        }
    }

    let part_id = part.part_id.clone();
    if needs_write {
        let next_root = ensure_ns_bindings_if_absent(
            &part,
            part.root.with_children(next_children),
            &[(w16cid_prefix.as_str(), w16cid_ns)],
        );
        let updated = OoxmlPart {
            part_id: part_id.clone(),
            content_type: CONTENT_TYPE_COMMENTS_IDS.to_owned(),
            root: next_root,
        };
        ensure_part(pkg, updated).map_err(|e| StoreRejection::InvalidOperation(e.to_string()))?;
        push_unique_part(touched, part_id.clone());
    }
    ensure_rel_to_part(pkg, REL_TYPE_COMMENTS_IDS, &part_id, touched)?;
    Ok(mapped)
}

fn normalize_comment_date_utc(raw: &str) -> String {
    let trimmed = raw.trim();
    normalize_iso8601_datetime(trimmed).unwrap_or_else(|| trimmed.to_owned())
}

fn sync_comments_extensible_part(
    pkg: &mut OoxmlPackage,
    mapped: &[(String, String, Option<String>)],
    touched: &mut Vec<PartId>,
) -> Result<(), StoreRejection> {
    if mapped.is_empty() {
        remove_sidecar_if_present(
            pkg,
            REL_TYPE_COMMENTS_EXTENSIBLE,
            "word/commentsExtensible.xml",
            touched,
        )?;
        return Ok(());
    }

    let w16cex_ns = XmlNamespace::from_uri(W16CEX_NS);
    let existing_part_id =
        find_related_part_id(pkg, REL_TYPE_COMMENTS_EXTENSIBLE, "word/commentsExtensible.xml");
    let part = match existing_part_id.as_ref().and_then(|id| pkg.part(id)) {
        Some(p) => p.clone(),
        None => {
            let pid = PartId::new("word/commentsExtensible.xml")
                .map_err(|e| StoreRejection::InvalidOperation(e.to_string()))?;
            build_empty_sidecar_part(
                pid,
                CONTENT_TYPE_COMMENTS_EXTENSIBLE,
                w16cex_ns.clone(),
                "w16cex",
                "commentsExtensible",
            )
        }
    };

    let w16cex_prefix = resolve_ns_prefix(&part.root, &w16cex_ns, "w16cex");
    let mut existing_by_did: BTreeMap<String, Arc<OoxmlElement>> = BTreeMap::new();
    for child in &part.root.children {
        if let Some(ce) = child.as_element()
            && ce.local_name.as_ref() == "commentExtensible"
            && let Some(did) = attr_by_local(ce, "durableId")
        {
            existing_by_did
                .entry(did.to_ascii_uppercase())
                .or_insert_with(|| Arc::clone(ce));
        }
    }

    let mut alloc = NodeIdAllocator::from_part(&part);
    let mut next_children = Vec::with_capacity(mapped.len());
    let mut needs_write = existing_part_id.is_none() || existing_by_did.len() != mapped.len();

    for (_, did_upper, date_opt) in mapped {
        if let Some(existing) = existing_by_did.get(did_upper) {
            next_children.push(OoxmlNode::Element(Arc::clone(existing)));
        } else {
            needs_write = true;
            let mut attrs = vec![custom_attr(
                w16cex_ns.clone(),
                &w16cex_prefix,
                "durableId",
                did_upper.as_str(),
            )];
            if let Some(date) = date_opt.as_deref().filter(|d| !d.trim().is_empty()) {
                attrs.push(custom_attr(
                    w16cex_ns.clone(),
                    &w16cex_prefix,
                    "dateUtc",
                    normalize_comment_date_utc(date),
                ));
            }
            let elem = make_custom_elem(
                alloc.alloc(),
                w16cex_ns.clone(),
                &w16cex_prefix,
                "commentExtensible",
                attrs,
                Vec::new(),
            );
            next_children.push(OoxmlNode::Element(elem));
        }
    }

    let part_id = part.part_id.clone();
    if needs_write {
        let next_root = ensure_ns_bindings_if_absent(
            &part,
            part.root.with_children(next_children),
            &[(w16cex_prefix.as_str(), w16cex_ns)],
        );
        let updated = OoxmlPart {
            part_id: part_id.clone(),
            content_type: CONTENT_TYPE_COMMENTS_EXTENSIBLE.to_owned(),
            root: next_root,
        };
        ensure_part(pkg, updated).map_err(|e| StoreRejection::InvalidOperation(e.to_string()))?;
        push_unique_part(touched, part_id.clone());
    }
    ensure_rel_to_part(pkg, REL_TYPE_COMMENTS_EXTENSIBLE, &part_id, touched)?;
    Ok(())
}

fn is_revision_author_carrier(elem: &OoxmlElement) -> bool {
    elem.kind.is_content_revision_kind()
        || (elem.namespace == XmlNamespace::Wml
            && matches!(
                elem.local_name.as_ref(),
                "ins"
                    | "del"
                    | "moveFrom"
                    | "moveTo"
                    | "rPrChange"
                    | "pPrChange"
                    | "tblPrChange"
                    | "tblPrExChange"
                    | "trPrChange"
                    | "tcPrChange"
                    | "sectPrChange"
                    | "tblGridChange"
                    | "cellIns"
                    | "cellDel"
                    | "cellMerge"
                    | "numberingChange"
                    | "customXmlInsRangeStart"
                    | "customXmlDelRangeStart"
                    | "customXmlMoveFromRangeStart"
                    | "customXmlMoveToRangeStart"
            ))
}

pub(crate) fn collect_active_package_authors(pkg: &OoxmlPackage) -> BTreeSet<String> {
    let mut authors = BTreeSet::new();
    let mut visited = 0usize;

    if let Some(cid) = find_related_part_id(pkg, REL_TYPE_COMMENTS, "word/comments.xml")
        && let Some(cpart) = pkg.part(&cid)
    {
        for child in &cpart.root.children {
            if let Some(ce) = child.as_element()
                && ce.kind == NodeKind::Comment
                && let Some(a) = ce.wml_attr("author").filter(|s| !s.trim().is_empty())
            {
                authors.insert(a.to_owned());
            }
        }
    }
    if let Some(cex_id) =
        find_related_part_id(pkg, REL_TYPE_COMMENTS_EXTENSIBLE, "word/commentsExtensible.xml")
        && let Some(cex_part) = pkg.part(&cex_id)
    {
        let mut stack = vec![cex_part.root.as_ref()];
        while let Some(elem) = stack.pop() {
            if visited >= MAX_ACTIVE_SCAN_NODES {
                break;
            }
            visited += 1;
            let local = elem.local_name.as_ref();
            if local == "reaction"
                && let Some(a) = attr_by_local(elem, "author").filter(|s| !s.trim().is_empty())
            {
                authors.insert(a.to_owned());
            } else if matches!(local, "task" | "commentExtensible")
                && let Some(a) = attr_by_local(elem, "assignee").filter(|s| !s.trim().is_empty())
            {
                authors.insert(a.to_owned());
            }
            for child in &elem.children {
                if let Some(ce) = child.as_element() {
                    stack.push(ce.as_ref());
                }
            }
        }
    }

    for part in pkg.parts().values() {
        if !is_story_xml_part(part) {
            continue;
        }
        let mut stack = vec![part.root.as_ref()];
        while let Some(elem) = stack.pop() {
            if visited >= MAX_ACTIVE_SCAN_NODES {
                break;
            }
            visited += 1;
            if is_revision_author_carrier(elem)
                && let Some(a) = elem.wml_attr("author").filter(|s| !s.trim().is_empty())
            {
                authors.insert(a.to_owned());
            }
            for child in &elem.children {
                if let Some(ce) = child.as_element() {
                    stack.push(ce.as_ref());
                }
            }
        }
    }
    authors
}

pub(crate) fn sync_people_part(
    pkg: &mut OoxmlPackage,
    required_authors: &BTreeSet<String>,
    prune_unlisted: bool,
    touched: &mut Vec<PartId>,
) -> Result<(), StoreRejection> {
    let existing_part_id = find_related_part_id(pkg, REL_TYPE_PEOPLE, "word/people.xml");
    if existing_part_id.is_none() && required_authors.is_empty() {
        return Ok(());
    }

    let part = match existing_part_id.as_ref().and_then(|id| pkg.part(id)) {
        Some(p) => p.clone(),
        None => {
            let pid = PartId::new("word/people.xml")
                .map_err(|e| StoreRejection::InvalidOperation(e.to_string()))?;
            build_empty_sidecar_part(
                pid,
                CONTENT_TYPE_PEOPLE,
                XmlNamespace::W15,
                "w15",
                "people",
            )
        }
    };

    let w15_prefix = resolve_ns_prefix(&part.root, &XmlNamespace::W15, "w15");
    let mut existing_authors = BTreeSet::new();
    let mut next_children = Vec::with_capacity(part.root.children.len() + required_authors.len());
    let mut changed = existing_part_id.is_none();

    for child in &part.root.children {
        let Some(ce) = child.as_element() else {
            next_children.push(child.clone());
            continue;
        };
        if ce.local_name.as_ref() == "person" {
            let author = ce
                .attr(&XmlNamespace::W15, "author")
                .or_else(|| attr_by_local(ce, "author"))
                .unwrap_or("");
            if prune_unlisted && !required_authors.contains(author) {
                changed = true;
                continue;
            }
            if !author.is_empty() && existing_authors.insert(author.to_owned()) {
                next_children.push(child.clone());
            } else {
                changed = true;
            }
        } else {
            next_children.push(child.clone());
        }
    }

    let mut alloc = NodeIdAllocator::from_part(&part);
    for author in required_authors {
        if author.trim().is_empty() || existing_authors.contains(author) {
            continue;
        }
        changed = true;
        existing_authors.insert(author.clone());
        let presence = make_custom_elem(
            alloc.alloc(),
            XmlNamespace::W15,
            &w15_prefix,
            "presenceInfo",
            vec![
                custom_attr(XmlNamespace::W15, &w15_prefix, "providerId", "None"),
                custom_attr(XmlNamespace::W15, &w15_prefix, "userId", author.as_str()),
            ],
            Vec::new(),
        );
        let person = make_custom_elem(
            alloc.alloc(),
            XmlNamespace::W15,
            &w15_prefix,
            "person",
            vec![custom_attr(
                XmlNamespace::W15,
                &w15_prefix,
                "author",
                author.as_str(),
            )],
            vec![OoxmlNode::Element(presence)],
        );
        next_children.push(OoxmlNode::Element(person));
    }

    if existing_authors.is_empty() && prune_unlisted {
        remove_sidecar_if_present(pkg, REL_TYPE_PEOPLE, "word/people.xml", touched)?;
        return Ok(());
    }

    let part_id = part.part_id.clone();
    if changed {
        let next_root = ensure_ns_bindings_if_absent(
            &part,
            part.root.with_children(next_children),
            &[(w15_prefix.as_str(), XmlNamespace::W15)],
        );
        let updated = OoxmlPart {
            part_id: part_id.clone(),
            content_type: CONTENT_TYPE_PEOPLE.to_owned(),
            root: next_root,
        };
        ensure_part(pkg, updated).map_err(|e| StoreRejection::InvalidOperation(e.to_string()))?;
        push_unique_part(touched, part_id.clone());
    }
    ensure_rel_to_part(pkg, REL_TYPE_PEOPLE, &part_id, touched)?;
    Ok(())
}

pub(crate) fn sync_people_for_revision_author(
    pkg: &mut OoxmlPackage,
    author: &str,
    touched: &mut Vec<PartId>,
) -> Result<(), StoreRejection> {
    if author.trim().is_empty() {
        return Ok(());
    }
    if let Some(pid) = find_related_part_id(pkg, REL_TYPE_PEOPLE, "word/people.xml")
        && let Some(part) = pkg.part(&pid)
        && part.root.children.iter().any(|c| {
            c.as_element().is_some_and(|ce| {
                ce.local_name.as_ref() == "person"
                    && ce
                        .attr(&XmlNamespace::W15, "author")
                        .or_else(|| attr_by_local(ce, "author"))
                        == Some(author)
            })
        })
    {
        ensure_rel_to_part(pkg, REL_TYPE_PEOPLE, &pid, touched)?;
        return Ok(());
    }
    let mut authors = collect_active_package_authors(pkg);
    authors.insert(author.to_owned());
    sync_people_part(pkg, &authors, false, touched)
}

pub(crate) fn prune_people_if_present(
    pkg: &mut OoxmlPackage,
    touched: &mut Vec<PartId>,
) -> Result<(), StoreRejection> {
    if find_related_part_id(pkg, REL_TYPE_PEOPLE, "word/people.xml").is_none() {
        return Ok(());
    }
    let active = collect_active_package_authors(pkg);
    sync_people_part(pkg, &active, true, touched)
}

fn sync_comments_metadata_parts(
    pkg: &mut OoxmlPackage,
    touched: &mut Vec<PartId>,
) -> Result<(), StoreRejection> {
    let active_comments = collect_active_comments_meta(pkg);
    let mapped = sync_comments_ids_part(pkg, &active_comments, touched)?;
    sync_comments_extensible_part(pkg, &mapped, touched)?;
    let active_authors = collect_active_package_authors(pkg);
    sync_people_part(pkg, &active_authors, true, touched)?;
    Ok(())
}

fn lookup_durable_id_for_para(pkg: &OoxmlPackage, para_id_upper: &str) -> Option<String> {
    let ids_id = find_related_part_id(pkg, REL_TYPE_COMMENTS_IDS, "word/commentsIds.xml")?;
    let ids_part = pkg.part(&ids_id)?;
    for child in &ids_part.root.children {
        if let Some(ce) = child.as_element()
            && ce.local_name.as_ref() == "commentId"
            && attr_by_local(ce, "paraId").is_some_and(|p| p.eq_ignore_ascii_case(para_id_upper))
        {
            return attr_by_local(ce, "durableId").map(str::to_ascii_uppercase);
        }
    }
    None
}

fn update_extensible_entry_for_para<F>(
    pkg: &mut OoxmlPackage,
    para_id_upper: &str,
    touched: &mut Vec<PartId>,
    mut mutate: F,
) -> Result<(), StoreRejection>
where
    F: FnMut(&OoxmlElement, &mut NodeIdAllocator) -> (Arc<OoxmlElement>, Vec<(&'static str, XmlNamespace)>),
{
    let Some(did_upper) = lookup_durable_id_for_para(pkg, para_id_upper) else {
        return Ok(());
    };
    let Some(cex_id) =
        find_related_part_id(pkg, REL_TYPE_COMMENTS_EXTENSIBLE, "word/commentsExtensible.xml")
    else {
        return Ok(());
    };
    let Some(cex_part) = pkg.part(&cex_id).cloned() else {
        return Ok(());
    };
    let mut alloc = NodeIdAllocator::from_part(&cex_part);
    let mut extra_ns: Vec<(&'static str, XmlNamespace)> = Vec::new();
    let mut found = false;
    let mut next_children = Vec::with_capacity(cex_part.root.children.len());

    for child in &cex_part.root.children {
        let Some(ce) = child.as_element() else {
            next_children.push(child.clone());
            continue;
        };
        if ce.local_name.as_ref() == "commentExtensible"
            && attr_by_local(ce, "durableId").is_some_and(|d| d.eq_ignore_ascii_case(&did_upper))
        {
            found = true;
            let (updated_ce, bindings) = mutate(ce, &mut alloc);
            extra_ns.extend(bindings);
            next_children.push(OoxmlNode::Element(updated_ce));
        } else {
            next_children.push(child.clone());
        }
    }
    if !found {
        return Ok(());
    }
    let next_root = ensure_ns_bindings_if_absent(
        &cex_part,
        cex_part.root.with_children(next_children),
        &extra_ns,
    );
    let updated = OoxmlPart {
        part_id: cex_id.clone(),
        content_type: cex_part.content_type,
        root: next_root,
    };
    ensure_part(pkg, updated).map_err(|e| StoreRejection::InvalidOperation(e.to_string()))?;
    push_unique_part(touched, cex_id);
    Ok(())
}

fn replace_task_on_extensible(
    elem: &OoxmlElement,
    task: Option<&CommentTaskState>,
    alloc: &mut NodeIdAllocator,
) -> (Arc<OoxmlElement>, Vec<(&'static str, XmlNamespace)>) {
    let w16cex_ns = XmlNamespace::from_uri(W16CEX_NS);
    let next_attrs: Vec<OoxmlAttribute> = elem
        .attributes
        .iter()
        .filter(|a| {
            !matches!(
                a.local_name.as_ref(),
                "task" | "taskDone" | "assignee" | "assigneeUserId" | "providerId" | "taskTitle"
            )
        })
        .cloned()
        .collect();
    let mut next_children: Vec<OoxmlNode> = elem
        .children
        .iter()
        .filter(|c| c.as_element().is_none_or(|e| e.local_name.as_ref() != "task"))
        .cloned()
        .collect();

    if let Some(t) = task
        && (t.is_task || t.done || t.assignee.is_some() || t.title.is_some())
    {
        let mut t_attrs = vec![
            custom_attr(
                w16cex_ns.clone(),
                "w16cex",
                "isTask",
                if t.is_task { "1" } else { "0" },
            ),
            custom_attr(
                w16cex_ns.clone(),
                "w16cex",
                "done",
                if t.done { "1" } else { "0" },
            ),
        ];
        if let Some(ref a) = t.assignee {
            t_attrs.push(custom_attr(w16cex_ns.clone(), "w16cex", "assignee", a.as_str()));
        }
        if let Some(ref uid) = t.assignee_user_id {
            t_attrs.push(custom_attr(
                w16cex_ns.clone(),
                "w16cex",
                "assigneeUserId",
                uid.as_str(),
            ));
        }
        if let Some(ref pid) = t.provider_id {
            t_attrs.push(custom_attr(
                w16cex_ns.clone(),
                "w16cex",
                "providerId",
                pid.as_str(),
            ));
        }
        if let Some(ref title) = t.title {
            t_attrs.push(custom_attr(w16cex_ns.clone(), "w16cex", "title", title.as_str()));
        }
        next_children.push(OoxmlNode::Element(make_custom_elem(
            alloc.alloc(),
            w16cex_ns.clone(),
            "w16cex",
            "task",
            t_attrs,
            Vec::new(),
        )));
    }
    let updated = elem.with_attributes(next_attrs).with_children(next_children);
    (updated, vec![("w16cex", w16cex_ns)])
}

fn replace_mentions_on_extensible(
    elem: &OoxmlElement,
    mentions: &[CommentMention],
    alloc: &mut NodeIdAllocator,
) -> (Arc<OoxmlElement>, Vec<(&'static str, XmlNamespace)>) {
    let w16se_ns = XmlNamespace::from_uri(W16SE_NS);
    let mut next_children: Vec<OoxmlNode> = elem
        .children
        .iter()
        .filter(|c| c.as_element().is_none_or(|e| e.local_name.as_ref() != "mention"))
        .cloned()
        .collect();
    let mut needs_w16se = false;

    for m in mentions {
        needs_w16se = true;
        let mut attrs = vec![
            custom_attr(w16se_ns.clone(), "w16se", "display", m.display.as_str()),
            custom_attr(
                w16se_ns.clone(),
                "w16se",
                "paraIndex",
                m.paragraph_index.to_string(),
            ),
            custom_attr(
                w16se_ns.clone(),
                "w16se",
                "utf16Start",
                m.utf16_start.to_string(),
            ),
            custom_attr(
                w16se_ns.clone(),
                "w16se",
                "utf16End",
                m.utf16_end.to_string(),
            ),
        ];
        if let Some(ref h) = m.handle {
            attrs.push(custom_attr(w16se_ns.clone(), "w16se", "handle", h.as_str()));
        }
        if let Some(ref uid) = m.user_id {
            attrs.push(custom_attr(w16se_ns.clone(), "w16se", "userId", uid.as_str()));
        }
        next_children.push(OoxmlNode::Element(make_custom_elem(
            alloc.alloc(),
            w16se_ns.clone(),
            "w16se",
            "mention",
            attrs,
            Vec::new(),
        )));
    }
    let bindings = if needs_w16se {
        vec![("w16se", w16se_ns)]
    } else {
        Vec::new()
    };
    (elem.with_children(next_children), bindings)
}

fn upsert_reaction_on_extensible(
    elem: &OoxmlElement,
    reaction: &CommentReaction,
    alloc: &mut NodeIdAllocator,
) -> (Arc<OoxmlElement>, Vec<(&'static str, XmlNamespace)>) {
    let w16cex_ns = XmlNamespace::from_uri(W16CEX_NS);
    let mut next_children: Vec<OoxmlNode> = Vec::with_capacity(elem.children.len() + 1);

    for child in &elem.children {
        if let Some(ce) = child.as_element()
            && ce.local_name.as_ref() == "reaction"
            && attr_by_local(ce, "type")
                .or_else(|| attr_by_local(ce, "reactionType"))
                .or_else(|| attr_by_local(ce, "emoji"))
                == Some(reaction.reaction_type.as_str())
            && attr_by_local(ce, "author") == Some(reaction.author.as_str())
        {
            continue;
        }
        next_children.push(child.clone());
    }

    let mut attrs = vec![
        custom_attr(
            w16cex_ns.clone(),
            "w16cex",
            "type",
            reaction.reaction_type.as_str(),
        ),
        custom_attr(
            w16cex_ns.clone(),
            "w16cex",
            "author",
            reaction.author.as_str(),
        ),
    ];
    if let Some(ref uid) = reaction.user_id {
        attrs.push(custom_attr(w16cex_ns.clone(), "w16cex", "userId", uid.as_str()));
    }
    if let Some(ref pid) = reaction.provider_id {
        attrs.push(custom_attr(
            w16cex_ns.clone(),
            "w16cex",
            "providerId",
            pid.as_str(),
        ));
    }
    if let Some(dt) = reaction.date_utc.as_deref().filter(|s| !s.trim().is_empty()) {
        attrs.push(custom_attr(
            w16cex_ns.clone(),
            "w16cex",
            "dateUtc",
            normalize_comment_date_utc(dt),
        ));
    }
    next_children.push(OoxmlNode::Element(make_custom_elem(
        alloc.alloc(),
        w16cex_ns.clone(),
        "w16cex",
        "reaction",
        attrs,
        Vec::new(),
    )));
    (elem.with_children(next_children), vec![("w16cex", w16cex_ns)])
}

fn reaction_matches(elem: &OoxmlElement, reaction_type: &str, author: &str) -> bool {
    elem.local_name.as_ref() == "reaction"
        && attr_by_local(elem, "type")
            .or_else(|| attr_by_local(elem, "reactionType"))
            .or_else(|| attr_by_local(elem, "emoji"))
            == Some(reaction_type)
        && attr_by_local(elem, "author") == Some(author)
}

fn remove_reaction_from_extensible(
    elem: &OoxmlElement,
    reaction_type: &str,
    author: &str,
) -> (Arc<OoxmlElement>, Vec<(&'static str, XmlNamespace)>) {
    let mut next_children = Vec::with_capacity(elem.children.len());
    for child in &elem.children {
        let Some(ce) = child.as_element() else {
            next_children.push(child.clone());
            continue;
        };
        if reaction_matches(ce, reaction_type, author) {
            continue;
        }
        if ce.local_name.as_ref() == "reactions" {
            let kept: Vec<OoxmlNode> = ce
                .children
                .iter()
                .filter(|inner| {
                    inner
                        .as_element()
                        .is_none_or(|re| !reaction_matches(re, reaction_type, author))
                })
                .cloned()
                .collect();
            if !kept.is_empty() {
                next_children.push(OoxmlNode::Element(ce.with_children(kept)));
            }
            continue;
        }
        next_children.push(child.clone());
    }
    (elem.with_children(next_children), Vec::new())
}

fn apply_extensible_mentions_and_task(
    pkg: &mut OoxmlPackage,
    para_id_upper: &str,
    mentions: &[CommentMention],
    task: Option<&CommentTaskState>,
    touched: &mut Vec<PartId>,
) -> Result<(), StoreRejection> {
    if mentions.is_empty() && task.is_none() {
        return Ok(());
    }
    update_extensible_entry_for_para(pkg, para_id_upper, touched, |elem, alloc| {
        let (with_mentions, mut bindings) = replace_mentions_on_extensible(elem, mentions, alloc);
        if let Some(t) = task {
            let (with_task, task_bindings) = replace_task_on_extensible(&with_mentions, Some(t), alloc);
            bindings.extend(task_bindings);
            (with_task, bindings)
        } else {
            (with_mentions, bindings)
        }
    })?;
    let active_authors = collect_active_package_authors(pkg);
    sync_people_part(pkg, &active_authors, false, touched)
}

fn apply_extensible_mentions_only(
    pkg: &mut OoxmlPackage,
    para_id_upper: &str,
    mentions: &[CommentMention],
    touched: &mut Vec<PartId>,
) -> Result<(), StoreRejection> {
    update_extensible_entry_for_para(pkg, para_id_upper, touched, |elem, alloc| {
        replace_mentions_on_extensible(elem, mentions, alloc)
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

    #[test]
    fn rich_comments_round_trip_formatting_lists_hyperlinks_and_sanitizes_hostile_urls() {
        use crate::errors::StoreRejection;
        use crate::revision_view::{
            CommentListKind, CommentListMarker, CommentRichParagraph, CommentRichSpan,
            CommentRunStyle,
        };

        let mut store = minimal_store("<w:p><w:r><w:t>Rich anchor target text</w:t></w:r></w:p>");
        let p0 = store.package().main_part().root.children[0]
            .as_element()
            .unwrap()
            .children[0]
            .as_element()
            .unwrap()
            .id;

        let rich_paragraphs = vec![
            CommentRichParagraph {
                para_id: Some("10000001".to_owned()),
                list: None,
                spans: vec![
                    CommentRichSpan {
                        text: "Intro ".to_owned(),
                        style: CommentRunStyle {
                            bold: true,
                            italic: true,
                            underline: true,
                            color: Some("AA2211".to_owned()),
                            font_family: Some("Georgia".to_owned()),
                        },
                        hyperlink_url: None,
                        hyperlink_anchor: None,
                    },
                    CommentRichSpan {
                        text: "SpecLink".to_owned(),
                        style: CommentRunStyle::default(),
                        hyperlink_url: Some("https://example.org/spec".to_owned()),
                        hyperlink_anchor: None,
                    },
                ],
            },
            CommentRichParagraph {
                para_id: Some("10000002".to_owned()),
                list: Some(CommentListMarker {
                    kind: CommentListKind::Bullet,
                    ilvl: 0,
                    num_id: None,
                    marker_text: "•".to_owned(),
                }),
                spans: vec![CommentRichSpan {
                    text: "Bullet item".to_owned(),
                    style: CommentRunStyle::default(),
                    hyperlink_url: None,
                    hyperlink_anchor: None,
                }],
            },
            CommentRichParagraph {
                para_id: Some("10000003".to_owned()),
                list: Some(CommentListMarker {
                    kind: CommentListKind::Ordered,
                    ilvl: 1,
                    num_id: None,
                    marker_text: "1.".to_owned(),
                }),
                spans: vec![CommentRichSpan {
                    text: "Ordered item".to_owned(),
                    style: CommentRunStyle {
                        italic: true,
                        ..CommentRunStyle::default()
                    },
                    hyperlink_url: None,
                    hyperlink_anchor: Some("SecAnchor".to_owned()),
                }],
            },
        ];

        store
            .transact([TreeDocOp::CreateRichComment {
                comment_id: "1".to_owned(),
                para_id: "10000001".to_owned(),
                author: "Alice".to_owned(),
                initials: "AL".to_owned(),
                date: "2026-12-01T10:00:00Z".to_owned(),
                paragraphs: rich_paragraphs,
                mentions: Vec::new(),
                task: None,
                anchor_paragraph_id: p0,
                start: 0,
                end: 11,
            }])
            .unwrap();
        validate_package_invariants(store.package()).expect("rich create valid");

        // Reject hostile javascript: hyperlink inside rich comment spans.
        let hostile_res = store.transact([TreeDocOp::ReplyToRichComment {
            comment_id: "2".to_owned(),
            para_id: "20000001".to_owned(),
            parent_para_id: "10000001".to_owned(),
            author: "Mallory".to_owned(),
            initials: "M".to_owned(),
            date: "2026-12-01T10:01:00Z".to_owned(),
            paragraphs: vec![CommentRichParagraph {
                para_id: None,
                list: None,
                spans: vec![CommentRichSpan {
                    text: "bad".to_owned(),
                    style: CommentRunStyle::default(),
                    hyperlink_url: Some("javascript:alert(1)".to_owned()),
                    hyperlink_anchor: None,
                }],
            }],
            mentions: Vec::new(),
            task: None,
        }]);
        assert!(matches!(hostile_res, Err(StoreRejection::InvalidArgs(_))));

        let saved = store.package().to_bytes().unwrap();
        let (reopened, _) = OoxmlPackage::from_bytes(&saved, &ResourceLimits::DEFAULT).unwrap();
        let comments = list_comments(&reopened);
        assert_eq!(comments.len(), 1);
        let c = &comments[0];
        assert_eq!(c.rich_paragraphs.len(), 3);
        let emitted_para_ids: Vec<&str> = c
            .rich_paragraphs
            .iter()
            .filter_map(|p| p.para_id.as_deref())
            .collect();
        let unique_para_ids: BTreeSet<&str> = emitted_para_ids.iter().copied().collect();
        assert_eq!(
            emitted_para_ids.len(),
            3,
            "every paragraph inside rich comment should emit a distinct w14:paraId"
        );
        assert_eq!(
            unique_para_ids.len(),
            3,
            "colliding input paraId on non-final paragraph must be deduplicated"
        );
        assert_eq!(c.para_id.as_deref(), Some("10000001"));
        assert_eq!(c.rich_paragraphs[0].spans[0].text, "Intro ");
        assert!(c.rich_paragraphs[0].spans[0].style.bold);
        assert!(c.rich_paragraphs[0].spans[0].style.italic);
        assert!(c.rich_paragraphs[0].spans[0].style.underline);
        assert_eq!(
            c.rich_paragraphs[0].spans[0].style.color.as_deref(),
            Some("AA2211")
        );
        assert_eq!(
            c.rich_paragraphs[0].spans[0].style.font_family.as_deref(),
            Some("Georgia")
        );
        assert_eq!(
            c.rich_paragraphs[0].spans[1].hyperlink_url.as_deref(),
            Some("https://example.org/spec")
        );
        assert_eq!(
            c.rich_paragraphs[1].list.as_ref().map(|m| m.kind),
            Some(CommentListKind::Bullet)
        );
        assert_eq!(
            c.rich_paragraphs[2].list.as_ref().map(|m| m.kind),
            Some(CommentListKind::Ordered)
        );
        assert_eq!(
            c.rich_paragraphs[2].spans[0].hyperlink_anchor.as_deref(),
            Some("SecAnchor")
        );

        // Editing removes the external hyperlink and garbage-collects the orphaned rel.
        store
            .transact([TreeDocOp::EditRichComment {
                comment_id: "1".to_owned(),
                paragraphs: vec![CommentRichParagraph {
                    para_id: None,
                    list: None,
                    spans: vec![CommentRichSpan {
                        text: "Updated plain rich".to_owned(),
                        style: CommentRunStyle {
                            bold: true,
                            ..CommentRunStyle::default()
                        },
                        hyperlink_url: None,
                        hyperlink_anchor: None,
                    }],
                }],
                mentions: Vec::new(),
            }])
            .unwrap();
        validate_package_invariants(store.package()).expect("edit rich valid");
        let comments_id = PartId::new("word/comments.xml").unwrap();
        let has_rel = !store
            .package()
            .relationships()
            .for_owner(Some(&comments_id))
            .is_empty();
        assert!(
            !has_rel,
            "orphaned external comment hyperlink relationship should be GC'd"
        );
        assert_eq!(
            list_comments(store.package())[0].para_id.as_deref(),
            Some("10000001")
        );
    }

    #[test]
    fn modern_comments_sync_comments_ids_extensible_and_people_and_clean_up_on_delete() {
        use crate::namespaces::{W16CEX_NS, W16CID_NS, XmlNamespace};
        use crate::revision_view::{CommentMention, CommentReaction, CommentTaskState};

        let mut store = minimal_store("<w:p><w:r><w:t>Sync test body</w:t></w:r></w:p>");
        let p0 = store.package().main_part().root.children[0]
            .as_element()
            .unwrap()
            .children[0]
            .as_element()
            .unwrap()
            .id;

        store
            .transact([TreeDocOp::CreateComment {
                comment_id: "1".to_owned(),
                para_id: "000000A1".to_owned(),
                author: "Alice".to_owned(),
                initials: "A".to_owned(),
                date: "2026-12-01T12:00:00Z".to_owned(),
                text: "Check @Bob please".to_owned(),
                anchor_paragraph_id: p0,
                start: 0,
                end: 9,
            }])
            .unwrap();
        store
            .transact([TreeDocOp::ReplyToComment {
                comment_id: "2".to_owned(),
                para_id: "000000A2".to_owned(),
                parent_para_id: "000000A1".to_owned(),
                author: "Bob".to_owned(),
                initials: "B".to_owned(),
                date: "2026-12-01T12:05:00Z".to_owned(),
                text: "On it".to_owned(),
            }])
            .unwrap();
        store
            .transact([TreeDocOp::SetCommentTask {
                para_id: "000000A1".to_owned(),
                task: Some(CommentTaskState {
                    is_task: true,
                    done: false,
                    assignee: Some("Carol".to_owned()),
                    assignee_user_id: Some("carol@example.com".to_owned()),
                    provider_id: Some("None".to_owned()),
                    title: Some("Follow up".to_owned()),
                }),
            }])
            .unwrap();
        store
            .transact([TreeDocOp::AddCommentReaction {
                para_id: "000000A1".to_owned(),
                reaction: CommentReaction {
                    reaction_type: "like".to_owned(),
                    author: "Dan".to_owned(),
                    user_id: Some("dan@example.com".to_owned()),
                    provider_id: Some("None".to_owned()),
                    date_utc: Some("2026-12-01T12:06:00Z".to_owned()),
                },
            }])
            .unwrap();
        let _unused = CommentMention::default();
        validate_package_invariants(store.package()).expect("modern sidecars valid");

        let cids_part = store
            .package()
            .part(&PartId::new("word/commentsIds.xml").unwrap())
            .expect("commentsIds.xml synced");
        let cid_entries: Vec<_> = cids_part
            .root
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .filter(|e| {
                e.namespace == XmlNamespace::from_uri(W16CID_NS)
                    && e.local_name.as_ref() == "commentId"
            })
            .collect();
        assert_eq!(cid_entries.len(), 2);

        let cex_part = store
            .package()
            .part(&PartId::new("word/commentsExtensible.xml").unwrap())
            .expect("commentsExtensible.xml synced");
        let cex_entries: Vec<_> = cex_part
            .root
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .filter(|e| {
                e.namespace == XmlNamespace::from_uri(W16CEX_NS)
                    && e.local_name.as_ref() == "commentExtensible"
            })
            .collect();
        assert_eq!(cex_entries.len(), 2);

        let people_part = store
            .package()
            .part(&PartId::new("word/people.xml").unwrap())
            .expect("people.xml synced");
        let authors: BTreeSet<String> = people_part
            .root
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .filter(|e| e.namespace == XmlNamespace::W15 && e.local_name.as_ref() == "person")
            .filter_map(|e| e.attr(&XmlNamespace::W15, "author").map(str::to_owned))
            .collect();
        assert!(authors.contains("Alice"));
        assert!(authors.contains("Bob"));
        assert!(authors.contains("Carol"));
        assert!(authors.contains("Dan"));

        let listed = list_comments(store.package());
        assert!(listed[0].durable_id.is_some());
        assert!(listed[0].task.as_ref().is_some_and(|t| t.is_task && !t.done));
        assert_eq!(listed[0].reactions.len(), 1);

        // Removing the reaction leaves Dan unreferenced; deleting comments prunes all sidecars.
        store
            .transact([TreeDocOp::RemoveCommentReaction {
                para_id: "000000A1".to_owned(),
                reaction_type: "like".to_owned(),
                author: "Dan".to_owned(),
            }])
            .unwrap();
        assert!(list_comments(store.package())[0].reactions.is_empty());

        store
            .transact([TreeDocOp::DeleteCommentThread {
                comment_ids: BTreeSet::from(["1".to_owned(), "2".to_owned()]),
            }])
            .unwrap();
        validate_package_invariants(store.package()).expect("delete cleanup valid");
        let people_after = store
            .package()
            .part(&PartId::new("word/people.xml").unwrap());
        assert!(
            people_after.is_none()
                || people_after
                    .unwrap()
                    .root
                    .children
                    .iter()
                    .filter_map(OoxmlNode::as_element)
                    .count()
                    == 0
        );
    }

    #[test]
    fn modern_comments_round_trip_word_xml_mentions_tasks_and_reactions() {
        use crate::namespaces::{
            OPC_CONTENT_TYPES_NS, OPC_RELS_NS, W14_NS, W15_NS, W16CEX_NS, W16CID_NS, W16SE_NS,
            WML_NS,
        };
        use crate::opc::{
            CONTENT_TYPE_COMMENTS, CONTENT_TYPE_COMMENTS_EXTENDED, CONTENT_TYPE_COMMENTS_EXTENSIBLE,
            CONTENT_TYPE_COMMENTS_IDS, CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_PEOPLE,
            CONTENT_TYPE_RELS, CONTENT_TYPE_STYLES, REL_TYPE_COMMENTS, REL_TYPE_COMMENTS_EXTENDED,
            REL_TYPE_COMMENTS_EXTENSIBLE, REL_TYPE_COMMENTS_IDS, REL_TYPE_OFFICE_DOCUMENT,
            REL_TYPE_PEOPLE, REL_TYPE_STYLES,
        };

        let ct = format!(
            r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}">
                <Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/>
                <Default Extension="xml" ContentType="application/xml"/>
                <Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/>
                <Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/>
                <Override PartName="/word/comments.xml" ContentType="{CONTENT_TYPE_COMMENTS}"/>
                <Override PartName="/word/commentsExtended.xml" ContentType="{CONTENT_TYPE_COMMENTS_EXTENDED}"/>
                <Override PartName="/word/commentsIds.xml" ContentType="{CONTENT_TYPE_COMMENTS_IDS}"/>
                <Override PartName="/word/commentsExtensible.xml" ContentType="{CONTENT_TYPE_COMMENTS_EXTENSIBLE}"/>
                <Override PartName="/word/people.xml" ContentType="{CONTENT_TYPE_PEOPLE}"/>
            </Types>"#
        );
        let root_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
        );
        let doc_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}">
                <Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/>
                <Relationship Id="rId2" Type="{REL_TYPE_COMMENTS}" Target="comments.xml"/>
                <Relationship Id="rId3" Type="{REL_TYPE_COMMENTS_EXTENDED}" Target="commentsExtended.xml"/>
                <Relationship Id="rId4" Type="{REL_TYPE_COMMENTS_IDS}" Target="commentsIds.xml"/>
                <Relationship Id="rId5" Type="{REL_TYPE_COMMENTS_EXTENSIBLE}" Target="commentsExtensible.xml"/>
                <Relationship Id="rId6" Type="{REL_TYPE_PEOPLE}" Target="people.xml"/>
            </Relationships>"#
        );
        let doc_xml = format!(
            r#"<w:document xmlns:w="{WML_NS}"><w:body><w:p><w:commentRangeStart w:id="1"/><w:r><w:t>Doc text</w:t></w:r><w:commentRangeEnd w:id="1"/><w:r><w:commentReference w:id="1"/></w:r></w:p></w:body></w:document>"#
        );
        let styles = format!(r#"<w:styles xmlns:w="{WML_NS}"/>"#);
        let comments = format!(
            r#"<w:comments xmlns:w="{WML_NS}" xmlns:w14="{W14_NS}" xmlns:w16se="{W16SE_NS}">
                <w:comment w:id="1" w:author="Alice" w:initials="A" w:date="2026-12-01T08:00:00Z">
                    <w:p w14:paraId="00000011">
                        <w:r><w:t xml:space="preserve">Ping </w:t></w:r>
                        <w16se:mention w16se:userId="bob@example.com" w16se:handle="mailto:bob@example.com"><w:r><w:t>@Bob</w:t></w:r></w16se:mention>
                    </w:p>
                </w:comment>
            </w:comments>"#
        );
        let comments_ext = format!(
            r#"<w15:commentsEx xmlns:w15="{W15_NS}"><w15:commentEx w15:paraId="00000011" w15:done="0"/></w15:commentsEx>"#
        );
        let comments_ids = format!(
            r#"<w16cid:commentsIds xmlns:w16cid="{W16CID_NS}"><w16cid:commentId w16cid:paraId="00000011" w16cid:durableId="77665544"/></w16cid:commentsIds>"#
        );
        let comments_cex = format!(
            r#"<w16cex:commentsExtensible xmlns:w16cex="{W16CEX_NS}">
                <w16cex:commentExtensible w16cex:durableId="77665544" w16cex:dateUtc="2026-12-01T08:00:00Z" w16cex:task="1" w16cex:taskDone="1" w16cex:assignee="Bob" w16cex:assigneeUserId="bob@example.com">
                    <w16cex:reaction w16cex:type="heart" w16cex:author="Carol" w16cex:userId="carol@example.com" w16cex:providerId="None" w16cex:dateUtc="2026-12-01T08:05:00Z"/>
                </w16cex:commentExtensible>
            </w16cex:commentsExtensible>"#
        );
        let people = format!(
            r#"<w15:people xmlns:w15="{W15_NS}"><w15:person w15:author="Alice"><w15:presenceInfo w15:providerId="None" w15:userId="Alice"/></w15:person></w15:people>"#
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
            ("word/comments.xml".to_owned(), comments.as_bytes()),
            (
                "word/commentsExtended.xml".to_owned(),
                comments_ext.as_bytes(),
            ),
            ("word/commentsIds.xml".to_owned(), comments_ids.as_bytes()),
            (
                "word/commentsExtensible.xml".to_owned(),
                comments_cex.as_bytes(),
            ),
            ("word/people.xml".to_owned(), people.as_bytes()),
        ])
        .unwrap();

        let (pkg, _) = OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT).unwrap();
        let summary = list_comments(&pkg).pop().expect("comment 1");
        assert_eq!(summary.durable_id.as_deref(), Some("77665544"));
        assert_eq!(summary.text, "Ping @Bob");
        assert_eq!(summary.mentions.len(), 1);
        assert_eq!(summary.mentions[0].display, "@Bob");
        assert_eq!(
            summary.mentions[0].handle.as_deref(),
            Some("mailto:bob@example.com")
        );
        assert_eq!(summary.mentions[0].utf16_start, 5);
        assert_eq!(summary.mentions[0].utf16_end, 9);
        assert_eq!(
            summary.task.as_ref().map(|t| (t.is_task, t.done, t.assignee.as_deref())),
            Some((true, true, Some("Bob")))
        );
        assert_eq!(summary.reactions.len(), 1);
        assert_eq!(summary.reactions[0].reaction_type, "heart");
        assert_eq!(summary.reactions[0].author, "Carol");

        // Ensure package write + re-parse preserves @mention, task, and reaction cleanly.
        let round_tripped = pkg.to_bytes().unwrap();
        let (pkg2, _) = OoxmlPackage::from_bytes(&round_tripped, &ResourceLimits::DEFAULT).unwrap();
        let summary2 = list_comments(&pkg2).pop().expect("comment 1 round-trip");
        assert_eq!(summary2.mentions, summary.mentions);
        assert_eq!(summary2.task, summary.task);
        assert_eq!(summary2.reactions, summary.reactions);
    }

    #[test]
    fn sync_comments_ids_avoids_orphaned_extensible_durable_id_collision() {
        use crate::namespaces::{
            OPC_CONTENT_TYPES_NS, OPC_RELS_NS, W16CEX_NS, WML_NS,
        };
        use crate::opc::{
            CONTENT_TYPE_COMMENTS_EXTENSIBLE, CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_RELS,
            CONTENT_TYPE_STYLES, REL_TYPE_COMMENTS_EXTENSIBLE, REL_TYPE_OFFICE_DOCUMENT,
            REL_TYPE_STYLES,
        };

        let ct = format!(
            r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}">
                <Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/>
                <Default Extension="xml" ContentType="application/xml"/>
                <Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/>
                <Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/>
                <Override PartName="/word/commentsExtensible.xml" ContentType="{CONTENT_TYPE_COMMENTS_EXTENSIBLE}"/>
            </Types>"#
        );
        let root_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
        );
        let doc_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}">
                <Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/>
                <Relationship Id="rId2" Type="{REL_TYPE_COMMENTS_EXTENSIBLE}" Target="commentsExtensible.xml"/>
            </Relationships>"#
        );
        let doc_xml = format!(
            r#"<w:document xmlns:w="{WML_NS}"><w:body><w:p><w:r><w:t>Hello</w:t></w:r></w:p></w:body></w:document>"#
        );
        let styles = format!(r#"<w:styles xmlns:w="{WML_NS}"/>"#);
        let orphan_cex = format!(
            r#"<w16cex:commentsExtensible xmlns:w16cex="{W16CEX_NS}">
                <w16cex:commentExtensible w16cex:durableId="00000001" w16cex:task="1" w16cex:assignee="Orphan"/>
            </w16cex:commentsExtensible>"#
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
            (
                "word/commentsExtensible.xml".to_owned(),
                orphan_cex.as_bytes(),
            ),
        ])
        .unwrap();
        let (pkg, _) = OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT).unwrap();
        let mut store = TreeDocumentStore::new(pkg);
        let p0 = store.package().main_part().root.children[0]
            .as_element()
            .unwrap()
            .children[0]
            .as_element()
            .unwrap()
            .id;

        store
            .transact([TreeDocOp::CreateComment {
                comment_id: "1".to_owned(),
                para_id: "000000AA".to_owned(),
                author: "Alice".to_owned(),
                initials: "A".to_owned(),
                date: "2026-12-01T10:00:00Z".to_owned(),
                text: "Fresh comment".to_owned(),
                anchor_paragraph_id: p0,
                start: 0,
                end: 5,
            }])
            .unwrap();
        validate_package_invariants(store.package()).expect("orphan collision avoided");
        let comments = list_comments(store.package());
        assert_eq!(comments.len(), 1);
        assert_ne!(
            comments[0].durable_id.as_deref(),
            Some("00000001"),
            "new comment must not collide with orphaned durableId in commentsExtensible.xml"
        );
        assert!(comments[0].task.is_none());
    }

    #[test]
    fn adjacent_mailto_hyperlinks_preserve_individual_mention_displays() {
        use crate::namespaces::{
            OPC_CONTENT_TYPES_NS, OPC_RELS_NS, RELS_NS, W14_NS, WML_NS,
        };
        use crate::opc::{
            CONTENT_TYPE_COMMENTS, CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_RELS,
            CONTENT_TYPE_STYLES, REL_TYPE_COMMENTS, REL_TYPE_HYPERLINK, REL_TYPE_OFFICE_DOCUMENT,
            REL_TYPE_STYLES,
        };

        let ct = format!(
            r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}">
                <Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/>
                <Default Extension="xml" ContentType="application/xml"/>
                <Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/>
                <Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/>
                <Override PartName="/word/comments.xml" ContentType="{CONTENT_TYPE_COMMENTS}"/>
            </Types>"#
        );
        let root_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
        );
        let doc_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}">
                <Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/>
                <Relationship Id="rId2" Type="{REL_TYPE_COMMENTS}" Target="comments.xml"/>
            </Relationships>"#
        );
        let doc_xml = format!(
            r#"<w:document xmlns:w="{WML_NS}"><w:body><w:p><w:commentRangeStart w:id="1"/><w:r><w:t>Hi</w:t></w:r><w:commentRangeEnd w:id="1"/><w:r><w:commentReference w:id="1"/></w:r></w:p></w:body></w:document>"#
        );
        let styles = format!(r#"<w:styles xmlns:w="{WML_NS}"/>"#);
        let comments = format!(
            r#"<w:comments xmlns:w="{WML_NS}" xmlns:w14="{W14_NS}" xmlns:r="{RELS_NS}">
                <w:comment w:id="1" w:author="Alice">
                    <w:p w14:paraId="00000010">
                        <w:hyperlink r:id="rIdM1"><w:r><w:t>@Alice</w:t></w:r></w:hyperlink>
                        <w:hyperlink r:id="rIdM1"><w:r><w:t>@Bob</w:t></w:r></w:hyperlink>
                    </w:p>
                </w:comment>
            </w:comments>"#
        );
        let comments_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rIdM1" Type="{REL_TYPE_HYPERLINK}" Target="mailto:team@example.com" TargetMode="External"/></Relationships>"#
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
            ("word/comments.xml".to_owned(), comments.as_bytes()),
            (
                "word/_rels/comments.xml.rels".to_owned(),
                comments_rels.as_bytes(),
            ),
        ])
        .unwrap();
        let (pkg, _) = OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT).unwrap();
        let listed = list_comments(&pkg);
        assert_eq!(listed[0].mentions.len(), 2);
        assert_eq!(listed[0].mentions[0].display, "@Alice");
        assert_eq!(listed[0].mentions[1].display, "@Bob");
    }
}
