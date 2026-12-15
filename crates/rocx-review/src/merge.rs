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

/// Performs a deterministic 3-way merge of `ours` and `theirs` relative to `base` without mutating
/// any input package, preserving reviewer attributions, deduplicating convergent edits, resolving
/// conflicts per `opts.conflict_policy`, and enabling `<w:trackRevisions/>`.
pub fn merge_packages(
    base: &OoxmlPackage,
    ours: &OoxmlPackage,
    theirs: &OoxmlPackage,
    opts: &MergeOptions,
) -> Result<MergeOutcome, ReviewError> {
    validate_author_identity(&opts.ours_author)?;
    validate_author_identity(&opts.theirs_author)?;
    let date = resolve_timestamp(opts.date_override.as_deref())?;

    let mut base_flat = flatten_working_package(base)?;
    let mut ours_flat = flatten_working_package(ours)?;
    let mut theirs_flat = flatten_working_package(theirs)?;

    let base_comments = extract_package_comments(&base_flat)?;
    let ours_comments = extract_package_comments(&ours_flat)?;
    let theirs_comments = extract_package_comments(&theirs_flat)?;

    strip_comment_markup_from_pkg(&mut base_flat)?;
    strip_comment_markup_from_pkg(&mut ours_flat)?;
    strip_comment_markup_from_pkg(&mut theirs_flat)?;

    if read_document_protection(&base_flat).enforced {
        upsert_settings_element(&mut base_flat, "documentProtection", None)?;
    }

    let (ours_hf, ours_hf_map) = pair_hf_maps(&base_flat, &ours_flat);
    let (theirs_hf, theirs_hf_map) = pair_hf_maps(&base_flat, &theirs_flat);
    let (ours_num_remap, theirs_num_remap) =
        build_three_way_num_id_remaps(&base_flat, &ours_flat, &theirs_flat);
    let (ours_note_remap, theirs_note_remap) =
        build_three_way_note_id_remaps(&base_flat, &ours_flat, &theirs_flat);
    let next_rev_id = rocx_store::allocate_next_revision_id(&base_flat)?;

    let mut ctx = MergeContext {
        out_pkg: base_flat,
        ours: SideSyncState {
            rev_flat: ours_flat,
            used_styles: BTreeSet::new(),
            used_num_ids: BTreeSet::new(),
            rev_num_id_remap: ours_num_remap,
            used_note_refs: BTreeMap::new(),
            note_id_remap: ours_note_remap,
            remapped_raw_parts: BTreeMap::new(),
            matched_hf_rev_to_out: ours_hf_map,
            remapped_hf_parts: BTreeMap::new(),
        },
        theirs: SideSyncState {
            rev_flat: theirs_flat,
            used_styles: BTreeSet::new(),
            used_num_ids: BTreeSet::new(),
            rev_num_id_remap: theirs_num_remap,
            used_note_refs: BTreeMap::new(),
            note_id_remap: theirs_note_remap,
            remapped_raw_parts: BTreeMap::new(),
            matched_hf_rev_to_out: theirs_hf_map,
            remapped_hf_parts: BTreeMap::new(),
        },
        ours_author: opts.ours_author.name.clone(),
        theirs_author: opts.theirs_author.name.clone(),
        date,
        next_rev_id,
        rev_count: 0,
        opts: opts.clone(),
        stats: MergeStats::default(),
        pending_conflicts: Vec::new(),
        pending_prop_conflict_props: BTreeSet::new(),
        anchor_map: BTreeMap::new(),
        fallback_first_para: BTreeMap::new(),
    };

    merge_body_part(&mut ctx)?;
    if opts.compare_headers_footers {
        merge_matched_hf_stories(&mut ctx, &ours_hf, &theirs_hf)?;
    }
    if opts.compare_notes {
        merge_matched_notes(&mut ctx)?;
    }

    sync_side_dependencies(&mut ctx, EditSide::Ours)?;
    sync_side_dependencies(&mut ctx, EditSide::Theirs)?;
    enable_track_revisions(&mut ctx.out_pkg)?;

    let merged_comments =
        apply_comments_and_conflicts(&mut ctx, &base_comments, &ours_comments, &theirs_comments)?;
    ctx.stats.merged_comments = merged_comments;

    validate_package_invariants(&ctx.out_pkg)?;
    let _ = RevisionInventory::scan(&ctx.out_pkg)?;

    Ok(MergeOutcome {
        package: ctx.out_pkg,
        stats: ctx.stats,
    })
}

fn pair_hf_maps(
    base_pkg: &OoxmlPackage,
    side_pkg: &OoxmlPackage,
) -> (Vec<(PartId, PartId)>, BTreeMap<PartId, PartId>) {
    let pairs = collect_matched_hf_pairs(base_pkg, side_pkg);
    let mut map = BTreeMap::new();
    for (orig_pid, rev_pid) in &pairs {
        map.insert(rev_pid.clone(), orig_pid.clone());
    }
    (pairs, map)
}

fn sync_side_dependencies(ctx: &mut MergeContext, side: EditSide) -> Result<(), ReviewError> {
    let mut sync = ctx.sync_ctx(side);
    sync_referenced_notes(&mut sync)?;
    for _ in 0..2 {
        let prev_styles = sync.side.used_styles.len();
        let prev_nums = sync.side.used_num_ids.len();
        sync_styles_from_revised(&mut sync)?;
        sync_numbering_from_revised(&mut sync)?;
        if sync.side.used_styles.len() == prev_styles && sync.side.used_num_ids.len() == prev_nums {
            break;
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// 3-way numbering and note ID collision remapping
// ---------------------------------------------------------------------------

fn load_numbering_maps(
    pkg: &OoxmlPackage,
) -> (
    BTreeMap<String, Arc<OoxmlElement>>,
    BTreeMap<String, Arc<OoxmlElement>>,
) {
    let Some(pid) = find_numbering_part_id(pkg) else {
        return (BTreeMap::new(), BTreeMap::new());
    };
    let Some(part) = pkg.part(&pid) else {
        return (BTreeMap::new(), BTreeMap::new());
    };
    index_numbering_defs(part)
}

fn build_three_way_num_id_remaps(
    base: &OoxmlPackage,
    ours: &OoxmlPackage,
    theirs: &OoxmlPackage,
) -> (BTreeMap<String, String>, BTreeMap<String, String>) {
    let (base_nums, base_abs) = load_numbering_maps(base);
    let (ours_nums, ours_abs) = load_numbering_maps(ours);
    let (theirs_nums, theirs_abs) = load_numbering_maps(theirs);

    let mut reserved: BTreeSet<String> = base_nums.keys().cloned().collect();
    reserved.extend(ours_nums.keys().cloned());
    reserved.extend(theirs_nums.keys().cloned());

    let mut effective_sigs: BTreeMap<String, String> = base_nums
        .iter()
        .map(|(nid, el)| (nid.clone(), semantic_numbering_def_sig(el, &base_abs)))
        .collect();

    let mut ours_remap = BTreeMap::new();
    for (nid, el) in &ours_nums {
        let sig = semantic_numbering_def_sig(el, &ours_abs);
        if let Some(existing_sig) = effective_sigs.get(nid)
            && *existing_sig != sig
        {
            let fresh = alloc_free_num_id(&reserved);
            reserved.insert(fresh.clone());
            effective_sigs.insert(fresh.clone(), sig);
            ours_remap.insert(nid.clone(), fresh);
        } else {
            effective_sigs.entry(nid.clone()).or_insert(sig);
        }
    }

    let mut theirs_remap = BTreeMap::new();
    for (nid, el) in &theirs_nums {
        let sig = semantic_numbering_def_sig(el, &theirs_abs);
        if let Some(existing_sig) = effective_sigs.get(nid)
            && *existing_sig != sig
        {
            if let Some((matching_id, _)) = effective_sigs
                .iter()
                .find(|(k, v)| **v == sig && !base_nums.contains_key(*k))
            {
                theirs_remap.insert(nid.clone(), matching_id.clone());
            } else {
                let fresh = alloc_free_num_id(&reserved);
                reserved.insert(fresh.clone());
                effective_sigs.insert(fresh.clone(), sig);
                theirs_remap.insert(nid.clone(), fresh);
            }
        } else {
            effective_sigs.entry(nid.clone()).or_insert(sig);
        }
    }

    (ours_remap, theirs_remap)
}

fn load_notes_map(
    pkg: &OoxmlPackage,
    rel_type: &str,
    default_path: &str,
) -> BTreeMap<String, String> {
    let Some(pid) = find_notes_part_id(pkg, rel_type, default_path) else {
        return BTreeMap::new();
    };
    let Some(part) = pkg.part(&pid) else {
        return BTreeMap::new();
    };
    let (by_id, _) = index_notes_by_id(part);
    by_id
        .into_iter()
        .map(|(id, el)| (id, elem_fingerprint_with_ctx(&el, 0, None)))
        .collect()
}

type NoteIdRemap = BTreeMap<(String, String), String>;

fn build_three_way_note_id_remaps(
    base: &OoxmlPackage,
    ours: &OoxmlPackage,
    theirs: &OoxmlPackage,
) -> (NoteIdRemap, NoteIdRemap) {
    let ours_remap = BTreeMap::new();
    let mut theirs_remap = BTreeMap::new();
    for (ref_local, rel_type, default_path) in [
        (
            "footnoteReference",
            REL_TYPE_FOOTNOTES,
            "word/footnotes.xml",
        ),
        ("endnoteReference", REL_TYPE_ENDNOTES, "word/endnotes.xml"),
    ] {
        let base_notes = load_notes_map(base, rel_type, default_path);
        let ours_notes = load_notes_map(ours, rel_type, default_path);
        let theirs_notes = load_notes_map(theirs, rel_type, default_path);
        let mut reserved: BTreeSet<String> = base_notes.keys().cloned().collect();
        reserved.extend(ours_notes.keys().cloned());
        reserved.extend(theirs_notes.keys().cloned());

        for (tid, tsig) in &theirs_notes {
            if !base_notes.contains_key(tid)
                && let Some(osig) = ours_notes.get(tid)
                && osig != tsig
            {
                let fresh = alloc_free_num_id(&reserved);
                reserved.insert(fresh.clone());
                theirs_remap.insert((ref_local.to_owned(), tid.clone()), fresh);
            }
        }
    }
    (ours_remap, theirs_remap)
}

// ---------------------------------------------------------------------------
// Comment extraction, stripping, deduplication, and attachment
// ---------------------------------------------------------------------------

fn elem_utf16_len(elem: &OoxmlElement, depth: usize) -> usize {
    if depth > MAX_MERGE_DEPTH || is_skipped_comment_anchor_elem(elem) {
        return 0;
    }
    if elem.kind == NodeKind::Text || elem.is_wml("t") {
        return elem
            .children
            .iter()
            .filter_map(OoxmlNode::as_text)
            .map(|t| t.value.encode_utf16().count())
            .sum();
    }
    if is_inline_unit_atom(elem) {
        return 1;
    }
    if elem.kind == NodeKind::ContentControl || elem.is_wml("sdt") {
        if let Some(content) = elem
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|c| c.kind == NodeKind::ContentControlContent || c.is_wml("sdtContent"))
        {
            return content
                .children
                .iter()
                .filter_map(OoxmlNode::as_element)
                .map(|c| elem_utf16_len(c, depth + 1))
                .sum();
        }
        return 0;
    }
    if elem.kind == NodeKind::Run
        || elem.is_wml("r")
        || elem.kind == NodeKind::Hyperlink
        || elem.is_wml("hyperlink")
        || elem.kind == NodeKind::FldSimple
        || elem.kind == NodeKind::RevisionInsert
        || elem.kind == NodeKind::RevisionMoveTo
        || (elem.kind == NodeKind::Generic
            && elem.namespace == XmlNamespace::Wml
            && matches!(
                elem.local_name.as_ref(),
                "ins" | "moveTo" | "smartTag" | "customXml"
            ))
    {
        return elem
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .map(|c| elem_utf16_len(c, depth + 1))
            .sum();
    }
    0
}

fn is_skipped_comment_anchor_elem(elem: &OoxmlElement) -> bool {
    matches!(
        elem.kind,
        NodeKind::ParagraphProperties
            | NodeKind::RunProperties
            | NodeKind::BookmarkStart
            | NodeKind::BookmarkEnd
            | NodeKind::CommentRangeStart
            | NodeKind::CommentRangeEnd
            | NodeKind::CommentReference
            | NodeKind::RevisionDelete
            | NodeKind::RevisionMoveFrom
            | NodeKind::MoveFromRangeStart
            | NodeKind::MoveFromRangeEnd
            | NodeKind::MoveToRangeStart
            | NodeKind::MoveToRangeEnd
    ) || elem.kind.is_range_marker_kind()
        || (elem.namespace == XmlNamespace::Wml
            && matches!(
                elem.local_name.as_ref(),
                "pPr" | "rPr" | "del" | "moveFrom" | "proofErr"
            ))
}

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

fn scan_story_comment_anchors(
    elem: &OoxmlElement,
    part_id: &PartId,
    anchors: &mut BTreeMap<String, (PartId, NodeId, usize, usize)>,
    first_para: &mut Option<NodeId>,
    depth: usize,
) {
    if depth > MAX_MERGE_DEPTH {
        return;
    }
    if elem.kind == NodeKind::Paragraph || elem.is_wml("p") {
        if first_para.is_none() {
            *first_para = Some(elem.id);
        }
        let mut scanner = ParaAnchorScanner::default();
        let mut cursor = 0usize;
        scanner.walk(&elem.children, &mut cursor, 0);
        for (cid, start) in scanner.starts {
            let end = scanner.ends.get(&cid).copied().unwrap_or(start).max(start);
            anchors
                .entry(cid)
                .or_insert_with(|| (part_id.clone(), elem.id, start, end));
        }
        for (cid, pos) in scanner.refs {
            anchors
                .entry(cid)
                .or_insert_with(|| (part_id.clone(), elem.id, pos, pos));
        }
        return;
    }
    for child in &elem.children {
        if let Some(ce) = child.as_element() {
            scan_story_comment_anchors(ce, part_id, anchors, first_para, depth + 1);
        }
    }
}

fn extract_package_comments(
    pkg: &OoxmlPackage,
) -> Result<Vec<ExtractedCommentThread>, ReviewError> {
    let threads = CommentService::list_threads(pkg, None)?;
    if threads.is_empty() {
        return Ok(Vec::new());
    }
    let mut anchors = BTreeMap::new();
    let mut first_paras: BTreeMap<PartId, NodeId> = BTreeMap::new();
    for (part_id, part) in pkg.parts() {
        if is_story_xml_part(part) {
            let mut first_para = None;
            scan_story_comment_anchors(&part.root, part_id, &mut anchors, &mut first_para, 0);
            if let Some(fp) = first_para {
                first_paras.insert(part_id.clone(), fp);
            }
        }
    }

    let main_id = pkg.main_part_id();
    let mut out = Vec::with_capacity(threads.len());
    for thread in threads {
        let fallback_part = thread
            .anchored_part
            .clone()
            .unwrap_or_else(|| main_id.clone());
        let (part_id, para_node_id, start, end) = match anchors.get(&thread.root.id) {
            Some((pid, nid, s, e)) => (pid.clone(), *nid, *s, *e),
            None => {
                let Some(nid) = first_paras
                    .get(&fallback_part)
                    .or_else(|| first_paras.get(main_id))
                    .copied()
                else {
                    continue;
                };
                (fallback_part, nid, 0, 0)
            }
        };
        out.push(ExtractedCommentThread {
            root: thread.root,
            replies: thread.replies,
            done: thread.done,
            part_id,
            para_node_id,
            start,
            end,
        });
    }
    Ok(out)
}

fn strip_comment_nodes_preserving_ids(
    elem: &Arc<OoxmlElement>,
    depth: usize,
) -> (Option<Arc<OoxmlElement>>, bool) {
    if depth > MAX_MERGE_DEPTH {
        return (Some(Arc::clone(elem)), false);
    }
    if matches!(
        elem.kind,
        NodeKind::CommentRangeStart | NodeKind::CommentRangeEnd | NodeKind::CommentReference
    ) || (elem.namespace == XmlNamespace::Wml
        && matches!(
            elem.local_name.as_ref(),
            "commentRangeStart" | "commentRangeEnd" | "commentReference"
        ))
    {
        return (
            None,
            elem.kind == NodeKind::CommentReference || elem.is_wml("commentReference"),
        );
    }

    let mut changed = false;
    let mut lost_ref = false;
    let mut next_children = Vec::with_capacity(elem.children.len());
    for child in &elem.children {
        let Some(ce) = child.as_element() else {
            next_children.push(child.clone());
            continue;
        };
        let (kept, sub_lost_ref) = strip_comment_nodes_preserving_ids(ce, depth + 1);
        if sub_lost_ref {
            lost_ref = true;
        }
        match kept {
            Some(k) => {
                if !Arc::ptr_eq(&k, ce) {
                    changed = true;
                }
                next_children.push(OoxmlNode::Element(k));
            }
            None => {
                changed = true;
            }
        }
    }

    if !changed {
        return (Some(Arc::clone(elem)), false);
    }
    let is_run = elem.kind == NodeKind::Run || elem.is_wml("r");
    let has_run_payload = next_children.iter().any(|n| match n {
        OoxmlNode::Text(_) => true,
        OoxmlNode::Element(e) => !(e.kind == NodeKind::RunProperties || e.is_wml("rPr")),
    });
    if lost_ref && is_run && !has_run_payload {
        return (None, false);
    }
    (Some(elem.with_children(next_children)), false)
}

fn find_comments_ext_part_ids(pkg: &OoxmlPackage) -> Vec<PartId> {
    pkg.parts()
        .iter()
        .filter(|(pid, part)| {
            let key = part_name_key(pid.as_str());
            key == "word/comments.xml"
                || key == "word/commentsextended.xml"
                || part.root.kind == NodeKind::Comments
                || (part.root.namespace == XmlNamespace::W15
                    && part.root.local_name.as_ref() == "commentsEx")
                || part.content_type == CONTENT_TYPE_COMMENTS
                || part.content_type == CONTENT_TYPE_COMMENTS_EXTENDED
        })
        .map(|(pid, _)| pid.clone())
        .collect()
}

fn strip_comment_markup_from_pkg(pkg: &mut OoxmlPackage) -> Result<(), ReviewError> {
    let story_ids: Vec<PartId> = pkg
        .parts()
        .values()
        .filter(|p| is_story_xml_part(p))
        .map(|p| p.part_id.clone())
        .collect();
    for pid in story_ids {
        let Some(part) = pkg.part(&pid).cloned() else {
            continue;
        };
        let (Some(next_root), _) = strip_comment_nodes_preserving_ids(&part.root, 0) else {
            continue;
        };
        if !Arc::ptr_eq(&next_root, &part.root) {
            ensure_part(
                pkg,
                OoxmlPart {
                    part_id: part.part_id,
                    content_type: part.content_type,
                    root: next_root,
                },
            )?;
        }
    }
    for c_pid in find_comments_ext_part_ids(pkg) {
        let _ = remove_part(pkg, &c_pid);
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// 3-way body, header/footer, and notes story coordination
// ---------------------------------------------------------------------------

fn merge_body_part(ctx: &mut MergeContext) -> Result<(), ReviewError> {
    let base_id = ctx.out_pkg.main_part_id().clone();
    let ours_id = ctx.ours.rev_flat.main_part_id().clone();
    let theirs_id = ctx.theirs.rev_flat.main_part_id().clone();

    let base_part = ctx.out_pkg.main_part().clone();
    let ours_part = ctx.ours.rev_flat.main_part().clone();
    let theirs_part = ctx.theirs.rev_flat.main_part().clone();

    let Some(base_body) = find_body_elem(&base_part.root) else {
        return Ok(());
    };
    let Some(ours_body) = find_body_elem(&ours_part.root) else {
        return Ok(());
    };
    let Some(theirs_body) = find_body_elem(&theirs_part.root) else {
        return Ok(());
    };

    let builder = WmlCtx::for_part(&base_part);
    let mut alloc = NodeIdAllocator::new();
    let (base_blocks, base_sect_pr) = split_story_blocks(&base_body);
    let (ours_blocks, ours_sect_pr) = split_story_blocks(&ours_body);
    let (theirs_blocks, theirs_sect_pr) = split_story_blocks(&theirs_body);

    let story = MergeStoryParts {
        out_part: &base_id,
        ours_part: &ours_id,
        theirs_part: &theirs_id,
        builder: &builder,
    };
    let mut new_body_children = merge_block_slices(
        ctx,
        &base_blocks,
        &ours_blocks,
        &theirs_blocks,
        story,
        &mut alloc,
    )?;
    if let Some(sp) = merge_body_sect_pr(
        ctx,
        base_sect_pr.as_ref(),
        ours_sect_pr.as_ref(),
        theirs_sect_pr.as_ref(),
        story,
        &mut alloc,
    )? {
        new_body_children.push(OoxmlNode::Element(sp));
    }

    let new_body = builder.elem(
        alloc.alloc(),
        NodeKind::Body,
        "body",
        Vec::new(),
        new_body_children,
    );
    let merged_root_base = merge_root_bindings(
        &merge_root_bindings(&base_part.root, &ours_part.root),
        &theirs_part.root,
    );
    let mut root_children = Vec::new();
    for child in &base_part.root.children {
        if let Some(ce) = child.as_element()
            && (ce.kind == NodeKind::Body || ce.is_wml("body"))
        {
            root_children.push(OoxmlNode::Element(Arc::clone(&new_body)));
        } else if let Some(ce) = child.as_element() {
            root_children.push(OoxmlNode::Element(clone_fresh_ids(ce, &mut alloc)));
        }
    }
    let updated_root = Arc::new(OoxmlElement {
        id: alloc.alloc(),
        children: root_children.into_boxed_slice(),
        ..merged_root_base
    });
    ensure_part(
        &mut ctx.out_pkg,
        OoxmlPart {
            part_id: base_part.part_id,
            content_type: base_part.content_type,
            root: updated_root,
        },
    )?;
    Ok(())
}

fn find_body_elem(root: &OoxmlElement) -> Option<Arc<OoxmlElement>> {
    root.children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.kind == NodeKind::Body || e.is_wml("body"))
        .cloned()
}

fn merge_body_sect_pr(
    ctx: &mut MergeContext,
    base_sp: Option<&Arc<OoxmlElement>>,
    ours_sp: Option<&Arc<OoxmlElement>>,
    theirs_sp: Option<&Arc<OoxmlElement>>,
    story: MergeStoryParts<'_>,
    alloc: &mut NodeIdAllocator,
) -> Result<Option<Arc<OoxmlElement>>, ReviewError> {
    let base_sig = base_sp.map(|s| sect_pr_signature(s, &ctx.out_pkg, story.out_part, None));
    let ours_sig = ours_sp.map(|s| {
        sect_pr_signature(
            s,
            &ctx.ours.rev_flat,
            story.ours_part,
            Some(&ctx.ours.matched_hf_rev_to_out),
        )
    });
    let theirs_sig = theirs_sp.map(|s| {
        sect_pr_signature(
            s,
            &ctx.theirs.rev_flat,
            story.theirs_part,
            Some(&ctx.theirs.matched_hf_rev_to_out),
        )
    });

    let ours_changed = ours_sig != base_sig;
    let theirs_changed = theirs_sig != base_sig;
    if !ours_changed && !theirs_changed {
        return Ok(base_sp.map(|sp| strip_rsid_attrs(sp, alloc)));
    }
    if !theirs_changed || (ours_changed && ours_sig == theirs_sig) {
        return run_side_sect_pr(ctx, EditSide::Ours, base_sp, ours_sp, story, alloc);
    }
    if !ours_changed {
        return run_side_sect_pr(ctx, EditSide::Theirs, base_sp, theirs_sp, story, alloc);
    }

    ctx.stats.conflict_count += 1;
    match ctx.opts.conflict_policy {
        MergeConflictPolicy::PreferTheirs => {
            run_side_sect_pr(ctx, EditSide::Theirs, base_sp, theirs_sp, story, alloc)
        }
        MergeConflictPolicy::PreferOurs => {
            run_side_sect_pr(ctx, EditSide::Ours, base_sp, ours_sp, story, alloc)
        }
        MergeConflictPolicy::KeepBothAsTracked => {
            if let Some(pid) = ctx.fallback_first_para.get(story.out_part).copied() {
                ctx.record_conflict_comment(story.out_part, pid, 0, 0);
            }
            run_side_sect_pr(ctx, EditSide::Ours, base_sp, ours_sp, story, alloc)
        }
    }
}

fn run_side_sect_pr(
    ctx: &mut MergeContext,
    side: EditSide,
    base_sp: Option<&Arc<OoxmlElement>>,
    side_sp: Option<&Arc<OoxmlElement>>,
    story: MergeStoryParts<'_>,
    alloc: &mut NodeIdAllocator,
) -> Result<Option<Arc<OoxmlElement>>, ReviewError> {
    let rev_part = match side {
        EditSide::Ours => story.ours_part,
        EditSide::Theirs => story.theirs_part,
    };
    let emit_ctx = EmitParaRunCtx {
        builder: story.builder,
        orig_part: story.out_part,
        rev_part,
    };
    ctx.run_side_emit(side, |sctx| {
        build_body_sect_pr(base_sp, side_sp, &emit_ctx, sctx, alloc)
    })
}

fn merge_matched_hf_stories(
    ctx: &mut MergeContext,
    ours_hf: &[(PartId, PartId)],
    theirs_hf: &[(PartId, PartId)],
) -> Result<(), ReviewError> {
    let ours_map: BTreeMap<PartId, PartId> = ours_hf.iter().cloned().collect();
    let theirs_map: BTreeMap<PartId, PartId> = theirs_hf.iter().cloned().collect();
    let mut base_hf_ids: BTreeSet<PartId> = ours_map.keys().cloned().collect();
    base_hf_ids.extend(theirs_map.keys().cloned());

    for base_pid in base_hf_ids {
        let ours_pid = ours_map.get(&base_pid).cloned();
        let theirs_pid = theirs_map.get(&base_pid).cloned();
        merge_flat_story_part(ctx, &base_pid, ours_pid.as_ref(), theirs_pid.as_ref())?;
    }
    Ok(())
}

fn merge_flat_story_part(
    ctx: &mut MergeContext,
    base_pid: &PartId,
    ours_pid: Option<&PartId>,
    theirs_pid: Option<&PartId>,
) -> Result<(), ReviewError> {
    let Some(base_part) = ctx.out_pkg.part(base_pid).cloned() else {
        return Ok(());
    };
    let ours_part = ours_pid.and_then(|id| ctx.ours.rev_flat.part(id).cloned());
    let theirs_part = theirs_pid.and_then(|id| ctx.theirs.rev_flat.part(id).cloned());
    let base_blocks: Vec<Arc<OoxmlElement>> = base_part
        .root
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .cloned()
        .collect();
    let ours_blocks = ours_part.as_ref().map_or_else(
        || base_blocks.clone(),
        |p| collect_element_children(&p.root),
    );
    let theirs_blocks = theirs_part.as_ref().map_or_else(
        || base_blocks.clone(),
        |p| collect_element_children(&p.root),
    );

    let builder = WmlCtx::for_part(&base_part);
    let mut alloc = NodeIdAllocator::new();
    let ours_eff_pid = ours_pid.unwrap_or(base_pid);
    let theirs_eff_pid = theirs_pid.unwrap_or(base_pid);
    let story = MergeStoryParts {
        out_part: base_pid,
        ours_part: ours_eff_pid,
        theirs_part: theirs_eff_pid,
        builder: &builder,
    };
    let new_children = merge_block_slices(
        ctx,
        &base_blocks,
        &ours_blocks,
        &theirs_blocks,
        story,
        &mut alloc,
    )?;

    let mut merged_root = base_part.root.as_ref().clone();
    if let Some(op) = &ours_part {
        merged_root = merge_root_bindings(&merged_root, &op.root);
    }
    if let Some(tp) = &theirs_part {
        merged_root = merge_root_bindings(&merged_root, &tp.root);
    }
    let updated_root = Arc::new(OoxmlElement {
        id: alloc.alloc(),
        children: new_children.into_boxed_slice(),
        ..merged_root
    });
    ensure_part(
        &mut ctx.out_pkg,
        OoxmlPart {
            part_id: base_part.part_id,
            content_type: base_part.content_type,
            root: updated_root,
        },
    )?;
    Ok(())
}

fn collect_element_children(elem: &OoxmlElement) -> Vec<Arc<OoxmlElement>> {
    elem.children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .cloned()
        .collect()
}

fn merge_matched_notes(ctx: &mut MergeContext) -> Result<(), ReviewError> {
    merge_notes_kind(ctx, REL_TYPE_FOOTNOTES, "word/footnotes.xml")?;
    merge_notes_kind(ctx, REL_TYPE_ENDNOTES, "word/endnotes.xml")?;
    Ok(())
}

fn merge_notes_kind(
    ctx: &mut MergeContext,
    rel_type: &str,
    default_path: &str,
) -> Result<(), ReviewError> {
    let Some(base_pid) = find_notes_part_id(&ctx.out_pkg, rel_type, default_path) else {
        return Ok(());
    };
    let Some(base_part) = ctx.out_pkg.part(&base_pid).cloned() else {
        return Ok(());
    };
    let ours_pid = find_notes_part_id(&ctx.ours.rev_flat, rel_type, default_path);
    let theirs_pid = find_notes_part_id(&ctx.theirs.rev_flat, rel_type, default_path);
    let ours_part = ours_pid
        .as_ref()
        .and_then(|id| ctx.ours.rev_flat.part(id).cloned());
    let theirs_part = theirs_pid
        .as_ref()
        .and_then(|id| ctx.theirs.rev_flat.part(id).cloned());

    let ours_by_id = ours_part
        .as_ref()
        .map_or_else(BTreeMap::new, |p| index_notes_by_id(p).0);
    let theirs_by_id = theirs_part
        .as_ref()
        .map_or_else(BTreeMap::new, |p| index_notes_by_id(p).0);

    let builder = WmlCtx::for_part(&base_part);
    let mut alloc = NodeIdAllocator::new();
    let story = MergeStoryParts {
        out_part: &base_pid,
        ours_part: ours_pid.as_ref().unwrap_or(&base_pid),
        theirs_part: theirs_pid.as_ref().unwrap_or(&base_pid),
        builder: &builder,
    };

    let mut out_notes = Vec::with_capacity(base_part.root.children.len());
    for child in &base_part.root.children {
        let Some(ce) = child.as_element() else {
            continue;
        };
        if ce.kind == NodeKind::Note && !is_separator_note(ce) {
            let on = match_non_separator_note(ce, &ours_by_id);
            let tn = match_non_separator_note(ce, &theirs_by_id);
            let merged_note = merge_single_note(ctx, ce, on, tn, story, &mut alloc)?;
            out_notes.push(OoxmlNode::Element(merged_note));
        } else {
            out_notes.push(OoxmlNode::Element(clone_fresh_ids(ce, &mut alloc)));
        }
    }

    let mut merged_root = base_part.root.as_ref().clone();
    if let Some(op) = &ours_part {
        merged_root = merge_root_bindings(&merged_root, &op.root);
    }
    if let Some(tp) = &theirs_part {
        merged_root = merge_root_bindings(&merged_root, &tp.root);
    }
    let updated_root = Arc::new(OoxmlElement {
        id: alloc.alloc(),
        children: out_notes.into_boxed_slice(),
        ..merged_root
    });
    ensure_part(
        &mut ctx.out_pkg,
        OoxmlPart {
            part_id: base_part.part_id,
            content_type: base_part.content_type,
            root: updated_root,
        },
    )?;
    Ok(())
}

fn merge_single_note(
    ctx: &mut MergeContext,
    base_note: &OoxmlElement,
    ours_note: Option<&Arc<OoxmlElement>>,
    theirs_note: Option<&Arc<OoxmlElement>>,
    story: MergeStoryParts<'_>,
    alloc: &mut NodeIdAllocator,
) -> Result<Arc<OoxmlElement>, ReviewError> {
    let base_blocks = collect_element_children(base_note);
    let ours_blocks =
        ours_note.map_or_else(|| base_blocks.clone(), |n| collect_element_children(n));
    let theirs_blocks =
        theirs_note.map_or_else(|| base_blocks.clone(), |n| collect_element_children(n));
    let merged_blocks = merge_block_slices(
        ctx,
        &base_blocks,
        &ours_blocks,
        &theirs_blocks,
        story,
        alloc,
    )?;
    let attrs: Vec<OoxmlAttribute> = base_note
        .attributes
        .iter()
        .filter(|a| !is_rsid_attr(a))
        .cloned()
        .collect();
    Ok(story.builder.elem(
        alloc.alloc(),
        NodeKind::Note,
        &base_note.local_name,
        attrs,
        merged_blocks,
    ))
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

fn build_side_block_plan(
    base: &[ComparableBlock],
    side: &[ComparableBlock],
    ops: &[DiffOp],
) -> SideBlockPlan {
    let mut mapping = vec![BaseBlockStatus::Deleted; base.len()];
    let mut inserts = vec![Vec::new(); base.len() + 1];

    let mut idx = 0usize;
    while idx < ops.len() {
        if let DiffOp::Equal(bi, si) = ops[idx] {
            mapping[bi] = BaseBlockStatus::Unchanged(si);
            idx += 1;
            continue;
        }
        let mut orig_indices = Vec::new();
        let mut side_indices = Vec::new();
        while idx < ops.len() && !matches!(ops[idx], DiffOp::Equal(_, _)) {
            match ops[idx] {
                DiffOp::Delete(bi) => orig_indices.push(bi),
                DiffOp::Insert(si) => side_indices.push(si),
                DiffOp::Equal(_, _) => break,
            }
            idx += 1;
        }
        let orig_refs: Vec<&ComparableBlock> = orig_indices.iter().map(|&i| &base[i]).collect();
        let side_refs: Vec<&ComparableBlock> = side_indices.iter().map(|&j| &side[j]).collect();
        let tail_gap = orig_indices.last().map_or_else(
            || {
                ops[idx..]
                    .iter()
                    .find_map(|op| match *op {
                        DiffOp::Equal(bi, _) | DiffOp::Delete(bi) => Some(bi),
                        DiffOp::Insert(_) => None,
                    })
                    .unwrap_or(base.len())
            },
            |&last_b| last_b + 1,
        );

        let mut pending_inserts = Vec::new();
        for (oi, sj) in pair_hunk_indices(&orig_refs, &side_refs) {
            match (oi, sj) {
                (Some(o), Some(s)) => {
                    let b_idx = orig_indices[o];
                    if !pending_inserts.is_empty() {
                        inserts[b_idx].append(&mut pending_inserts);
                    }
                    mapping[b_idx] = BaseBlockStatus::Modified(side_indices[s]);
                }
                (Some(o), None) => {
                    let b_idx = orig_indices[o];
                    if !pending_inserts.is_empty() {
                        inserts[b_idx].append(&mut pending_inserts);
                    }
                    mapping[b_idx] = BaseBlockStatus::Deleted;
                }
                (None, Some(s)) => pending_inserts.push(side_indices[s]),
                (None, None) => {}
            }
        }
        if !pending_inserts.is_empty() {
            inserts[tail_gap].extend(pending_inserts);
        }
    }

    SideBlockPlan { mapping, inserts }
}

fn merge_block_slices(
    ctx: &mut MergeContext,
    base_elems: &[Arc<OoxmlElement>],
    ours_elems: &[Arc<OoxmlElement>],
    theirs_elems: &[Arc<OoxmlElement>],
    story: MergeStoryParts<'_>,
    alloc: &mut NodeIdAllocator,
) -> Result<Vec<OoxmlNode>, ReviewError> {
    if base_elems.len() > MAX_COMPARE_BLOCKS
        || ours_elems.len() > MAX_COMPARE_BLOCKS
        || theirs_elems.len() > MAX_COMPARE_BLOCKS
    {
        return emit_three_way_fallback_blocks(
            ctx,
            base_elems,
            ours_elems,
            theirs_elems,
            story,
            alloc,
        );
    }

    let table_opaque = !ctx.opts.compare_tables;
    let base_fctx = ctx.base_fp_ctx(story.out_part);
    let ours_fctx = ctx.side_fp_ctx(EditSide::Ours, story.ours_part);
    let theirs_fctx = ctx.side_fp_ctx(EditSide::Theirs, story.theirs_part);

    let base_blocks: Vec<ComparableBlock> = base_elems
        .iter()
        .map(|e| build_comparable_block(e, table_opaque, base_fctx))
        .collect();
    let ours_blocks: Vec<ComparableBlock> = ours_elems
        .iter()
        .map(|e| build_comparable_block(e, table_opaque, ours_fctx))
        .collect();
    let theirs_blocks: Vec<ComparableBlock> = theirs_elems
        .iter()
        .map(|e| build_comparable_block(e, table_opaque, theirs_fctx))
        .collect();

    let base_fps: Vec<&str> = base_blocks.iter().map(|b| b.fingerprint.as_str()).collect();
    let ours_fps: Vec<&str> = ours_blocks.iter().map(|b| b.fingerprint.as_str()).collect();
    let theirs_fps: Vec<&str> = theirs_blocks
        .iter()
        .map(|b| b.fingerprint.as_str())
        .collect();

    let Some(ops_bo) = bounded_myers_diff(&base_fps, &ours_fps, MAX_DIFF_EDIT_STEPS) else {
        return emit_three_way_fallback_blocks(
            ctx,
            base_elems,
            ours_elems,
            theirs_elems,
            story,
            alloc,
        );
    };
    let Some(ops_bt) = bounded_myers_diff(&base_fps, &theirs_fps, MAX_DIFF_EDIT_STEPS) else {
        return emit_three_way_fallback_blocks(
            ctx,
            base_elems,
            ours_elems,
            theirs_elems,
            story,
            alloc,
        );
    };

    let ours_plan = build_side_block_plan(&base_blocks, &ours_blocks, &ops_bo);
    let theirs_plan = build_side_block_plan(&base_blocks, &theirs_blocks, &ops_bt);

    let mut out = Vec::new();
    let sides = SideBlocks {
        ours: &ours_blocks,
        theirs: &theirs_blocks,
    };
    let mut sink = StoryEmitSink {
        story,
        alloc,
        out: &mut out,
    };
    for b_idx in 0..=base_blocks.len() {
        emit_gap_inserts(
            ctx,
            &ours_plan.inserts[b_idx],
            &theirs_plan.inserts[b_idx],
            &sides,
            &mut sink,
        )?;
        if b_idx < base_blocks.len() {
            emit_merged_base_block(
                ctx,
                &base_blocks[b_idx],
                ours_plan.mapping[b_idx],
                theirs_plan.mapping[b_idx],
                &sides,
                &mut sink,
            )?;
        }
    }
    Ok(out)
}

fn emit_three_way_fallback_blocks(
    ctx: &mut MergeContext,
    base_elems: &[Arc<OoxmlElement>],
    ours_elems: &[Arc<OoxmlElement>],
    theirs_elems: &[Arc<OoxmlElement>],
    story: MergeStoryParts<'_>,
    alloc: &mut NodeIdAllocator,
) -> Result<Vec<OoxmlNode>, ReviewError> {
    ctx.stats.conflict_count += 1;
    let mut out = Vec::new();
    match ctx.opts.conflict_policy {
        MergeConflictPolicy::PreferOurs => {
            for elem in base_elems {
                out.push(emit_side_deleted_block(
                    ctx,
                    EditSide::Ours,
                    elem,
                    story,
                    alloc,
                )?);
            }
            for elem in ours_elems {
                out.push(emit_side_inserted_block(
                    ctx,
                    EditSide::Ours,
                    elem,
                    story,
                    alloc,
                )?);
            }
        }
        MergeConflictPolicy::PreferTheirs => {
            for elem in base_elems {
                out.push(emit_side_deleted_block(
                    ctx,
                    EditSide::Theirs,
                    elem,
                    story,
                    alloc,
                )?);
            }
            for elem in theirs_elems {
                out.push(emit_side_inserted_block(
                    ctx,
                    EditSide::Theirs,
                    elem,
                    story,
                    alloc,
                )?);
            }
        }
        MergeConflictPolicy::KeepBothAsTracked => {
            for elem in base_elems {
                out.push(emit_side_deleted_block(
                    ctx,
                    EditSide::Ours,
                    elem,
                    story,
                    alloc,
                )?);
            }
            let mut first_para = None;
            for elem in ours_elems {
                let node = emit_side_inserted_block(ctx, EditSide::Ours, elem, story, alloc)?;
                if first_para.is_none() {
                    first_para = find_first_para_id_in_node(&node);
                }
                out.push(node);
            }
            for elem in theirs_elems {
                let node = emit_side_inserted_block(ctx, EditSide::Theirs, elem, story, alloc)?;
                if first_para.is_none() {
                    first_para = find_first_para_id_in_node(&node);
                }
                out.push(node);
            }
            if let Some(pid) = first_para {
                ctx.record_conflict_comment(story.out_part, pid, 0, 0);
            }
        }
    }
    Ok(out)
}

fn emit_gap_inserts(
    ctx: &mut MergeContext,
    ours_ins: &[usize],
    theirs_ins: &[usize],
    sides: &SideBlocks<'_>,
    sink: &mut StoryEmitSink<'_>,
) -> Result<(), ReviewError> {
    if ours_ins.is_empty() && theirs_ins.is_empty() {
        return Ok(());
    }
    if theirs_ins.is_empty() {
        for &oi in ours_ins {
            emit_filtered_side_insert(
                ctx,
                EditSide::Ours,
                &sides.ours[oi],
                sink.story,
                sink.alloc,
                sink.out,
            )?;
        }
        return Ok(());
    }
    if ours_ins.is_empty() {
        for &ti in theirs_ins {
            emit_filtered_side_insert(
                ctx,
                EditSide::Theirs,
                &sides.theirs[ti],
                sink.story,
                sink.alloc,
                sink.out,
            )?;
        }
        return Ok(());
    }

    let ours_fps: Vec<&str> = ours_ins
        .iter()
        .map(|&oi| sides.ours[oi].fingerprint.as_str())
        .collect();
    let theirs_fps: Vec<&str> = theirs_ins
        .iter()
        .map(|&ti| sides.theirs[ti].fingerprint.as_str())
        .collect();
    let Some(ops) = bounded_myers_diff(&ours_fps, &theirs_fps, MAX_DIFF_EDIT_STEPS) else {
        return emit_gap_conflict_hunk(ctx, ours_ins, theirs_ins, sides, sink);
    };

    let mut idx = 0usize;
    while idx < ops.len() {
        if let DiffOp::Equal(oi_pos, ti_pos) = ops[idx] {
            let ob = &sides.ours[ours_ins[oi_pos]];
            let tb = &sides.theirs[theirs_ins[ti_pos]];
            let len_before = sink.out.len();
            emit_filtered_side_insert(ctx, EditSide::Ours, ob, sink.story, sink.alloc, sink.out)?;
            if let Some(node) = sink.out.get(len_before) {
                record_block_anchors(
                    ctx,
                    SourceSide::Theirs,
                    sink.story.theirs_part,
                    &tb.elem,
                    sink.story.out_part,
                    node,
                );
            }
            idx += 1;
            continue;
        }
        let mut o_hunk = Vec::new();
        let mut t_hunk = Vec::new();
        while idx < ops.len() && !matches!(ops[idx], DiffOp::Equal(_, _)) {
            match ops[idx] {
                DiffOp::Delete(oi_pos) => o_hunk.push(ours_ins[oi_pos]),
                DiffOp::Insert(ti_pos) => t_hunk.push(theirs_ins[ti_pos]),
                DiffOp::Equal(_, _) => break,
            }
            idx += 1;
        }
        emit_gap_conflict_hunk(ctx, &o_hunk, &t_hunk, sides, sink)?;
    }
    Ok(())
}

fn emit_gap_conflict_hunk(
    ctx: &mut MergeContext,
    o_hunk: &[usize],
    t_hunk: &[usize],
    sides: &SideBlocks<'_>,
    sink: &mut StoryEmitSink<'_>,
) -> Result<(), ReviewError> {
    if t_hunk.is_empty() {
        for &oi in o_hunk {
            emit_filtered_side_insert(
                ctx,
                EditSide::Ours,
                &sides.ours[oi],
                sink.story,
                sink.alloc,
                sink.out,
            )?;
        }
        return Ok(());
    }
    if o_hunk.is_empty() {
        for &ti in t_hunk {
            emit_filtered_side_insert(
                ctx,
                EditSide::Theirs,
                &sides.theirs[ti],
                sink.story,
                sink.alloc,
                sink.out,
            )?;
        }
        return Ok(());
    }

    ctx.stats.conflict_count += 1;
    match ctx.opts.conflict_policy {
        MergeConflictPolicy::PreferOurs => {
            for &oi in o_hunk {
                emit_filtered_side_insert(
                    ctx,
                    EditSide::Ours,
                    &sides.ours[oi],
                    sink.story,
                    sink.alloc,
                    sink.out,
                )?;
            }
        }
        MergeConflictPolicy::PreferTheirs => {
            for &ti in t_hunk {
                emit_filtered_side_insert(
                    ctx,
                    EditSide::Theirs,
                    &sides.theirs[ti],
                    sink.story,
                    sink.alloc,
                    sink.out,
                )?;
            }
        }
        MergeConflictPolicy::KeepBothAsTracked => {
            let start_idx = sink.out.len();
            for &oi in o_hunk {
                emit_filtered_side_insert(
                    ctx,
                    EditSide::Ours,
                    &sides.ours[oi],
                    sink.story,
                    sink.alloc,
                    sink.out,
                )?;
            }
            for &ti in t_hunk {
                emit_filtered_side_insert(
                    ctx,
                    EditSide::Theirs,
                    &sides.theirs[ti],
                    sink.story,
                    sink.alloc,
                    sink.out,
                )?;
            }
            if let Some(pid) = sink.out[start_idx..]
                .iter()
                .find_map(find_first_para_id_in_node)
            {
                ctx.record_conflict_comment(sink.story.out_part, pid, 0, 0);
            }
        }
    }
    Ok(())
}

fn emit_filtered_side_insert(
    ctx: &mut MergeContext,
    side: EditSide,
    block: &ComparableBlock,
    story: MergeStoryParts<'_>,
    alloc: &mut NodeIdAllocator,
    out: &mut Vec<OoxmlNode>,
) -> Result<(), ReviewError> {
    if !ctx.opts.compare_tables && block.kind == BlockKind::Table {
        return Ok(());
    }
    let node = emit_side_inserted_block(ctx, side, &block.elem, story, alloc)?;
    let src_part = match side {
        EditSide::Ours => story.ours_part,
        EditSide::Theirs => story.theirs_part,
    };
    record_block_anchors(
        ctx,
        side.as_source(),
        src_part,
        &block.elem,
        story.out_part,
        &node,
    );
    out.push(node);
    Ok(())
}

fn emit_merged_base_block(
    ctx: &mut MergeContext,
    base_blk: &ComparableBlock,
    ours_status: BaseBlockStatus,
    theirs_status: BaseBlockStatus,
    sides: &SideBlocks<'_>,
    sink: &mut StoryEmitSink<'_>,
) -> Result<(), ReviewError> {
    match (ours_status, theirs_status) {
        (BaseBlockStatus::Unchanged(oi), BaseBlockStatus::Unchanged(ti)) => {
            let cloned = clone_fresh_ids(&base_blk.elem, sink.alloc);
            let node = OoxmlNode::Element(cloned);
            record_block_anchors(
                ctx,
                SourceSide::Base,
                sink.story.out_part,
                &base_blk.elem,
                sink.story.out_part,
                &node,
            );
            record_block_anchors(
                ctx,
                SourceSide::Ours,
                sink.story.ours_part,
                &sides.ours[oi].elem,
                sink.story.out_part,
                &node,
            );
            record_block_anchors(
                ctx,
                SourceSide::Theirs,
                sink.story.theirs_part,
                &sides.theirs[ti].elem,
                sink.story.out_part,
                &node,
            );
            sink.out.push(node);
        }
        (BaseBlockStatus::Deleted, BaseBlockStatus::Unchanged(ti)) => {
            let node =
                emit_filtered_side_delete(ctx, EditSide::Ours, base_blk, sink.story, sink.alloc)?;
            record_block_anchors(
                ctx,
                SourceSide::Theirs,
                sink.story.theirs_part,
                &sides.theirs[ti].elem,
                sink.story.out_part,
                &node,
            );
            sink.out.push(node);
        }
        (BaseBlockStatus::Unchanged(oi), BaseBlockStatus::Deleted) => {
            let node =
                emit_filtered_side_delete(ctx, EditSide::Theirs, base_blk, sink.story, sink.alloc)?;
            record_block_anchors(
                ctx,
                SourceSide::Ours,
                sink.story.ours_part,
                &sides.ours[oi].elem,
                sink.story.out_part,
                &node,
            );
            sink.out.push(node);
        }
        (BaseBlockStatus::Deleted, BaseBlockStatus::Deleted) => {
            let node =
                emit_filtered_side_delete(ctx, EditSide::Ours, base_blk, sink.story, sink.alloc)?;
            sink.out.push(node);
        }
        (BaseBlockStatus::Modified(oi), BaseBlockStatus::Unchanged(ti)) => {
            let nodes = emit_single_side_matched(
                ctx,
                EditSide::Ours,
                base_blk,
                &sides.ours[oi],
                sink.story,
                sink.alloc,
            )?;
            for node in &nodes {
                record_block_anchors(
                    ctx,
                    SourceSide::Base,
                    sink.story.out_part,
                    &base_blk.elem,
                    sink.story.out_part,
                    node,
                );
                record_block_anchors(
                    ctx,
                    SourceSide::Ours,
                    sink.story.ours_part,
                    &sides.ours[oi].elem,
                    sink.story.out_part,
                    node,
                );
                record_block_anchors(
                    ctx,
                    SourceSide::Theirs,
                    sink.story.theirs_part,
                    &sides.theirs[ti].elem,
                    sink.story.out_part,
                    node,
                );
            }
            sink.out.extend(nodes);
        }
        (BaseBlockStatus::Unchanged(oi), BaseBlockStatus::Modified(ti)) => {
            let nodes = emit_single_side_matched(
                ctx,
                EditSide::Theirs,
                base_blk,
                &sides.theirs[ti],
                sink.story,
                sink.alloc,
            )?;
            for node in &nodes {
                record_block_anchors(
                    ctx,
                    SourceSide::Base,
                    sink.story.out_part,
                    &base_blk.elem,
                    sink.story.out_part,
                    node,
                );
                record_block_anchors(
                    ctx,
                    SourceSide::Ours,
                    sink.story.ours_part,
                    &sides.ours[oi].elem,
                    sink.story.out_part,
                    node,
                );
                record_block_anchors(
                    ctx,
                    SourceSide::Theirs,
                    sink.story.theirs_part,
                    &sides.theirs[ti].elem,
                    sink.story.out_part,
                    node,
                );
            }
            sink.out.extend(nodes);
        }
        (BaseBlockStatus::Deleted, BaseBlockStatus::Modified(ti)) => {
            emit_delete_vs_modify_conflict(
                ctx,
                EditSide::Ours,
                base_blk,
                &sides.theirs[ti],
                sink.story,
                sink.alloc,
                sink.out,
            )?;
        }
        (BaseBlockStatus::Modified(oi), BaseBlockStatus::Deleted) => {
            emit_delete_vs_modify_conflict(
                ctx,
                EditSide::Theirs,
                base_blk,
                &sides.ours[oi],
                sink.story,
                sink.alloc,
                sink.out,
            )?;
        }
        (BaseBlockStatus::Modified(oi), BaseBlockStatus::Modified(ti)) => {
            emit_both_modified_block(
                ctx,
                base_blk,
                &sides.ours[oi],
                &sides.theirs[ti],
                sink.story,
                sink.alloc,
                sink.out,
            )?;
        }
    }
    Ok(())
}

fn emit_filtered_side_delete(
    ctx: &mut MergeContext,
    side: EditSide,
    base_blk: &ComparableBlock,
    story: MergeStoryParts<'_>,
    alloc: &mut NodeIdAllocator,
) -> Result<OoxmlNode, ReviewError> {
    let node = if !ctx.opts.compare_tables && base_blk.kind == BlockKind::Table {
        OoxmlNode::Element(clone_fresh_ids(&base_blk.elem, alloc))
    } else {
        emit_side_deleted_block(ctx, side, &base_blk.elem, story, alloc)?
    };
    record_block_anchors(
        ctx,
        SourceSide::Base,
        story.out_part,
        &base_blk.elem,
        story.out_part,
        &node,
    );
    Ok(node)
}

fn emit_single_side_matched(
    ctx: &mut MergeContext,
    side: EditSide,
    base_blk: &ComparableBlock,
    side_blk: &ComparableBlock,
    story: MergeStoryParts<'_>,
    alloc: &mut NodeIdAllocator,
) -> Result<Vec<OoxmlNode>, ReviewError> {
    let rev_part = match side {
        EditSide::Ours => story.ours_part,
        EditSide::Theirs => story.theirs_part,
    };
    let emit_ctx = EmitParaRunCtx {
        builder: story.builder,
        orig_part: story.out_part,
        rev_part,
    };
    ctx.run_side_emit(side, |sctx| {
        emit_matched_pair(base_blk, side_blk, &emit_ctx, sctx, alloc)
    })
}

fn emit_delete_vs_modify_conflict(
    ctx: &mut MergeContext,
    deleted_by: EditSide,
    base_blk: &ComparableBlock,
    mod_blk: &ComparableBlock,
    story: MergeStoryParts<'_>,
    alloc: &mut NodeIdAllocator,
    out: &mut Vec<OoxmlNode>,
) -> Result<(), ReviewError> {
    let modified_by = match deleted_by {
        EditSide::Ours => EditSide::Theirs,
        EditSide::Theirs => EditSide::Ours,
    };
    if !ctx.opts.compare_tables && base_blk.kind == BlockKind::Table {
        out.push(OoxmlNode::Element(clone_fresh_ids(&base_blk.elem, alloc)));
        return Ok(());
    }
    ctx.stats.conflict_count += 1;
    let mod_part = match modified_by {
        EditSide::Ours => story.ours_part,
        EditSide::Theirs => story.theirs_part,
    };

    match ctx.opts.conflict_policy {
        MergeConflictPolicy::PreferOurs => {
            if deleted_by == EditSide::Ours {
                out.push(emit_filtered_side_delete(
                    ctx,
                    EditSide::Ours,
                    base_blk,
                    story,
                    alloc,
                )?);
            } else {
                let nodes =
                    emit_single_side_matched(ctx, EditSide::Ours, base_blk, mod_blk, story, alloc)?;
                for n in &nodes {
                    record_block_anchors(
                        ctx,
                        SourceSide::Base,
                        story.out_part,
                        &base_blk.elem,
                        story.out_part,
                        n,
                    );
                    record_block_anchors(
                        ctx,
                        SourceSide::Ours,
                        story.ours_part,
                        &mod_blk.elem,
                        story.out_part,
                        n,
                    );
                }
                out.extend(nodes);
            }
        }
        MergeConflictPolicy::PreferTheirs => {
            if deleted_by == EditSide::Theirs {
                out.push(emit_filtered_side_delete(
                    ctx,
                    EditSide::Theirs,
                    base_blk,
                    story,
                    alloc,
                )?);
            } else {
                let nodes = emit_single_side_matched(
                    ctx,
                    EditSide::Theirs,
                    base_blk,
                    mod_blk,
                    story,
                    alloc,
                )?;
                for n in &nodes {
                    record_block_anchors(
                        ctx,
                        SourceSide::Base,
                        story.out_part,
                        &base_blk.elem,
                        story.out_part,
                        n,
                    );
                    record_block_anchors(
                        ctx,
                        SourceSide::Theirs,
                        story.theirs_part,
                        &mod_blk.elem,
                        story.out_part,
                        n,
                    );
                }
                out.extend(nodes);
            }
        }
        MergeConflictPolicy::KeepBothAsTracked => {
            let del_node = emit_side_deleted_block(ctx, deleted_by, &base_blk.elem, story, alloc)?;
            let ins_node = emit_side_inserted_block(ctx, modified_by, &mod_blk.elem, story, alloc)?;
            record_block_anchors(
                ctx,
                SourceSide::Base,
                story.out_part,
                &base_blk.elem,
                story.out_part,
                &del_node,
            );
            record_block_anchors(
                ctx,
                modified_by.as_source(),
                mod_part,
                &mod_blk.elem,
                story.out_part,
                &ins_node,
            );
            let comment_para = find_first_para_id_in_node(&ins_node)
                .or_else(|| find_first_para_id_in_node(&del_node));
            if deleted_by == EditSide::Ours {
                out.push(del_node);
                out.push(ins_node);
            } else {
                out.push(ins_node);
                out.push(del_node);
            }
            if let Some(pid) = comment_para {
                ctx.record_conflict_comment(story.out_part, pid, 0, 0);
            }
        }
    }
    Ok(())
}

fn emit_both_modified_block(
    ctx: &mut MergeContext,
    base_blk: &ComparableBlock,
    ours_blk: &ComparableBlock,
    theirs_blk: &ComparableBlock,
    story: MergeStoryParts<'_>,
    alloc: &mut NodeIdAllocator,
    out: &mut Vec<OoxmlNode>,
) -> Result<(), ReviewError> {
    if ours_blk.fingerprint == theirs_blk.fingerprint {
        let nodes =
            emit_single_side_matched(ctx, EditSide::Ours, base_blk, ours_blk, story, alloc)?;
        for node in &nodes {
            record_block_anchors(
                ctx,
                SourceSide::Base,
                story.out_part,
                &base_blk.elem,
                story.out_part,
                node,
            );
            record_block_anchors(
                ctx,
                SourceSide::Ours,
                story.ours_part,
                &ours_blk.elem,
                story.out_part,
                node,
            );
            record_block_anchors(
                ctx,
                SourceSide::Theirs,
                story.theirs_part,
                &theirs_blk.elem,
                story.out_part,
                node,
            );
        }
        out.extend(nodes);
        return Ok(());
    }

    match (base_blk.kind, ours_blk.kind, theirs_blk.kind) {
        (BlockKind::Paragraph, BlockKind::Paragraph, BlockKind::Paragraph) => {
            let nodes = merge_paragraph_three_way(
                ctx,
                &base_blk.elem,
                &ours_blk.elem,
                &theirs_blk.elem,
                story,
                alloc,
            )?;
            for node in &nodes {
                record_block_anchors(
                    ctx,
                    SourceSide::Base,
                    story.out_part,
                    &base_blk.elem,
                    story.out_part,
                    node,
                );
                record_block_anchors(
                    ctx,
                    SourceSide::Ours,
                    story.ours_part,
                    &ours_blk.elem,
                    story.out_part,
                    node,
                );
                record_block_anchors(
                    ctx,
                    SourceSide::Theirs,
                    story.theirs_part,
                    &theirs_blk.elem,
                    story.out_part,
                    node,
                );
            }
            out.extend(nodes);
        }
        (BlockKind::Table, BlockKind::Table, BlockKind::Table) => {
            if !ctx.opts.compare_tables {
                let node = OoxmlNode::Element(clone_fresh_ids(&base_blk.elem, alloc));
                record_block_anchors(
                    ctx,
                    SourceSide::Base,
                    story.out_part,
                    &base_blk.elem,
                    story.out_part,
                    &node,
                );
                out.push(node);
                return Ok(());
            }
            let nodes = merge_table_three_way(
                ctx,
                &base_blk.elem,
                &ours_blk.elem,
                &theirs_blk.elem,
                story,
                alloc,
            )?;
            out.extend(nodes);
        }
        _ => {
            emit_whole_block_replace_conflict(
                ctx,
                &base_blk.elem,
                &ours_blk.elem,
                &theirs_blk.elem,
                story,
                alloc,
                out,
            )?;
        }
    }
    Ok(())
}

fn emit_whole_block_replace_conflict(
    ctx: &mut MergeContext,
    base_el: &OoxmlElement,
    ours_el: &OoxmlElement,
    theirs_el: &OoxmlElement,
    story: MergeStoryParts<'_>,
    alloc: &mut NodeIdAllocator,
    out: &mut Vec<OoxmlNode>,
) -> Result<(), ReviewError> {
    ctx.stats.conflict_count += 1;
    match ctx.opts.conflict_policy {
        MergeConflictPolicy::PreferOurs => {
            let del = emit_side_deleted_block(ctx, EditSide::Ours, base_el, story, alloc)?;
            let ins = emit_side_inserted_block(ctx, EditSide::Ours, ours_el, story, alloc)?;
            record_block_anchors(
                ctx,
                SourceSide::Base,
                story.out_part,
                base_el,
                story.out_part,
                &del,
            );
            record_block_anchors(
                ctx,
                SourceSide::Ours,
                story.ours_part,
                ours_el,
                story.out_part,
                &ins,
            );
            out.push(del);
            out.push(ins);
        }
        MergeConflictPolicy::PreferTheirs => {
            let del = emit_side_deleted_block(ctx, EditSide::Theirs, base_el, story, alloc)?;
            let ins = emit_side_inserted_block(ctx, EditSide::Theirs, theirs_el, story, alloc)?;
            record_block_anchors(
                ctx,
                SourceSide::Base,
                story.out_part,
                base_el,
                story.out_part,
                &del,
            );
            record_block_anchors(
                ctx,
                SourceSide::Theirs,
                story.theirs_part,
                theirs_el,
                story.out_part,
                &ins,
            );
            out.push(del);
            out.push(ins);
        }
        MergeConflictPolicy::KeepBothAsTracked => {
            let del = emit_side_deleted_block(ctx, EditSide::Ours, base_el, story, alloc)?;
            let ins_o = emit_side_inserted_block(ctx, EditSide::Ours, ours_el, story, alloc)?;
            let ins_t = emit_side_inserted_block(ctx, EditSide::Theirs, theirs_el, story, alloc)?;
            record_block_anchors(
                ctx,
                SourceSide::Base,
                story.out_part,
                base_el,
                story.out_part,
                &del,
            );
            record_block_anchors(
                ctx,
                SourceSide::Ours,
                story.ours_part,
                ours_el,
                story.out_part,
                &ins_o,
            );
            record_block_anchors(
                ctx,
                SourceSide::Theirs,
                story.theirs_part,
                theirs_el,
                story.out_part,
                &ins_t,
            );
            let comment_pid = find_first_para_id_in_node(&ins_o)
                .or_else(|| find_first_para_id_in_node(&ins_t))
                .or_else(|| find_first_para_id_in_node(&del));
            out.push(del);
            out.push(ins_o);
            out.push(ins_t);
            if let Some(pid) = comment_pid {
                ctx.record_conflict_comment(story.out_part, pid, 0, 0);
            }
        }
    }
    Ok(())
}

fn emit_side_inserted_block(
    ctx: &mut MergeContext,
    side: EditSide,
    elem: &OoxmlElement,
    story: MergeStoryParts<'_>,
    alloc: &mut NodeIdAllocator,
) -> Result<OoxmlNode, ReviewError> {
    let rev_part = match side {
        EditSide::Ours => story.ours_part,
        EditSide::Theirs => story.theirs_part,
    };
    let emit_ctx = EmitParaRunCtx {
        builder: story.builder,
        orig_part: story.out_part,
        rev_part,
    };
    ctx.run_side_emit(side, |sctx| {
        wrap_inserted_block(elem, &emit_ctx, sctx, alloc)
    })
}

fn emit_side_deleted_block(
    ctx: &mut MergeContext,
    side: EditSide,
    elem: &OoxmlElement,
    story: MergeStoryParts<'_>,
    alloc: &mut NodeIdAllocator,
) -> Result<OoxmlNode, ReviewError> {
    let rev_part = match side {
        EditSide::Ours => story.ours_part,
        EditSide::Theirs => story.theirs_part,
    };
    let emit_ctx = EmitParaRunCtx {
        builder: story.builder,
        orig_part: story.out_part,
        rev_part,
    };
    ctx.run_side_emit(side, |sctx| {
        wrap_deleted_block(elem, &emit_ctx, sctx, alloc)
    })
}

fn record_block_anchors(
    ctx: &mut MergeContext,
    src_side: SourceSide,
    src_part: &PartId,
    src_elem: &OoxmlElement,
    dst_part: &PartId,
    dst_node: &OoxmlNode,
) {
    let mut src_paras = Vec::new();
    let mut dst_paras = Vec::new();
    collect_elem_para_ids(src_elem, &mut src_paras);
    if let Some(de) = dst_node.as_element() {
        collect_elem_para_ids(de, &mut dst_paras);
    }
    for (idx, sp) in src_paras.into_iter().enumerate() {
        if let Some(dp) = dst_paras.get(idx).or_else(|| dst_paras.first()).copied() {
            ctx.record_anchor(src_side, src_part, sp, dst_part, dp);
        }
    }
}

fn collect_elem_para_ids(elem: &OoxmlElement, out: &mut Vec<NodeId>) {
    if elem.kind == NodeKind::Paragraph || elem.is_wml("p") {
        out.push(elem.id);
        return;
    }
    for child in &elem.children {
        if let Some(ce) = child.as_element() {
            collect_elem_para_ids(ce, out);
        }
    }
}

fn find_first_para_id_in_node(node: &OoxmlNode) -> Option<NodeId> {
    let el = node.as_element()?;
    let mut ids = Vec::new();
    collect_elem_para_ids(el, &mut ids);
    ids.into_iter().next()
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

fn collect_token_edit_spans(ops: &[DiffOp]) -> Vec<TokenEditSpan> {
    let mut spans = Vec::new();
    let mut b_pos = 0usize;
    let mut s_pos = 0usize;
    let mut idx = 0usize;
    while idx < ops.len() {
        if let DiffOp::Equal(_, _) = ops[idx] {
            b_pos += 1;
            s_pos += 1;
            idx += 1;
            continue;
        }
        let b_start = b_pos;
        while idx < ops.len() && !matches!(ops[idx], DiffOp::Equal(_, _)) {
            match ops[idx] {
                DiffOp::Delete(_) => b_pos += 1,
                DiffOp::Insert(_) => s_pos += 1,
                DiffOp::Equal(_, _) => break,
            }
            idx += 1;
        }
        spans.push(TokenEditSpan {
            b_start,
            b_end: b_pos,
            side_end: s_pos,
        });
    }
    spans
}

fn spans_overlap(a_start: usize, a_end: usize, b_start: usize, b_end: usize) -> bool {
    if a_start == a_end && b_start == b_end {
        a_start == b_start
    } else if a_start == a_end {
        b_start < a_start && a_start < b_end
    } else if b_start == b_end {
        a_start < b_start && b_start < a_end
    } else {
        a_start < b_end && b_start < a_end
    }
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

fn advance_side_cursor_over_cluster(
    edits: &[TokenEditSpan],
    e_idx: &mut usize,
    s_cur: &mut usize,
    cb_start: usize,
    cb_end: usize,
) -> (usize, usize) {
    let start = *s_cur;
    let mut b_pos = cb_start;
    while *e_idx < edits.len() {
        let ed = edits[*e_idx];
        let in_cluster = if cb_start == cb_end {
            ed.b_start == cb_start && ed.b_end == cb_start
        } else {
            ed.b_start >= cb_start
                && ed.b_end <= cb_end
                && !(ed.b_start == cb_end && ed.b_end == cb_end)
        };
        if !in_cluster {
            break;
        }
        *s_cur += ed.b_start - b_pos;
        *s_cur = ed.side_end;
        b_pos = ed.b_end;
        *e_idx += 1;
    }
    *s_cur += cb_end - b_pos;
    (start, *s_cur)
}

fn build_inline_clusters(
    edits_o: &[TokenEditSpan],
    edits_t: &[TokenEditSpan],
) -> Vec<InlineCluster> {
    let mut tagged: Vec<TaggedEditSpan> = edits_o
        .iter()
        .map(|&span| TaggedEditSpan {
            side: EditSide::Ours,
            span,
        })
        .chain(edits_t.iter().map(|&span| TaggedEditSpan {
            side: EditSide::Theirs,
            span,
        }))
        .collect();
    tagged.sort_by_key(|t| (t.span.b_start, t.span.b_end));

    let mut raw_ranges: Vec<(usize, usize, bool, bool)> = Vec::new();
    for item in tagged {
        let (s, e) = (item.span.b_start, item.span.b_end);
        let is_o = item.side == EditSide::Ours;
        let is_t = item.side == EditSide::Theirs;
        if let Some((cs, ce, ho, ht)) = raw_ranges.last_mut()
            && spans_overlap(*cs, *ce, s, e)
        {
            *cs = (*cs).min(s);
            *ce = (*ce).max(e);
            *ho |= is_o;
            *ht |= is_t;
        } else {
            raw_ranges.push((s, e, is_o, is_t));
        }
    }

    let mut clusters = Vec::with_capacity(raw_ranges.len());
    let (mut b_cur, mut o_cur, mut t_cur) = (0usize, 0usize, 0usize);
    let (mut o_idx, mut t_idx) = (0usize, 0usize);
    for (cb_start, cb_end, has_ours, has_theirs) in raw_ranges {
        let eq_len = cb_start - b_cur;
        o_cur += eq_len;
        t_cur += eq_len;
        let (co_start, co_end) =
            advance_side_cursor_over_cluster(edits_o, &mut o_idx, &mut o_cur, cb_start, cb_end);
        let (ct_start, ct_end) =
            advance_side_cursor_over_cluster(edits_t, &mut t_idx, &mut t_cur, cb_start, cb_end);
        b_cur = cb_end;
        clusters.push(InlineCluster {
            cb_start,
            cb_end,
            co_start,
            co_end,
            ct_start,
            ct_end,
            has_ours,
            has_theirs,
        });
    }
    clusters
}

struct SectPrCtx<'a> {
    pkg: &'a OoxmlPackage,
    part: &'a PartId,
    sp: Option<&'a OoxmlElement>,
    hf: Option<&'a BTreeMap<PartId, PartId>>,
}

fn sect_pr_equal_between(a: &SectPrCtx<'_>, b: &SectPrCtx<'_>) -> bool {
    match (a.sp, b.sp) {
        (None, None) => true,
        (Some(sa), Some(sb)) => {
            sect_pr_signature(sa, a.pkg, a.part, a.hf) == sect_pr_signature(sb, b.pkg, b.part, b.hf)
        }
        _ => false,
    }
}

fn merge_paragraph_three_way(
    ctx: &mut MergeContext,
    base_para: &OoxmlElement,
    ours_para: &OoxmlElement,
    theirs_para: &OoxmlElement,
    story: MergeStoryParts<'_>,
    alloc: &mut NodeIdAllocator,
) -> Result<Vec<OoxmlNode>, ReviewError> {
    let base_ppr = find_ppr(base_para).map(Arc::as_ref);
    let ours_ppr = find_ppr(ours_para).map(Arc::as_ref);
    let theirs_ppr = find_ppr(theirs_para).map(Arc::as_ref);
    let base_sect = extract_ppr_sect_pr(base_ppr);
    let ours_sect = extract_ppr_sect_pr(ours_ppr);
    let theirs_sect = extract_ppr_sect_pr(theirs_ppr);

    let base_sp_ctx = SectPrCtx {
        pkg: &ctx.out_pkg,
        part: story.out_part,
        sp: base_sect.as_deref(),
        hf: None,
    };
    let o_sect_eq = sect_pr_equal_between(
        &base_sp_ctx,
        &SectPrCtx {
            pkg: &ctx.ours.rev_flat,
            part: story.ours_part,
            sp: ours_sect.as_deref(),
            hf: Some(&ctx.ours.matched_hf_rev_to_out),
        },
    );
    let t_sect_eq = sect_pr_equal_between(
        &base_sp_ctx,
        &SectPrCtx {
            pkg: &ctx.theirs.rev_flat,
            part: story.theirs_part,
            sp: theirs_sect.as_deref(),
            hf: Some(&ctx.theirs.matched_hf_rev_to_out),
        },
    );
    if !o_sect_eq || !t_sect_eq {
        let mut out = Vec::new();
        emit_whole_block_replace_conflict(
            ctx,
            base_para,
            ours_para,
            theirs_para,
            story,
            alloc,
            &mut out,
        )?;
        return Ok(out);
    }

    let base_tokens = tokenize_paragraph(base_para, ctx.base_fp_ctx(story.out_part));
    let ours_tokens =
        tokenize_paragraph(ours_para, ctx.side_fp_ctx(EditSide::Ours, story.ours_part));
    let theirs_tokens = tokenize_paragraph(
        theirs_para,
        ctx.side_fp_ctx(EditSide::Theirs, story.theirs_part),
    );

    if base_tokens.len() > MAX_COMPARE_TOKENS_PER_PARA
        || ours_tokens.len() > MAX_COMPARE_TOKENS_PER_PARA
        || theirs_tokens.len() > MAX_COMPARE_TOKENS_PER_PARA
    {
        let mut out = Vec::new();
        emit_whole_block_replace_conflict(
            ctx,
            base_para,
            ours_para,
            theirs_para,
            story,
            alloc,
            &mut out,
        )?;
        return Ok(out);
    }

    let base_keys: Vec<TokenMatchKey> = base_tokens.iter().map(InlineToken::match_key).collect();
    let ours_keys: Vec<TokenMatchKey> = ours_tokens.iter().map(InlineToken::match_key).collect();
    let theirs_keys: Vec<TokenMatchKey> =
        theirs_tokens.iter().map(InlineToken::match_key).collect();

    let Some(ops_bo) = bounded_myers_diff(&base_keys, &ours_keys, MAX_DIFF_EDIT_STEPS) else {
        let mut out = Vec::new();
        emit_whole_block_replace_conflict(
            ctx,
            base_para,
            ours_para,
            theirs_para,
            story,
            alloc,
            &mut out,
        )?;
        return Ok(out);
    };
    let Some(ops_bt) = bounded_myers_diff(&base_keys, &theirs_keys, MAX_DIFF_EDIT_STEPS) else {
        let mut out = Vec::new();
        emit_whole_block_replace_conflict(
            ctx,
            base_para,
            ours_para,
            theirs_para,
            story,
            alloc,
            &mut out,
        )?;
        return Ok(out);
    };

    let edits_o = collect_token_edit_spans(&ops_bo);
    let edits_t = collect_token_edit_spans(&ops_bt);
    let clusters = build_inline_clusters(&edits_o, &edits_t);

    let (new_ppr, ppr_changed, ppr_conflict) = merge_prop_container(
        ctx,
        &ThreeWayPropInput {
            local: "pPr",
            base: base_ppr,
            ours: ours_ppr,
            theirs: theirs_ppr,
            live_sect_pr: base_sect,
        },
        story,
        alloc,
    )?;

    let mut children = Vec::new();
    if let Some(ppr) = new_ppr {
        children.push(OoxmlNode::Element(ppr));
    }

    let mut para_conflicts: Vec<(usize, usize)> = Vec::new();
    let mut live_cursor = 0usize;
    let mut b_cur = 0usize;
    let mut o_cur = 0usize;
    let mut t_cur = 0usize;
    let mut any_inline_changed = ppr_changed;
    let mut emit = ParaEmitState {
        story,
        alloc,
        children: &mut children,
        live_cursor: &mut live_cursor,
        para_conflicts: &mut para_conflicts,
    };

    for cluster in clusters {
        if cluster.cb_start > b_cur {
            let eq_len = cluster.cb_start - b_cur;
            let _ = emit_three_way_equal_tokens(
                ctx,
                &base_tokens[b_cur..cluster.cb_start],
                &ours_tokens[o_cur..o_cur + eq_len],
                &theirs_tokens[t_cur..t_cur + eq_len],
                &mut emit,
            )?;
        }
        any_inline_changed = true;
        emit_inline_cluster(
            ctx,
            &base_tokens[cluster.cb_start..cluster.cb_end],
            &ours_tokens[cluster.co_start..cluster.co_end],
            &theirs_tokens[cluster.ct_start..cluster.ct_end],
            &cluster,
            &mut emit,
        )?;
        b_cur = cluster.cb_end;
        o_cur = cluster.co_end;
        t_cur = cluster.ct_end;
    }

    if b_cur < base_tokens.len() {
        any_inline_changed |= emit_three_way_equal_tokens(
            ctx,
            &base_tokens[b_cur..],
            &ours_tokens[o_cur..],
            &theirs_tokens[t_cur..],
            &mut emit,
        )?;
    }

    if any_inline_changed {
        ctx.stats.modified_paragraphs += 1;
    }
    let para_el = story.builder.elem(
        emit.alloc.alloc(),
        NodeKind::Paragraph,
        "p",
        Vec::new(),
        children,
    );
    let para_id = para_el.id;
    if ppr_conflict {
        ctx.record_prop_conflict_comment(story.out_part, para_id, 0, live_cursor);
    }
    for (s, e) in para_conflicts {
        ctx.record_prop_conflict_comment(story.out_part, para_id, s, e);
    }
    Ok(vec![OoxmlNode::Element(para_el)])
}

fn token_slices_convergent(
    ours: &[InlineToken],
    theirs: &[InlineToken],
    compare_formatting: bool,
) -> bool {
    if ours.len() != theirs.len() {
        return false;
    }
    ours.iter().zip(theirs.iter()).all(|(o, t)| {
        o.match_key() == t.match_key() && (!compare_formatting || o.rpr_sig == t.rpr_sig)
    })
}

fn emit_inline_cluster(
    ctx: &mut MergeContext,
    base_slice: &[InlineToken],
    ours_slice: &[InlineToken],
    theirs_slice: &[InlineToken],
    cluster: &InlineCluster,
    emit: &mut ParaEmitState<'_>,
) -> Result<(), ReviewError> {
    if !cluster.has_theirs {
        return emit_side_del_ins_tokens(ctx, EditSide::Ours, base_slice, ours_slice, emit);
    }
    if !cluster.has_ours {
        return emit_side_del_ins_tokens(ctx, EditSide::Theirs, base_slice, theirs_slice, emit);
    }
    if token_slices_convergent(ours_slice, theirs_slice, ctx.opts.compare_formatting) {
        return emit_side_del_ins_tokens(ctx, EditSide::Ours, base_slice, ours_slice, emit);
    }

    ctx.stats.conflict_count += 1;
    match ctx.opts.conflict_policy {
        MergeConflictPolicy::PreferOurs => {
            emit_side_del_ins_tokens(ctx, EditSide::Ours, base_slice, ours_slice, emit)
        }
        MergeConflictPolicy::PreferTheirs => {
            emit_side_del_ins_tokens(ctx, EditSide::Theirs, base_slice, theirs_slice, emit)
        }
        MergeConflictPolicy::KeepBothAsTracked => {
            let del_author_side = if ours_slice.is_empty() || !theirs_slice.is_empty() {
                EditSide::Ours
            } else {
                EditSide::Theirs
            };
            if !base_slice.is_empty() {
                emit_wrapped_tokens(ctx, del_author_side, EmitKind::Delete, base_slice, emit)?;
            }
            let c_start = *emit.live_cursor;
            if !ours_slice.is_empty() {
                emit_wrapped_tokens(ctx, EditSide::Ours, EmitKind::Insert, ours_slice, emit)?;
            }
            if !theirs_slice.is_empty() {
                emit_wrapped_tokens(ctx, EditSide::Theirs, EmitKind::Insert, theirs_slice, emit)?;
            }
            emit.para_conflicts.push((c_start, *emit.live_cursor));
            Ok(())
        }
    }
}

fn emit_side_del_ins_tokens(
    ctx: &mut MergeContext,
    side: EditSide,
    base_slice: &[InlineToken],
    side_slice: &[InlineToken],
    emit: &mut ParaEmitState<'_>,
) -> Result<(), ReviewError> {
    if !base_slice.is_empty() {
        emit_wrapped_tokens(ctx, side, EmitKind::Delete, base_slice, emit)?;
    }
    if !side_slice.is_empty() {
        emit_wrapped_tokens(ctx, side, EmitKind::Insert, side_slice, emit)?;
    }
    Ok(())
}

fn emit_wrapped_tokens(
    ctx: &mut MergeContext,
    side: EditSide,
    kind: EmitKind,
    tokens: &[InlineToken],
    emit: &mut ParaEmitState<'_>,
) -> Result<(), ReviewError> {
    let items: Vec<EmittedSpanItem<'_>> = tokens
        .iter()
        .map(|tok| match kind {
            EmitKind::Delete => EmittedSpanItem {
                kind: EmitKind::Delete,
                orig_tok: Some(tok),
                rev_tok: None,
            },
            EmitKind::Insert => EmittedSpanItem {
                kind: EmitKind::Insert,
                orig_tok: None,
                rev_tok: Some(tok),
            },
            EmitKind::Equal => EmittedSpanItem {
                kind: EmitKind::Equal,
                orig_tok: Some(tok),
                rev_tok: Some(tok),
            },
        })
        .collect();
    let rev_part = match side {
        EditSide::Ours => emit.story.ours_part,
        EditSide::Theirs => emit.story.theirs_part,
    };
    let emit_ctx = EmitParaRunCtx {
        builder: emit.story.builder,
        orig_part: emit.story.out_part,
        rev_part,
    };
    let nodes = ctx.run_side_emit(side, |sctx| {
        emit_span_nodes(&items, &emit_ctx, sctx, emit.alloc)
    })?;
    if kind == EmitKind::Insert {
        for n in &nodes {
            if let Some(el) = n.as_element() {
                *emit.live_cursor += elem_utf16_len(el, 0);
            }
        }
    }
    ctx.run_side_emit(side, |sctx| {
        wrap_diff_span_nodes(kind, nodes, &emit_ctx, sctx, emit.alloc, emit.children)
    })
}

fn emit_three_way_equal_tokens(
    ctx: &mut MergeContext,
    base_slice: &[InlineToken],
    ours_slice: &[InlineToken],
    theirs_slice: &[InlineToken],
    emit: &mut ParaEmitState<'_>,
) -> Result<bool, ReviewError> {
    let mut changed = false;
    let mut idx = 0usize;
    while idx < base_slice.len() {
        let is_para_atom = matches!(base_slice[idx].payload, TokenPayload::ParaAtom { .. });
        let start = idx;
        idx += 1;
        let first_bucket = equal_token_fmt_bucket(
            &base_slice[start],
            &ours_slice[start],
            &theirs_slice[start],
            ctx.opts.compare_formatting,
        );
        while idx < base_slice.len() && !is_para_atom {
            if matches!(base_slice[idx].payload, TokenPayload::ParaAtom { .. }) {
                break;
            }
            if equal_token_fmt_bucket(
                &base_slice[idx],
                &ours_slice[idx],
                &theirs_slice[idx],
                ctx.opts.compare_formatting,
            ) != first_bucket
            {
                break;
            }
            idx += 1;
        }
        let seg_start_cursor = *emit.live_cursor;
        let (seg_nodes, seg_changed, seg_conflict) = emit_three_way_equal_segment(
            ctx,
            &base_slice[start..idx],
            &ours_slice[start..idx],
            &theirs_slice[start..idx],
            emit.story,
            emit.alloc,
        )?;
        changed |= seg_changed;
        for node in seg_nodes {
            if let Some(el) = node.as_element() {
                *emit.live_cursor += elem_utf16_len(el, 0);
            }
            emit.children.push(node);
        }
        if seg_conflict {
            emit.para_conflicts
                .push((seg_start_cursor, *emit.live_cursor));
        }
    }
    Ok(changed)
}

fn equal_token_fmt_bucket<'a>(
    b: &'a InlineToken,
    o: &'a InlineToken,
    t: &'a InlineToken,
    compare_fmt: bool,
) -> (Vec<String>, Vec<String>, Vec<String>, Option<&'a LinkKey>) {
    if compare_fmt {
        (
            b.rpr_sig.clone(),
            o.rpr_sig.clone(),
            t.rpr_sig.clone(),
            b.link_key.as_ref(),
        )
    } else {
        (
            b.rpr_sig.clone(),
            b.rpr_sig.clone(),
            b.rpr_sig.clone(),
            b.link_key.as_ref(),
        )
    }
}

fn emit_three_way_equal_segment(
    ctx: &mut MergeContext,
    base_seg: &[InlineToken],
    ours_seg: &[InlineToken],
    theirs_seg: &[InlineToken],
    story: MergeStoryParts<'_>,
    alloc: &mut NodeIdAllocator,
) -> Result<(Vec<OoxmlNode>, bool, bool), ReviewError> {
    if matches!(base_seg[0].payload, TokenPayload::ParaAtom { .. }) {
        let items: Vec<EmittedSpanItem<'_>> = base_seg
            .iter()
            .zip(ours_seg.iter())
            .map(|(b, o)| EmittedSpanItem {
                kind: EmitKind::Equal,
                orig_tok: Some(b),
                rev_tok: Some(o),
            })
            .collect();
        let emit_ctx = EmitParaRunCtx {
            builder: story.builder,
            orig_part: story.out_part,
            rev_part: story.ours_part,
        };
        let nodes = ctx.run_side_emit(EditSide::Ours, |sctx| {
            emit_span_nodes(&items, &emit_ctx, sctx, alloc)
        })?;
        return Ok((nodes, false, false));
    }

    let (rpr, rpr_changed, rpr_conflict) = merge_prop_container(
        ctx,
        &ThreeWayPropInput {
            local: "rPr",
            base: base_seg[0].rpr.as_deref(),
            ours: ours_seg[0].rpr.as_deref(),
            theirs: theirs_seg[0].rpr.as_deref(),
            live_sect_pr: None,
        },
        story,
        alloc,
    )?;

    let mut run_children = Vec::new();
    if let Some(rp) = rpr
        && !rp.children.is_empty()
    {
        run_children.push(OoxmlNode::Element(rp));
    }

    let mut text_buf = String::new();
    for tok in base_seg {
        if let Some(piece) = token_text_slice(tok) {
            text_buf.push_str(piece);
        } else {
            if !text_buf.is_empty() {
                run_children.push(OoxmlNode::Element(story.builder.text_elem(
                    alloc.alloc(),
                    alloc.alloc(),
                    false,
                    &text_buf,
                )));
                text_buf.clear();
            }
            if let TokenPayload::RunAtom { elem, .. } = &tok.payload {
                run_children.push(OoxmlNode::Element(clone_fresh_ids(elem, alloc)));
            }
        }
    }
    if !text_buf.is_empty() {
        run_children.push(OoxmlNode::Element(story.builder.text_elem(
            alloc.alloc(),
            alloc.alloc(),
            false,
            &text_buf,
        )));
    }

    let run = story
        .builder
        .elem(alloc.alloc(), NodeKind::Run, "r", Vec::new(), run_children);
    let mut nodes = vec![OoxmlNode::Element(run)];
    if let Some(shell) = &base_seg[0].link_shell {
        let link_el = clone_base_link_shell(shell, nodes, story.builder, alloc);
        nodes = vec![OoxmlNode::Element(link_el)];
    }
    Ok((nodes, rpr_changed, rpr_conflict))
}

fn clone_base_link_shell(
    shell: &OoxmlElement,
    children: Vec<OoxmlNode>,
    builder: &WmlCtx,
    alloc: &mut NodeIdAllocator,
) -> Arc<OoxmlElement> {
    let attrs: Vec<OoxmlAttribute> = shell
        .attributes
        .iter()
        .filter(|a| !is_rsid_attr(a))
        .map(|a| {
            if a.namespace == XmlNamespace::Wml {
                builder.attr(&a.local_name, a.value.as_ref())
            } else {
                a.clone()
            }
        })
        .collect();
    Arc::new(OoxmlElement {
        id: alloc.alloc(),
        kind: shell.kind,
        prefix_tag: builder.prefix_tag,
        namespace: XmlNamespace::Wml,
        local_name: Arc::clone(&shell.local_name),
        meta: shell.meta.clone(),
        attributes: attrs.into_boxed_slice(),
        children: children.into_boxed_slice(),
    })
}

// ---------------------------------------------------------------------------
// 3-way property container merging
// ---------------------------------------------------------------------------

fn merge_prop_container(
    ctx: &mut MergeContext,
    input: &ThreeWayPropInput<'_>,
    story: MergeStoryParts<'_>,
    alloc: &mut NodeIdAllocator,
) -> Result<(Option<Arc<OoxmlElement>>, bool, bool), ReviewError> {
    let ignore_sect = input.local == "pPr";
    let kind = prop_container_kind(input.local);

    if !ctx.opts.compare_formatting {
        let mut nodes = clean_prop_children(input.base, ignore_sect, alloc);
        if let Some(sp) = input.live_sect_pr.clone() {
            nodes.push(OoxmlNode::Element(strip_rsid_attrs(&sp, alloc)));
        }
        let sorted = sort_prop_children(input.local, nodes);
        return Ok((
            (!sorted.is_empty()).then(|| {
                story
                    .builder
                    .elem(alloc.alloc(), kind, input.local, vec![], sorted)
            }),
            false,
            false,
        ));
    }

    let base_fctx = Some(ctx.base_fp_ctx(story.out_part));
    let ours_fctx = Some(ctx.side_fp_ctx(EditSide::Ours, story.ours_part));
    let theirs_fctx = Some(ctx.side_fp_ctx(EditSide::Theirs, story.theirs_part));

    let o_changed =
        !props_equal_with_ctx(input.base, input.ours, ignore_sect, base_fctx, ours_fctx);
    let t_changed = !props_equal_with_ctx(
        input.base,
        input.theirs,
        ignore_sect,
        base_fctx,
        theirs_fctx,
    );

    if !o_changed && !t_changed {
        let mut nodes = clean_prop_children(input.base, ignore_sect, alloc);
        if let Some(sp) = input.live_sect_pr.clone() {
            nodes.push(OoxmlNode::Element(strip_rsid_attrs(&sp, alloc)));
        }
        let sorted = sort_prop_children(input.local, nodes);
        return Ok((
            (!sorted.is_empty()).then(|| {
                story
                    .builder
                    .elem(alloc.alloc(), kind, input.local, vec![], sorted)
            }),
            false,
            false,
        ));
    }

    if !t_changed
        || (o_changed
            && props_equal_with_ctx(
                input.ours,
                input.theirs,
                ignore_sect,
                ours_fctx,
                theirs_fctx,
            ))
    {
        let side_in = SidePropInput {
            local: input.local,
            orig: input.base,
            rev: input.ours,
            live_sect_pr: input.live_sect_pr.clone(),
        };
        let (c, chg) = run_side_prop_diff(ctx, EditSide::Ours, &side_in, story, alloc)?;
        return Ok((c, chg, false));
    }

    if !o_changed {
        let side_in = SidePropInput {
            local: input.local,
            orig: input.base,
            rev: input.theirs,
            live_sect_pr: input.live_sect_pr.clone(),
        };
        let (c, chg) = run_side_prop_diff(ctx, EditSide::Theirs, &side_in, story, alloc)?;
        return Ok((c, chg, false));
    }

    merge_both_changed_props(ctx, input, story, alloc)
}

fn run_side_prop_diff(
    ctx: &mut MergeContext,
    side: EditSide,
    prop_in: &SidePropInput<'_>,
    story: MergeStoryParts<'_>,
    alloc: &mut NodeIdAllocator,
) -> Result<(Option<Arc<OoxmlElement>>, bool), ReviewError> {
    let rev_part = match side {
        EditSide::Ours => story.ours_part,
        EditSide::Theirs => story.theirs_part,
    };
    let input = PropDiffInput {
        local: prop_in.local,
        orig: prop_in.orig,
        rev: prop_in.rev,
        live_sect_pr: prop_in.live_sect_pr.clone(),
        src_rev_part: rev_part,
        dst_part: story.out_part,
    };
    ctx.run_side_emit(side, |sctx| {
        build_diffed_prop_container(&input, story.builder, sctx, alloc)
    })
}

fn group_prop_nodes_by_key(
    nodes: Vec<OoxmlNode>,
    fctx: Option<FingerprintCtx<'_>>,
) -> BTreeMap<(String, String), (Vec<OoxmlNode>, Vec<String>)> {
    let mut map: BTreeMap<(String, String), (Vec<OoxmlNode>, Vec<String>)> = BTreeMap::new();
    for node in nodes {
        let Some(ce) = node.as_element() else {
            continue;
        };
        let key = (
            ce.namespace.as_str().to_owned(),
            ce.local_name.as_ref().to_owned(),
        );
        let sig = node_fingerprint_with_ctx(&node, 0, fctx);
        let entry = map.entry(key).or_default();
        entry.0.push(node);
        entry.1.push(sig);
    }
    for (_, sigs) in map.values_mut() {
        sigs.sort();
    }
    map
}

fn merge_both_changed_props(
    ctx: &mut MergeContext,
    input: &ThreeWayPropInput<'_>,
    story: MergeStoryParts<'_>,
    alloc: &mut NodeIdAllocator,
) -> Result<(Option<Arc<OoxmlElement>>, bool, bool), ReviewError> {
    let local = input.local;
    let base = input.base;
    let ours = input.ours;
    let theirs = input.theirs;
    let live_sect_pr = input.live_sect_pr.clone();
    let ignore_sect = local == "pPr";
    let kind = prop_container_kind(local);

    let mut dummy = NodeIdAllocator::new();
    let base_nodes = clean_prop_children(base, ignore_sect, &mut dummy);
    let ours_nodes = match ours {
        Some(el) => {
            let mut sync = ctx.sync_ctx(EditSide::Ours);
            collect_clean_revised_prop_nodes(
                el,
                ignore_sect,
                story.ours_part,
                story.out_part,
                story.builder,
                &mut sync,
                alloc,
            )?
        }
        None => Vec::new(),
    };
    let theirs_nodes = match theirs {
        Some(el) => {
            let mut sync = ctx.sync_ctx(EditSide::Theirs);
            collect_clean_revised_prop_nodes(
                el,
                ignore_sect,
                story.theirs_part,
                story.out_part,
                story.builder,
                &mut sync,
                alloc,
            )?
        }
        None => Vec::new(),
    };

    let base_map = group_prop_nodes_by_key(base_nodes, Some(ctx.base_fp_ctx(story.out_part)));
    let ours_map = group_prop_nodes_by_key(
        ours_nodes,
        Some(ctx.side_fp_ctx(EditSide::Ours, story.ours_part)),
    );
    let theirs_map = group_prop_nodes_by_key(
        theirs_nodes,
        Some(ctx.side_fp_ctx(EditSide::Theirs, story.theirs_part)),
    );

    let mut all_keys: BTreeSet<(String, String)> = base_map.keys().cloned().collect();
    all_keys.extend(ours_map.keys().cloned());
    all_keys.extend(theirs_map.keys().cloned());

    let mut live_nodes = Vec::new();
    let mut has_conflict = false;
    let mut ours_contributed = false;
    let mut theirs_contributed = false;
    let mut conflict_props: BTreeSet<String> = BTreeSet::new();

    for key in all_keys {
        let b_sigs = base_map.get(&key).map(|v| &v.1);
        let o_sigs = ours_map.get(&key).map(|v| &v.1);
        let t_sigs = theirs_map.get(&key).map(|v| &v.1);
        let o_chg = o_sigs != b_sigs;
        let t_chg = t_sigs != b_sigs;

        if !o_chg && !t_chg {
            if let Some((nodes, _)) = base_map.get(&key) {
                for n in nodes {
                    if let Some(el) = n.as_element() {
                        live_nodes.push(OoxmlNode::Element(clone_fresh_ids(el, alloc)));
                    }
                }
            }
        } else if !t_chg || (o_chg && o_sigs == t_sigs) {
            ours_contributed = true;
            if o_chg && t_chg {
                theirs_contributed = true;
            }
            if let Some((nodes, _)) = ours_map.get(&key) {
                live_nodes.extend(nodes.iter().cloned());
            }
        } else if !o_chg {
            theirs_contributed = true;
            if let Some((nodes, _)) = theirs_map.get(&key) {
                live_nodes.extend(nodes.iter().cloned());
            }
        } else {
            has_conflict = true;
            conflict_props.insert(key.1.clone());
            match ctx.opts.conflict_policy {
                MergeConflictPolicy::PreferTheirs => {
                    theirs_contributed = true;
                    if let Some((nodes, _)) = theirs_map.get(&key) {
                        live_nodes.extend(nodes.iter().cloned());
                    }
                }
                MergeConflictPolicy::PreferOurs => {
                    ours_contributed = true;
                    if let Some((nodes, _)) = ours_map.get(&key) {
                        live_nodes.extend(nodes.iter().cloned());
                    }
                }
                MergeConflictPolicy::KeepBothAsTracked => {
                    ours_contributed = true;
                    theirs_contributed = true;
                    if let Some((nodes, _)) = ours_map.get(&key) {
                        live_nodes.extend(nodes.iter().cloned());
                    }
                }
            }
        }
    }

    if has_conflict {
        ctx.stats.conflict_count += 1;
    }
    if let Some(sp) = live_sect_pr {
        live_nodes.push(OoxmlNode::Element(strip_rsid_attrs(&sp, alloc)));
    }

    let rev_id = ctx.alloc_rev_id()?;
    let author = match (ours_contributed, theirs_contributed) {
        (true, true) => format!(
            "{} & {}",
            ctx.author_for(EditSide::Ours),
            ctx.author_for(EditSide::Theirs)
        ),
        (false, true) => ctx.author_for(EditSide::Theirs).to_owned(),
        _ => ctx.author_for(EditSide::Ours).to_owned(),
    };
    let orig_snap = clean_prop_children(base, ignore_sect, alloc);
    let snap_container = story
        .builder
        .elem(alloc.alloc(), kind, local, Vec::new(), orig_snap);
    let attrs = story.builder.rev_attrs(&rev_id, &author, &ctx.date);
    let change_el = story.builder.generic_wml(
        alloc.alloc(),
        prop_change_local(local),
        attrs,
        vec![OoxmlNode::Element(snap_container)],
    );
    live_nodes.push(OoxmlNode::Element(change_el));

    let sorted = sort_prop_children(local, live_nodes);
    let container = (!sorted.is_empty()).then(|| {
        story
            .builder
            .elem(alloc.alloc(), kind, local, vec![], sorted)
    });
    let emit_conflict_comment =
        has_conflict && ctx.opts.conflict_policy == MergeConflictPolicy::KeepBothAsTracked;
    if emit_conflict_comment {
        ctx.pending_prop_conflict_props.extend(conflict_props);
    }
    Ok((container, true, emit_conflict_comment))
}

// ---------------------------------------------------------------------------
// 3-way table alignment & merge
// ---------------------------------------------------------------------------

fn merge_table_three_way(
    ctx: &mut MergeContext,
    base_tbl: &OoxmlElement,
    ours_tbl: &OoxmlElement,
    theirs_tbl: &OoxmlElement,
    story: MergeStoryParts<'_>,
    alloc: &mut NodeIdAllocator,
) -> Result<Vec<OoxmlNode>, ReviewError> {
    let base_p = parse_table(base_tbl);
    let ours_p = parse_table(ours_tbl);
    let theirs_p = parse_table(theirs_tbl);

    if base_p.rows.is_empty()
        || ours_p.rows.is_empty()
        || theirs_p.rows.is_empty()
        || base_p.rows.len() > MAX_COMPARE_BLOCKS
        || ours_p.rows.len() > MAX_COMPARE_BLOCKS
        || theirs_p.rows.len() > MAX_COMPARE_BLOCKS
    {
        let mut out = Vec::new();
        emit_whole_block_replace_conflict(
            ctx, base_tbl, ours_tbl, theirs_tbl, story, alloc, &mut out,
        )?;
        return Ok(out);
    }

    let base_fctx = ctx.base_fp_ctx(story.out_part);
    let ours_fctx = ctx.side_fp_ctx(EditSide::Ours, story.ours_part);
    let theirs_fctx = ctx.side_fp_ctx(EditSide::Theirs, story.theirs_part);

    let base_rows: Vec<ComparableBlock> = base_p
        .rows
        .iter()
        .map(|r| row_comparable(r, base_fctx))
        .collect();
    let ours_rows: Vec<ComparableBlock> = ours_p
        .rows
        .iter()
        .map(|r| row_comparable(r, ours_fctx))
        .collect();
    let theirs_rows: Vec<ComparableBlock> = theirs_p
        .rows
        .iter()
        .map(|r| row_comparable(r, theirs_fctx))
        .collect();

    let base_fps: Vec<&str> = base_rows.iter().map(|b| b.fingerprint.as_str()).collect();
    let ours_fps: Vec<&str> = ours_rows.iter().map(|b| b.fingerprint.as_str()).collect();
    let theirs_fps: Vec<&str> = theirs_rows.iter().map(|b| b.fingerprint.as_str()).collect();

    let Some(ops_bo) = bounded_myers_diff(&base_fps, &ours_fps, MAX_DIFF_EDIT_STEPS) else {
        let mut out = Vec::new();
        emit_whole_block_replace_conflict(
            ctx, base_tbl, ours_tbl, theirs_tbl, story, alloc, &mut out,
        )?;
        return Ok(out);
    };
    let Some(ops_bt) = bounded_myers_diff(&base_fps, &theirs_fps, MAX_DIFF_EDIT_STEPS) else {
        let mut out = Vec::new();
        emit_whole_block_replace_conflict(
            ctx, base_tbl, ours_tbl, theirs_tbl, story, alloc, &mut out,
        )?;
        return Ok(out);
    };

    let row_pairs_bo = collect_row_pair_plan(&ops_bo, &base_rows, &ours_rows);
    let row_pairs_bt = collect_row_pair_plan(&ops_bt, &base_rows, &theirs_rows);

    let compat_bo = table_grids_compatible(
        base_p.tbl_grid,
        ours_p.tbl_grid,
        &row_pairs_bo,
        &base_p.rows,
        &ours_p.rows,
    );
    let compat_bt = table_grids_compatible(
        base_p.tbl_grid,
        theirs_p.tbl_grid,
        &row_pairs_bt,
        &base_p.rows,
        &theirs_p.rows,
    );
    if !compat_bo || !compat_bt {
        let mut out = Vec::new();
        emit_whole_block_replace_conflict(
            ctx, base_tbl, ours_tbl, theirs_tbl, story, alloc, &mut out,
        )?;
        return Ok(out);
    }

    let ours_plan = build_row_plan(base_p.rows.len(), &row_pairs_bo);
    let theirs_plan = build_row_plan(base_p.rows.len(), &row_pairs_bt);

    let (new_tblpr, tblpr_chg, tblpr_conflict) = merge_prop_container(
        ctx,
        &ThreeWayPropInput {
            local: "tblPr",
            base: base_p.tbl_pr.map(Arc::as_ref),
            ours: ours_p.tbl_pr.map(Arc::as_ref),
            theirs: theirs_p.tbl_pr.map(Arc::as_ref),
            live_sect_pr: None,
        },
        story,
        alloc,
    )?;
    let (new_grid, grid_chg, grid_conflict) = merge_tbl_grid(
        ctx,
        base_p.tbl_grid,
        ours_p.tbl_grid,
        theirs_p.tbl_grid,
        story,
        alloc,
    )?;

    let mut tbl_children = Vec::new();
    if let Some(tp) = new_tblpr {
        tbl_children.push(OoxmlNode::Element(tp));
    }
    if let Some(g) = new_grid {
        tbl_children.push(OoxmlNode::Element(g));
    }

    let mut rows_changed = false;
    let row_sides = SideBlocks {
        ours: &ours_rows,
        theirs: &theirs_rows,
    };
    let mut sink = StoryEmitSink {
        story,
        alloc,
        out: &mut tbl_children,
    };
    for b_idx in 0..=base_rows.len() {
        rows_changed |= emit_table_gap_rows(
            ctx,
            &ours_plan.inserts[b_idx],
            &theirs_plan.inserts[b_idx],
            &row_sides,
            &mut sink,
        )?;
        if b_idx < base_rows.len() {
            rows_changed |= emit_merged_base_row(
                ctx,
                &base_rows[b_idx],
                ours_plan.mapping[b_idx],
                theirs_plan.mapping[b_idx],
                &row_sides,
                &mut sink,
            )?;
        }
    }

    if tblpr_chg || grid_chg || rows_changed {
        ctx.stats.modified_tables += 1;
    }
    let out_tbl = story.builder.elem(
        sink.alloc.alloc(),
        NodeKind::Table,
        "tbl",
        Vec::new(),
        tbl_children,
    );
    let out_node = OoxmlNode::Element(out_tbl);
    if (tblpr_conflict || grid_conflict)
        && let Some(pid) = find_first_para_id_in_node(&out_node)
    {
        ctx.record_prop_conflict_comment(story.out_part, pid, 0, 0);
    }
    Ok(vec![out_node])
}

fn build_row_plan(base_len: usize, pairs: &[(Option<usize>, Option<usize>)]) -> SideBlockPlan {
    let mut mapping = vec![BaseBlockStatus::Deleted; base_len];
    let mut inserts = vec![Vec::new(); base_len + 1];
    let mut pending = Vec::new();

    for &(oi, rj) in pairs {
        match (oi, rj) {
            (Some(b), Some(s)) => {
                if !pending.is_empty() {
                    inserts[b].append(&mut pending);
                }
                mapping[b] = BaseBlockStatus::Modified(s);
            }
            (Some(b), None) => {
                if !pending.is_empty() {
                    inserts[b].append(&mut pending);
                }
                mapping[b] = BaseBlockStatus::Deleted;
            }
            (None, Some(s)) => pending.push(s),
            (None, None) => {}
        }
    }
    if !pending.is_empty() {
        inserts[base_len].extend(pending);
    }
    SideBlockPlan { mapping, inserts }
}

fn merge_tbl_grid(
    ctx: &mut MergeContext,
    base_grid: Option<&Arc<OoxmlElement>>,
    ours_grid: Option<&Arc<OoxmlElement>>,
    theirs_grid: Option<&Arc<OoxmlElement>>,
    story: MergeStoryParts<'_>,
    alloc: &mut NodeIdAllocator,
) -> Result<(Option<Arc<OoxmlElement>>, bool, bool), ReviewError> {
    let (Some(bg), Some(og), Some(tg)) = (base_grid, ours_grid, theirs_grid) else {
        return Ok((None, false, false));
    };
    let b_sigs = ordered_grid_col_sigs(bg);
    let o_sigs = ordered_grid_col_sigs(og);
    let t_sigs = ordered_grid_col_sigs(tg);
    let o_chg = o_sigs != b_sigs;
    let t_chg = t_sigs != b_sigs;

    if !ctx.opts.compare_formatting || (!o_chg && !t_chg) {
        let clean = clean_prop_children(Some(bg), false, alloc);
        return Ok((
            Some(
                story
                    .builder
                    .elem(alloc.alloc(), NodeKind::TableGrid, "tblGrid", vec![], clean),
            ),
            false,
            false,
        ));
    }
    if !t_chg || (o_chg && o_sigs == t_sigs) {
        let emit_ctx = EmitParaRunCtx {
            builder: story.builder,
            orig_part: story.out_part,
            rev_part: story.ours_part,
        };
        let (g, chg) = ctx.run_side_emit(EditSide::Ours, |sctx| {
            build_diffed_tbl_grid(base_grid, ours_grid, &emit_ctx, sctx, alloc)
        })?;
        return Ok((g, chg, false));
    }
    if !o_chg {
        let emit_ctx = EmitParaRunCtx {
            builder: story.builder,
            orig_part: story.out_part,
            rev_part: story.theirs_part,
        };
        let (g, chg) = ctx.run_side_emit(EditSide::Theirs, |sctx| {
            build_diffed_tbl_grid(base_grid, theirs_grid, &emit_ctx, sctx, alloc)
        })?;
        return Ok((g, chg, false));
    }

    ctx.stats.conflict_count += 1;
    let (win_side, win_grid, emit_comment) = match ctx.opts.conflict_policy {
        MergeConflictPolicy::PreferTheirs => (EditSide::Theirs, theirs_grid, false),
        MergeConflictPolicy::PreferOurs => (EditSide::Ours, ours_grid, false),
        MergeConflictPolicy::KeepBothAsTracked => (EditSide::Ours, ours_grid, true),
    };
    let rev_part = match win_side {
        EditSide::Ours => story.ours_part,
        EditSide::Theirs => story.theirs_part,
    };
    let emit_ctx = EmitParaRunCtx {
        builder: story.builder,
        orig_part: story.out_part,
        rev_part,
    };
    let (g, chg) = ctx.run_side_emit(win_side, |sctx| {
        build_diffed_tbl_grid(base_grid, win_grid, &emit_ctx, sctx, alloc)
    })?;
    Ok((g, chg, emit_comment))
}

fn emit_table_gap_rows(
    ctx: &mut MergeContext,
    ours_ins: &[usize],
    theirs_ins: &[usize],
    sides: &SideBlocks<'_>,
    sink: &mut StoryEmitSink<'_>,
) -> Result<bool, ReviewError> {
    if ours_ins.is_empty() && theirs_ins.is_empty() {
        return Ok(false);
    }
    let mut changed = false;
    if theirs_ins.is_empty() {
        for &oi in ours_ins {
            emit_marked_side_row(
                ctx,
                EditSide::Ours,
                false,
                &sides.ours[oi].elem,
                sink.story,
                sink.alloc,
                sink.out,
            )?;
            changed = true;
        }
        return Ok(changed);
    }
    if ours_ins.is_empty() {
        for &ti in theirs_ins {
            emit_marked_side_row(
                ctx,
                EditSide::Theirs,
                false,
                &sides.theirs[ti].elem,
                sink.story,
                sink.alloc,
                sink.out,
            )?;
            changed = true;
        }
        return Ok(changed);
    }

    let ours_fps: Vec<&str> = ours_ins
        .iter()
        .map(|&oi| sides.ours[oi].fingerprint.as_str())
        .collect();
    let theirs_fps: Vec<&str> = theirs_ins
        .iter()
        .map(|&ti| sides.theirs[ti].fingerprint.as_str())
        .collect();
    if let Some(ops) = bounded_myers_diff(&ours_fps, &theirs_fps, MAX_DIFF_EDIT_STEPS) {
        let mut idx = 0usize;
        while idx < ops.len() {
            if let DiffOp::Equal(oi_pos, ti_pos) = ops[idx] {
                let row_node_idx = sink.out.len();
                emit_marked_side_row(
                    ctx,
                    EditSide::Ours,
                    false,
                    &sides.ours[ours_ins[oi_pos]].elem,
                    sink.story,
                    sink.alloc,
                    sink.out,
                )?;
                if let Some(node) = sink.out.get(row_node_idx) {
                    record_block_anchors(
                        ctx,
                        SourceSide::Theirs,
                        sink.story.theirs_part,
                        &sides.theirs[theirs_ins[ti_pos]].elem,
                        sink.story.out_part,
                        node,
                    );
                }
                changed = true;
                idx += 1;
                continue;
            }
            let mut o_hunk = Vec::new();
            let mut t_hunk = Vec::new();
            while idx < ops.len() && !matches!(ops[idx], DiffOp::Equal(_, _)) {
                match ops[idx] {
                    DiffOp::Delete(oi_pos) => o_hunk.push(ours_ins[oi_pos]),
                    DiffOp::Insert(ti_pos) => t_hunk.push(theirs_ins[ti_pos]),
                    DiffOp::Equal(_, _) => break,
                }
                idx += 1;
            }
            changed |= emit_table_gap_conflict_hunk(ctx, &o_hunk, &t_hunk, sides, sink)?;
        }
    } else {
        changed |= emit_table_gap_conflict_hunk(ctx, ours_ins, theirs_ins, sides, sink)?;
    }
    Ok(changed)
}

fn emit_table_gap_conflict_hunk(
    ctx: &mut MergeContext,
    o_hunk: &[usize],
    t_hunk: &[usize],
    sides: &SideBlocks<'_>,
    sink: &mut StoryEmitSink<'_>,
) -> Result<bool, ReviewError> {
    if t_hunk.is_empty() {
        for &oi in o_hunk {
            emit_marked_side_row(
                ctx,
                EditSide::Ours,
                false,
                &sides.ours[oi].elem,
                sink.story,
                sink.alloc,
                sink.out,
            )?;
        }
        return Ok(!o_hunk.is_empty());
    }
    if o_hunk.is_empty() {
        for &ti in t_hunk {
            emit_marked_side_row(
                ctx,
                EditSide::Theirs,
                false,
                &sides.theirs[ti].elem,
                sink.story,
                sink.alloc,
                sink.out,
            )?;
        }
        return Ok(!t_hunk.is_empty());
    }

    ctx.stats.conflict_count += 1;
    match ctx.opts.conflict_policy {
        MergeConflictPolicy::PreferOurs => {
            for &oi in o_hunk {
                emit_marked_side_row(
                    ctx,
                    EditSide::Ours,
                    false,
                    &sides.ours[oi].elem,
                    sink.story,
                    sink.alloc,
                    sink.out,
                )?;
            }
        }
        MergeConflictPolicy::PreferTheirs => {
            for &ti in t_hunk {
                emit_marked_side_row(
                    ctx,
                    EditSide::Theirs,
                    false,
                    &sides.theirs[ti].elem,
                    sink.story,
                    sink.alloc,
                    sink.out,
                )?;
            }
        }
        MergeConflictPolicy::KeepBothAsTracked => {
            let start_idx = sink.out.len();
            for &oi in o_hunk {
                emit_marked_side_row(
                    ctx,
                    EditSide::Ours,
                    false,
                    &sides.ours[oi].elem,
                    sink.story,
                    sink.alloc,
                    sink.out,
                )?;
            }
            for &ti in t_hunk {
                emit_marked_side_row(
                    ctx,
                    EditSide::Theirs,
                    false,
                    &sides.theirs[ti].elem,
                    sink.story,
                    sink.alloc,
                    sink.out,
                )?;
            }
            if let Some(pid) = sink.out[start_idx..]
                .iter()
                .find_map(find_first_para_id_in_node)
            {
                ctx.record_conflict_comment(sink.story.out_part, pid, 0, 0);
            }
        }
    }
    Ok(true)
}

fn emit_marked_side_row(
    ctx: &mut MergeContext,
    side: EditSide,
    deleted: bool,
    tr: &OoxmlElement,
    story: MergeStoryParts<'_>,
    alloc: &mut NodeIdAllocator,
    tbl_children: &mut Vec<OoxmlNode>,
) -> Result<(), ReviewError> {
    let rev_part = match side {
        EditSide::Ours => story.ours_part,
        EditSide::Theirs => story.theirs_part,
    };
    let emit_ctx = EmitParaRunCtx {
        builder: story.builder,
        orig_part: story.out_part,
        rev_part,
    };
    let row = ctx.run_side_emit(side, |sctx| {
        build_marked_row(tr, deleted, &emit_ctx, sctx, alloc)
    })?;
    let node = OoxmlNode::Element(row);
    let (src_side, src_part) = if deleted {
        (SourceSide::Base, story.out_part)
    } else {
        (side.as_source(), rev_part)
    };
    record_block_anchors(ctx, src_side, src_part, tr, story.out_part, &node);
    tbl_children.push(node);
    Ok(())
}

fn emit_merged_base_row(
    ctx: &mut MergeContext,
    base_row: &ComparableBlock,
    ours_status: BaseBlockStatus,
    theirs_status: BaseBlockStatus,
    sides: &SideBlocks<'_>,
    sink: &mut StoryEmitSink<'_>,
) -> Result<bool, ReviewError> {
    match (ours_status, theirs_status) {
        (BaseBlockStatus::Deleted, BaseBlockStatus::Deleted) => {
            emit_marked_side_row(
                ctx,
                EditSide::Ours,
                true,
                &base_row.elem,
                sink.story,
                sink.alloc,
                sink.out,
            )?;
            Ok(true)
        }
        (BaseBlockStatus::Deleted, BaseBlockStatus::Modified(ti)) => {
            if sides.theirs[ti].fingerprint == base_row.fingerprint {
                emit_marked_side_row(
                    ctx,
                    EditSide::Ours,
                    true,
                    &base_row.elem,
                    sink.story,
                    sink.alloc,
                    sink.out,
                )?;
                return Ok(true);
            }
            emit_row_delete_vs_modify(
                ctx,
                EditSide::Ours,
                base_row,
                &sides.theirs[ti],
                sink.story,
                sink.alloc,
                sink.out,
            )
        }
        (BaseBlockStatus::Modified(oi), BaseBlockStatus::Deleted) => {
            if sides.ours[oi].fingerprint == base_row.fingerprint {
                emit_marked_side_row(
                    ctx,
                    EditSide::Theirs,
                    true,
                    &base_row.elem,
                    sink.story,
                    sink.alloc,
                    sink.out,
                )?;
                return Ok(true);
            }
            emit_row_delete_vs_modify(
                ctx,
                EditSide::Theirs,
                base_row,
                &sides.ours[oi],
                sink.story,
                sink.alloc,
                sink.out,
            )
        }
        (BaseBlockStatus::Modified(oi), BaseBlockStatus::Modified(ti)) => {
            let o_row = &sides.ours[oi];
            let t_row = &sides.theirs[ti];
            let o_same = o_row.fingerprint == base_row.fingerprint;
            let t_same = t_row.fingerprint == base_row.fingerprint;
            if o_same && t_same {
                let node = OoxmlNode::Element(clone_fresh_ids(&base_row.elem, sink.alloc));
                record_block_anchors(
                    ctx,
                    SourceSide::Base,
                    sink.story.out_part,
                    &base_row.elem,
                    sink.story.out_part,
                    &node,
                );
                record_block_anchors(
                    ctx,
                    SourceSide::Ours,
                    sink.story.ours_part,
                    &o_row.elem,
                    sink.story.out_part,
                    &node,
                );
                record_block_anchors(
                    ctx,
                    SourceSide::Theirs,
                    sink.story.theirs_part,
                    &t_row.elem,
                    sink.story.out_part,
                    &node,
                );
                sink.out.push(node);
                return Ok(false);
            }
            if t_same || o_row.fingerprint == t_row.fingerprint {
                return emit_single_side_matched_row(
                    ctx,
                    EditSide::Ours,
                    &base_row.elem,
                    &o_row.elem,
                    sink.story,
                    sink.alloc,
                    sink.out,
                );
            }
            if o_same {
                return emit_single_side_matched_row(
                    ctx,
                    EditSide::Theirs,
                    &base_row.elem,
                    &t_row.elem,
                    sink.story,
                    sink.alloc,
                    sink.out,
                );
            }
            merge_both_modified_row(
                ctx,
                &base_row.elem,
                &o_row.elem,
                &t_row.elem,
                sink.story,
                sink.alloc,
                sink.out,
            )
        }
        _ => Ok(false),
    }
}

fn emit_single_side_matched_row(
    ctx: &mut MergeContext,
    side: EditSide,
    base_tr: &OoxmlElement,
    side_tr: &OoxmlElement,
    story: MergeStoryParts<'_>,
    alloc: &mut NodeIdAllocator,
    tbl_children: &mut Vec<OoxmlNode>,
) -> Result<bool, ReviewError> {
    let rev_part = match side {
        EditSide::Ours => story.ours_part,
        EditSide::Theirs => story.theirs_part,
    };
    let emit_ctx = EmitParaRunCtx {
        builder: story.builder,
        orig_part: story.out_part,
        rev_part,
    };
    let (nodes, chg, _) = ctx.run_side_emit(side, |sctx| {
        diff_matched_row(base_tr, side_tr, &emit_ctx, sctx, alloc)
    })?;
    for n in &nodes {
        record_block_anchors(
            ctx,
            SourceSide::Base,
            story.out_part,
            base_tr,
            story.out_part,
            n,
        );
        record_block_anchors(ctx, side.as_source(), rev_part, side_tr, story.out_part, n);
    }
    tbl_children.extend(nodes);
    Ok(chg)
}

fn emit_row_delete_vs_modify(
    ctx: &mut MergeContext,
    deleted_by: EditSide,
    base_row: &ComparableBlock,
    mod_row: &ComparableBlock,
    story: MergeStoryParts<'_>,
    alloc: &mut NodeIdAllocator,
    tbl_children: &mut Vec<OoxmlNode>,
) -> Result<bool, ReviewError> {
    let modified_by = match deleted_by {
        EditSide::Ours => EditSide::Theirs,
        EditSide::Theirs => EditSide::Ours,
    };
    ctx.stats.conflict_count += 1;
    match ctx.opts.conflict_policy {
        MergeConflictPolicy::PreferOurs => {
            if deleted_by == EditSide::Ours {
                emit_marked_side_row(
                    ctx,
                    EditSide::Ours,
                    true,
                    &base_row.elem,
                    story,
                    alloc,
                    tbl_children,
                )?;
                Ok(true)
            } else {
                emit_single_side_matched_row(
                    ctx,
                    EditSide::Ours,
                    &base_row.elem,
                    &mod_row.elem,
                    story,
                    alloc,
                    tbl_children,
                )
            }
        }
        MergeConflictPolicy::PreferTheirs => {
            if deleted_by == EditSide::Theirs {
                emit_marked_side_row(
                    ctx,
                    EditSide::Theirs,
                    true,
                    &base_row.elem,
                    story,
                    alloc,
                    tbl_children,
                )?;
                Ok(true)
            } else {
                emit_single_side_matched_row(
                    ctx,
                    EditSide::Theirs,
                    &base_row.elem,
                    &mod_row.elem,
                    story,
                    alloc,
                    tbl_children,
                )
            }
        }
        MergeConflictPolicy::KeepBothAsTracked => {
            let start_idx = tbl_children.len();
            if deleted_by == EditSide::Ours {
                emit_marked_side_row(
                    ctx,
                    EditSide::Ours,
                    true,
                    &base_row.elem,
                    story,
                    alloc,
                    tbl_children,
                )?;
                emit_marked_side_row(
                    ctx,
                    EditSide::Theirs,
                    false,
                    &mod_row.elem,
                    story,
                    alloc,
                    tbl_children,
                )?;
            } else {
                emit_marked_side_row(
                    ctx,
                    EditSide::Ours,
                    false,
                    &mod_row.elem,
                    story,
                    alloc,
                    tbl_children,
                )?;
                emit_marked_side_row(
                    ctx,
                    EditSide::Theirs,
                    true,
                    &base_row.elem,
                    story,
                    alloc,
                    tbl_children,
                )?;
            }
            if let Some(pid) = tbl_children[start_idx..]
                .iter()
                .find_map(find_first_para_id_in_node)
            {
                ctx.record_conflict_comment(story.out_part, pid, 0, 0);
            }
            let _ = modified_by;
            Ok(true)
        }
    }
}

fn merge_both_modified_row(
    ctx: &mut MergeContext,
    base_tr: &OoxmlElement,
    ours_tr: &OoxmlElement,
    theirs_tr: &OoxmlElement,
    story: MergeStoryParts<'_>,
    alloc: &mut NodeIdAllocator,
    tbl_children: &mut Vec<OoxmlNode>,
) -> Result<bool, ReviewError> {
    let base_cells = row_cells(base_tr);
    let ours_cells = row_cells(ours_tr);
    let theirs_cells = row_cells(theirs_tr);
    if base_cells.len() != ours_cells.len() || base_cells.len() != theirs_cells.len() {
        ctx.stats.conflict_count += 1;
        match ctx.opts.conflict_policy {
            MergeConflictPolicy::PreferOurs => {
                return emit_single_side_matched_row(
                    ctx,
                    EditSide::Ours,
                    base_tr,
                    ours_tr,
                    story,
                    alloc,
                    tbl_children,
                );
            }
            MergeConflictPolicy::PreferTheirs => {
                return emit_single_side_matched_row(
                    ctx,
                    EditSide::Theirs,
                    base_tr,
                    theirs_tr,
                    story,
                    alloc,
                    tbl_children,
                );
            }
            MergeConflictPolicy::KeepBothAsTracked => {
                let start_idx = tbl_children.len();
                emit_marked_side_row(
                    ctx,
                    EditSide::Ours,
                    true,
                    base_tr,
                    story,
                    alloc,
                    tbl_children,
                )?;
                emit_marked_side_row(
                    ctx,
                    EditSide::Ours,
                    false,
                    ours_tr,
                    story,
                    alloc,
                    tbl_children,
                )?;
                emit_marked_side_row(
                    ctx,
                    EditSide::Theirs,
                    false,
                    theirs_tr,
                    story,
                    alloc,
                    tbl_children,
                )?;
                if let Some(pid) = tbl_children[start_idx..]
                    .iter()
                    .find_map(find_first_para_id_in_node)
                {
                    ctx.record_conflict_comment(story.out_part, pid, 0, 0);
                }
                return Ok(true);
            }
        }
    }

    let (new_trpr, mut changed, trpr_conflict) = merge_prop_container(
        ctx,
        &ThreeWayPropInput {
            local: "trPr",
            base: find_child_wml(base_tr, "trPr"),
            ours: find_child_wml(ours_tr, "trPr"),
            theirs: find_child_wml(theirs_tr, "trPr"),
            live_sect_pr: None,
        },
        story,
        alloc,
    )?;

    let mut row_children = Vec::new();
    if let Some(trpr) = new_trpr {
        row_children.push(OoxmlNode::Element(trpr));
    }
    let row_conflict = trpr_conflict;
    for ((bc, oc), tc) in base_cells
        .iter()
        .zip(ours_cells.iter())
        .zip(theirs_cells.iter())
    {
        let (cell_el, cell_chg) = merge_matched_cell(ctx, bc, oc, tc, story, alloc)?;
        changed |= cell_chg;
        row_children.push(OoxmlNode::Element(cell_el));
    }
    let row_el = story.builder.elem(
        alloc.alloc(),
        NodeKind::TableRow,
        "tr",
        vec![],
        row_children,
    );
    let node = OoxmlNode::Element(row_el);
    if row_conflict && let Some(pid) = find_first_para_id_in_node(&node) {
        ctx.record_prop_conflict_comment(story.out_part, pid, 0, 0);
    }
    tbl_children.push(node);
    Ok(changed)
}

fn find_child_wml<'a>(elem: &'a OoxmlElement, local: &str) -> Option<&'a OoxmlElement> {
    elem.children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml(local))
        .map(Arc::as_ref)
}

fn merge_matched_cell(
    ctx: &mut MergeContext,
    base_tc: &OoxmlElement,
    ours_tc: &OoxmlElement,
    theirs_tc: &OoxmlElement,
    story: MergeStoryParts<'_>,
    alloc: &mut NodeIdAllocator,
) -> Result<(Arc<OoxmlElement>, bool), ReviewError> {
    let (new_tcpr, tcpr_chg, tcpr_conflict) = merge_prop_container(
        ctx,
        &ThreeWayPropInput {
            local: "tcPr",
            base: find_child_wml(base_tc, "tcPr"),
            ours: find_child_wml(ours_tc, "tcPr"),
            theirs: find_child_wml(theirs_tc, "tcPr"),
            live_sect_pr: None,
        },
        story,
        alloc,
    )?;

    let cell_blocks = |tc: &OoxmlElement| -> Vec<Arc<OoxmlElement>> {
        tc.children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .filter(|e| !e.is_wml("tcPr"))
            .cloned()
            .collect()
    };
    let prev_stats = ctx.stats;
    let merged_blocks = merge_block_slices(
        ctx,
        &cell_blocks(base_tc),
        &cell_blocks(ours_tc),
        &cell_blocks(theirs_tc),
        story,
        alloc,
    )?;
    let blocks_chg = prev_stats != ctx.stats;

    let mut children = Vec::new();
    if let Some(tcpr) = new_tcpr {
        children.push(OoxmlNode::Element(tcpr));
    }
    children.extend(merged_blocks);
    let cell_el = story
        .builder
        .elem(alloc.alloc(), NodeKind::TableCell, "tc", vec![], children);
    if tcpr_conflict
        && let Some(pid) = find_first_para_id_in_node(&OoxmlNode::Element(Arc::clone(&cell_el)))
    {
        ctx.record_prop_conflict_comment(story.out_part, pid, 0, 0);
    }
    Ok((cell_el, tcpr_chg || blocks_chg))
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

fn resolve_thread_to_out(
    ctx: &MergeContext,
    side: SourceSide,
    thread: &ExtractedCommentThread,
) -> Option<ResolvedThread> {
    let mapped_part = match side {
        SourceSide::Base => thread.part_id.clone(),
        SourceSide::Ours => ctx
            .ours
            .matched_hf_rev_to_out
            .get(&thread.part_id)
            .cloned()
            .unwrap_or_else(|| thread.part_id.clone()),
        SourceSide::Theirs => ctx
            .theirs
            .matched_hf_rev_to_out
            .get(&thread.part_id)
            .cloned()
            .unwrap_or_else(|| thread.part_id.clone()),
    };
    let (out_part, out_para) = ctx
        .anchor_map
        .get(&(side, thread.part_id.clone(), thread.para_node_id))
        .cloned()
        .or_else(|| {
            ctx.fallback_first_para
                .get(&mapped_part)
                .map(|&pid| (mapped_part.clone(), pid))
        })
        .or_else(|| {
            let main = ctx.out_pkg.main_part_id().clone();
            ctx.fallback_first_para.get(&main).map(|&pid| (main, pid))
        })?;
    let key = ThreadDedupKey {
        part_id: out_part,
        para_id: out_para,
        author: thread.root.author.clone(),
        text: normalize_comment_text(&thread.root.text),
    };
    Some(ResolvedThread {
        key,
        orig_para_id: thread.root.para_id.clone(),
        root: thread.root.clone(),
        replies: thread.replies.clone(),
        done: thread.done,
        start: thread.start,
        end: thread.end,
    })
}

fn normalize_comment_text(raw: &str) -> String {
    raw.replace("\r\n", "\n").replace('\r', "\n")
}

fn sanitize_comment_author(author: &str, initials: Option<&str>, fallback: &str) -> AuthorIdentity {
    let candidate = if author.trim().is_empty() || !is_valid_xml_text(author) {
        fallback
    } else {
        author
    };
    let clipped = clip_utf8_bytes(candidate, MAX_AUTHOR_NAME_BYTES);
    AuthorIdentity::new(clipped, initials)
        .or_else(|_| AuthorIdentity::new(clipped, None))
        .unwrap_or_else(|_| AuthorIdentity {
            name: fallback.to_owned(),
            initials: fallback.chars().take(1).collect(),
        })
}

fn clip_utf8_bytes(s: &str, max_bytes: usize) -> &str {
    if s.len() <= max_bytes {
        return s;
    }
    let mut end = max_bytes;
    while end > 0 && !s.is_char_boundary(end) {
        end -= 1;
    }
    &s[..end]
}

fn sanitize_comment_date(raw: Option<&str>, fallback: &str) -> Option<String> {
    raw.filter(|d| !d.trim().is_empty() && is_valid_xml_text(d) && !d.contains(['\n', '\r', '\t']))
        .map(str::to_owned)
        .or_else(|| Some(fallback.to_owned()))
}

fn find_base_match(base_list: &[ResolvedThread], cand: &ResolvedThread) -> Option<usize> {
    base_list.iter().position(|b| {
        b.key == cand.key
            || (b.orig_para_id.is_some()
                && b.orig_para_id == cand.orig_para_id
                && b.key.part_id == cand.key.part_id
                && b.key.author == cand.key.author
                && b.key.text == cand.key.text)
    })
}

fn clamp_anchor_range_for_para(para: &OoxmlElement, start: usize, end: usize) -> (usize, usize) {
    let mut utf16_units = Vec::new();
    collect_live_utf16_units(para, &mut utf16_units, 0);
    let max_len = utf16_units.len();
    let s = snap_off_surrogate(&utf16_units, start.min(max_len));
    let e = snap_off_surrogate(&utf16_units, end.min(max_len).max(s));
    (s, e)
}

fn collect_live_utf16_units(elem: &OoxmlElement, units: &mut Vec<u16>, depth: usize) {
    if depth > MAX_MERGE_DEPTH || is_skipped_comment_anchor_elem(elem) {
        return;
    }
    if elem.kind == NodeKind::Text || elem.is_wml("t") {
        for t in elem.children.iter().filter_map(OoxmlNode::as_text) {
            units.extend(t.value.encode_utf16());
        }
        return;
    }
    if is_inline_unit_atom(elem) {
        units.push(0x0020);
        return;
    }
    for child in &elem.children {
        if let Some(ce) = child.as_element() {
            collect_live_utf16_units(ce, units, depth + 1);
        }
    }
}

fn snap_off_surrogate(units: &[u16], pos: usize) -> usize {
    if pos > 0
        && pos < units.len()
        && (0xD800..=0xDBFF).contains(&units[pos - 1])
        && (0xDC00..=0xDFFF).contains(&units[pos])
    {
        pos - 1
    } else {
        pos
    }
}

fn reply_sig(r: &CommentEntry) -> (String, String) {
    (r.author.clone(), normalize_comment_text(&r.text))
}

struct MergedThreadPlan {
    thread: ResolvedThread,
    added_count: usize,
}

fn build_merged_thread_plans(
    ctx: &MergeContext,
    base_comments: &[ExtractedCommentThread],
    ours_comments: &[ExtractedCommentThread],
    theirs_comments: &[ExtractedCommentThread],
) -> Vec<MergedThreadPlan> {
    let base_res: Vec<ResolvedThread> = base_comments
        .iter()
        .filter_map(|t| resolve_thread_to_out(ctx, SourceSide::Base, t))
        .collect();
    if !ctx.opts.merge_comments {
        return base_res
            .into_iter()
            .map(|thread| MergedThreadPlan {
                thread,
                added_count: 0,
            })
            .collect();
    }

    let ours_res: Vec<ResolvedThread> = ours_comments
        .iter()
        .filter_map(|t| resolve_thread_to_out(ctx, SourceSide::Ours, t))
        .collect();
    let theirs_res: Vec<ResolvedThread> = theirs_comments
        .iter()
        .filter_map(|t| resolve_thread_to_out(ctx, SourceSide::Theirs, t))
        .collect();

    let mut matched_ours_to_base: BTreeMap<usize, ResolvedThread> = BTreeMap::new();
    let mut new_ours = Vec::new();
    for ot in ours_res {
        if let Some(b_idx) = find_base_match(&base_res, &ot) {
            matched_ours_to_base.entry(b_idx).or_insert(ot);
        } else {
            new_ours.push(ot);
        }
    }

    let mut matched_theirs_to_base: BTreeMap<usize, ResolvedThread> = BTreeMap::new();
    let mut new_theirs = Vec::new();
    for tt in theirs_res {
        if let Some(b_idx) = find_base_match(&base_res, &tt) {
            matched_theirs_to_base.entry(b_idx).or_insert(tt);
        } else {
            new_theirs.push(tt);
        }
    }

    let mut plans = Vec::new();
    for (b_idx, bt) in base_res.into_iter().enumerate() {
        let om = matched_ours_to_base.remove(&b_idx);
        let tm = matched_theirs_to_base.remove(&b_idx);
        if let Some(plan) = merge_existing_base_thread(bt, om, tm, ctx.opts.conflict_policy) {
            plans.push(plan);
        }
    }

    let mut seen_new_keys: BTreeMap<ThreadDedupKey, usize> = BTreeMap::new();
    for ot in new_ours {
        if let Some(&pos) = seen_new_keys.get(&ot.key) {
            merge_duplicate_new_thread(&mut plans[pos], ot);
        } else {
            let pos = plans.len();
            seen_new_keys.insert(ot.key.clone(), pos);
            let added_count = 1 + ot.replies.len();
            plans.push(MergedThreadPlan {
                thread: ot,
                added_count,
            });
        }
    }
    for tt in new_theirs {
        if let Some(&pos) = seen_new_keys.get(&tt.key) {
            merge_duplicate_new_thread(&mut plans[pos], tt);
        } else {
            let pos = plans.len();
            seen_new_keys.insert(tt.key.clone(), pos);
            let added_count = 1 + tt.replies.len();
            plans.push(MergedThreadPlan {
                thread: tt,
                added_count,
            });
        }
    }
    plans
}

fn thread_modified_against_base(base: &ResolvedThread, side: &ResolvedThread) -> bool {
    if side.done != base.done || side.replies.len() != base.replies.len() {
        return true;
    }
    let base_replies: BTreeSet<(String, String)> = base.replies.iter().map(reply_sig).collect();
    side.replies
        .iter()
        .any(|reply| !base_replies.contains(&reply_sig(reply)))
}

fn keep_one_sided_base_thread(
    base: &ResolvedThread,
    kept: &ResolvedThread,
    keep_policy: MergeConflictPolicy,
    policy: MergeConflictPolicy,
) -> bool {
    policy == keep_policy
        || policy == MergeConflictPolicy::KeepBothAsTracked
        || thread_modified_against_base(base, kept)
}

fn merge_existing_base_thread(
    mut bt: ResolvedThread,
    om: Option<ResolvedThread>,
    tm: Option<ResolvedThread>,
    policy: MergeConflictPolicy,
) -> Option<MergedThreadPlan> {
    let (o_t, t_t) = match (om, tm) {
        (None, None) => return None,
        (Some(o), None) => {
            if keep_one_sided_base_thread(&bt, &o, MergeConflictPolicy::PreferOurs, policy) {
                (Some(o), None)
            } else {
                return None;
            }
        }
        (None, Some(t)) => {
            if keep_one_sided_base_thread(&bt, &t, MergeConflictPolicy::PreferTheirs, policy) {
                (None, Some(t))
            } else {
                return None;
            }
        }
        (Some(o), Some(t)) => (Some(o), Some(t)),
    };

    let mut seen_replies: BTreeSet<(String, String)> = bt.replies.iter().map(reply_sig).collect();
    let mut added_count = 0usize;
    let mut done = bt.done;
    for side_t in [o_t, t_t].into_iter().flatten() {
        if side_t.done != bt.done {
            done = side_t.done;
        }
        for r in side_t.replies {
            if seen_replies.insert(reply_sig(&r)) {
                bt.replies.push(r);
                added_count += 1;
            }
        }
    }
    bt.done = done;
    Some(MergedThreadPlan {
        thread: bt,
        added_count,
    })
}

fn merge_duplicate_new_thread(existing: &mut MergedThreadPlan, dup: ResolvedThread) {
    let mut seen: BTreeSet<(String, String)> =
        existing.thread.replies.iter().map(reply_sig).collect();
    for r in dup.replies {
        if seen.insert(reply_sig(&r)) {
            existing.thread.replies.push(r);
            existing.added_count += 1;
        }
    }
    existing.thread.done |= dup.done;
}

fn apply_comments_and_conflicts(
    ctx: &mut MergeContext,
    base_comments: &[ExtractedCommentThread],
    ours_comments: &[ExtractedCommentThread],
    theirs_comments: &[ExtractedCommentThread],
) -> Result<usize, ReviewError> {
    let plans = build_merged_thread_plans(ctx, base_comments, ours_comments, theirs_comments);
    if plans.is_empty() && ctx.pending_conflicts.is_empty() {
        return Ok(0);
    }

    let conflict_text = ctx.conflict_comment_text();
    let conflict_cfg = TrackedAuthoringConfig {
        author: AuthorIdentity {
            name: "Merge".to_owned(),
            initials: "M".to_owned(),
        },
        date_override: Some(ctx.date.clone()),
    };

    let mut store = TreePackageStore::new(ctx.out_pkg.clone());
    let mut merged_count = 0usize;
    let mut seen_conflicts: BTreeSet<(PartId, NodeId, usize, usize)> = BTreeSet::new();

    for pending in &ctx.pending_conflicts {
        if !seen_conflicts.insert((
            pending.part_id.clone(),
            pending.para_id,
            pending.start,
            pending.end,
        )) {
            continue;
        }
        let Some((s, e)) = clamped_range_in_store(
            store.package(),
            &pending.part_id,
            pending.para_id,
            pending.start,
            pending.end,
        ) else {
            continue;
        };
        let text = pending.detail.as_deref().unwrap_or(&conflict_text);
        let _ = CommentService::create_comment(
            &mut store,
            &pending.part_id,
            pending.para_id,
            s,
            e,
            text,
            &conflict_cfg,
        )?;
    }

    for plan in plans {
        let Some((s, e)) = clamped_range_in_store(
            store.package(),
            &plan.thread.key.part_id,
            plan.thread.key.para_id,
            plan.thread.start,
            plan.thread.end,
        ) else {
            continue;
        };
        let root_cfg = TrackedAuthoringConfig {
            author: sanitize_comment_author(
                &plan.thread.root.author,
                plan.thread.root.initials.as_deref(),
                &ctx.ours_author,
            ),
            date_override: sanitize_comment_date(plan.thread.root.date.as_deref(), &ctx.date),
        };
        let root_text = normalize_comment_text(&plan.thread.root.text);
        let root_id = CommentService::create_comment(
            &mut store,
            &plan.thread.key.part_id,
            plan.thread.key.para_id,
            s,
            e,
            &root_text,
            &root_cfg,
        )?;
        for reply in &plan.thread.replies {
            let reply_cfg = TrackedAuthoringConfig {
                author: sanitize_comment_author(
                    &reply.author,
                    reply.initials.as_deref(),
                    &ctx.ours_author,
                ),
                date_override: sanitize_comment_date(reply.date.as_deref(), &ctx.date),
            };
            let reply_text = normalize_comment_text(&reply.text);
            let _ =
                CommentService::reply_to_comment(&mut store, &root_id, &reply_text, &reply_cfg)?;
        }
        if plan.thread.done {
            CommentService::set_thread_done(&mut store, &root_id, true)?;
        }
        merged_count += plan.added_count;
    }

    ctx.out_pkg = store.package().clone();
    Ok(merged_count)
}

fn clamped_range_in_store(
    pkg: &OoxmlPackage,
    part_id: &PartId,
    para_id: NodeId,
    start: usize,
    end: usize,
) -> Option<(usize, usize)> {
    let part = pkg.part(part_id)?;
    let para = find_element_in_part(part, para_id)?;
    if para.kind != NodeKind::Paragraph {
        return None;
    }
    Some(clamp_anchor_range_for_para(para, start, end))
}

#[cfg(test)]
mod tests {
    use rocx_contracts::{AuthorIdentity, MarkupFilter, MergeConflictPolicy, ResourceLimits};
    use rocx_store::{
        CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_RELS, CONTENT_TYPE_SETTINGS, CONTENT_TYPE_STYLES,
        NodeKind, OPC_CONTENT_TYPES_NS, OPC_RELS_NS, OoxmlElement, OoxmlPackage,
        REL_TYPE_OFFICE_DOCUMENT, REL_TYPE_SETTINGS, REL_TYPE_STYLES, RELS_NS, TreePackageStore,
        WML_NS, project_final_paragraph_text, read_tracking_settings, validate_package_invariants,
        write_zip_deterministic,
    };

    use super::{MergeOptions, merge_packages};
    use crate::comments::CommentService;
    use crate::error::ReviewError;
    use crate::inventory::RevisionInventory;
    use crate::limits::MAX_COMPARE_BLOCKS;
    use crate::resolve::{accept_all_filtered, reject_all_filtered};

    fn build_doc_pkg(body_xml: &str) -> OoxmlPackage {
        let ct = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/></Types>"#
        );
        let root_rels = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
        );
        let doc_rels = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rIdStyles" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="rIdSettings" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/></Relationships>"#
        );
        let doc_xml = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:document xmlns:w="{WML_NS}" xmlns:r="{RELS_NS}"><w:body>{body_xml}<w:sectPr><w:pgSz w:w="12240" w:h="15840"/></w:sectPr></w:body></w:document>"#
        );
        let styles = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style></w:styles>"#
        );
        let settings = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:settings xmlns:w="{WML_NS}"/>"#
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
            ("word/settings.xml".to_owned(), settings.as_bytes()),
        ])
        .expect("build test zip");
        OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT)
            .expect("open test pkg")
            .0
    }

    fn collect_paragraphs<'a>(elem: &'a OoxmlElement, out: &mut Vec<&'a OoxmlElement>) {
        if elem.kind == NodeKind::Paragraph {
            out.push(elem);
            return;
        }
        for child in &elem.children {
            if let Some(ce) = child.as_element() {
                collect_paragraphs(ce, out);
            }
        }
    }

    fn body_texts(pkg: &OoxmlPackage) -> Vec<String> {
        let mut paras = Vec::new();
        collect_paragraphs(&pkg.main_part().root, &mut paras);
        paras
            .into_iter()
            .map(project_final_paragraph_text)
            .collect()
    }

    fn para_xml(text: &str) -> String {
        format!(r#"<w:p><w:r><w:t xml:space="preserve">{text}</w:t></w:r></w:p>"#)
    }

    #[test]
    fn merge_three_way_non_overlapping_and_convergent_edits_preserve_d9_oracles() {
        let base = build_doc_pkg(&format!(
            "{}{}{}",
            para_xml("Alpha"),
            para_xml("Beta"),
            para_xml("Gamma")
        ));
        let ours = build_doc_pkg(&format!(
            "{}{}{}{}",
            para_xml("Alpha One"),
            para_xml("Beta"),
            para_xml("Gamma"),
            para_xml("Shared Tail")
        ));
        let theirs = build_doc_pkg(&format!(
            "{}{}{}{}",
            para_xml("Alpha"),
            para_xml("Beta"),
            para_xml("Gamma Two"),
            para_xml("Shared Tail")
        ));

        let opts = MergeOptions {
            ours_author: AuthorIdentity::new("Alice", None).expect("valid ours"),
            theirs_author: AuthorIdentity::new("Bob", None).expect("valid theirs"),
            date_override: Some("2026-11-27T12:00:00Z".to_owned()),
            ..MergeOptions::default()
        };
        let outcome = merge_packages(&base, &ours, &theirs, &opts).expect("3-way merge succeeds");
        assert_eq!(outcome.stats.conflict_count, 0);
        assert!(read_tracking_settings(&outcome.package).track_revisions);
        validate_package_invariants(&outcome.package).expect("valid merged invariants");

        let inv = RevisionInventory::scan(&outcome.package).expect("scan merged revisions");
        assert!(
            inv.reviewers.contains(&"Alice".to_owned()),
            "missing Alice attribution: {:?}",
            inv.reviewers
        );
        assert!(
            inv.reviewers.contains(&"Bob".to_owned()),
            "missing Bob attribution: {:?}",
            inv.reviewers
        );

        let mut acc_store = TreePackageStore::new(outcome.package.clone());
        accept_all_filtered(&mut acc_store, &MarkupFilter::default()).expect("accept all");
        assert_eq!(
            body_texts(acc_store.package()),
            vec!["Alpha One", "Beta", "Gamma Two", "Shared Tail"]
        );

        let mut rej_store = TreePackageStore::new(outcome.package);
        reject_all_filtered(&mut rej_store, &MarkupFilter::default()).expect("reject all");
        assert_eq!(body_texts(rej_store.package()), body_texts(&base));
    }

    #[test]
    fn merge_three_way_conflicts_honor_all_three_policies_and_bounds() {
        let base = build_doc_pkg(&para_xml("The quick brown fox."));
        let ours = build_doc_pkg(&para_xml("The quick red fox."));
        let theirs = build_doc_pkg(&para_xml("The quick blue fox."));

        let base_opts = MergeOptions {
            ours_author: AuthorIdentity::new("Alice", None).expect("valid ours"),
            theirs_author: AuthorIdentity::new("Bob", None).expect("valid theirs"),
            date_override: Some("2026-11-27T12:00:00Z".to_owned()),
            ..MergeOptions::default()
        };

        // 1) KeepBothAsTracked
        let keep_out = merge_packages(
            &base,
            &ours,
            &theirs,
            &MergeOptions {
                conflict_policy: MergeConflictPolicy::KeepBothAsTracked,
                ..base_opts.clone()
            },
        )
        .expect("KeepBothAsTracked succeeds");
        assert_eq!(keep_out.stats.conflict_count, 1);
        validate_package_invariants(&keep_out.package).expect("valid KeepBoth invariants");
        let keep_inv = RevisionInventory::scan(&keep_out.package).expect("scan KeepBoth");
        assert!(keep_inv.reviewers.contains(&"Alice".to_owned()));
        assert!(keep_inv.reviewers.contains(&"Bob".to_owned()));
        let threads = CommentService::list_threads(&keep_out.package, None).expect("list comments");
        assert!(
            threads
                .iter()
                .any(|t| t.root.text.contains("Merge conflict between Alice and Bob")),
            "expected conflict annotation comment, got {threads:?}"
        );
        let mut keep_rej = TreePackageStore::new(keep_out.package);
        reject_all_filtered(&mut keep_rej, &MarkupFilter::default()).expect("reject KeepBoth");
        assert_eq!(body_texts(keep_rej.package()), body_texts(&base));

        // 2) PreferOurs
        let ours_out = merge_packages(
            &base,
            &ours,
            &theirs,
            &MergeOptions {
                conflict_policy: MergeConflictPolicy::PreferOurs,
                ..base_opts.clone()
            },
        )
        .expect("PreferOurs succeeds");
        assert_eq!(ours_out.stats.conflict_count, 1);
        validate_package_invariants(&ours_out.package).expect("valid PreferOurs invariants");
        let mut ours_acc = TreePackageStore::new(ours_out.package);
        accept_all_filtered(&mut ours_acc, &MarkupFilter::default()).expect("accept PreferOurs");
        assert_eq!(body_texts(ours_acc.package()), vec!["The quick red fox."]);

        // 3) PreferTheirs
        let theirs_out = merge_packages(
            &base,
            &ours,
            &theirs,
            &MergeOptions {
                conflict_policy: MergeConflictPolicy::PreferTheirs,
                ..base_opts.clone()
            },
        )
        .expect("PreferTheirs succeeds");
        assert_eq!(theirs_out.stats.conflict_count, 1);
        validate_package_invariants(&theirs_out.package).expect("valid PreferTheirs invariants");
        let mut theirs_acc = TreePackageStore::new(theirs_out.package);
        accept_all_filtered(&mut theirs_acc, &MarkupFilter::default())
            .expect("accept PreferTheirs");
        assert_eq!(
            body_texts(theirs_acc.package()),
            vec!["The quick blue fox."]
        );

        // 4) Bounds: exceeding MAX_COMPARE_BLOCKS falls back or errors cleanly without panic
        let huge_count = MAX_COMPARE_BLOCKS + 2;
        let mut huge_base_xml = String::new();
        let mut huge_ours_xml = String::new();
        let mut huge_theirs_xml = String::new();
        for idx in 0..huge_count {
            huge_base_xml.push_str(&para_xml(&format!("B{idx}")));
            huge_ours_xml.push_str(&para_xml(&format!("O{idx}")));
            huge_theirs_xml.push_str(&para_xml(&format!("T{idx}")));
        }
        let huge_base = build_doc_pkg(&huge_base_xml);
        let huge_ours = build_doc_pkg(&huge_ours_xml);
        let huge_theirs = build_doc_pkg(&huge_theirs_xml);
        let bounded = merge_packages(&huge_base, &huge_ours, &huge_theirs, &base_opts);
        match bounded {
            Ok(out) => validate_package_invariants(&out.package).expect("valid bounded fallback"),
            Err(ReviewError::ResourceLimitExceeded(_)) => {}
            Err(other) => panic!("unexpected error on MAX_COMPARE_BLOCKS: {other:?}"),
        }
    }

    #[derive(Default)]
    struct RichPkgSpec<'a> {
        body_xml: &'a str,
        settings_xml: &'a str,
        header_xml: Option<&'a str>,
        footer_xml: Option<&'a str>,
        footnotes_xml: Option<&'a str>,
        endnotes_xml: Option<&'a str>,
        styles_extra: &'a str,
        numbering_xml: Option<&'a str>,
        doc_rels_extra: &'a str,
        extra_raw_parts: &'a [(&'a str, &'a str, &'a [u8])],
    }

    fn build_rich_pkg(spec: &RichPkgSpec<'_>) -> OoxmlPackage {
        use rocx_store::{
            CONTENT_TYPE_ENDNOTES, CONTENT_TYPE_FOOTER, CONTENT_TYPE_FOOTNOTES,
            CONTENT_TYPE_HEADER, CONTENT_TYPE_NUMBERING, REL_TYPE_ENDNOTES, REL_TYPE_FOOTER,
            REL_TYPE_FOOTNOTES, REL_TYPE_HEADER, REL_TYPE_NUMBERING,
        };
        let mut ct = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/>"#
        );
        let mut doc_rels = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rIdStyles" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="rIdSettings" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/>"#
        );
        doc_rels.push_str(spec.doc_rels_extra);
        let mut extra_entries: Vec<(String, Vec<u8>)> = Vec::new();
        for (path, mime, bytes) in spec.extra_raw_parts {
            let trimmed = path.trim_start_matches('/');
            ct.push_str(&format!(
                r#"<Override PartName="/{trimmed}" ContentType="{mime}"/>"#
            ));
            extra_entries.push((trimmed.to_owned(), bytes.to_vec()));
        }
        let mut sect_refs = String::new();
        if let Some(hdr) = spec.header_xml {
            ct.push_str(&format!(
                r#"<Override PartName="/word/header1.xml" ContentType="{CONTENT_TYPE_HEADER}"/>"#
            ));
            doc_rels.push_str(&format!(
                r#"<Relationship Id="rIdHdr1" Type="{REL_TYPE_HEADER}" Target="header1.xml"/>"#
            ));
            sect_refs.push_str(r#"<w:headerReference w:type="default" r:id="rIdHdr1"/>"#);
            extra_entries.push(("word/header1.xml".to_owned(), hdr.as_bytes().to_vec()));
        }
        if let Some(ftr) = spec.footer_xml {
            ct.push_str(&format!(
                r#"<Override PartName="/word/footer1.xml" ContentType="{CONTENT_TYPE_FOOTER}"/>"#
            ));
            doc_rels.push_str(&format!(
                r#"<Relationship Id="rIdFtr1" Type="{REL_TYPE_FOOTER}" Target="footer1.xml"/>"#
            ));
            sect_refs.push_str(r#"<w:footerReference w:type="default" r:id="rIdFtr1"/>"#);
            extra_entries.push(("word/footer1.xml".to_owned(), ftr.as_bytes().to_vec()));
        }
        if let Some(fn_xml) = spec.footnotes_xml {
            ct.push_str(&format!(
                r#"<Override PartName="/word/footnotes.xml" ContentType="{CONTENT_TYPE_FOOTNOTES}"/>"#
            ));
            doc_rels.push_str(&format!(
                r#"<Relationship Id="rIdFn" Type="{REL_TYPE_FOOTNOTES}" Target="footnotes.xml"/>"#
            ));
            extra_entries.push(("word/footnotes.xml".to_owned(), fn_xml.as_bytes().to_vec()));
        }
        if let Some(en_xml) = spec.endnotes_xml {
            ct.push_str(&format!(
                r#"<Override PartName="/word/endnotes.xml" ContentType="{CONTENT_TYPE_ENDNOTES}"/>"#
            ));
            doc_rels.push_str(&format!(
                r#"<Relationship Id="rIdEn" Type="{REL_TYPE_ENDNOTES}" Target="endnotes.xml"/>"#
            ));
            extra_entries.push(("word/endnotes.xml".to_owned(), en_xml.as_bytes().to_vec()));
        }
        if let Some(num_xml) = spec.numbering_xml {
            ct.push_str(&format!(
                r#"<Override PartName="/word/numbering.xml" ContentType="{CONTENT_TYPE_NUMBERING}"/>"#
            ));
            doc_rels.push_str(&format!(
                r#"<Relationship Id="rIdNum" Type="{REL_TYPE_NUMBERING}" Target="numbering.xml"/>"#
            ));
            extra_entries.push(("word/numbering.xml".to_owned(), num_xml.as_bytes().to_vec()));
        }
        ct.push_str("</Types>");
        doc_rels.push_str("</Relationships>");
        let root_rels = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
        );
        let doc_xml = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:document xmlns:w="{WML_NS}" xmlns:r="{RELS_NS}"><w:body>{}<w:sectPr>{sect_refs}<w:pgSz w:w="12240" w:h="15840"/></w:sectPr></w:body></w:document>"#,
            spec.body_xml
        );
        let styles = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style>{}</w:styles>"#,
            spec.styles_extra
        );
        let settings = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:settings xmlns:w="{WML_NS}">{}</w:settings>"#,
            spec.settings_xml
        );
        let mut owned: Vec<(String, Vec<u8>)> = vec![
            ("[Content_Types].xml".to_owned(), ct.into_bytes()),
            ("_rels/.rels".to_owned(), root_rels.into_bytes()),
            (
                "word/_rels/document.xml.rels".to_owned(),
                doc_rels.into_bytes(),
            ),
            ("word/document.xml".to_owned(), doc_xml.into_bytes()),
            ("word/styles.xml".to_owned(), styles.into_bytes()),
            ("word/settings.xml".to_owned(), settings.into_bytes()),
        ];
        owned.extend(extra_entries);
        let entries: Vec<(String, &[u8])> = owned
            .iter()
            .map(|(k, v)| (k.clone(), v.as_slice()))
            .collect();
        let bytes = write_zip_deterministic(&entries).expect("build rich zip");
        OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT)
            .expect("open rich pkg")
            .0
    }

    fn part_texts(pkg: &OoxmlPackage, part_path: &str) -> Vec<String> {
        let pid = rocx_contracts::PartId::new(part_path).expect("part id");
        let part = pkg.part(&pid).expect("part present");
        let mut paras = Vec::new();
        collect_paragraphs(&part.root, &mut paras);
        paras
            .into_iter()
            .map(project_final_paragraph_text)
            .collect()
    }

    fn merge_opts(policy: MergeConflictPolicy) -> MergeOptions {
        MergeOptions {
            conflict_policy: policy,
            ours_author: AuthorIdentity::new("Alice", None).expect("ours"),
            theirs_author: AuthorIdentity::new("Bob", None).expect("theirs"),
            date_override: Some("2026-11-27T12:00:00Z".to_owned()),
            ..MergeOptions::default()
        }
    }

    #[test]
    fn merge_handles_block_deletions_insertions_and_delete_vs_modify_conflicts() {
        let base = build_doc_pkg(&format!(
            "{}{}{}{}{}",
            para_xml("Keep"),
            para_xml("Sep"),
            para_xml("BothDelete"),
            para_xml("ConflictTarget"),
            para_xml("Tail")
        ));
        let ours = build_doc_pkg(&format!(
            "{}{}{}{}{}",
            para_xml("Keep"),
            para_xml("OursInsert"),
            para_xml("Sep"),
            para_xml("Tail"),
            para_xml("ExtraOurs")
        ));
        let theirs = build_doc_pkg(&format!(
            "{}{}{}{}{}",
            para_xml("Keep"),
            para_xml("TheirsInsert"),
            para_xml("Sep"),
            para_xml("ConflictTarget Edited"),
            para_xml("Tail")
        ));

        let keep_out = merge_packages(
            &base,
            &ours,
            &theirs,
            &merge_opts(MergeConflictPolicy::KeepBothAsTracked),
        )
        .expect("keep both block conflicts");
        // 1 gap insert conflict + 1 delete-vs-modify conflict
        assert_eq!(keep_out.stats.conflict_count, 2);
        assert!(keep_out.stats.ours_deleted_blocks >= 2);
        assert!(keep_out.stats.ours_inserted_blocks >= 2);
        assert!(keep_out.stats.theirs_inserted_blocks >= 2);
        validate_package_invariants(&keep_out.package).expect("valid invariants");

        let mut rej = TreePackageStore::new(keep_out.package);
        reject_all_filtered(&mut rej, &MarkupFilter::default()).expect("reject all");
        assert_eq!(body_texts(rej.package()), body_texts(&base));

        let pref_ours = merge_packages(
            &base,
            &ours,
            &theirs,
            &merge_opts(MergeConflictPolicy::PreferOurs),
        )
        .expect("prefer ours");
        assert_eq!(pref_ours.stats.conflict_count, 2);
        let mut acc_o = TreePackageStore::new(pref_ours.package);
        accept_all_filtered(&mut acc_o, &MarkupFilter::default()).expect("accept ours");
        assert_eq!(body_texts(acc_o.package()), body_texts(&ours));

        let pref_theirs = merge_packages(
            &base,
            &ours,
            &theirs,
            &merge_opts(MergeConflictPolicy::PreferTheirs),
        )
        .expect("prefer theirs");
        assert_eq!(pref_theirs.stats.conflict_count, 2);
        let mut acc_t = TreePackageStore::new(pref_theirs.package);
        accept_all_filtered(&mut acc_t, &MarkupFilter::default()).expect("accept theirs");
        assert_eq!(
            body_texts(acc_t.package()),
            vec![
                "Keep",
                "TheirsInsert",
                "Sep",
                "ConflictTarget Edited",
                "Tail",
                "ExtraOurs"
            ]
        );
    }

    fn collect_prop_change_authors(
        el: &rocx_store::OoxmlElement,
        local: &str,
        out: &mut Vec<String>,
    ) {
        if el.is_wml(local)
            && let Some(author) = el.wml_attr("author")
        {
            out.push(author.to_owned());
        }
        for child in &el.children {
            if let Some(ce) = child.as_element() {
                collect_prop_change_authors(ce, local, out);
            }
        }
    }

    #[test]
    fn merge_handles_formatting_disjoint_merge_conflicts_and_disabled_flag() {
        let base = build_doc_pkg(
            r#"<w:p><w:pPr><w:jc w:val="left"/></w:pPr><w:r><w:rPr><w:sz w:val="22"/></w:rPr><w:t>Hello</w:t></w:r></w:p>"#,
        );
        // Disjoint: ours adds bold + spacing, theirs adds italic
        let ours_disjoint = build_doc_pkg(
            r#"<w:p><w:pPr><w:jc w:val="left"/><w:spacing w:after="120"/></w:pPr><w:r><w:rPr><w:b/><w:sz w:val="22"/></w:rPr><w:t>Hello</w:t></w:r></w:p>"#,
        );
        let theirs_disjoint = build_doc_pkg(
            r#"<w:p><w:pPr><w:jc w:val="left"/></w:pPr><w:r><w:rPr><w:i/><w:sz w:val="22"/></w:rPr><w:t>Hello</w:t></w:r></w:p>"#,
        );

        let dis_out = merge_packages(
            &base,
            &ours_disjoint,
            &theirs_disjoint,
            &merge_opts(MergeConflictPolicy::KeepBothAsTracked),
        )
        .expect("disjoint formatting");
        assert_eq!(dis_out.stats.conflict_count, 0);
        let mut ppr_authors = Vec::new();
        collect_prop_change_authors(
            &dis_out.package.main_part().root,
            "pPrChange",
            &mut ppr_authors,
        );
        assert_eq!(ppr_authors, vec!["Alice".to_owned()]);
        let mut rpr_authors = Vec::new();
        collect_prop_change_authors(
            &dis_out.package.main_part().root,
            "rPrChange",
            &mut rpr_authors,
        );
        assert_eq!(rpr_authors, vec!["Alice & Bob".to_owned()]);
        let p_xml = format!("{:?}", dis_out.package.main_part().root);
        assert!(p_xml.contains("\"b\"") && p_xml.contains("\"i\""));

        // Theirs-only formatting change preserves Theirs attribution cleanly.
        let theirs_only_out = merge_packages(
            &base,
            &base,
            &theirs_disjoint,
            &merge_opts(MergeConflictPolicy::KeepBothAsTracked),
        )
        .expect("theirs only fmt");
        let mut theirs_rpr_authors = Vec::new();
        collect_prop_change_authors(
            &theirs_only_out.package.main_part().root,
            "rPrChange",
            &mut theirs_rpr_authors,
        );
        assert_eq!(theirs_rpr_authors, vec!["Bob".to_owned()]);

        // Overlapping formatting conflict: sz=28 vs sz=36, jc=center vs jc=right
        let ours_conf = build_doc_pkg(
            r#"<w:p><w:pPr><w:jc w:val="center"/></w:pPr><w:r><w:rPr><w:sz w:val="28"/></w:rPr><w:t>Hello</w:t></w:r></w:p>"#,
        );
        let theirs_conf = build_doc_pkg(
            r#"<w:p><w:pPr><w:jc w:val="right"/></w:pPr><w:r><w:rPr><w:sz w:val="36"/></w:rPr><w:t>Hello</w:t></w:r></w:p>"#,
        );

        let fmt_keep = merge_packages(
            &base,
            &ours_conf,
            &theirs_conf,
            &merge_opts(MergeConflictPolicy::KeepBothAsTracked),
        )
        .expect("fmt conflict keep");
        assert_eq!(fmt_keep.stats.conflict_count, 2);
        let mut keep_ppr_authors = Vec::new();
        collect_prop_change_authors(
            &fmt_keep.package.main_part().root,
            "pPrChange",
            &mut keep_ppr_authors,
        );
        assert_eq!(keep_ppr_authors, vec!["Alice & Bob".to_owned()]);
        let mut keep_rpr_authors = Vec::new();
        collect_prop_change_authors(
            &fmt_keep.package.main_part().root,
            "rPrChange",
            &mut keep_rpr_authors,
        );
        assert_eq!(keep_rpr_authors, vec!["Alice & Bob".to_owned()]);
        let comments = CommentService::list_threads(&fmt_keep.package, None).expect("comments");
        assert!(!comments.is_empty());
        assert!(
            comments
                .iter()
                .any(|c| c.root.text.contains("Alice") && c.root.text.contains("Bob")),
            "conflict comment must mention both reviewers"
        );

        let fmt_ours = merge_packages(
            &base,
            &ours_conf,
            &theirs_conf,
            &merge_opts(MergeConflictPolicy::PreferOurs),
        )
        .expect("fmt conflict ours");
        let mut ours_rpr_authors = Vec::new();
        collect_prop_change_authors(
            &fmt_ours.package.main_part().root,
            "rPrChange",
            &mut ours_rpr_authors,
        );
        assert_eq!(ours_rpr_authors, vec!["Alice".to_owned()]);

        let fmt_theirs = merge_packages(
            &base,
            &ours_conf,
            &theirs_conf,
            &merge_opts(MergeConflictPolicy::PreferTheirs),
        )
        .expect("fmt conflict theirs");
        assert_eq!(fmt_theirs.stats.conflict_count, 2);
        let mut conf_theirs_authors = Vec::new();
        collect_prop_change_authors(
            &fmt_theirs.package.main_part().root,
            "rPrChange",
            &mut conf_theirs_authors,
        );
        assert_eq!(conf_theirs_authors, vec!["Bob".to_owned()]);
        let theirs_dbg = format!("{:?}", fmt_theirs.package.main_part().root);
        assert!(theirs_dbg.contains("\"right\""));
        assert!(theirs_dbg.contains("\"36\""));

        let no_fmt = merge_packages(
            &base,
            &ours_conf,
            &theirs_conf,
            &MergeOptions {
                compare_formatting: false,
                ..merge_opts(MergeConflictPolicy::KeepBothAsTracked)
            },
        )
        .expect("compare_formatting false");
        assert_eq!(no_fmt.stats.conflict_count, 0);
        assert!(
            RevisionInventory::scan(&no_fmt.package)
                .expect("scan")
                .groups
                .is_empty()
        );
    }

    #[test]
    fn merge_handles_tables_headers_footers_notes_styles_numbering_and_media() {
        let base_tbl = r#"<w:tbl><w:tblGrid><w:gridCol w:w="2400"/><w:gridCol w:w="2400"/></w:tblGrid><w:tr><w:tc><w:p><w:r><w:t>A1</w:t></w:r></w:p></w:tc><w:tc><w:p><w:r><w:t>B1</w:t></w:r></w:p></w:tc></w:tr><w:tr><w:tc><w:p><w:r><w:t>A2</w:t></w:r></w:p></w:tc><w:tc><w:p><w:r><w:t>B2</w:t></w:r></w:p></w:tc></w:tr></w:tbl>"#;
        let ours_tbl = r#"<w:tbl><w:tblGrid><w:gridCol w:w="2400"/><w:gridCol w:w="2400"/></w:tblGrid><w:tr><w:tc><w:p><w:r><w:t>A1-Ours</w:t></w:r></w:p></w:tc><w:tc><w:p><w:r><w:t>B1</w:t></w:r></w:p></w:tc></w:tr><w:tr><w:tc><w:p><w:r><w:t>A2</w:t></w:r></w:p></w:tc><w:tc><w:p><w:r><w:t>B2</w:t></w:r></w:p></w:tc></w:tr><w:tr><w:tc><w:p><w:r><w:t>A3-Ours</w:t></w:r></w:p></w:tc><w:tc><w:p><w:r><w:t>B3-Ours</w:t></w:r></w:p></w:tc></w:tr></w:tbl>"#;
        let theirs_tbl = r#"<w:tbl><w:tblGrid><w:gridCol w:w="2400"/><w:gridCol w:w="2400"/></w:tblGrid><w:tr><w:tc><w:p><w:r><w:t>A1</w:t></w:r></w:p></w:tc><w:tc><w:p><w:r><w:t>B1-Theirs</w:t></w:r></w:p></w:tc></w:tr><w:tr><w:tc><w:p><w:r><w:t>A2</w:t></w:r></w:p></w:tc><w:tc><w:p><w:r><w:t>B2</w:t></w:r></w:p></w:tc></w:tr></w:tbl>"#;

        let num_ours = format!(
            r#"<w:numbering xmlns:w="{WML_NS}"><w:abstractNum w:abstractNumId="1"><w:lvl w:ilvl="0"><w:numFmt w:val="decimal"/></w:lvl></w:abstractNum><w:num w:numId="1"><w:abstractNumId w:val="1"/></w:num></w:numbering>"#
        );
        let num_theirs = format!(
            r#"<w:numbering xmlns:w="{WML_NS}"><w:abstractNum w:abstractNumId="1"><w:lvl w:ilvl="0"><w:numFmt w:val="upperRoman"/></w:lvl></w:abstractNum><w:num w:numId="1"><w:abstractNumId w:val="1"/></w:num></w:numbering>"#
        );

        let base = build_rich_pkg(&RichPkgSpec {
            body_xml: &format!(
                "{base_tbl}<w:p><w:r><w:t>Ref</w:t><w:footnoteReference w:id=\"1\"/></w:r></w:p>"
            ),
            header_xml: Some(&format!(
                r#"<w:hdr xmlns:w="{WML_NS}"><w:p><w:r><w:t>Hdr Base</w:t></w:r></w:p></w:hdr>"#
            )),
            footer_xml: Some(&format!(
                r#"<w:ftr xmlns:w="{WML_NS}"><w:p><w:r><w:t>Ftr Base</w:t></w:r></w:p></w:ftr>"#
            )),
            footnotes_xml: Some(&format!(
                r#"<w:footnotes xmlns:w="{WML_NS}"><w:footnote w:type="separator" w:id="-1"/><w:footnote w:id="1"><w:p><w:r><w:t>Note Base</w:t></w:r></w:p></w:footnote></w:footnotes>"#
            )),
            ..Default::default()
        });

        let ours = build_rich_pkg(&RichPkgSpec {
            body_xml: &format!(
                r#"{ours_tbl}<w:p><w:pPr><w:pStyle w:val="OursStyle"/><w:numPr><w:ilvl w:val="0"/><w:numId w:val="1"/></w:numPr></w:pPr><w:r><w:t>Ref</w:t><w:footnoteReference w:id="1"/></w:r></w:p><w:p><w:r><w:drawing><w:blip r:embed="rIdImg"/></w:drawing></w:r></w:p>"#
            ),
            header_xml: Some(&format!(
                r#"<w:hdr xmlns:w="{WML_NS}"><w:p><w:r><w:t>Hdr Ours</w:t></w:r></w:p></w:hdr>"#
            )),
            footer_xml: Some(&format!(
                r#"<w:ftr xmlns:w="{WML_NS}"><w:p><w:r><w:t>Ftr Base</w:t></w:r></w:p></w:ftr>"#
            )),
            footnotes_xml: Some(&format!(
                r#"<w:footnotes xmlns:w="{WML_NS}"><w:footnote w:type="separator" w:id="-1"/><w:footnote w:id="1"><w:p><w:r><w:t>Note Ours</w:t></w:r></w:p></w:footnote></w:footnotes>"#
            )),
            styles_extra: r#"<w:style w:type="paragraph" w:styleId="OursStyle"><w:name w:val="OursStyle"/></w:style>"#,
            numbering_xml: Some(&num_ours),
            doc_rels_extra: r#"<Relationship Id="rIdImg" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/image" Target="media/image1.png"/>"#,
            extra_raw_parts: &[("word/media/image1.png", "image/png", b"OURS_PNG")],
            ..Default::default()
        });

        let theirs = build_rich_pkg(&RichPkgSpec {
            body_xml: &format!(
                r#"{theirs_tbl}<w:p><w:r><w:t>Ref</w:t><w:footnoteReference w:id="1"/><w:footnoteReference w:id="2"/></w:r></w:p><w:p><w:pPr><w:pStyle w:val="TheirsStyle"/><w:numPr><w:ilvl w:val="0"/><w:numId w:val="1"/></w:numPr></w:pPr><w:r><w:drawing><w:blip r:embed="rIdImg"/></w:drawing></w:r></w:p>"#
            ),
            header_xml: Some(&format!(
                r#"<w:hdr xmlns:w="{WML_NS}"><w:p><w:r><w:t>Hdr Base</w:t></w:r></w:p></w:hdr>"#
            )),
            footer_xml: Some(&format!(
                r#"<w:ftr xmlns:w="{WML_NS}"><w:p><w:r><w:t>Ftr Theirs</w:t></w:r></w:p></w:ftr>"#
            )),
            footnotes_xml: Some(&format!(
                r#"<w:footnotes xmlns:w="{WML_NS}"><w:footnote w:type="separator" w:id="-1"/><w:footnote w:id="1"><w:p><w:r><w:t>Note Base</w:t></w:r></w:p></w:footnote><w:footnote w:id="2"><w:p><w:r><w:t>Note New Theirs</w:t></w:r></w:p></w:footnote></w:footnotes>"#
            )),
            styles_extra: r#"<w:style w:type="paragraph" w:styleId="TheirsStyle"><w:name w:val="TheirsStyle"/></w:style>"#,
            numbering_xml: Some(&num_theirs),
            doc_rels_extra: r#"<Relationship Id="rIdImg" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/image" Target="media/image1.png"/>"#,
            extra_raw_parts: &[("word/media/image1.png", "image/png", b"THEIRS_PNG")],
            ..Default::default()
        });

        let out = merge_packages(
            &base,
            &ours,
            &theirs,
            &merge_opts(MergeConflictPolicy::KeepBothAsTracked),
        )
        .expect("rich 3-way merge succeeds");
        validate_package_invariants(&out.package).expect("rich invariants");
        assert!(out.stats.modified_tables >= 1);

        // Both colliding media files exist without overwriting one another
        assert!(
            out.package
                .raw_part(&rocx_contracts::PartId::new("word/media/image1.png").expect("p1"))
                .is_some()
        );
        assert!(
            out.package
                .raw_part(&rocx_contracts::PartId::new("word/media/cmp_1_image1.png").expect("p2"))
                .is_some()
        );

        let mut acc = TreePackageStore::new(out.package.clone());
        accept_all_filtered(&mut acc, &MarkupFilter::default()).expect("accept rich");
        let doc_t = body_texts(acc.package());
        assert!(doc_t.contains(&"A1-Ours".to_owned()));
        assert!(doc_t.contains(&"B1-Theirs".to_owned()));
        assert!(doc_t.contains(&"A3-Ours".to_owned()));
        assert_eq!(
            part_texts(acc.package(), "word/header1.xml"),
            vec!["Hdr Ours"]
        );
        assert_eq!(
            part_texts(acc.package(), "word/footer1.xml"),
            vec!["Ftr Theirs"]
        );
        let fn_t = part_texts(acc.package(), "word/footnotes.xml");
        assert!(fn_t.contains(&"Note Ours".to_owned()));
        assert!(fn_t.contains(&"Note New Theirs".to_owned()));

        let mut rej = TreePackageStore::new(out.package);
        reject_all_filtered(&mut rej, &MarkupFilter::default()).expect("reject rich");
        assert_eq!(body_texts(rej.package()), body_texts(&base));
        assert_eq!(
            part_texts(rej.package(), "word/header1.xml"),
            vec!["Hdr Base"]
        );
        assert_eq!(
            part_texts(rej.package(), "word/footer1.xml"),
            vec!["Ftr Base"]
        );
    }

    #[test]
    fn merge_deduplicates_comments_merges_replies_and_respects_merge_comments_flag() {
        let body_id = rocx_contracts::PartId::new("word/document.xml").expect("doc id");
        let base_pkg = build_doc_pkg(&format!("{}{}", para_xml("Alpha"), para_xml("Beta")));
        let mut base_store = TreePackageStore::new(base_pkg);
        let base_p0 = base_store.body().index().paragraphs()[0];
        let alice_cfg = crate::authoring::TrackedAuthoringConfig {
            author: AuthorIdentity::new("Alice", None).expect("alice"),
            date_override: Some("2026-11-27T10:00:00Z".to_owned()),
        };
        let bob_cfg = crate::authoring::TrackedAuthoringConfig {
            author: AuthorIdentity::new("Bob", None).expect("bob"),
            date_override: Some("2026-11-27T11:00:00Z".to_owned()),
        };
        let c0 = CommentService::create_comment(
            &mut base_store,
            &body_id,
            base_p0,
            0,
            5,
            "Base note",
            &alice_cfg,
        )
        .expect("base comment");
        let base = base_store.package().clone();

        // Ours replies to c0, adds duplicate comment on Beta, and adds Ours-only comment on Alpha
        let mut ours_store = TreePackageStore::new(base.clone());
        let o_p0 = ours_store.body().index().paragraphs()[0];
        let o_p1 = ours_store.body().index().paragraphs()[1];
        CommentService::reply_to_comment(&mut ours_store, &c0, "Reply Alice", &alice_cfg)
            .expect("o reply");
        CommentService::create_comment(
            &mut ours_store,
            &body_id,
            o_p1,
            0,
            4,
            "Shared note",
            &alice_cfg,
        )
        .expect("o shared");
        CommentService::create_comment(
            &mut ours_store,
            &body_id,
            o_p0,
            0,
            5,
            "Alice only",
            &alice_cfg,
        )
        .expect("o only");
        let ours = ours_store.package().clone();

        // Theirs replies to c0, marks done, adds identical duplicate "Shared note" on Beta, and adds Theirs-only comment
        let mut theirs_store = TreePackageStore::new(base.clone());
        let t_p1 = theirs_store.body().index().paragraphs()[1];
        CommentService::reply_to_comment(&mut theirs_store, &c0, "Reply Bob", &bob_cfg)
            .expect("t reply");
        CommentService::set_thread_done(&mut theirs_store, &c0, true).expect("t done");
        CommentService::create_comment(
            &mut theirs_store,
            &body_id,
            t_p1,
            0,
            4,
            "Shared note",
            &alice_cfg,
        )
        .expect("t shared");
        CommentService::create_comment(
            &mut theirs_store,
            &body_id,
            t_p1,
            0,
            4,
            "Bob only",
            &bob_cfg,
        )
        .expect("t only");
        let theirs = theirs_store.package().clone();

        let out = merge_packages(
            &base,
            &ours,
            &theirs,
            &merge_opts(MergeConflictPolicy::KeepBothAsTracked),
        )
        .expect("merge comments");
        validate_package_invariants(&out.package).expect("valid comments invariants");
        // 2 replies added to base thread + 1 deduplicated "Shared note" + 1 "Alice only" + 1 "Bob only" = 5
        assert_eq!(out.stats.merged_comments, 5);
        let threads = CommentService::list_threads(&out.package, None).expect("list merged");
        assert_eq!(threads.len(), 4);
        let base_thread = threads
            .iter()
            .find(|t| t.root.text == "Base note")
            .expect("base thread");
        assert!(base_thread.done);
        assert_eq!(base_thread.replies.len(), 2);
        assert_eq!(
            threads
                .iter()
                .filter(|t| t.root.text == "Shared note")
                .count(),
            1,
            "duplicate comment must be deduplicated"
        );

        let no_comments = merge_packages(
            &base,
            &ours,
            &theirs,
            &MergeOptions {
                merge_comments: false,
                ..merge_opts(MergeConflictPolicy::KeepBothAsTracked)
            },
        )
        .expect("merge_comments false");
        assert_eq!(no_comments.stats.merged_comments, 0);
        let nc_threads =
            CommentService::list_threads(&no_comments.package, None).expect("list base only");
        assert_eq!(nc_threads.len(), 1);
        assert_eq!(nc_threads[0].root.text, "Base note");
    }

    #[test]
    fn merge_flattens_dirty_tracked_inputs_and_validates_options_and_token_caps() {
        let base = build_rich_pkg(&RichPkgSpec {
            body_xml: r#"<w:p><w:r><w:t xml:space="preserve">One </w:t></w:r><w:ins w:id="1" w:author="Old"><w:r><w:t>Two</w:t></w:r></w:ins></w:p>"#,
            settings_xml: r#"<w:trackRevisions/><w:documentProtection w:edit="readOnly" w:enforcement="1"/>"#,
            ..Default::default()
        });
        let ours = build_doc_pkg(&para_xml("One Two Three"));
        let theirs = build_doc_pkg(&para_xml("Zero One Two"));

        let out = merge_packages(
            &base,
            &ours,
            &theirs,
            &merge_opts(MergeConflictPolicy::KeepBothAsTracked),
        )
        .expect("dirty inputs flatten cleanly");
        assert_eq!(out.stats.conflict_count, 0);
        validate_package_invariants(&out.package).expect("valid invariants");

        let mut acc = TreePackageStore::new(out.package.clone());
        accept_all_filtered(&mut acc, &MarkupFilter::default()).expect("accept all");
        assert_eq!(body_texts(acc.package()), vec!["Zero One Two Three"]);

        let mut rej = TreePackageStore::new(out.package);
        reject_all_filtered(&mut rej, &MarkupFilter::default()).expect("reject all");
        assert_eq!(body_texts(rej.package()), vec!["One Two"]);

        // Invalid date_override returns InvalidInput cleanly
        let bad_date = merge_packages(
            &base,
            &ours,
            &theirs,
            &MergeOptions {
                date_override: Some("   ".to_owned()),
                ..merge_opts(MergeConflictPolicy::KeepBothAsTracked)
            },
        );
        assert!(matches!(bad_date, Err(ReviewError::InvalidInput(_))));

        // Exceeding MAX_COMPARE_TOKENS_PER_PARA falls back cleanly without panic
        let big_base_str: String = (0..=crate::limits::MAX_COMPARE_TOKENS_PER_PARA)
            .map(|i| format!("w{i}"))
            .collect::<Vec<_>>()
            .join(" ");
        let big_ours_str = format!("{big_base_str} extra_ours");
        let big_theirs_str = format!("{big_base_str} extra_theirs");
        let cap_out = merge_packages(
            &build_doc_pkg(&para_xml(&big_base_str)),
            &build_doc_pkg(&para_xml(&big_ours_str)),
            &build_doc_pkg(&para_xml(&big_theirs_str)),
            &merge_opts(MergeConflictPolicy::KeepBothAsTracked),
        )
        .expect("token cap fallback completes");
        assert_eq!(cap_out.stats.conflict_count, 1);
        validate_package_invariants(&cap_out.package).expect("valid token cap invariants");
    }

    #[test]
    fn merge_one_sided_comment_deletion_honors_conflict_policy_and_done_toggles() {
        let body_id = rocx_contracts::PartId::new("word/document.xml").expect("doc id");
        let base_pkg = build_doc_pkg(&format!(
            "{}{}{}{}{}{}",
            para_xml("P0"),
            para_xml("P1"),
            para_xml("P2"),
            para_xml("P3"),
            para_xml("P4"),
            para_xml("P5"),
        ));
        let mut base_store = TreePackageStore::new(base_pkg);
        let paras = base_store.body().index().paragraphs().to_vec();
        let cfg = crate::authoring::TrackedAuthoringConfig {
            author: AuthorIdentity::new("Alice", None).expect("alice"),
            date_override: Some("2026-11-27T10:00:00Z".to_owned()),
        };

        let c_ours_unchanged = CommentService::create_comment(
            &mut base_store,
            &body_id,
            paras[0],
            0,
            2,
            "KeptOursUnchanged",
            &cfg,
        )
        .expect("c0");
        let c_ours_done = CommentService::create_comment(
            &mut base_store,
            &body_id,
            paras[1],
            0,
            2,
            "KeptOursDone",
            &cfg,
        )
        .expect("c1");
        let c_theirs_unchanged = CommentService::create_comment(
            &mut base_store,
            &body_id,
            paras[2],
            0,
            2,
            "KeptTheirsUnchanged",
            &cfg,
        )
        .expect("c2");
        let c_theirs_done = CommentService::create_comment(
            &mut base_store,
            &body_id,
            paras[3],
            0,
            2,
            "KeptTheirsDone",
            &cfg,
        )
        .expect("c3");
        let c_both_deleted = CommentService::create_comment(
            &mut base_store,
            &body_id,
            paras[4],
            0,
            2,
            "BothDeleted",
            &cfg,
        )
        .expect("c4");
        let c_ours_reopened = CommentService::create_comment(
            &mut base_store,
            &body_id,
            paras[5],
            0,
            2,
            "KeptOursReopened",
            &cfg,
        )
        .expect("c5");
        CommentService::set_thread_done(&mut base_store, &c_ours_reopened, true)
            .expect("init done");
        let base = base_store.package().clone();

        // Ours: keeps c0 unchanged, marks c1 done=true, reopens c5 (done=false), deletes c2/c3/c4.
        let mut ours_store = TreePackageStore::new(base.clone());
        CommentService::set_thread_done(&mut ours_store, &c_ours_done, true).expect("o c1 done");
        CommentService::set_thread_done(&mut ours_store, &c_ours_reopened, false)
            .expect("o c5 reopen");
        CommentService::delete_comment_or_thread(&mut ours_store, &c_theirs_unchanged)
            .expect("o del c2");
        CommentService::delete_comment_or_thread(&mut ours_store, &c_theirs_done)
            .expect("o del c3");
        CommentService::delete_comment_or_thread(&mut ours_store, &c_both_deleted)
            .expect("o del c4");
        let ours = ours_store.package().clone();

        // Theirs: keeps c2 unchanged, marks c3 done=true, deletes c0/c1/c4/c5.
        let mut theirs_store = TreePackageStore::new(base.clone());
        CommentService::set_thread_done(&mut theirs_store, &c_theirs_done, true)
            .expect("t c3 done");
        CommentService::delete_comment_or_thread(&mut theirs_store, &c_ours_unchanged)
            .expect("t del c0");
        CommentService::delete_comment_or_thread(&mut theirs_store, &c_ours_done)
            .expect("t del c1");
        CommentService::delete_comment_or_thread(&mut theirs_store, &c_both_deleted)
            .expect("t del c4");
        CommentService::delete_comment_or_thread(&mut theirs_store, &c_ours_reopened)
            .expect("t del c5");
        let theirs = theirs_store.package().clone();

        let thread_states = |pkg: &OoxmlPackage| -> std::collections::BTreeMap<String, bool> {
            CommentService::list_threads(pkg, None)
                .expect("list threads")
                .into_iter()
                .map(|t| (t.root.text, t.done))
                .collect()
        };

        let pref_ours = merge_packages(
            &base,
            &ours,
            &theirs,
            &merge_opts(MergeConflictPolicy::PreferOurs),
        )
        .expect("PreferOurs merge");
        validate_package_invariants(&pref_ours.package).expect("PreferOurs invariants");
        assert_eq!(
            thread_states(&pref_ours.package),
            std::collections::BTreeMap::from([
                ("KeptOursUnchanged".to_owned(), false),
                ("KeptOursDone".to_owned(), true),
                ("KeptTheirsDone".to_owned(), true),
                ("KeptOursReopened".to_owned(), false),
            ])
        );

        let pref_theirs = merge_packages(
            &base,
            &ours,
            &theirs,
            &merge_opts(MergeConflictPolicy::PreferTheirs),
        )
        .expect("PreferTheirs merge");
        validate_package_invariants(&pref_theirs.package).expect("PreferTheirs invariants");
        assert_eq!(
            thread_states(&pref_theirs.package),
            std::collections::BTreeMap::from([
                ("KeptOursDone".to_owned(), true),
                ("KeptTheirsUnchanged".to_owned(), false),
                ("KeptTheirsDone".to_owned(), true),
                ("KeptOursReopened".to_owned(), false),
            ])
        );

        let keep_both = merge_packages(
            &base,
            &ours,
            &theirs,
            &merge_opts(MergeConflictPolicy::KeepBothAsTracked),
        )
        .expect("KeepBothAsTracked merge");
        validate_package_invariants(&keep_both.package).expect("KeepBothAsTracked invariants");
        assert_eq!(
            thread_states(&keep_both.package),
            std::collections::BTreeMap::from([
                ("KeptOursUnchanged".to_owned(), false),
                ("KeptOursDone".to_owned(), true),
                ("KeptTheirsUnchanged".to_owned(), false),
                ("KeptTheirsDone".to_owned(), true),
                ("KeptOursReopened".to_owned(), false),
            ])
        );
    }

    #[test]
    fn three_way_merge_handles_numbering_custom_xml_cell_revisions_and_comments() {
        let base_body = r#"
            <w:p><w:pPr><w:numPr><w:numId w:val="1"/><w:numberingChange w:id="1" w:author="Base" w:original="%1."/></w:numPr></w:pPr><w:r><w:t>P1</w:t></w:r></w:p>
            <w:p><w:customXmlInsRangeStart w:id="2" w:author="Base"/><w:r><w:t>Xml</w:t></w:r><w:customXmlInsRangeEnd w:id="2"/></w:p>
            <w:tbl>
              <w:tblGrid><w:gridCol w:w="2400"/><w:gridCol w:w="2400"/></w:tblGrid>
              <w:tr>
                <w:tc><w:tcPr><w:cellIns w:id="3" w:author="Base"/></w:tcPr><w:p><w:r><w:t>C0</w:t></w:r></w:p></w:tc>
                <w:tc><w:p><w:r><w:t>C1</w:t></w:r></w:p></w:tc>
              </w:tr>
            </w:tbl>
        "#;
        let ours_body = r#"
            <w:p><w:pPr><w:numPr><w:numId w:val="1"/></w:numPr></w:pPr><w:r><w:t>P1 Ours</w:t></w:r></w:p>
            <w:p><w:r><w:t>Xml</w:t></w:r></w:p>
            <w:tbl>
              <w:tblGrid><w:gridCol w:w="2400"/><w:gridCol w:w="2400"/></w:tblGrid>
              <w:tr>
                <w:tc><w:p><w:r><w:t>C0 Ours</w:t></w:r></w:p></w:tc>
                <w:tc><w:p><w:r><w:t>C1</w:t></w:r></w:p></w:tc>
              </w:tr>
            </w:tbl>
        "#;
        let theirs_body = r#"
            <w:p><w:pPr><w:numPr><w:numId w:val="1"/></w:numPr></w:pPr><w:r><w:t>P1</w:t></w:r></w:p>
            <w:p><w:r><w:t>Xml Theirs</w:t></w:r></w:p>
            <w:tbl>
              <w:tblGrid><w:gridCol w:w="2400"/><w:gridCol w:w="2400"/></w:tblGrid>
              <w:tr>
                <w:tc><w:p><w:r><w:t>C0</w:t></w:r></w:p></w:tc>
                <w:tc><w:p><w:r><w:t>C1 Theirs</w:t></w:r></w:p></w:tc>
              </w:tr>
            </w:tbl>
        "#;
        let base = build_doc_pkg(base_body);
        let ours = build_doc_pkg(ours_body);
        let theirs = build_doc_pkg(theirs_body);
        let merged = merge_packages(
            &base,
            &ours,
            &theirs,
            &merge_opts(MergeConflictPolicy::KeepBothAsTracked),
        )
        .expect("3-way merge succeeds");
        validate_package_invariants(&merged.package).expect("merged invariants");
        let main_body = merged.package.main_part().root.children[0]
            .as_element()
            .unwrap();
        let p0_text = rocx_store::project_final_paragraph_text(
            main_body.children[0].as_element().unwrap(),
        );
        let p1_text = rocx_store::project_final_paragraph_text(
            main_body.children[1].as_element().unwrap(),
        );
        assert_eq!(p0_text, "P1 Ours");
        assert_eq!(p1_text, "Xml Theirs");
    }
}
