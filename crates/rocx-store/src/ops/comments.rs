//! Comment creation, reply threading, edit, resolution, and deletion primitives.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use rocx_contracts::{NodeId, PartId, sanitize_hyperlink_url};

use crate::errors::StoreRejection;
use crate::namespaces::{PrefixTag, W16CEX_NS, W16CID_NS, W16SE_NS, XmlNamespace};
use crate::opc::{
    CONTENT_TYPE_COMMENTS, CONTENT_TYPE_COMMENTS_EXTENDED, CONTENT_TYPE_COMMENTS_EXTENSIBLE,
    CONTENT_TYPE_COMMENTS_IDS, CONTENT_TYPE_PEOPLE, REL_TYPE_COMMENTS, REL_TYPE_COMMENTS_EXTENDED,
    REL_TYPE_COMMENTS_EXTENSIBLE, REL_TYPE_COMMENTS_IDS, REL_TYPE_HYPERLINK, REL_TYPE_PEOPLE,
    TargetMode,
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

mod comment;
pub(crate) use self::comment::apply_comment_op;
use self::comment::{
    anchor_comment_markers_in_story, append_comment_node, build_comment_paragraphs,
    collect_existing_comment_ids, collect_existing_para_ids_upper, ensure_comments_extended_part,
    ensure_comments_part, ensure_rel_to_part, find_related_part_id, normalize_para_id,
    resolve_ns_prefix, upsert_comment_ex_entry, validate_comment_id, validate_comment_meta_fields,
};

mod delete_comment_thread;
use self::delete_comment_thread::{
    apply_create_comment, apply_delete_comment_thread, apply_edit_comment_text,
    apply_reply_to_comment, apply_set_comment_done, extract_comment_para_id, is_story_xml_part,
    validate_rich_comment_paragraphs, validate_single_line_xml, validate_task_state,
};

mod edit_rich_comment;
use self::edit_rich_comment::{
    apply_add_comment_reaction, apply_create_rich_comment, apply_edit_rich_comment,
    apply_remove_comment_reaction, apply_reply_to_rich_comment, apply_set_comment_task,
    attr_by_local, custom_attr, gc_orphan_comment_hyperlinks, make_custom_elem,
};

mod sync_comments_ids;
use self::sync_comments_ids::{
    allocate_unique_hex_id, apply_extensible_mentions_and_task, apply_extensible_mentions_only,
    remove_reaction_from_extensible, replace_task_on_extensible, sync_comments_metadata_parts,
    update_extensible_entry_for_para, upsert_reaction_on_extensible,
};
pub(crate) use self::sync_comments_ids::{
    collect_active_package_authors, prune_people_if_present, sync_people_for_revision_author,
    sync_people_part,
};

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

#[cfg(test)]
mod tests;
