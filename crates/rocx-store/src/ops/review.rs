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

mod review_op;
pub(crate) use self::review_op::apply_review_op;
use self::review_op::{
    clean_rpr_snapshot_children, clone_text_children, convert_run_to_deleted,
    flush_pending_del_runs, is_del_or_movefrom_wrapper, is_inline_descent_wrapper,
    is_ins_or_moveto_wrapper, preserved_xml_space_attrs, update_field_depth_run,
};

mod tracked;
use self::tracked::{
    apply_delete_tracked_range, apply_join_paragraphs_tracked, apply_set_run_properties_tracked,
    apply_split_paragraph_tracked, clean_ppr_snapshot_children, filter_prior_without_pr_change,
    replace_leading_pr,
};

mod paragraph_properties_tracked;
use self::paragraph_properties_tracked::{
    apply_set_paragraph_properties_tracked, collect_hoisted_comment_markers, is_matching_id,
    is_range_marker_elem, resolve_ppr_node, resolve_pr_change_in_container, resolve_tc_pr_node,
    resolve_tr_pr_node, restore_deleted_leaf_in_node, restore_unwrapped_deleted_leaves_in_elem,
};

mod element_revisions;
use self::element_revisions::{
    is_story_xml_part, remove_cells_from_table, resolve_element_revisions,
};

mod move_nodes;
pub(crate) use self::move_nodes::accept_all_revisions_in_part;
use self::move_nodes::{
    apply_accept_or_reject_revisions, apply_move_tracked_range, cell_is_tracked_deleted,
    convert_paragraph_runs_to_del, insert_nodes_into_children, require_table_editable_for_tracked,
    row_is_tracked_deleted, sequential_meta, wrap_paragraph_runs_in_rev,
};

mod cell;
use self::cell::{
    apply_delete_table_cell_tracked, apply_delete_table_row_tracked,
    apply_insert_table_cell_tracked, apply_insert_table_row_tracked, attach_cell_merge_elem,
    attach_tc_pr_change, build_merged_anchor_blocks, convert_cell_paragraphs_to_del,
    convert_cell_paragraphs_to_del_with_marks,
};

mod merge_table_cells_tracked;
use self::merge_table_cells_tracked::{
    apply_merge_table_cells_tracked, apply_set_table_cell_properties_tracked,
    apply_set_table_column_widths_tracked, apply_set_table_properties_tracked,
    apply_set_table_row_properties_tracked,
};

struct TrackedDelCtx<'a> {
    meta: &'a RevisionMeta,
    builder: &'a WmlBuilder,
    alloc: &'a mut NodeIdAllocator,
    created: &'a mut Vec<NodeId>,
    deleted: &'a mut Vec<NodeId>,
}

struct TrackedParagraphPropsInput<'a> {
    target_part: &'a PartId,
    paragraph_id: NodeId,
    properties: &'a [OoxmlProperty],
    suppress_line_numbers: Option<bool>,
    meta: &'a RevisionMeta,
}

#[derive(Clone, Copy)]
pub(crate) enum RevisionSelection<'a> {
    Ids(&'a BTreeSet<String>),
    All,
}

struct PrResolveOpts<'a> {
    container_local: &'a str,
    target_ids: RevisionSelection<'a>,
    accept: bool,
    prior_changed: bool,
}

struct TrPrResolveOut {
    resolved: Option<Arc<OoxmlElement>>,
    changed: bool,
    delete_row: bool,
    unwrap_deleted_leaves: bool,
}

struct TcPrResolveOut {
    resolved: Option<Arc<OoxmlElement>>,
    changed: bool,
    delete_cell: bool,
    unwrap_deleted_leaves: bool,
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

struct ElementResolveOut {
    nodes: Vec<OoxmlNode>,
    changed: bool,
    merge_with_next: bool,
    delete_row: bool,
    delete_cell: bool,
    unwrap_deleted_leaves: bool,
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

struct MoveReplaceCtx<'a> {
    replacement: &'a [OoxmlNode],
    inserted: bool,
    deleted: &'a mut Vec<NodeId>,
}

struct TrackedContCellSpec {
    prior_vmerge: Option<VMergeKind>,
    old_col_span: usize,
    span_cols: usize,
    merged_w: i32,
}

#[cfg(test)]
mod tests;
