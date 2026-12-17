//! Clean-room bounded 3-way document combine and merge engine (`base` + `ours` + `theirs`).

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use rocx_contracts::{AuthorIdentity, MergeConflictPolicy, NodeId, PartId};
use rocx_store::{
    CONTENT_TYPE_COMMENTS, CONTENT_TYPE_COMMENTS_EXTENDED, NodeIdAllocator, NodeKind,
    OoxmlAttribute, OoxmlElement, OoxmlNode, OoxmlPackage, OoxmlPart, REL_TYPE_ENDNOTES,
    REL_TYPE_FOOTNOTES, TreePackageStore, XmlNamespace, ensure_part, is_inline_unit_atom,
    is_valid_xml_text, ops::find_element_in_part, part_name_key, read_document_protection,
    remove_part, upsert_settings_element, validate_package_invariants,
};
use serde::{Deserialize, Serialize};

use crate::authoring::{TrackedAuthoringConfig, resolve_timestamp, validate_author_identity};
use crate::comments::{CommentEntry, CommentService};
use crate::compare::{
    BlockKind, ComparableBlock, CompareStats, DiffOp, EmitKind, EmitParaRunCtx, EmittedSpanItem,
    FingerprintCtx, InlineToken, LinkKey, PackageSyncCtx, PropDiffInput, SideCompareCtx,
    SideSyncState, TokenMatchKey, TokenPayload, WmlCtx, alloc_free_num_id, bounded_myers_diff,
    build_body_sect_pr, build_comparable_block, build_diffed_prop_container, build_diffed_tbl_grid,
    build_marked_row, clean_prop_children, clone_fresh_ids, collect_clean_revised_prop_nodes,
    collect_matched_hf_pairs, collect_row_pair_plan, diff_matched_row, elem_fingerprint_with_ctx,
    emit_matched_pair, emit_span_nodes, enable_track_revisions, extract_ppr_sect_pr,
    find_notes_part_id, find_numbering_part_id, find_ppr, flatten_working_package,
    index_notes_by_id, index_numbering_defs, is_rsid_attr, is_separator_note, is_story_xml_part,
    match_non_separator_note, merge_root_bindings, node_fingerprint_with_ctx,
    ordered_grid_col_sigs, pair_hunk_indices, parse_table, prop_change_local, prop_container_kind,
    props_equal_with_ctx, row_cells, row_comparable, sect_pr_signature, semantic_numbering_def_sig,
    sort_prop_children, split_story_blocks, strip_rsid_attrs, sync_numbering_from_revised,
    sync_referenced_notes, sync_styles_from_revised, table_grids_compatible, token_text_slice,
    tokenize_paragraph, wrap_deleted_block, wrap_diff_span_nodes, wrap_inserted_block,
};
use crate::error::ReviewError;
use crate::inventory::RevisionInventory;
use crate::limits::{
    MAX_AUTHOR_NAME_BYTES, MAX_COMPARE_BLOCKS, MAX_COMPARE_TOKENS_PER_PARA, MAX_DIFF_EDIT_STEPS,
    MAX_REVISIONS_PER_DOCUMENT,
};

const MAX_MERGE_DEPTH: usize = 256;

/// Options controlling 3-way document merge attribution, scope, and conflict policy.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MergeOptions {
    /// Policy used to resolve overlapping conflicting edits between `ours` and `theirs`.
    pub conflict_policy: MergeConflictPolicy,
    /// Reviewer identity recorded on revisions originating from `ours` (and convergent edits).
    pub ours_author: AuthorIdentity,
    /// Reviewer identity recorded on revisions originating from `theirs`.
    pub theirs_author: AuthorIdentity,
    /// Optional explicit ISO-8601 UTC timestamp overriding the system clock.
    pub date_override: Option<String>,
    /// When `true`, compare and merge formatting (`rPr`, `pPr`, table/section properties).
    pub compare_formatting: bool,
    /// When `true`, align and merge tables row-by-row and cell-by-cell.
    pub compare_tables: bool,
    /// When `true`, merge matched header and footer stories.
    pub compare_headers_footers: bool,
    /// When `true`, merge matched footnotes and endnotes stories.
    pub compare_notes: bool,
    /// When `true`, merge threaded comments across `base`, `ours`, and `theirs`.
    pub merge_comments: bool,
}

impl Default for MergeOptions {
    fn default() -> Self {
        Self {
            conflict_policy: MergeConflictPolicy::KeepBothAsTracked,
            ours_author: AuthorIdentity {
                name: "Ours".to_owned(),
                initials: "O".to_owned(),
            },
            theirs_author: AuthorIdentity {
                name: "Theirs".to_owned(),
                initials: "T".to_owned(),
            },
            date_override: None,
            compare_formatting: true,
            compare_tables: true,
            compare_headers_footers: true,
            compare_notes: true,
            merge_comments: true,
        }
    }
}

/// Summary statistics recorded during [`merge_packages`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct MergeStats {
    /// Number of whole blocks inserted from `ours` (including deduplicated convergent blocks).
    pub ours_inserted_blocks: usize,
    /// Number of whole blocks inserted from `theirs`.
    pub theirs_inserted_blocks: usize,
    /// Number of whole blocks deleted by `ours` (including convergent deletions).
    pub ours_deleted_blocks: usize,
    /// Number of whole blocks deleted by `theirs`.
    pub theirs_deleted_blocks: usize,
    /// Number of matched paragraphs containing inline text or property revisions.
    pub modified_paragraphs: usize,
    /// Number of matched tables containing row, cell, or property revisions.
    pub modified_tables: usize,
    /// Number of overlapping conflicts encountered and resolved under `conflict_policy`.
    pub conflict_count: usize,
    /// Number of distinct comments merged from `ours` and `theirs`.
    pub merged_comments: usize,
}

/// Result produced by [`merge_packages`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MergeOutcome {
    /// Combined `.docx` package containing tracked redlines, merged comments, and `<w:trackRevisions/>`.
    pub package: OoxmlPackage,
    /// Quantitative summary of merged changes, conflicts, and comments.
    pub stats: MergeStats,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum SourceSide {
    Base,
    Ours,
    Theirs,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum EditSide {
    Ours,
    Theirs,
}

impl EditSide {
    fn as_source(self) -> SourceSide {
        match self {
            Self::Ours => SourceSide::Ours,
            Self::Theirs => SourceSide::Theirs,
        }
    }
}

#[derive(Debug, Clone)]
struct ExtractedCommentThread {
    root: CommentEntry,
    replies: Vec<CommentEntry>,
    done: bool,
    part_id: PartId,
    para_node_id: NodeId,
    start: usize,
    end: usize,
}

#[derive(Debug, Clone)]
struct PendingConflictComment {
    part_id: PartId,
    para_id: NodeId,
    start: usize,
    end: usize,
    detail: Option<String>,
}

#[derive(Clone, Copy)]
struct MergeStoryParts<'a> {
    out_part: &'a PartId,
    ours_part: &'a PartId,
    theirs_part: &'a PartId,
    builder: &'a WmlCtx,
}

struct StoryEmitSink<'a> {
    story: MergeStoryParts<'a>,
    alloc: &'a mut NodeIdAllocator,
    out: &'a mut Vec<OoxmlNode>,
}

struct SideBlocks<'a> {
    ours: &'a [ComparableBlock],
    theirs: &'a [ComparableBlock],
}

struct ParaEmitState<'a> {
    story: MergeStoryParts<'a>,
    alloc: &'a mut NodeIdAllocator,
    children: &'a mut Vec<OoxmlNode>,
    live_cursor: &'a mut usize,
    para_conflicts: &'a mut Vec<(usize, usize)>,
}

struct ThreeWayPropInput<'a> {
    local: &'a str,
    base: Option<&'a OoxmlElement>,
    ours: Option<&'a OoxmlElement>,
    theirs: Option<&'a OoxmlElement>,
    live_sect_pr: Option<Arc<OoxmlElement>>,
}

struct SidePropInput<'a> {
    local: &'a str,
    orig: Option<&'a OoxmlElement>,
    rev: Option<&'a OoxmlElement>,
    live_sect_pr: Option<Arc<OoxmlElement>>,
}

struct MergeContext {
    out_pkg: OoxmlPackage,
    ours: SideSyncState,
    theirs: SideSyncState,
    ours_author: String,
    theirs_author: String,
    date: String,
    next_rev_id: i64,
    rev_count: usize,
    opts: MergeOptions,
    stats: MergeStats,
    pending_conflicts: Vec<PendingConflictComment>,
    pending_prop_conflict_props: BTreeSet<String>,
    anchor_map: BTreeMap<(SourceSide, PartId, NodeId), (PartId, NodeId)>,
    fallback_first_para: BTreeMap<PartId, NodeId>,
}

impl MergeContext {
    fn author_for(&self, side: EditSide) -> &str {
        match side {
            EditSide::Ours => &self.ours_author,
            EditSide::Theirs => &self.theirs_author,
        }
    }

    fn base_fp_ctx<'a>(&'a self, part_id: &'a PartId) -> FingerprintCtx<'a> {
        FingerprintCtx {
            pkg: &self.out_pkg,
            part_id,
            hf_alias: None,
            num_id_remap: None,
            note_id_remap: None,
        }
    }

    fn side_fp_ctx<'a>(&'a self, side: EditSide, part_id: &'a PartId) -> FingerprintCtx<'a> {
        match side {
            EditSide::Ours => self.ours.fp_ctx(part_id),
            EditSide::Theirs => self.theirs.fp_ctx(part_id),
        }
    }

    fn sync_ctx(&mut self, side: EditSide) -> PackageSyncCtx<'_> {
        match side {
            EditSide::Ours => PackageSyncCtx {
                out_pkg: &mut self.out_pkg,
                side: &mut self.ours,
            },
            EditSide::Theirs => PackageSyncCtx {
                out_pkg: &mut self.out_pkg,
                side: &mut self.theirs,
            },
        }
    }

    fn alloc_rev_id(&mut self) -> Result<String, ReviewError> {
        if self.rev_count >= MAX_REVISIONS_PER_DOCUMENT {
            return Err(ReviewError::ResourceLimitExceeded(format!(
                "merge output exceeds {MAX_REVISIONS_PER_DOCUMENT} revisions"
            )));
        }
        self.rev_count += 1;
        let id = self.next_rev_id;
        self.next_rev_id = self
            .next_rev_id
            .checked_add(1)
            .ok_or_else(|| ReviewError::ResourceLimitExceeded("revision ID overflow".into()))?;
        Ok(id.to_string())
    }

    fn run_side_emit<T, F>(&mut self, side: EditSide, f: F) -> Result<T, ReviewError>
    where
        F: FnOnce(&mut SideCompareCtx<'_>) -> Result<T, ReviewError>,
    {
        let mut side_stats = CompareStats::default();
        let author = match side {
            EditSide::Ours => self.ours_author.as_str(),
            EditSide::Theirs => self.theirs_author.as_str(),
        };
        let sync_side = match side {
            EditSide::Ours => &mut self.ours,
            EditSide::Theirs => &mut self.theirs,
        };
        let result = {
            let mut sctx = SideCompareCtx {
                author,
                date: &self.date,
                next_rev_id: &mut self.next_rev_id,
                rev_count: &mut self.rev_count,
                compare_formatting: self.opts.compare_formatting,
                compare_tables: self.opts.compare_tables,
                stats: &mut side_stats,
                out_pkg: &mut self.out_pkg,
                side: sync_side,
            };
            f(&mut sctx)?
        };
        self.record_side_stats(side, side_stats);
        Ok(result)
    }

    fn record_side_stats(&mut self, side: EditSide, side_stats: CompareStats) {
        match side {
            EditSide::Ours => {
                self.stats.ours_inserted_blocks += side_stats.inserted_blocks;
                self.stats.ours_deleted_blocks += side_stats.deleted_blocks;
            }
            EditSide::Theirs => {
                self.stats.theirs_inserted_blocks += side_stats.inserted_blocks;
                self.stats.theirs_deleted_blocks += side_stats.deleted_blocks;
            }
        }
        self.stats.modified_paragraphs += side_stats.modified_paragraphs;
        self.stats.modified_tables += side_stats.modified_tables;
    }

    fn record_anchor(
        &mut self,
        side: SourceSide,
        src_part: &PartId,
        src_id: NodeId,
        dst_part: &PartId,
        dst_id: NodeId,
    ) {
        self.anchor_map
            .insert((side, src_part.clone(), src_id), (dst_part.clone(), dst_id));
        self.fallback_first_para
            .entry(dst_part.clone())
            .or_insert(dst_id);
    }

    fn record_conflict_comment(
        &mut self,
        part_id: &PartId,
        para_id: NodeId,
        start: usize,
        end: usize,
    ) {
        self.record_conflict_comment_with_detail(part_id, para_id, start, end, None);
    }

    fn record_conflict_comment_with_detail(
        &mut self,
        part_id: &PartId,
        para_id: NodeId,
        start: usize,
        end: usize,
        detail: Option<String>,
    ) {
        if self.opts.conflict_policy == MergeConflictPolicy::KeepBothAsTracked {
            self.pending_conflicts.push(PendingConflictComment {
                part_id: part_id.clone(),
                para_id,
                start,
                end,
                detail,
            });
        }
    }

    fn record_prop_conflict_comment(
        &mut self,
        part_id: &PartId,
        para_id: NodeId,
        start: usize,
        end: usize,
    ) {
        let props = std::mem::take(&mut self.pending_prop_conflict_props);
        let detail = if props.is_empty() {
            None
        } else {
            let list: Vec<&str> = props.iter().map(String::as_str).collect();
            Some(format!(
                "{} (formatting: {})",
                self.conflict_comment_text(),
                list.join(", ")
            ))
        };
        self.record_conflict_comment_with_detail(part_id, para_id, start, end, detail);
    }

    fn conflict_comment_text(&self) -> String {
        format!(
            "Merge conflict between {} and {}",
            self.ours_author, self.theirs_author
        )
    }
}

mod merge_packages;
pub use self::merge_packages::merge_packages;
use self::merge_packages::{elem_utf16_len, is_skipped_comment_anchor_elem};

mod merge_operations;
use self::merge_operations::{merge_block_slices, merge_matched_hf_stories, merge_matched_notes};

mod block;
use self::block::{
    advance_side_cursor_over_cluster, collect_token_edit_spans, emit_merged_base_block,
    emit_side_deleted_block, emit_side_inserted_block, emit_whole_block_replace_conflict,
    find_first_para_id_in_node, record_block_anchors, spans_overlap,
};

mod merge_paragraph_three;
use self::merge_paragraph_three::{
    group_prop_nodes_by_key, merge_paragraph_three_way, merge_prop_container,
};

mod merge_table_three_way;
use self::merge_table_three_way::{merge_both_changed_props, merge_table_three_way};

mod merged_base_row;
use self::merged_base_row::{
    apply_comments_and_conflicts, emit_marked_side_row, emit_merged_base_row,
};

type NoteIdRemap = BTreeMap<(String, String), String>;

#[derive(Default)]
struct ParaAnchorScanner {
    starts: BTreeMap<String, usize>,
    ends: BTreeMap<String, usize>,
    refs: BTreeMap<String, usize>,
}

impl ParaAnchorScanner {
    fn walk(&mut self, children: &[OoxmlNode], cursor: &mut usize, depth: usize) {
        if depth > MAX_MERGE_DEPTH {
            return;
        }
        for child in children {
            let Some(ce) = child.as_element() else {
                continue;
            };
            if ce.kind == NodeKind::CommentRangeStart || ce.is_wml("commentRangeStart") {
                if let Some(id) = ce.wml_attr("id") {
                    self.starts.entry(id.to_owned()).or_insert(*cursor);
                }
                continue;
            }
            if ce.kind == NodeKind::CommentRangeEnd || ce.is_wml("commentRangeEnd") {
                if let Some(id) = ce.wml_attr("id") {
                    self.ends.insert(id.to_owned(), *cursor);
                }
                continue;
            }
            if ce.kind == NodeKind::CommentReference || ce.is_wml("commentReference") {
                if let Some(id) = ce.wml_attr("id") {
                    self.refs.entry(id.to_owned()).or_insert(*cursor);
                }
                continue;
            }
            if is_skipped_comment_anchor_elem(ce) {
                continue;
            }
            if ce.kind == NodeKind::Run
                || ce.is_wml("r")
                || ce.kind == NodeKind::Hyperlink
                || ce.is_wml("hyperlink")
                || ce.kind == NodeKind::FldSimple
            {
                self.walk(&ce.children, cursor, depth + 1);
                continue;
            }
            *cursor += elem_utf16_len(ce, depth + 1);
        }
    }
}

// ---------------------------------------------------------------------------
// 3-way block alignment & emission
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BaseBlockStatus {
    Unchanged(usize),
    Modified(usize),
    Deleted,
}

struct SideBlockPlan {
    mapping: Vec<BaseBlockStatus>,
    inserts: Vec<Vec<usize>>,
}

// ---------------------------------------------------------------------------
// 3-way inline paragraph merge & 3-way property merge
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy)]
struct TokenEditSpan {
    b_start: usize,
    b_end: usize,
    side_end: usize,
}

#[derive(Debug, Clone, Copy)]
struct TaggedEditSpan {
    side: EditSide,
    span: TokenEditSpan,
}

struct InlineCluster {
    cb_start: usize,
    cb_end: usize,
    co_start: usize,
    co_end: usize,
    ct_start: usize,
    ct_end: usize,
    has_ours: bool,
    has_theirs: bool,
}

struct SectPrCtx<'a> {
    pkg: &'a OoxmlPackage,
    part: &'a PartId,
    sp: Option<&'a OoxmlElement>,
    hf: Option<&'a BTreeMap<PartId, PartId>>,
}

// ---------------------------------------------------------------------------
// Finalizing merged comments & conflict annotations via CommentService
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct ThreadDedupKey {
    part_id: PartId,
    para_id: NodeId,
    author: String,
    text: String,
}

#[derive(Debug, Clone)]
struct ResolvedThread {
    key: ThreadDedupKey,
    orig_para_id: Option<String>,
    root: CommentEntry,
    replies: Vec<CommentEntry>,
    done: bool,
    start: usize,
    end: usize,
}

struct MergedThreadPlan {
    thread: ResolvedThread,
    added_count: usize,
}

#[cfg(test)]
mod tests;
