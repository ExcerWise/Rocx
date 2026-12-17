//! Incremental layout checkpoints, deterministic SHA-256 block keys, and D12-exact splicing.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use rocx_contracts::{
    HyphenationSettings, MarkupFilter, MarkupViewMode, NodeId, PartId, RevisionId,
};
use rocx_fonts::script::FontFallbackSpec;
use rocx_fonts::{ShapingOptions, TextDirection, TextMeasurer, VerticalLayoutMode};
use rocx_proof::ProofEngine;
use rocx_store::{
    BibliographyStore, ImpactClass, ModelChange, NodeKind, OoxmlElement, OoxmlNode, OoxmlPackage,
    read_bibliography_from_package, read_hyphenation_settings,
};
use sha2::{Digest, Sha256};
use unicode_script::Script;

use crate::LayoutError;
use crate::cascade::{ResolvedBorderEdge, StyleCascade, effective_p_pr_for_mode};
use crate::compat::CompatibilityProfile;
use crate::fields::{FieldEvalRuntime, FieldSettlementState, PackageMetadata, ToaSpec, TocSpec};
use crate::header_footer::{HeaderFooterCatalog, HfLayoutCache, build_hf_catalog};
use crate::limits::MAX_NOTE_REFLOW_ATTEMPTS;
use crate::line_break::{
    ActiveColumnPage, BuiltParagraphLines, DocumentFieldDeps, EndnoteTracking, FlowReadEnv,
    LayoutOptions, LayoutPassContext, LineNumberCounterState, PageMarginOracle,
    PendingSectionItem, PrewalkedBlock, PrewalkedParagraph, PrewalkedSection,
    PrewalkedSubDocument, ProofChunkSpec, StyleCatalogMeta, advance_active_page_line_counter,
    append_unique_cited_tags, attach_proofing_results, border_group_matches,
    bundled_hyphenator_registry, collect_blocked_ref_bookmarks_for_mode,
    collect_page_all_endnote_sites, collect_story_toa_regions, collect_story_toc_regions,
    collect_style_catalog_meta, collect_suppressed_line_para_ids,
    compute_package_byte_size_for_deps, effective_counter_entering_page,
    effective_viewport_width_pt, extract_outline_level, find_body_element, find_wml_child,
    initial_vertical_col_x, push_unique_tags, resolve_subdoc_target_from_pkg, run_layout_pass,
    scan_document_field_deps, should_collapse_contextual, wml_attr,
};
use crate::model::{
    BlockBox, BookmarkPageLocation, CollectedCaptionEntry, CollectedIndexEntry, CollectedTocEntry,
    DocumentLayout, InlineSpacerKind, PageLayout, ParagraphBox,
};
use crate::notes::{
    FootnoteNegotiationState, NoteCatalog, ResolvedNoteMarks, collect_custom_mark_note_refs,
};
use crate::numbering::{NumberingCounterSnapshot, NumberingResolver};
use crate::section::{
    DocGridType, PageBordersSpec, PageVerticalAlign, RawNotePr, SectionBreakType, SectionSpec,
    group_blocks_into_sections, is_section_continuous_balanced, read_section_settings,
};
use crate::theme::ThemeCatalog;
use crate::walker::{
    MarkupCatalog, MarkupWalkOptions, ParaCommentSpan, SdtKind, SdtMetadata, StoryBlock,
    StoryParagraph, StoryTable, walk_paragraph_inlines_for_story,
    walk_story_blocks_with_package_for_mode,
};

const MAX_ELEMENT_DIGEST_CACHE: usize = 16_384;
const MAX_PREWALK_CACHE: usize = 8_192;
const MAX_BUILT_ITEM_CACHE: usize = 8_192;

/// Diagnostic counters recorded during [`layout_document_incremental`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct IncrementalLayoutStats {
    /// Total top-level body blocks processed in the layout.
    pub total_blocks: usize,
    /// Number of body blocks whose inline prewalk was reused from cache.
    pub reused_prewalk_blocks: usize,
    /// Number of body blocks whose inline prewalk was recomputed.
    pub rebuilt_prewalk_blocks: usize,
    /// Number of body items whose shaping/line-breaking/table-prep was reused from cache.
    pub reused_built_items: usize,
    /// Number of body items shaped/built during this incremental pass.
    pub rebuilt_built_items: usize,
    /// Number of unchanged leading `Arc<PageLayout>` instances reused by pointer identity.
    pub prefix_pages_reused: usize,
    /// Number of converged trailing `Arc<PageLayout>` instances reused by pointer identity.
    pub suffix_pages_reused: usize,
    /// Number of unchanged `BlockBox` instances reused on repaginated pages.
    pub reused_body_blocks_on_dirty_pages: usize,
    /// Total pages in the returned [`DocumentLayout`].
    pub total_pages: usize,
    /// Convergence passes executed during this call.
    pub passes_executed: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
struct BlockScanFlags {
    has_dynamic_fields: bool,
    has_note_refs: bool,
    has_styleref: bool,
    has_word_char_stats: bool,
}

#[derive(Clone)]
struct CachedElementDigest {
    element: Arc<OoxmlElement>,
    digest: [u8; 32],
    flags: BlockScanFlags,
}

#[derive(Clone)]
struct CachedPrewalkEntry {
    element: Arc<OoxmlElement>,
    subtree_digest: [u8; 32],
    enclosing_sdts_digest: [u8; 32],
    para_env_digest: [u8; 32],
    incoming_open_comments: Vec<String>,
    outgoing_open_comments: Vec<String>,
    prewalked: Arc<PrewalkedParagraph>,
}

#[derive(Clone)]
struct BuiltItemCacheEntry {
    item: PendingSectionItem,
    proof_chunks: Vec<(NodeId, Vec<ProofChunkSpec>)>,
    post_numbering: Option<NumberingCounterSnapshot>,
    post_seq_counters: Option<BTreeMap<String, u32>>,
    post_field_runtime: Option<FieldEvalRuntime>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ItemSigRecord {
    node_id: NodeId,
    section_index: usize,
    sec_spec_digest: [u8; 32],
    is_toc_synthesized: bool,
    block_build_key: [u8; 32],
    flags: BlockScanFlags,
    neighbor_sig: u64,
}

#[derive(Clone)]
struct SingleBlockSettlementDelta {
    para_pages: Vec<(NodeId, crate::fields::ParagraphPageInfo)>,
    para_orders: Vec<NodeId>,
    style_occs: Vec<(String, usize, String)>,
    style_num_occs: Vec<(String, usize, String)>,
    bookmarks: Vec<(String, BookmarkPageLocation)>,
    toc_entries: Vec<CollectedTocEntry>,
    caption_entries: Vec<CollectedCaptionEntry>,
    index_entries: Vec<CollectedIndexEntry>,
    cited_tags: Vec<String>,
}

#[derive(Clone, Copy)]
struct VerticalCursorState {
    cursor_v_x: f64,
    v_band_top_pt: f64,
    v_band_bottom_pt: f64,
    last_flow_vertical: bool,
    last_vert_stacks_rl: bool,
}

impl VerticalCursorState {
    fn from_page(ap: &ActiveColumnPage) -> Self {
        Self {
            cursor_v_x: ap.cursor_v_x,
            v_band_top_pt: ap.v_band_top_pt,
            v_band_bottom_pt: ap.v_band_bottom_pt,
            last_flow_vertical: ap.last_flow_vertical,
            last_vert_stacks_rl: ap.last_vert_stacks_rl,
        }
    }

    fn empty() -> Self {
        Self {
            cursor_v_x: 0.0,
            v_band_top_pt: 0.0,
            v_band_bottom_pt: 0.0,
            last_flow_vertical: false,
            last_vert_stacks_rl: false,
        }
    }

    fn matches_page(self, ap: &ActiveColumnPage) -> bool {
        (ap.cursor_v_x - self.cursor_v_x).abs() <= 1e-9
            && (ap.v_band_top_pt - self.v_band_top_pt).abs() <= 1e-9
            && (ap.v_band_bottom_pt - self.v_band_bottom_pt).abs() <= 1e-9
            && ap.last_flow_vertical == self.last_flow_vertical
            && ap.last_vert_stacks_rl == self.last_vert_stacks_rl
    }

    fn apply_to(self, ap: &mut ActiveColumnPage) {
        ap.cursor_v_x = self.cursor_v_x;
        ap.v_band_top_pt = self.v_band_top_pt;
        ap.v_band_bottom_pt = self.v_band_bottom_pt;
        ap.last_flow_vertical = self.last_flow_vertical;
        ap.last_vert_stacks_rl = self.last_vert_stacks_rl;
    }
}

#[derive(Clone)]
struct SingleBlockReuseRecord {
    item_sig: ItemSigRecord,
    page_idx: usize,
    col_idx: usize,
    entry_cursor_y: f64,
    post_cursor_y: f64,
    entry_vert: VerticalCursorState,
    post_vert: VerticalCursorState,
    last_para_sig: u64,
    next_para_sig: u64,
    wrap_obstacles_sig: u64,
    col_bottom_pt: f64,
    entry_after_explicit_page_break: bool,
    entry_is_even_page: bool,
    block: BlockBox,
    settlement_delta: SingleBlockSettlementDelta,
}

#[derive(Clone)]
struct ItemPlacementRecord {
    entry_page_idx: usize,
    entry_at_clean_fresh_page_top: bool,
    single_block_reuse: Option<SingleBlockReuseRecord>,
}

#[derive(Clone)]
struct PageRecord {
    page_index: usize,
    display_page_number: u32,
    formatted_page_number: Arc<str>,
    section_index: usize,
    active_band_section_index: usize,
    section_page_index: usize,
    sec_spec_digest: [u8; 32],
    first_item_idx: Option<usize>,
    starts_mid_item: bool,
    starts_on_toc_synth: bool,
    has_committed_bands: bool,
    is_blank_filler: bool,
    is_continuous_balanced_section: bool,
    is_first_page_of_section: bool,
    wrap_obstacles_entry_empty: bool,
    ended_by_explicit_break: bool,
    entry_after_explicit_page_break: bool,
    receives_fn_overflow_from_prev: bool,
    endnote_sites_on_page: Vec<(usize, i32)>,
    entry_pending_endnotes: Vec<i32>,
    entry_seen_endnotes: BTreeSet<i32>,
    entry_running_fn_count: usize,
    entry_running_en_count: usize,
    entry_settlement: FieldSettlementState,
    extra_hf_proof_chunks: Vec<(NodeId, Vec<ProofChunkSpec>)>,
    hf_sig: (u64, u64),
    hf_depends_on_total_pages: bool,
    hf_depends_on_section_pages: bool,
    hf_depends_on_dynamic_refs: bool,
    entry_line_counter: LineNumberCounterState,
    exit_line_counter: LineNumberCounterState,
    fn_cited_tags: Vec<String>,
}

#[derive(Clone)]
struct ConvergedLayoutState {
    revision: Option<RevisionId>,
    options_probe_digest: [u8; 32],
    main_part_root: Arc<OoxmlElement>,
    pages: Vec<Arc<PageLayout>>,
    env_without_hf_notes: [u8; 32],
    hf_parts_digest: [u8; 32],
    notes_parts_digest: [u8; 32],
    custom_mark_refs: BTreeSet<(bool, i32)>,
    had_proof: bool,
    package_byte_size: Option<u64>,
    settlement: FieldSettlementState,
    section_page_counts: BTreeMap<usize, usize>,
    visible_section_count: usize,
    note_marks: ResolvedNoteMarks,
    fn_negotiation: FootnoteNegotiationState,
    hf_heights_sig: Vec<(u64, u64)>,
    prewalk_sigs: Vec<(usize, NodeId, [u8; 32])>,
    sec_spec_digests: Vec<[u8; 32]>,
    item_sigs: Vec<ItemSigRecord>,
    item_checkpoints: Vec<ItemPlacementRecord>,
    page_records: Vec<PageRecord>,
    note_ref_blocks: BTreeMap<NodeId, [u8; 32]>,
    para_proof_chunks: BTreeMap<NodeId, Vec<ProofChunkSpec>>,
    doc_end_pending_endnotes: Vec<i32>,
    last_content_sec_idx: usize,
    body_cited_tags: Vec<String>,
    doc_end_en_cited_tags: Vec<String>,
}

#[derive(Clone, Default)]
struct StyleRefTargetSet {
    keys: BTreeSet<String>,
    opaque: bool,
}

impl StyleRefTargetSet {
    fn extend_from(&mut self, other: &Self) {
        self.keys.extend(other.keys.iter().cloned());
        self.opaque |= other.opaque;
    }

    fn matches(&self, prev: &FieldSettlementState, curr: &FieldSettlementState) -> bool {
        if self.opaque {
            prev.style_occurrences == curr.style_occurrences
                && prev.style_number_occurrences == curr.style_number_occurrences
        } else {
            self.keys.iter().all(|k| {
                prev.style_occurrences.get(k) == curr.style_occurrences.get(k)
                    && prev.style_number_occurrences.get(k) == curr.style_number_occurrences.get(k)
            })
        }
    }
}

struct CachedSharedCatalogs {
    main_part_id: PartId,
    non_main_xml_roots: BTreeMap<PartId, Arc<OoxmlElement>>,
    raw_parts_len: usize,
    rels_len: usize,
    mirror_margins: bool,
    gutter_at_top: bool,
    options_base_digest: [u8; 32],
    compat: CompatibilityProfile,
    theme: ThemeCatalog,
    cascade: StyleCascade,
    metadata: PackageMetadata,
    bibliography: BibliographyStore,
    note_catalog: NoteCatalog,
    style_meta: StyleCatalogMeta,
    hf_catalog: HeaderFooterCatalog,
    markup_mode: MarkupViewMode,
    markup_filter: MarkupFilter,
    markup_catalog: MarkupCatalog,
    hyphenation: HyphenationSettings,
    sec_spec_digests: Vec<[u8; 32]>,
    shaping_env_digest: [u8; 32],
    hf_parts_digest: [u8; 32],
    notes_parts_digest: [u8; 32],
    main_rels_digest: [u8; 32],
    hf_dep_flags_by_part: BTreeMap<PartId, (bool, bool, bool)>,
    hf_styleref_targets: StyleRefTargetSet,
    custom_mark_refs: BTreeSet<(bool, i32)>,
}

/// Persistent incremental layout cache retaining shaping keys, checkpoints, and page `Arc`s across revisions.
#[derive(Default)]
pub struct IncrementalLayoutCache {
    element_digests: BTreeMap<NodeId, CachedElementDigest>,
    prewalk_cache: BTreeMap<NodeId, CachedPrewalkEntry>,
    built_items: BTreeMap<[u8; 32], BuiltItemCacheEntry>,
    shared_catalogs: Option<Arc<CachedSharedCatalogs>>,
    prev_state: Option<ConvergedLayoutState>,
    last_stats: Option<IncrementalLayoutStats>,
}

impl IncrementalLayoutCache {
    /// Creates an empty [`IncrementalLayoutCache`].
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Clears all cached subtrees, shaped blocks, checkpoints, and `Arc<PageLayout>` snapshots.
    pub fn clear(&mut self) {
        self.element_digests.clear();
        self.prewalk_cache.clear();
        self.built_items.clear();
        self.shared_catalogs = None;
        self.prev_state = None;
        self.last_stats = None;
    }

    /// Returns statistics from the most recent [`layout_document_incremental`] invocation.
    #[must_use]
    pub const fn last_stats(&self) -> Option<&IncrementalLayoutStats> {
        self.last_stats.as_ref()
    }
}

pub(crate) struct BuiltItemReuse {
    pub(crate) item: PendingSectionItem,
    pub(crate) proof_chunks: Vec<(NodeId, Vec<ProofChunkSpec>)>,
    pub(crate) post_numbering: Option<NumberingCounterSnapshot>,
    pub(crate) post_seq_counters: Option<BTreeMap<String, u32>>,
    pub(crate) post_field_runtime: Option<FieldEvalRuntime>,
}

pub(crate) struct BuiltItemRecordArgs<'a> {
    pub(crate) section_index: usize,
    pub(crate) col_width: f64,
    pub(crate) grid_pitch_pt: Option<f64>,
    pub(crate) block: &'a PrewalkedBlock,
    pub(crate) pre_numbering: NumberingCounterSnapshot,
    pub(crate) pre_seq: BTreeMap<String, u32>,
    pub(crate) pre_field_runtime: FieldEvalRuntime,
    pub(crate) item: &'a PendingSectionItem,
    pub(crate) added_proof_chunks: &'a [(NodeId, Vec<ProofChunkSpec>)],
    pub(crate) post_numbering: &'a NumberingResolver,
    pub(crate) post_seq: &'a BTreeMap<String, u32>,
    pub(crate) post_field_runtime: &'a FieldEvalRuntime,
    pub(crate) pass: &'a LayoutPassContext<'a>,
}

pub(crate) struct BuiltItemQueryArgs<'a> {
    pub(crate) section_index: usize,
    pub(crate) col_width: f64,
    pub(crate) grid_pitch_pt: Option<f64>,
    pub(crate) blk: &'a PrewalkedBlock,
    pub(crate) numbering: &'a NumberingResolver,
    pub(crate) seq_counters: &'a BTreeMap<String, u32>,
    pub(crate) field_runtime: &'a FieldEvalRuntime,
    pub(crate) pass: &'a LayoutPassContext<'a>,
}

pub(crate) struct TocSynthRecordArgs<'a> {
    pub(crate) section_index: usize,
    pub(crate) col_width: f64,
    pub(crate) grid_pitch_pt: Option<f64>,
    pub(crate) anchor_para: &'a PrewalkedParagraph,
    pub(crate) cached_styles: &'a BTreeMap<String, crate::line_break::CachedTocStyleOverride>,
    pub(crate) toc_spec: &'a TocSpec,
    pub(crate) pass: &'a LayoutPassContext<'a>,
    pub(crate) built: &'a Arc<BuiltParagraphLines>,
}

pub(crate) struct ToaSynthRecordArgs<'a> {
    pub(crate) section_index: usize,
    pub(crate) col_width: f64,
    pub(crate) grid_pitch_pt: Option<f64>,
    pub(crate) anchor_para: &'a PrewalkedParagraph,
    pub(crate) cached_styles: &'a BTreeMap<String, crate::line_break::CachedTocStyleOverride>,
    pub(crate) toa_spec: &'a ToaSpec,
    pub(crate) pass: &'a LayoutPassContext<'a>,
    pub(crate) built: &'a Arc<BuiltParagraphLines>,
}

pub(crate) struct PrefixResumePlan {
    pub(crate) start_page: usize,
    pub(crate) prefix_pages: Vec<ActiveColumnPage>,
    pub(crate) resume_sec_idx: usize,
    pub(crate) resume_sec_item_offset: usize,
    pub(crate) sec_page_idx: usize,
    pub(crate) page_num_counter: u32,
    pub(crate) pending_endnotes: Vec<i32>,
    pub(crate) seen_endnotes: BTreeSet<i32>,
    pub(crate) last_content_sec_idx: usize,
    pub(crate) settlement: FieldSettlementState,
    pub(crate) prefix_proof_chunks: Vec<(NodeId, Vec<ProofChunkSpec>)>,
}

pub(crate) struct SplicedPageFinalizeCtx<'a> {
    pub(crate) sec_count: usize,
    pub(crate) entry_ln_state: LineNumberCounterState,
    pub(crate) settlement: &'a FieldSettlementState,
    pub(crate) section_page_counts: &'a BTreeMap<usize, usize>,
    pub(crate) next_note_marks: &'a ResolvedNoteMarks,
}

pub(crate) struct FinalizedSplicedPage {
    pub(crate) page: Arc<PageLayout>,
    pub(crate) hf_sig: (u64, u64),
    pub(crate) exit_line_counter: LineNumberCounterState,
}

pub(crate) struct PreItemCheckpoint {
    page_idx: usize,
    col_idx: usize,
    cursor_y: f64,
    vert: VerticalCursorState,
    col_blocks_len: usize,
    floating_anchors_len: usize,
    wrap_obstacles_len: usize,
    wrap_obstacles_sig: u64,
    drop_cap_state_active: bool,
    pre_last_para_in_col: Option<Arc<BuiltParagraphLines>>,
    pre_continued_border_para: Option<Arc<BuiltParagraphLines>>,
    at_clean_fresh_page_top: bool,
    entry_after_explicit_page_break: bool,
    entry_is_even_page: bool,
    pending_endnotes: Vec<i32>,
    seen_endnotes: BTreeSet<i32>,
    fresh_page_settlement: Option<FieldSettlementState>,
    pre_toc_len: usize,
    pre_caption_len: usize,
    pre_index_len: usize,
    pre_cited_len: usize,
    pre_bm_len: usize,
    pre_style_occ_lens: Vec<(String, usize)>,
    pre_style_num_occ_lens: Vec<(String, usize)>,
}

/// Captures pagination/settlement state immediately before placing an item.
pub(crate) fn capture_pre_item_checkpoint(
    pages_in_prog: &[ActiveColumnPage],
    endnotes: &EndnoteTracking,
    settlement: &FieldSettlementState,
    item: &PendingSectionItem,
) -> PreItemCheckpoint {
    let page_idx = pages_in_prog.len().saturating_sub(1);
    let (
        col_idx,
        cursor_y,
        vert,
        col_blocks_len,
        fa_len,
        wo_len,
        wo_sig,
        drop_cap_state_active,
        pre_last_para_in_col,
        pre_continued_border_para,
        fresh_top,
        after_explicit_pg_brk,
        entry_is_even_page,
    ) = if let Some(ap) = pages_in_prog.last() {
        let fresh = is_ap_clean_fresh_page_top(ap);
        (
            ap.cur_col_idx,
            ap.cursor_y,
            VerticalCursorState::from_page(ap),
            ap.col_blocks[ap.cur_col_idx].len(),
            ap.floating_anchors.len(),
            ap.wrap_obstacles.len(),
            hash_active_wrap_and_drop_cap(ap),
            ap.drop_cap_min_clear_y.is_some() || ap.drop_cap_pair_active,
            ap.last_para_in_col.clone(),
            ap.continued_border_para.clone(),
            fresh,
            ap.after_explicit_page_break,
            ap.display_page_number.is_multiple_of(2),
        )
    } else {
        (
            0,
            0.0,
            VerticalCursorState::empty(),
            0,
            0,
            0,
            hash_wrap_obstacles(&[]),
            false,
            None,
            None,
            false,
            false,
            false,
        )
    };
    let has_pg_brk_before = matches!(
        item,
        PendingSectionItem::Paragraph { para, .. } if para.para_style.page_break_before()
    );
    let need_entry_settlement = fresh_top || has_pg_brk_before;
    PreItemCheckpoint {
        page_idx,
        col_idx,
        cursor_y,
        vert,
        col_blocks_len,
        floating_anchors_len: fa_len,
        wrap_obstacles_len: wo_len,
        wrap_obstacles_sig: wo_sig,
        drop_cap_state_active,
        pre_last_para_in_col,
        pre_continued_border_para,
        at_clean_fresh_page_top: fresh_top,
        entry_after_explicit_page_break: after_explicit_pg_brk,
        entry_is_even_page,
        pending_endnotes: endnotes.pending.clone(),
        seen_endnotes: endnotes.seen.clone(),
        fresh_page_settlement: need_entry_settlement.then(|| settlement.clone()),
        pre_toc_len: settlement.toc_entries.len(),
        pre_caption_len: settlement.caption_entries.len(),
        pre_index_len: settlement.index_entries.len(),
        pre_cited_len: settlement.cited_tags.len(),
        pre_bm_len: settlement.bookmarks.len(),
        pre_style_occ_lens: settlement
            .style_occurrences
            .iter()
            .map(|(k, v)| (k.clone(), v.len()))
            .collect(),
        pre_style_num_occ_lens: settlement
            .style_number_occurrences
            .iter()
            .map(|(k, v)| (k.clone(), v.len()))
            .collect(),
    }
}

#[derive(Clone)]
struct EnvDigests {
    shaping_env_digest: [u8; 32],
    hf_parts_digest: [u8; 32],
    notes_parts_digest: [u8; 32],
    main_rels_digest: [u8; 32],
    hyphenation: HyphenationSettings,
    sec_spec_digests: Vec<[u8; 32]>,
    section_specs: Vec<SectionSpec>,
    hf_dep_flags_by_part: BTreeMap<PartId, (bool, bool, bool)>,
    styleref_targets: StyleRefTargetSet,
    locked_subdoc_rel_ids: BTreeSet<String>,
}

struct DraftPageState {
    first_item_idx: Option<usize>,
    starts_mid_item: bool,
    starts_on_toc_synth: bool,
    ended_by_explicit_break: bool,
    entry_after_explicit_page_break: bool,
    wrap_obstacles_entry_empty: bool,
    entry_pending_endnotes: Vec<i32>,
    entry_seen_endnotes: BTreeSet<i32>,
    entry_running_fn_count: usize,
    entry_running_en_count: usize,
    entry_settlement: FieldSettlementState,
    body_depends_on_total_pages: bool,
    body_depends_on_section_pages: bool,
    body_depends_on_dynamic_refs: bool,
}

impl DraftPageState {
    fn empty() -> Self {
        Self {
            first_item_idx: None,
            starts_mid_item: false,
            starts_on_toc_synth: false,
            ended_by_explicit_break: false,
            entry_after_explicit_page_break: false,
            wrap_obstacles_entry_empty: true,
            entry_pending_endnotes: Vec::new(),
            entry_seen_endnotes: BTreeSet::new(),
            entry_running_fn_count: 0,
            entry_running_en_count: 0,
            entry_settlement: FieldSettlementState::default(),
            body_depends_on_total_pages: false,
            body_depends_on_section_pages: false,
            body_depends_on_dynamic_refs: false,
        }
    }
}

/// Active per-pass hook context threaded through [`run_layout_pass`].
pub(crate) struct IncrementalRunHooks<'a> {
    element_digests: &'a mut BTreeMap<NodeId, CachedElementDigest>,
    built_items: &'a mut BTreeMap<[u8; 32], BuiltItemCacheEntry>,
    prev_state: Option<&'a ConvergedLayoutState>,
    env: &'a EnvDigests,
    allow_splicing: bool,
    stats: &'a mut IncrementalLayoutStats,
    // Per-pass populated state:
    curr_item_sigs: Vec<ItemSigRecord>,
    curr_item_checkpoints: Vec<ItemPlacementRecord>,
    curr_page_records: Vec<PageRecord>,
    draft_pages: BTreeMap<usize, DraftPageState>,
    running_fn_count: usize,
    running_en_count: usize,
    first_dirty_item: usize,
    last_dirty_item: usize,
    trailing_match: Vec<Option<usize>>,
    spliced_pages: BTreeMap<usize, Arc<PageLayout>>,
    spliced_hf_sigs: BTreeMap<usize, (u64, u64)>,
    spliced_suffix_chunks: Vec<(NodeId, Vec<ProofChunkSpec>)>,
    spliced_last_content_sec: Option<usize>,
    spliced_invalidated: bool,
    splice_restored_fn_pages: BTreeSet<usize>,
    invalidated_spliced_pages: BTreeSet<usize>,
    prefix_reused_count: usize,
    suffix_reused_count: usize,
    doc_end_pending_endnotes: Vec<i32>,
    last_content_sec_idx: usize,
    seen_build_keys: BTreeSet<[u8; 32]>,
    pruned_built_items: bool,
    curr_body_cited_tags: Vec<String>,
    curr_fn_cited_tags_by_page: BTreeMap<usize, Vec<String>>,
    curr_doc_end_en_cited_tags: Vec<String>,
    any_line_numbering: bool,
    suppressed_para_ids: BTreeSet<NodeId>,
}

impl<'a> IncrementalRunHooks<'a> {
    fn new(
        cache: &'a mut IncrementalLayoutCache,
        prev_state: Option<&'a ConvergedLayoutState>,
        env: &'a EnvDigests,
        allow_splicing: bool,
        stats: &'a mut IncrementalLayoutStats,
    ) -> Self {
        Self {
            element_digests: &mut cache.element_digests,
            built_items: &mut cache.built_items,
            prev_state,
            env,
            allow_splicing,
            stats,
            curr_item_sigs: Vec::new(),
            curr_item_checkpoints: Vec::new(),
            curr_page_records: Vec::new(),
            draft_pages: BTreeMap::new(),
            running_fn_count: 0,
            running_en_count: 0,
            first_dirty_item: usize::MAX,
            last_dirty_item: 0,
            trailing_match: Vec::new(),
            spliced_pages: BTreeMap::new(),
            spliced_hf_sigs: BTreeMap::new(),
            spliced_suffix_chunks: Vec::new(),
            spliced_last_content_sec: None,
            spliced_invalidated: false,
            splice_restored_fn_pages: BTreeSet::new(),
            invalidated_spliced_pages: BTreeSet::new(),
            prefix_reused_count: 0,
            suffix_reused_count: 0,
            doc_end_pending_endnotes: Vec::new(),
            last_content_sec_idx: 0,
            seen_build_keys: BTreeSet::new(),
            pruned_built_items: false,
            curr_body_cited_tags: Vec::new(),
            curr_fn_cited_tags_by_page: BTreeMap::new(),
            curr_doc_end_en_cited_tags: Vec::new(),
            any_line_numbering: false,
            suppressed_para_ids: BTreeSet::new(),
        }
    }

    pub(crate) fn spliced_page(&self, page_index: usize) -> Option<&Arc<PageLayout>> {
        self.spliced_pages.get(&page_index)
    }

    pub(crate) fn restore_spliced_fn_negotiation(
        &mut self,
        p_idx: usize,
        next_fn_neg: &mut FootnoteNegotiationState,
        settlement: &mut FieldSettlementState,
    ) {
        if let Some(prev) = self.prev_state {
            let mut has_entry = false;
            if let Some(&res) = prev.fn_negotiation.page_reserves_pt.get(&p_idx) {
                next_fn_neg.page_reserves_pt.entry(p_idx).or_insert(res);
                has_entry = true;
            }
            if let Some(&cap) = prev.fn_negotiation.page_max_body_y_pt.get(&p_idx) {
                next_fn_neg.page_max_body_y_pt.entry(p_idx).or_insert(cap);
                has_entry = true;
            }
            for (&(pg, col), &res) in &prev.fn_negotiation.col_reserves_pt {
                if pg == p_idx {
                    next_fn_neg.col_reserves_pt.entry((pg, col)).or_insert(res);
                    has_entry = true;
                }
            }
            for (&(pg, col), &cap) in &prev.fn_negotiation.col_max_body_y_pt {
                if pg == p_idx {
                    next_fn_neg.col_max_body_y_pt.entry((pg, col)).or_insert(cap);
                    has_entry = true;
                }
            }
            if has_entry {
                next_fn_neg.warm_inherited_pages.insert(p_idx);
                self.splice_restored_fn_pages.insert(p_idx);
            }
            if let Some(rec) = prev.page_records.get(p_idx)
                && !rec.fn_cited_tags.is_empty()
            {
                append_unique_cited_tags(settlement, &rec.fn_cited_tags);
                self.record_page_fn_cited_tags(p_idx, rec.fn_cited_tags.clone());
            }
        }
    }

    pub(crate) fn record_page_fn_cited_tags(&mut self, p_idx: usize, tags: Vec<String>) {
        if tags.is_empty() {
            return;
        }
        let dst = self.curr_fn_cited_tags_by_page.entry(p_idx).or_default();
        push_unique_tags(dst, &tags);
    }

    pub(crate) fn mark_spliced_page_invalidated(&mut self, p_idx: usize) {
        self.spliced_invalidated = true;
        self.invalidated_spliced_pages.insert(p_idx);
    }

    pub(crate) const fn spliced_invalidated(&self) -> bool {
        self.spliced_invalidated
    }

    pub(crate) fn spliced_last_content_sec_idx(&self) -> usize {
        self.spliced_last_content_sec.unwrap_or(0)
    }

    pub(crate) fn spliced_suffix_proof_chunks(&self) -> Vec<(NodeId, Vec<ProofChunkSpec>)> {
        self.spliced_suffix_chunks.clone()
    }

    pub(crate) fn record_doc_end_before_footnotes(
        &mut self,
        pending_endnotes: &[i32],
        last_sec: usize,
        body_cited_tags: &[String],
    ) {
        self.doc_end_pending_endnotes = pending_endnotes.to_vec();
        self.last_content_sec_idx = last_sec;
        self.curr_body_cited_tags = body_cited_tags.to_vec();
    }

    pub(crate) fn record_doc_end_en_cited_tags(&mut self, tags: &[String]) {
        self.curr_doc_end_en_cited_tags = tags.to_vec();
    }

    pub(crate) fn spliced_doc_end_en_cited_tags(&self) -> &[String] {
        &self.curr_doc_end_en_cited_tags
    }

    pub(crate) fn record_toc_synth_item(&mut self, args: TocSynthRecordArgs<'_>) {
        let TocSynthRecordArgs {
            section_index,
            col_width,
            grid_pitch_pt,
            anchor_para,
            cached_styles,
            toc_spec,
            pass,
            built,
        } = args;
        let (anchor_digest, _) =
            element_digest_cached(self.element_digests, &anchor_para.story.element);
        let mut h = Sha256::new();
        h.update(b"toc_synth_v3");
        h.update(anchor_digest);
        h.update((cached_styles.len() as u64).to_le_bytes());
        for (sid, ov) in cached_styles {
            hash_str(&mut h, sid);
            match ov.tab_stops.as_deref() {
                Some(stops) => {
                    h.update([1]);
                    h.update((stops.len() as u64).to_le_bytes());
                    for stop in stops {
                        h.update(stop.position_pt.to_bits().to_le_bytes());
                        h.update([stop.alignment as u8, stop.leader as u8]);
                    }
                }
                None => h.update([0]),
            }
            h.update(ov.default_run_style.font_size_pt.to_bits().to_le_bytes());
            let style_bits = u8::from(ov.default_run_style.is_bold())
                | (u8::from(ov.default_run_style.is_italic()) << 1)
                | (u8::from(ov.default_run_style.is_caps()) << 2)
                | (u8::from(ov.default_run_style.is_small_caps()) << 3);
            h.update([style_bits]);
            hash_opt_str(&mut h, ov.default_run_style.font_family.as_deref());
            hash_opt_str(
                &mut h,
                ov.default_run_style.font_family_east_asia.as_deref(),
            );
            hash_opt_str(&mut h, ov.default_run_style.font_family_cs());
        }
        hash_toc_spec(&mut h, toc_spec);
        h.update(col_width.to_bits().to_le_bytes());
        hash_opt_f64(&mut h, grid_pitch_pt);
        h.update(self.env.shaping_env_digest);
        h.update((pass.prev_settlement.toc_entries.len() as u64).to_le_bytes());
        for e in &pass.prev_settlement.toc_entries {
            hash_toc_entry(&mut h, e);
        }
        h.update((pass.prev_settlement.caption_entries.len() as u64).to_le_bytes());
        for c in &pass.prev_settlement.caption_entries {
            hash_caption_entry(&mut h, c);
        }
        let key: [u8; 32] = h.finalize().into();
        let sec_spec_digest = self
            .env
            .sec_spec_digests
            .get(section_index)
            .copied()
            .unwrap_or([0; 32]);
        self.curr_item_sigs.push(ItemSigRecord {
            node_id: built.paragraph_id,
            section_index,
            sec_spec_digest,
            is_toc_synthesized: true,
            block_build_key: key,
            flags: BlockScanFlags::default(),
            neighbor_sig: compute_para_neighbor_sig(built),
        });
    }

    pub(crate) fn record_toa_synth_item(&mut self, args: ToaSynthRecordArgs<'_>) {
        let ToaSynthRecordArgs {
            section_index,
            col_width,
            grid_pitch_pt,
            anchor_para,
            cached_styles,
            toa_spec,
            pass,
            built,
        } = args;
        let (anchor_digest, _) =
            element_digest_cached(self.element_digests, &anchor_para.story.element);
        let mut h = Sha256::new();
        h.update(b"toa_synth_v1");
        h.update(anchor_digest);
        h.update((cached_styles.len() as u64).to_le_bytes());
        for sid in cached_styles.keys() {
            hash_str(&mut h, sid);
        }
        if let Some(cat) = toa_spec.category {
            h.update([1, cat]);
        } else {
            h.update([0]);
        }
        h.update([
            u8::from(toa_spec.include_heading),
            u8::from(toa_spec.use_passim),
            u8::from(toa_spec.omit_formatting),
        ]);
        hash_str(&mut h, &toa_spec.separator);
        hash_str(&mut h, &toa_spec.page_separator);
        hash_str(&mut h, &toa_spec.range_separator);
        h.update(col_width.to_bits().to_le_bytes());
        hash_opt_f64(&mut h, grid_pitch_pt);
        h.update(self.env.shaping_env_digest);
        h.update((pass.prev_settlement.ta_entries.len() as u64).to_le_bytes());
        for ta in &pass.prev_settlement.ta_entries {
            hash_ta_entry(&mut h, ta);
        }
        let key: [u8; 32] = h.finalize().into();
        let sec_spec_digest = self
            .env
            .sec_spec_digests
            .get(section_index)
            .copied()
            .unwrap_or([0; 32]);
        self.curr_item_sigs.push(ItemSigRecord {
            node_id: built.paragraph_id,
            section_index,
            sec_spec_digest,
            is_toc_synthesized: true,
            block_build_key: key,
            flags: BlockScanFlags::default(),
            neighbor_sig: compute_para_neighbor_sig(built),
        });
    }

    pub(crate) fn try_reuse_built_item(
        &mut self,
        args: BuiltItemQueryArgs<'_>,
    ) -> Option<BuiltItemReuse> {
        let (build_key, flags, node_id, needs_num, has_dyn) =
            self.compute_block_build_key(&args);
        let BuiltItemQueryArgs {
            section_index,
            col_width: _,
            grid_pitch_pt: _,
            blk,
            numbering: _,
            seq_counters: _,
            field_runtime: _,
            pass: _,
        } = args;
        self.seen_build_keys.insert(build_key);
        if matches!(
            blk,
            PrewalkedBlock::Paragraph(p) if p.para_style.drop_cap.is_some()
        ) {
            return None;
        }
        let entry = self.built_items.get(&build_key)?.clone();
        self.stats.reused_built_items += 1;
        let item = match &entry.item {
            PendingSectionItem::Paragraph { para, .. } => PendingSectionItem::Paragraph {
                section_index,
                para: Arc::clone(para),
            },
            PendingSectionItem::Table { table, .. } => PendingSectionItem::Table {
                section_index,
                table: Arc::clone(table),
            },
            PendingSectionItem::SubDocument { subdoc, .. } => PendingSectionItem::SubDocument {
                section_index,
                subdoc: Arc::clone(subdoc),
            },
        };
        let sec_spec_digest = self
            .env
            .sec_spec_digests
            .get(section_index)
            .copied()
            .unwrap_or([0; 32]);
        let neighbor_sig = compute_item_neighbor_sig(&item);
        self.curr_item_sigs.push(ItemSigRecord {
            node_id,
            section_index,
            sec_spec_digest,
            is_toc_synthesized: false,
            block_build_key: build_key,
            flags,
            neighbor_sig,
        });
        Some(BuiltItemReuse {
            item,
            proof_chunks: entry.proof_chunks,
            post_numbering: if needs_num {
                entry.post_numbering
            } else {
                None
            },
            post_seq_counters: if has_dyn {
                entry.post_seq_counters
            } else {
                None
            },
            post_field_runtime: if has_dyn {
                entry.post_field_runtime
            } else {
                None
            },
        })
    }

    pub(crate) fn record_built_item(&mut self, args: BuiltItemRecordArgs<'_>) {
        let pre_num_hash = args.pre_numbering.stable_hash();
        let pre_seq_hash = hash_seq_counters(&args.pre_seq);
        let pre_rt_digest = args.pre_field_runtime.stable_digest();
        let (build_key, flags, node_id, needs_num, has_dyn) = self.compute_block_build_key_hashes(
            args.section_index,
            args.col_width,
            args.grid_pitch_pt,
            args.block,
            (pre_num_hash, pre_seq_hash, pre_rt_digest),
            args.pass,
        );
        self.seen_build_keys.insert(build_key);
        self.stats.rebuilt_built_items += 1;

        let sec_spec_digest = self
            .env
            .sec_spec_digests
            .get(args.section_index)
            .copied()
            .unwrap_or([0; 32]);
        let neighbor_sig = compute_item_neighbor_sig(args.item);
        self.curr_item_sigs.push(ItemSigRecord {
            node_id,
            section_index: args.section_index,
            sec_spec_digest,
            is_toc_synthesized: false,
            block_build_key: build_key,
            flags,
            neighbor_sig,
        });

        let cached_item = match args.item {
            PendingSectionItem::Paragraph {
                section_index,
                para,
            } => PendingSectionItem::Paragraph {
                section_index: *section_index,
                para: Arc::clone(para),
            },
            PendingSectionItem::Table {
                section_index,
                table,
            } => PendingSectionItem::Table {
                section_index: *section_index,
                table: Arc::clone(table),
            },
            PendingSectionItem::SubDocument {
                section_index,
                subdoc,
            } => PendingSectionItem::SubDocument {
                section_index: *section_index,
                subdoc: Arc::clone(subdoc),
            },
        };
        if self.built_items.len() >= MAX_BUILT_ITEM_CACHE && !self.pruned_built_items {
            self.pruned_built_items = true;
            let keep = &self.seen_build_keys;
            self.built_items.retain(|k, _| keep.contains(k));
        }
        if (self.built_items.len() < MAX_BUILT_ITEM_CACHE
            || self.built_items.contains_key(&build_key))
            && !matches!(
                args.block,
                PrewalkedBlock::Paragraph(p) if p.para_style.drop_cap.is_some()
            )
        {
            self.built_items.insert(
                build_key,
                BuiltItemCacheEntry {
                    item: cached_item,
                    proof_chunks: args.added_proof_chunks.to_vec(),
                    post_numbering: needs_num.then(|| args.post_numbering.snapshot()),
                    post_seq_counters: has_dyn.then(|| args.post_seq.clone()),
                    post_field_runtime: has_dyn.then(|| args.post_field_runtime.clone()),
                },
            );
        }
    }

    fn compute_block_build_key(
        &mut self,
        args: &BuiltItemQueryArgs<'_>,
    ) -> ([u8; 32], BlockScanFlags, NodeId, bool, bool) {
        let blk = args.blk;
        let (needs_num, has_dyn) = match blk {
            PrewalkedBlock::Paragraph(pre) => {
                let (_, flags) = element_digest_cached(self.element_digests, &pre.story.element);
                (pre.para_style.num_id.is_some(), flags.has_dynamic_fields)
            }
            PrewalkedBlock::Table(tbl) => {
                let (_, flags) = element_digest_cached(self.element_digests, &tbl.element);
                (true, flags.has_dynamic_fields)
            }
            PrewalkedBlock::SubDocument(_) => (false, false),
        };
        let pre_num_hash = if needs_num {
            args.numbering.snapshot().stable_hash()
        } else {
            0
        };
        let (pre_seq_hash, pre_rt_digest) = if has_dyn {
            (
                hash_seq_counters(args.seq_counters),
                args.field_runtime.stable_digest(),
            )
        } else {
            (0, [0u8; 32])
        };
        self.compute_block_build_key_hashes(
            args.section_index,
            args.col_width,
            args.grid_pitch_pt,
            blk,
            (pre_num_hash, pre_seq_hash, pre_rt_digest),
            args.pass,
        )
    }

    fn compute_block_build_key_hashes(
        &mut self,
        section_index: usize,
        col_width: f64,
        grid_pitch_pt: Option<f64>,
        blk: &PrewalkedBlock,
        (pre_num_hash, pre_seq_hash, pre_rt_digest): (u64, u64, [u8; 32]),
        pass: &LayoutPassContext<'_>,
    ) -> ([u8; 32], BlockScanFlags, NodeId, bool, bool) {
        let (kind_tag, part_id, node_id, elem_digest, flags, needs_num, extra_enclosing_digest) =
            match blk {
                PrewalkedBlock::Paragraph(pre) => {
                    let (ed, fl) = element_digest_cached(self.element_digests, &pre.story.element);
                    let extra_d =
                        hash_para_enclosing_context(&pre.story, &pre.walked.comment_spans);
                    (
                        0u8,
                        pre.story.part_id.as_str(),
                        pre.story.element.id,
                        ed,
                        fl,
                        pre.para_style.num_id.is_some(),
                        extra_d,
                    )
                }
                PrewalkedBlock::Table(tbl) => {
                    let (ed, fl) = element_digest_cached(self.element_digests, &tbl.element);
                    let extra_d = hash_table_enclosing_context(tbl);
                    (
                        1u8,
                        tbl.part_id.as_str(),
                        tbl.element.id,
                        ed,
                        fl,
                        true,
                        extra_d,
                    )
                }
                PrewalkedBlock::SubDocument(subdoc) => {
                    let mut h_sub = Sha256::new();
                    hash_str(&mut h_sub, &subdoc.rel_id);
                    hash_str(&mut h_sub, &subdoc.target_path);
                    h_sub.update([u8::from(subdoc.locked)]);
                    let ed: [u8; 32] = h_sub.finalize().into();
                    (
                        2u8,
                        subdoc.part_id.as_str(),
                        subdoc.node_id,
                        ed,
                        BlockScanFlags::default(),
                        false,
                        [0u8; 32],
                    )
                }
            };
        let mut h = Sha256::new();
        h.update([kind_tag]);
        hash_str(&mut h, part_id);
        h.update(elem_digest);
        h.update(extra_enclosing_digest);
        h.update(col_width.to_bits().to_le_bytes());
        hash_opt_f64(&mut h, grid_pitch_pt);
        h.update(self.env.shaping_env_digest);
        hash_hyphenation_settings(&mut h, self.env.hyphenation);
        if let Some(sec_spec) = pass.section_specs.get(section_index) {
            let mut needs_vert_height = sec_spec.text_direction != TextDirection::LrTb;
            if sec_spec.text_direction != TextDirection::LrTb {
                let mode: VerticalLayoutMode = sec_spec.text_direction.to_layout_mode();
                h.update([mode as u8]);
            }
            match blk {
                PrewalkedBlock::Paragraph(pre)
                    if pre.para_style.has_explicit_text_direction() =>
                {
                    let p_dir = pre.para_style.text_direction();
                    h.update([2u8, p_dir as u8]);
                    if p_dir.is_vertical_flow() {
                        needs_vert_height = true;
                    }
                }
                PrewalkedBlock::Table(tbl)
                    if !needs_vert_height
                        && table_uses_vertical_flow(&tbl.element, pass.read.cascade) =>
                {
                    needs_vert_height = true;
                }
                _ => {}
            }
            if needs_vert_height {
                h.update(sec_spec.content_height_pt().to_bits().to_le_bytes());
            }
            if sec_spec.doc_grid_type != DocGridType::Default {
                h.update([sec_spec.doc_grid_type as u8]);
            }
            if let Some(cs) = sec_spec.char_space_raw {
                h.update([1]);
                h.update(cs.to_le_bytes());
            }
        }
        if needs_num {
            h.update([1]);
            h.update(pre_num_hash.to_le_bytes());
        } else {
            h.update([0]);
        }
        if flags.has_dynamic_fields {
            h.update([1, u8::from(pass.is_pass_two)]);
            h.update(pre_seq_hash.to_le_bytes());
            h.update(pre_rt_digest);
            match pass.read.package_byte_size {
                Some(sz) => {
                    h.update([1]);
                    h.update(sz.to_le_bytes());
                }
                None => h.update([0]),
            }
            if flags.has_word_char_stats {
                h.update([1]);
                h.update(pass.prev_settlement.total_words.to_le_bytes());
                h.update(pass.prev_settlement.total_chars.to_le_bytes());
            } else {
                h.update([0]);
            }
            hash_settlement_for_block(&mut h, pass.prev_settlement);
        } else {
            h.update([0]);
        }
        if flags.has_note_refs {
            h.update([1]);
            hash_note_marks(&mut h, pass.note_marks);
        } else {
            h.update([0]);
        }
        (
            h.finalize().into(),
            flags,
            node_id,
            needs_num,
            flags.has_dynamic_fields,
        )
    }

    pub(crate) fn prepare_pagination(
        &mut self,
        pass: &LayoutPassContext<'_>,
        items: &[PendingSectionItem],
        sec_ranges: &[std::ops::Range<usize>],
        oracle: PageMarginOracle<'_>,
    ) -> Result<Option<PrefixResumePlan>, LayoutError> {
        self.any_line_numbering = pass
            .section_specs
            .iter()
            .any(|s| s.line_numbering.is_some());
        self.suppressed_para_ids =
            collect_suppressed_line_para_ids(pass.sections, pass.section_specs);
        let Some(prev) = self.prev_state else {
            return Ok(None);
        };
        let n = self.curr_item_sigs.len();
        let m = prev.item_sigs.len();

        let (first_diff, last_diff) =
            compute_dirty_item_bounds(&self.curr_item_sigs, &prev.item_sigs);
        self.first_dirty_item = first_diff;
        self.last_dirty_item = last_diff;

        // Precompute exact matching suffix mapping for trailing convergence splices.
        self.trailing_match = vec![None; n];
        if self.allow_splicing && n > 0 && m > 0 {
            let mut max_suf = 0usize;
            while max_suf < n && max_suf < m {
                let c_idx = n - 1 - max_suf;
                let o_idx = m - 1 - max_suf;
                if c_idx <= last_diff {
                    break;
                }
                if self.curr_item_sigs[c_idx] == prev.item_sigs[o_idx] {
                    self.trailing_match[c_idx] = Some(o_idx);
                    max_suf += 1;
                } else {
                    break;
                }
            }
        }

        if !self.allow_splicing || prev.page_records.is_empty() || first_diff == 0 {
            return Ok(None);
        }

        let start_page = choose_safe_prefix_skip_page(prev, first_diff, items, pass);
        if start_page == 0 {
            return Ok(None);
        }

        let target_rec = &prev.page_records[start_page];
        let Some(resume_global_idx) = target_rec.first_item_idx else {
            return Ok(None);
        };
        let resume_sec_idx = items.get(resume_global_idx).map_or(0, item_section_index);
        let Some(sec_range) = sec_ranges.get(resume_sec_idx) else {
            return Ok(None);
        };
        if resume_global_idx < sec_range.start || resume_global_idx > sec_range.end {
            return Ok(None);
        }
        let resume_sec_item_offset = resume_global_idx - sec_range.start;

        let mut prefix_pages = Vec::with_capacity(start_page + 1);
        let mut prefix_proof_chunks = Vec::new();
        let mut prefix_para_ids = BTreeSet::new();
        for p_idx in 0..start_page {
            let pr = &prev.page_records[p_idx];
            let pg = &prev.pages[p_idx];
            prefix_pages.push(make_stub_active_page(pr, pg, pass));
            self.spliced_pages.insert(p_idx, Arc::clone(pg));
            self.spliced_hf_sigs.insert(p_idx, pr.hf_sig);
            prefix_proof_chunks.extend(pr.extra_hf_proof_chunks.iter().cloned());
            collect_spliced_para_ids_on_page(pg, &mut prefix_para_ids);
        }
        for nid in prefix_para_ids {
            if let Some(chunks) = prev.para_proof_chunks.get(&nid) {
                prefix_proof_chunks.push((nid, chunks.clone()));
            }
        }
        prefix_pages.push(make_fresh_entry_active_page(target_rec, pass, oracle)?);

        self.running_fn_count = target_rec.entry_running_fn_count;
        self.running_en_count = target_rec.entry_running_en_count;
        self.prefix_reused_count = start_page;

        // Pre-populate item_checkpoints and page_records for skipped prefix 0..start_page & 0..resume_global_idx.
        for o_idx in 0..resume_global_idx {
            if let Some(ckpt) = prev.item_checkpoints.get(o_idx) {
                self.curr_item_checkpoints.push(ckpt.clone());
            }
        }
        self.curr_page_records
            .extend(prev.page_records.iter().take(start_page).cloned());
        self.draft_pages.insert(
            start_page,
            DraftPageState {
                first_item_idx: target_rec.first_item_idx,
                starts_mid_item: false,
                starts_on_toc_synth: false,
                ended_by_explicit_break: false,
                entry_after_explicit_page_break: target_rec.entry_after_explicit_page_break,
                wrap_obstacles_entry_empty: true,
                entry_pending_endnotes: target_rec.entry_pending_endnotes.clone(),
                entry_seen_endnotes: target_rec.entry_seen_endnotes.clone(),
                entry_running_fn_count: target_rec.entry_running_fn_count,
                entry_running_en_count: target_rec.entry_running_en_count,
                entry_settlement: target_rec.entry_settlement.clone(),
                body_depends_on_total_pages: false,
                body_depends_on_section_pages: false,
                body_depends_on_dynamic_refs: false,
            },
        );

        let last_content_sec_idx = resume_sec_idx;
        Ok(Some(PrefixResumePlan {
            start_page,
            prefix_pages,
            resume_sec_idx,
            resume_sec_item_offset,
            sec_page_idx: target_rec.section_page_index,
            page_num_counter: target_rec.display_page_number,
            pending_endnotes: target_rec.entry_pending_endnotes.clone(),
            seen_endnotes: target_rec.entry_seen_endnotes.clone(),
            last_content_sec_idx,
            settlement: target_rec.entry_settlement.clone(),
            prefix_proof_chunks,
        }))
    }

    pub(crate) fn should_check_trailing_splice(
        &self,
        global_idx: usize,
        pages_in_prog: &[ActiveColumnPage],
    ) -> bool {
        if !self.allow_splicing {
            return false;
        }
        let Some(Some(old_idx)) = self.trailing_match.get(global_idx).copied() else {
            return false;
        };
        let Some(prev) = self.prev_state else {
            return false;
        };
        let Some(old_ck) = prev.item_checkpoints.get(old_idx) else {
            return false;
        };
        if !old_ck.entry_at_clean_fresh_page_top {
            return false;
        }
        pages_in_prog.last().is_some_and(is_ap_clean_fresh_page_top)
    }

    pub(crate) fn try_splice_trailing(
        &mut self,
        global_idx: usize,
        pages_in_prog: &mut Vec<ActiveColumnPage>,
        sec_page_idx: &mut usize,
        page_num_counter: &mut u32,
        endnotes: &mut EndnoteTracking,
        settlement: &mut FieldSettlementState,
    ) -> bool {
        let Some(prev) = self.prev_state else {
            return false;
        };
        let Some(Some(old_idx)) = self.trailing_match.get(global_idx).copied() else {
            return false;
        };
        let Some(old_ck) = prev.item_checkpoints.get(old_idx) else {
            return false;
        };
        if !old_ck.entry_at_clean_fresh_page_top {
            return false;
        }
        let old_q = old_ck.entry_page_idx;
        let Some(old_rec) = prev.page_records.get(old_q) else {
            return false;
        };
        let Some(ap) = pages_in_prog.last() else {
            return false;
        };
        if !is_ap_clean_fresh_page_top(ap) {
            return false;
        }
        let Some(curr_sec_spec_d) = self.env.sec_spec_digests.get(ap.section_index) else {
            return false;
        };
        let curr_entry_ln_state = self.compute_trailing_entry_ln_state(prev, pages_in_prog);

        let page_state_matches = ap.page_index == old_rec.page_index
            && ap.display_page_number == old_rec.display_page_number
            && ap.formatted_page_number == old_rec.formatted_page_number
            && ap.section_index == old_rec.section_index
            && ap.active_band_section_index == ap.section_index
            && ap.section_page_index == old_rec.section_page_index
            && ap.after_explicit_page_break == old_rec.entry_after_explicit_page_break
            && *curr_sec_spec_d == old_rec.sec_spec_digest
            && curr_entry_ln_state == old_rec.entry_line_counter
            && !old_rec.receives_fn_overflow_from_prev
            && !old_rec.has_committed_bands
            && (!old_rec.is_continuous_balanced_section || old_rec.is_first_page_of_section)
            && endnotes.pending == old_rec.entry_pending_endnotes
            && endnotes.seen == old_rec.entry_seen_endnotes
            && self.running_fn_count == old_rec.entry_running_fn_count
            && self.running_en_count == old_rec.entry_running_en_count
            && settlement.cited_tags == old_rec.entry_settlement.cited_tags
            && settlement.set_variables == old_rec.entry_settlement.set_variables;

        if !page_state_matches {
            return false;
        }

        // Trailing convergence achieved! Pop the empty entry page and splice `prev.pages[old_q..]`.
        pages_in_prog.pop();
        let mut suffix_para_ids = BTreeSet::new();
        for p_idx in old_q..prev.pages.len() {
            let pr = &prev.page_records[p_idx];
            let pg = &prev.pages[p_idx];
            pages_in_prog.push(make_stub_active_page_from_record(pr, pg));
            self.spliced_pages.insert(p_idx, Arc::clone(pg));
            self.spliced_hf_sigs.insert(p_idx, pr.hf_sig);
            self.spliced_suffix_chunks
                .extend(pr.extra_hf_proof_chunks.iter().cloned());
            collect_spliced_para_ids_on_page(pg, &mut suffix_para_ids);
            self.suffix_reused_count += 1;
        }
        merge_trailing_settlement(
            old_q,
            old_rec,
            &prev.settlement,
            &prev.body_cited_tags,
            settlement,
        );
        for nid in suffix_para_ids {
            if let Some(chunks) = prev.para_proof_chunks.get(&nid) {
                self.spliced_suffix_chunks.push((nid, chunks.clone()));
            }
        }

        if let Some(last_rec) = prev.page_records.last() {
            *sec_page_idx = last_rec.section_page_index;
            *page_num_counter = last_rec.display_page_number;
        }
        endnotes.pending.clear();
        self.spliced_last_content_sec = Some(prev.last_content_sec_idx);
        self.doc_end_pending_endnotes = prev.doc_end_pending_endnotes.clone();
        self.curr_body_cited_tags = settlement.cited_tags.clone();
        self.curr_doc_end_en_cited_tags = prev.doc_end_en_cited_tags.clone();

        self.curr_item_checkpoints
            .extend(prev.item_checkpoints.iter().skip(old_idx).cloned());
        true
    }

    fn compute_trailing_entry_ln_state(
        &self,
        prev: &ConvergedLayoutState,
        pages_in_prog: &[ActiveColumnPage],
    ) -> LineNumberCounterState {
        if !self.any_line_numbering {
            return LineNumberCounterState::default();
        }
        let mut ln_state = if self.prefix_reused_count > 0 {
            prev.page_records
                .get(self.prefix_reused_count - 1)
                .map_or_else(LineNumberCounterState::default, |r| r.exit_line_counter)
        } else {
            LineNumberCounterState::default()
        };
        let tail_end = pages_in_prog.len().saturating_sub(1);
        for p in pages_in_prog
            .iter()
            .take(tail_end)
            .skip(self.prefix_reused_count)
        {
            advance_active_page_line_counter(
                &mut ln_state,
                p,
                &self.env.section_specs,
                &self.suppressed_para_ids,
            );
        }
        if let Some(ap) = pages_in_prog.last() {
            let sec_spec = self
                .env
                .section_specs
                .get(ap.section_index)
                .unwrap_or(&ap.raw_spec);
            effective_counter_entering_page(ln_state, ap.section_index, sec_spec)
        } else {
            LineNumberCounterState::default()
        }
    }

    pub(crate) fn try_reuse_single_block(
        &mut self,
        global_idx: usize,
        item: &PendingSectionItem,
        next_para_opt: Option<&BuiltParagraphLines>,
        pages_in_prog: &mut [ActiveColumnPage],
        settlement: &mut FieldSettlementState,
    ) -> bool {
        if !self.allow_splicing {
            return false;
        }
        let Some(prev) = self.prev_state else {
            return false;
        };
        let Some(curr_sig) = self.curr_item_sigs.get(global_idx) else {
            return false;
        };
        if curr_sig.flags.has_dynamic_fields || curr_sig.flags.has_note_refs {
            return false;
        }
        let Some(old_ckpt) = prev.item_checkpoints.get(global_idx) else {
            return false;
        };
        let Some(reuse) = old_ckpt.single_block_reuse.as_ref() else {
            return false;
        };
        if reuse.item_sig != *curr_sig {
            return false;
        }
        if let PendingSectionItem::Paragraph { para, .. } = item
            && (para.para_style.drop_cap.is_some()
                || para.para_style.frame_pr().is_some()
                || para.para_style.has_spec_vanish_mark()
                || para.run_in_from_prev_x.is_some())
        {
            return false;
        }
        if next_para_opt.is_some_and(|np| {
            np.para_style.drop_cap.is_some()
                || np.para_style.frame_pr().is_some()
                || np.para_style.has_spec_vanish_mark()
        }) {
            return false;
        }
        let Some(ap) = pages_in_prog.last_mut() else {
            return false;
        };
        if ap.drop_cap_min_clear_y.is_some() || ap.drop_cap_pair_active {
            return false;
        }
        if !ap.committed_bands.is_empty()
            || ap.is_blank_filler
            || ap.raw_spec.v_align != PageVerticalAlign::Top
            || ap.page_index != reuse.page_idx
            || ap.cur_col_idx != reuse.col_idx
            || ap.after_explicit_page_break != reuse.entry_after_explicit_page_break
            || ap.display_page_number.is_multiple_of(2) != reuse.entry_is_even_page
            || (ap.cursor_y - reuse.entry_cursor_y).abs() > 1e-9
            || !reuse.entry_vert.matches_page(ap)
        {
            return false;
        }
        let col_bottom = ap.spec.height_pt - ap.spec.margin_bottom_pt;
        if (col_bottom - reuse.col_bottom_pt).abs() > 1e-6 {
            return false;
        }
        let last_sig = compute_opt_para_sig(ap.last_para_in_col.as_deref());
        let next_sig = compute_opt_para_sig(next_para_opt);
        let wrap_sig = hash_active_wrap_and_drop_cap(ap);
        if last_sig != reuse.last_para_sig
            || next_sig != reuse.next_para_sig
            || wrap_sig != reuse.wrap_obstacles_sig
        {
            return false;
        }
        if ap.continued_border_para.is_some() {
            return false;
        }
        if let PendingSectionItem::Paragraph { para, .. } = item
            && let Some(prev_p) = ap.last_para_in_col.as_deref()
            && (should_collapse_contextual(prev_p, para) || border_group_matches(prev_p, para))
        {
            return false;
        }

        let col_idx = ap.cur_col_idx;
        ap.col_blocks[col_idx].push(reuse.block.clone());
        ap.cursor_y = reuse.post_cursor_y;
        reuse.post_vert.apply_to(ap);
        ap.continued_border_para = None;
        ap.after_explicit_page_break = false;
        ap.last_para_in_col = match item {
            PendingSectionItem::Paragraph { para, .. } => Some(Arc::clone(para)),
            PendingSectionItem::Table { .. } | PendingSectionItem::SubDocument { .. } => None,
        };
        apply_single_block_settlement_delta(&reuse.settlement_delta, settlement);
        self.stats.reused_body_blocks_on_dirty_pages += 1;
        true
    }

    pub(crate) fn record_placed_item(
        &mut self,
        global_idx: usize,
        item: &PendingSectionItem,
        next_para_opt: Option<&BuiltParagraphLines>,
        pages_in_prog: &[ActiveColumnPage],
        pre_ck: &PreItemCheckpoint,
        settlement: &FieldSettlementState,
    ) {
        let item_flags = self
            .curr_item_sigs
            .get(global_idx)
            .map_or(BlockScanFlags::default(), |s| s.flags);
        let is_toc_synth = self
            .curr_item_sigs
            .get(global_idx)
            .is_some_and(|s| s.is_toc_synthesized);

        let end_page = pages_in_prog.len().saturating_sub(1);
        let is_only_pg_brk = matches!(
            item,
            PendingSectionItem::Paragraph { para, .. } if para.only_page_break
        );
        let has_pg_brk_before = matches!(
            item,
            PendingSectionItem::Paragraph { para, .. } if para.para_style.page_break_before()
        );
        if is_only_pg_brk && end_page > pre_ck.page_idx {
            let entry = self
                .draft_pages
                .entry(pre_ck.page_idx)
                .or_insert_with(DraftPageState::empty);
            entry.ended_by_explicit_break = true;
        }
        if has_pg_brk_before && end_page > pre_ck.page_idx {
            let entry = self
                .draft_pages
                .entry(pre_ck.page_idx)
                .or_insert_with(DraftPageState::empty);
            entry.ended_by_explicit_break = true;
        }

        for p_idx in pre_ck.page_idx..=end_page {
            // Do not claim an untouched trailing page opened by `only_page_break` before any content landed on it.
            if p_idx > pre_ck.page_idx
                && pages_in_prog
                    .get(p_idx)
                    .is_some_and(is_ap_clean_fresh_page_top)
            {
                continue;
            }
            let is_pg_brk_before_landing =
                has_pg_brk_before && p_idx == pre_ck.page_idx + 1 && pre_ck.page_idx < end_page;
            let effective_first_page = if is_pg_brk_before_landing {
                p_idx
            } else {
                pre_ck.page_idx
            };
            let entry = self
                .draft_pages
                .entry(p_idx)
                .or_insert_with(DraftPageState::empty);
            if entry.first_item_idx.is_none() {
                entry.first_item_idx = Some(global_idx);
                entry.starts_mid_item = p_idx > effective_first_page;
                entry.starts_on_toc_synth = is_toc_synth;
                if (p_idx == pre_ck.page_idx && pre_ck.at_clean_fresh_page_top)
                    || is_pg_brk_before_landing
                {
                    entry.wrap_obstacles_entry_empty = if is_pg_brk_before_landing {
                        !item_has_floating_anchors(item)
                            && pages_in_prog.get(p_idx).is_some_and(|ap| {
                                ap.wrap_obstacles.is_empty()
                                    && ap.drop_cap_min_clear_y.is_none()
                                    && !ap.drop_cap_pair_active
                            })
                    } else {
                        pre_ck.wrap_obstacles_len == 0 && !pre_ck.drop_cap_state_active
                    };
                    entry.entry_after_explicit_page_break = if is_pg_brk_before_landing {
                        false
                    } else {
                        pre_ck.entry_after_explicit_page_break
                    };
                    entry.entry_pending_endnotes = pre_ck.pending_endnotes.clone();
                    entry.entry_seen_endnotes = pre_ck.seen_endnotes.clone();
                    entry.entry_running_fn_count = self.running_fn_count;
                    entry.entry_running_en_count = self.running_en_count;
                    if let Some(st) = pre_ck.fresh_page_settlement.as_ref() {
                        entry.entry_settlement = st.clone();
                    }
                }
            }
            if item_flags.has_dynamic_fields {
                entry.body_depends_on_total_pages = true;
                entry.body_depends_on_section_pages = true;
                entry.body_depends_on_dynamic_refs = true;
            }
        }

        // Update running footnote/endnote counts from newly added blocks on pre_ck.page_idx..=end_page.
        let mut added_blocks_for_single: Option<BlockBox> = None;
        let last_ap = pages_in_prog.get(end_page);
        if end_page == pre_ck.page_idx
            && let Some(ap) = last_ap
            && ap.cur_col_idx == pre_ck.col_idx
            && ap.col_blocks[pre_ck.col_idx].len() == pre_ck.col_blocks_len + 1
            && ap.floating_anchors.len() == pre_ck.floating_anchors_len
            && ap.wrap_obstacles.len() == pre_ck.wrap_obstacles_len
            && ap.footnotes.is_empty()
            && ap.endnotes.is_empty()
            && ap.committed_bands.is_empty()
            && !ap.is_blank_filler
            && ap.raw_spec.v_align == PageVerticalAlign::Top
            && !item_flags.has_dynamic_fields
            && !item_flags.has_note_refs
            && settlement.bookmarks.len() == pre_ck.pre_bm_len
            && !item_has_bookmark_markers(item)
        {
            added_blocks_for_single = ap.col_blocks[pre_ck.col_idx].last().cloned();
        }

        let single_reuse = added_blocks_for_single.and_then(|block| {
            build_single_block_reuse(
                self.curr_item_sigs.get(global_idx)?.clone(),
                item,
                next_para_opt,
                pages_in_prog.get(pre_ck.page_idx)?,
                pre_ck,
                block,
                settlement,
            )
        });

        // Count note sites newly emitted during this item.
        let (add_fn, add_en) = count_item_note_sites(item);
        self.running_fn_count += add_fn;
        self.running_en_count += add_en;

        while self.curr_item_checkpoints.len() < global_idx {
            self.curr_item_checkpoints.push(ItemPlacementRecord {
                entry_page_idx: pre_ck.page_idx,
                entry_at_clean_fresh_page_top: false,
                single_block_reuse: None,
            });
        }
        self.curr_item_checkpoints.push(ItemPlacementRecord {
            entry_page_idx: pre_ck.page_idx,
            entry_at_clean_fresh_page_top: pre_ck.at_clean_fresh_page_top,
            single_block_reuse: single_reuse,
        });
    }

    pub(crate) fn snapshot_pages_before_finalize(
        &mut self,
        pages_in_prog: &[ActiveColumnPage],
        pass: &LayoutPassContext<'_>,
    ) {
        self.curr_page_records.clear();
        let mut seen_sections = BTreeSet::new();
        let mut en_seen = BTreeSet::new();
        let mut en_pending = Vec::new();
        let mut en_cur_sec = 0usize;

        for (p_idx, ap) in pages_in_prog.iter().enumerate() {
            let is_first_of_sec = seen_sections.insert(ap.section_index);
            let entry_sec = ap
                .committed_bands
                .first()
                .map_or(ap.section_index, |b| b.section_index);
            advance_endnote_sections(&mut en_cur_sec, entry_sec, pass, &mut en_pending);
            let entry_pending = en_pending.clone();
            let entry_seen = en_seen.clone();

            if let Some(prev) = self.prev_state
                && self.spliced_pages.contains_key(&p_idx)
                && let Some(prev_rec) = prev.page_records.get(p_idx)
            {
                consume_page_endnote_sites(
                    &prev_rec.endnote_sites_on_page,
                    &mut en_cur_sec,
                    pass,
                    &mut en_seen,
                    &mut en_pending,
                );
                self.curr_page_records.push(prev_rec.clone());
                continue;
            }

            let draft = self.draft_pages.get(&p_idx);
            let ended_by_explicit_break = page_ends_with_explicit_break(ap)
                || draft.is_some_and(|d| d.ended_by_explicit_break);
            let sec_spec_digest = self
                .env
                .sec_spec_digests
                .get(ap.section_index)
                .copied()
                .unwrap_or_else(|| hash_section_spec(&ap.raw_spec));
            let is_cont_bal = is_section_continuous_balanced(
                ap.section_index,
                pass.section_specs,
                pass.read.compat,
            );
            let (hf_tot, hf_sec, hf_dyn) = page_hf_dep_flags(
                pass.hf_catalog,
                ap.section_index,
                &ap.raw_spec,
                ap.section_page_index,
                ap.display_page_number,
                &self.env.hf_dep_flags_by_part,
            );
            let endnote_sites_on_page = collect_page_all_endnote_sites(ap, pass.custom_mark_refs);
            consume_page_endnote_sites(
                &endnote_sites_on_page,
                &mut en_cur_sec,
                pass,
                &mut en_seen,
                &mut en_pending,
            );

            self.curr_page_records.push(PageRecord {
                page_index: ap.page_index,
                display_page_number: ap.display_page_number,
                formatted_page_number: Arc::clone(&ap.formatted_page_number),
                section_index: ap.section_index,
                active_band_section_index: ap.active_band_section_index,
                section_page_index: ap.section_page_index,
                sec_spec_digest,
                first_item_idx: draft.and_then(|d| d.first_item_idx),
                starts_mid_item: draft.is_none_or(|d| d.starts_mid_item),
                starts_on_toc_synth: draft.is_some_and(|d| d.starts_on_toc_synth),
                has_committed_bands: !ap.committed_bands.is_empty(),
                is_blank_filler: ap.is_blank_filler,
                is_continuous_balanced_section: is_cont_bal,
                is_first_page_of_section: is_first_of_sec,
                wrap_obstacles_entry_empty: draft.is_some_and(|d| d.wrap_obstacles_entry_empty),
                ended_by_explicit_break,
                entry_after_explicit_page_break: draft
                    .is_some_and(|d| d.entry_after_explicit_page_break),
                receives_fn_overflow_from_prev: ap.receives_fn_overflow_from_prev,
                endnote_sites_on_page,
                entry_pending_endnotes: entry_pending,
                entry_seen_endnotes: entry_seen,
                entry_running_fn_count: draft.map_or(0, |d| d.entry_running_fn_count),
                entry_running_en_count: draft.map_or(0, |d| d.entry_running_en_count),
                entry_settlement: draft
                    .map(|d| d.entry_settlement.clone())
                    .unwrap_or_default(),
                extra_hf_proof_chunks: Vec::new(),
                hf_sig: (0, 0),
                hf_depends_on_total_pages: hf_tot
                    || draft.is_some_and(|d| d.body_depends_on_total_pages),
                hf_depends_on_section_pages: hf_sec
                    || draft.is_some_and(|d| d.body_depends_on_section_pages),
                hf_depends_on_dynamic_refs: hf_dyn
                    || draft.is_some_and(|d| d.body_depends_on_dynamic_refs),
                entry_line_counter: LineNumberCounterState::default(),
                exit_line_counter: LineNumberCounterState::default(),
                fn_cited_tags: self
                    .curr_fn_cited_tags_by_page
                    .remove(&p_idx)
                    .unwrap_or_default(),
            });
        }
    }

    pub(crate) fn try_finalize_spliced_page(
        &mut self,
        p_idx: usize,
        ap: &ActiveColumnPage,
        ctx: &SplicedPageFinalizeCtx<'_>,
    ) -> Option<FinalizedSplicedPage> {
        if self.spliced_invalidated {
            return None;
        }
        let arc_page = self.spliced_pages.get(&p_idx)?;
        let prev = self.prev_state?;
        let pr = prev.page_records.get(p_idx)?;

        if arc_page.page_index != ap.page_index
            || arc_page.display_page_number != ap.display_page_number
            || arc_page.formatted_page_number != ap.formatted_page_number
            || arc_page.section_index != ap.section_index
            || arc_page.section_page_index != ap.section_page_index
            || arc_page.section_page_count != ctx.sec_count
            || ctx.entry_ln_state != pr.entry_line_counter
            || *ctx.next_note_marks != prev.note_marks
        {
            return None;
        }

        let total_changed = ctx.settlement.total_pages != prev.settlement.total_pages;
        let prev_sec_count = prev
            .section_page_counts
            .get(&ap.section_index)
            .copied()
            .unwrap_or(1);
        let sec_count_changed = ctx
            .section_page_counts
            .get(&ap.section_index)
            .copied()
            .unwrap_or(1)
            != prev_sec_count;
        let dyn_changed = ctx.settlement.toc_entries != prev.settlement.toc_entries
            || ctx.settlement.caption_entries != prev.settlement.caption_entries
            || ctx.settlement.bookmarks != prev.settlement.bookmarks
            || ctx.settlement.blocked_ref_bookmarks != prev.settlement.blocked_ref_bookmarks
            || ctx.settlement.index_entries != prev.settlement.index_entries
            || ctx.settlement.ta_entries != prev.settlement.ta_entries
            || ctx.settlement.set_variables != prev.settlement.set_variables
            || ctx.settlement.cited_tags != prev.settlement.cited_tags
            || (pr.hf_depends_on_dynamic_refs
                && !self
                    .env
                    .styleref_targets
                    .matches(&prev.settlement, ctx.settlement));

        if (total_changed && pr.hf_depends_on_total_pages)
            || (sec_count_changed && pr.hf_depends_on_section_pages)
            || (dyn_changed && pr.hf_depends_on_dynamic_refs)
        {
            return None;
        }

        let hf_sig = self
            .spliced_hf_sigs
            .get(&p_idx)
            .copied()
            .unwrap_or(pr.hf_sig);
        Some(FinalizedSplicedPage {
            page: Arc::clone(arc_page),
            hf_sig,
            exit_line_counter: pr.exit_line_counter,
        })
    }

    pub(crate) fn record_page_hf(
        &mut self,
        p_idx: usize,
        hf_sig: (u64, u64),
        chunks: &[(NodeId, Vec<ProofChunkSpec>)],
    ) {
        if let Some(rec) = self.curr_page_records.get_mut(p_idx) {
            rec.hf_sig = hf_sig;
            rec.extra_hf_proof_chunks = chunks.to_vec();
        }
    }

    pub(crate) fn record_page_ln_state(
        &mut self,
        p_idx: usize,
        entry: LineNumberCounterState,
        exit: LineNumberCounterState,
    ) {
        if let Some(rec) = self.curr_page_records.get_mut(p_idx) {
            rec.entry_line_counter = entry;
            rec.exit_line_counter = exit;
        }
    }
}

/// Performs incremental multi-pass Word-faithful layout using `cache` and optional `ModelChange`.
///
/// Guarantees bit-exact equivalence (`layout_hash()` and every coordinate) with
/// `layout_document_full`, while caching prewalks/shaping/table preparation and splicing
/// unchanged `Arc<PageLayout>` prefixes/suffixes and `Arc<BlockBox>` elements when converged.
pub fn layout_document_incremental(
    pkg: &OoxmlPackage,
    measurer: &dyn TextMeasurer,
    proof: Option<&mut ProofEngine>,
    options: &LayoutOptions<'_>,
    cache: &mut IncrementalLayoutCache,
    change: Option<&ModelChange>,
) -> Result<DocumentLayout, LayoutError> {
    let main_part_id = pkg.main_part_id().clone();
    let main_part = pkg.main_part();
    let has_proof = proof.is_some();
    let bundled_hyph_fp = bundled_hyphenator_registry().fingerprint();
    let hyphenator_fp = proof
        .as_ref()
        .map_or(bundled_hyph_fp, |e| e.hyphenators().fingerprint());
    let options_probe = compute_options_probe_digest(options, measurer, has_proof, hyphenator_fp);

    if let Some(cached_doc) = try_noop_cached_layout(
        pkg,
        &main_part.root,
        options_probe,
        options,
        has_proof,
        cache,
        change,
    ) {
        return Ok(cached_doc);
    }

    let body = find_body_element(&main_part.root).ok_or_else(|| {
        LayoutError::InvalidDefinition("missing <w:body> element in main document".to_owned())
    })?;
    let (blocks, trailing_sect_pr) = walk_story_blocks_with_package_for_mode(
        pkg,
        &main_part_id,
        body,
        options.markup_mode,
        &options.markup_filter,
    );
    let custom_mark_refs = collect_custom_mark_note_refs(&blocks);
    let (mirror_margins, gutter_at_top) = read_section_settings(pkg);

    let shared = resolve_shared_catalogs(
        SharedCatalogInputs {
            pkg,
            main_part_id: &main_part_id,
            blocks: &blocks,
            trailing_sect_pr: trailing_sect_pr.as_deref(),
            mirror_margins,
            gutter_at_top,
            custom_mark_refs: &custom_mark_refs,
            options,
            measurer,
            change,
        },
        cache,
    )?;
    let PreparedSections {
        sections,
        sec_spec_digests,
        mut env,
    } = build_sections_and_env(&shared, &blocks, trailing_sect_pr.as_deref(), options)?;
    if hyphenator_fp != bundled_hyph_fp {
        let mut h_mix = Sha256::new();
        h_mix.update(env.shaping_env_digest);
        h_mix.update(hyphenator_fp.to_le_bytes());
        env.shaping_env_digest = h_mix.finalize().into();
    }

    let mut stats = IncrementalLayoutStats::default();
    let prewalk_res = prewalk_with_cache(
        pkg,
        &main_part_id,
        &shared,
        &sections,
        &env,
        cache,
        &mut stats,
    );
    env.styleref_targets
        .extend_from(&prewalk_res.doc_styleref_targets);
    let toc_regions = collect_story_toc_regions(&prewalk_res.sections);
    let toa_regions = collect_story_toa_regions(&prewalk_res.sections);
    let field_deps = scan_document_field_deps(&prewalk_res.sections, &shared.hf_catalog);
    let package_byte_size = compute_package_byte_size_for_deps(pkg, field_deps);
    let blocked_ref_bookmarks = collect_blocked_ref_bookmarks_for_mode(
        &prewalk_res.sections,
        options.markup_mode,
        &options.markup_filter,
    );

    let prev_snapshot = cache.prev_state.take();
    let env_changed = prev_snapshot
        .as_ref()
        .is_some_and(|prev| prev.env_without_hf_notes != env.shaping_env_digest);
    let notes_reset = env_changed
        || prev_snapshot.as_ref().is_none_or(|prev| {
            prev.notes_parts_digest != env.notes_parts_digest
                || prev.custom_mark_refs != custom_mark_refs
                || prev.note_ref_blocks != prewalk_res.note_ref_blocks
        });
    let ref_cycles_changed = prev_snapshot
        .as_ref()
        .is_none_or(|prev| prev.settlement.blocked_ref_bookmarks != blocked_ref_bookmarks);
    let filesize_changed = field_deps.has_filesize
        && prev_snapshot
            .as_ref()
            .is_some_and(|prev| prev.package_byte_size != package_byte_size);
    let mut allow_splicing = !ref_cycles_changed
        && !env_changed
        && !filesize_changed
        && prev_snapshot.as_ref().is_some_and(|prev| {
            !notes_reset
                && prev.env_without_hf_notes == env.shaping_env_digest
                && prev.hf_parts_digest == env.hf_parts_digest
                && prev.had_proof == has_proof
        });

    let active_prev_snapshot = (!env_changed).then_some(prev_snapshot.as_ref()).flatten();
    let mut hf_cache = HfLayoutCache::default();
    let section_specs: Vec<SectionSpec> = sections.iter().map(|s| s.spec.clone()).collect();
    let InitPassState {
        mut note_marks,
        mut fn_negotiation,
        mut prev_sec_page_counts,
        mut prev_settlement,
        mut prev_hf_sig,
        warm_start,
    } = init_incremental_pass_state(
        active_prev_snapshot,
        notes_reset,
        allow_splicing,
        &prewalk_res.prewalk_sigs,
        &sec_spec_digests,
        &section_specs,
        &shared.compat,
    );
    prev_settlement.blocked_ref_bookmarks = blocked_ref_bookmarks;

    let mut final_pages: Vec<Arc<PageLayout>> = Vec::new();
    let mut final_proof_inputs: Vec<(NodeId, Vec<ProofChunkSpec>)> = Vec::new();
    let mut settled_state = prev_settlement.clone();
    let mut final_sec_page_counts = BTreeMap::new();
    let mut final_item_sigs = Vec::new();
    let mut final_item_checkpoints = Vec::new();
    let mut final_page_records = Vec::new();
    let mut final_doc_end_endnotes = Vec::new();
    let mut final_last_content_sec = 0usize;
    let mut final_body_cited_tags = Vec::new();
    let mut final_doc_end_en_cited_tags = Vec::new();
    let mut final_note_marks = note_marks.clone();
    let mut final_fn_neg = fn_negotiation.clone();
    let mut final_hf_sig = Vec::new();

    let hyphenators = match proof.as_ref() {
        Some(engine) => engine.hyphenators(),
        None => bundled_hyphenator_registry(),
    };
    for pass_idx in 0..MAX_NOTE_REFLOW_ATTEMPTS {
        stats.passes_executed += 1;
        let is_pass_two = warm_start || pass_idx > 0;
        let mut hooks = IncrementalRunHooks::new(
            cache,
            active_prev_snapshot,
            &env,
            allow_splicing,
            &mut stats,
        );
        let pass_res = run_layout_pass(
            LayoutPassContext {
                read: FlowReadEnv {
                    pkg,
                    compat: &shared.compat,
                    cascade: &shared.cascade,
                    metadata: &shared.metadata,
                    measurer,
                    options,
                    markup_catalog: &shared.markup_catalog,
                    style_meta: &shared.style_meta,
                    theme: &shared.theme,
                    bibliography: &shared.bibliography,
                    hyphenation: shared.hyphenation,
                    hyphenators,
                    package_byte_size,
                },
                sections: &prewalk_res.sections,
                section_specs: &section_specs,
                toc_regions: &toc_regions,
                toa_regions: &toa_regions,
                prev_settlement: &prev_settlement,
                prev_sec_page_counts: &prev_sec_page_counts,
                hf_catalog: &shared.hf_catalog,
                hf_cache: &mut hf_cache,
                note_catalog: &shared.note_catalog,
                note_marks: &note_marks,
                fn_negotiation: &fn_negotiation,
                custom_mark_refs: &custom_mark_refs,
                is_pass_two,
            },
            Some(&mut hooks),
        )?;

        let pre_reused = hooks.prefix_reused_count;
        let suf_reused = hooks.suffix_reused_count;
        let pass_spliced_invalid = pass_res.spliced_invalidated || hooks.spliced_invalidated;
        let splice_restored_fn_pages = hooks.splice_restored_fn_pages;
        let invalidated_spliced_pages = hooks.invalidated_spliced_pages;

        settled_state = pass_res.settlement;
        final_pages = pass_res.pages;
        final_proof_inputs = pass_res.proof_chunks;
        final_sec_page_counts = pass_res.section_page_counts;
        final_note_marks = pass_res.next_note_marks;
        final_fn_neg = pass_res.next_fn_negotiation;
        final_hf_sig = pass_res.hf_heights_sig;
        final_item_sigs = hooks.curr_item_sigs;
        final_item_checkpoints = hooks.curr_item_checkpoints;
        final_page_records = hooks.curr_page_records;
        final_doc_end_endnotes = hooks.doc_end_pending_endnotes;
        final_last_content_sec = hooks.last_content_sec_idx;
        final_body_cited_tags = hooks.curr_body_cited_tags;
        final_doc_end_en_cited_tags = hooks.curr_doc_end_en_cited_tags;

        let fields_ok = is_pass_two
            && settlement_converged_for_dynamic(
                &prev_settlement,
                &settled_state,
                &prewalk_res.dynamic_para_ids,
                field_deps,
            )
            && env
                .styleref_targets
                .matches(&prev_settlement, &settled_state)
            && final_sec_page_counts == prev_sec_page_counts;
        let marks_ok = final_note_marks == note_marks;
        let fn_ok = !pass_res.needs_note_reflow;
        let hf_ok = is_pass_two && final_hf_sig == prev_hf_sig;

        if fields_ok && marks_ok && fn_ok && hf_ok && !pass_spliced_invalid {
            stats.prefix_pages_reused = pre_reused;
            stats.suffix_pages_reused = suf_reused;
            break;
        }

        // Disable page splicing on subsequent reflow passes so back-edges re-evaluate cleanly.
        let was_splicing = allow_splicing;
        allow_splicing = false;
        stats.prefix_pages_reused = 0;
        stats.suffix_pages_reused = 0;
        let field_shift = crate::line_break::should_reconcile_fn_after_field_shift(
            pass_idx,
            &crate::line_break::FieldShiftCheck {
                prev: &prev_settlement,
                curr: &settled_state,
                prev_sec_counts: &prev_sec_page_counts,
                curr_sec_counts: &final_sec_page_counts,
                prev_hf_sig: &prev_hf_sig,
                curr_hf_sig: &final_hf_sig,
            },
        );
        prev_settlement = settled_state.clone();
        note_marks = final_note_marks.clone();
        fn_negotiation = final_fn_neg.clone();
        if was_splicing && let Some(prev) = prev_snapshot.as_ref() {
            prune_fn_negotiation_for_unspliced_pass(
                &UnsplicedPruneContext {
                    prev,
                    pre_reused,
                    splice_restored_fn_pages: &splice_restored_fn_pages,
                    invalidated_spliced_pages: &invalidated_spliced_pages,
                    settled: &settled_state,
                    sec_page_counts: &final_sec_page_counts,
                    hf_sig: &final_hf_sig,
                    styleref_targets: &env.styleref_targets,
                },
                &mut fn_negotiation,
            );
        }
        if field_shift {
            fn_negotiation.mark_all_warm_inherited();
        }
        prev_sec_page_counts = final_sec_page_counts.clone();
        prev_hf_sig = final_hf_sig.clone();
    }

    final_fn_neg.warm_inherited_pages.clear();

    if let Some(engine) = proof {
        attach_proofing_results(engine, &final_proof_inputs, &mut final_pages)?;
    }

    stats.total_pages = final_pages.len();
    let para_proof_chunks = collect_para_proof_chunks(&final_proof_inputs, &final_pages);
    let visible_section_count = sections
        .iter()
        .filter(|s| !(s.is_trailing_empty && s.spec.break_type == SectionBreakType::Continuous))
        .count()
        .max(1);
    cache.prev_state = Some(ConvergedLayoutState {
        revision: change.map(|mc| mc.to_revision),
        options_probe_digest: options_probe,
        main_part_root: Arc::clone(&main_part.root),
        pages: final_pages.clone(),
        env_without_hf_notes: env.shaping_env_digest,
        hf_parts_digest: env.hf_parts_digest,
        notes_parts_digest: env.notes_parts_digest,
        custom_mark_refs,
        had_proof: has_proof,
        package_byte_size,
        settlement: settled_state.clone(),
        section_page_counts: final_sec_page_counts,
        visible_section_count,
        note_marks: final_note_marks,
        fn_negotiation: final_fn_neg,
        hf_heights_sig: final_hf_sig,
        prewalk_sigs: prewalk_res.prewalk_sigs,
        sec_spec_digests,
        item_sigs: final_item_sigs,
        item_checkpoints: final_item_checkpoints,
        page_records: final_page_records,
        note_ref_blocks: prewalk_res.note_ref_blocks,
        para_proof_chunks,
        doc_end_pending_endnotes: final_doc_end_endnotes,
        last_content_sec_idx: final_last_content_sec,
        body_cited_tags: final_body_cited_tags,
        doc_end_en_cited_tags: final_doc_end_en_cited_tags,
    });
    cache.last_stats = Some(stats);

    Ok(DocumentLayout {
        pages: Arc::from(final_pages),
        bookmarks: settled_state.bookmarks,
        section_count: visible_section_count,
        style_cache_token: shared.cascade.cache_token(),
        compat_mode_class: shared.compat.mode_class(),
        toc_entries: Arc::from(settled_state.toc_entries),
        caption_entries: Arc::from(settled_state.caption_entries),
        index_entries: Arc::from(settled_state.index_entries),
        cited_tags: Arc::from(settled_state.cited_tags),
        markup_mode: options.markup_mode,
        markup_filter: options.markup_filter.clone(),
        view_mode: options.view_mode,
        viewport_width_pt: effective_viewport_width_pt(options),
        paragraph_composer: options
            .paragraph_composer
            .unwrap_or_else(|| shared.compat.paragraph_composer()),
        page_background: crate::section::parse_page_background(pkg),
        mail_merge_skipped: settled_state.mail_merge_skipped,
        query_index: crate::model::LayoutQueryIndex::default(),
    })
}

fn compute_options_probe_digest(
    options: &LayoutOptions<'_>,
    measurer: &dyn TextMeasurer,
    has_proof: bool,
    hyphenator_fingerprint: u64,
) -> [u8; 32] {
    let mut h = Sha256::new();
    hash_layout_options(&mut h, options);
    hash_measurer_probe(&mut h, measurer);
    h.update([u8::from(has_proof)]);
    h.update(hyphenator_fingerprint.to_le_bytes());
    h.finalize().into()
}

fn try_noop_cached_layout(
    pkg: &OoxmlPackage,
    main_root: &Arc<OoxmlElement>,
    options_probe: [u8; 32],
    options: &LayoutOptions<'_>,
    has_proof: bool,
    cache: &mut IncrementalLayoutCache,
    change: Option<&ModelChange>,
) -> Option<DocumentLayout> {
    let mc = change?;
    if has_proof
        || mc.from_revision != mc.to_revision
        || !mc.dirty_nodes.is_empty()
        || !mc.created_nodes.is_empty()
        || !mc.deleted_nodes.is_empty()
        || !mc.touched_parts.is_empty()
    {
        return None;
    }
    let prev = cache.prev_state.as_ref()?;
    let shared = cache.shared_catalogs.as_ref()?;
    if prev.revision != Some(mc.to_revision)
        || prev.options_probe_digest != options_probe
        || !Arc::ptr_eq(&prev.main_part_root, main_root)
        || !shared_parts_unchanged(pkg, &shared.main_part_id, shared)
    {
        return None;
    }
    let total_blks = prev.prewalk_sigs.len();
    let total_pgs = prev.pages.len();
    cache.last_stats = Some(IncrementalLayoutStats {
        total_blocks: total_blks,
        reused_prewalk_blocks: total_blks,
        rebuilt_prewalk_blocks: 0,
        reused_built_items: prev.item_sigs.len(),
        rebuilt_built_items: 0,
        prefix_pages_reused: total_pgs,
        suffix_pages_reused: 0,
        reused_body_blocks_on_dirty_pages: 0,
        total_pages: total_pgs,
        passes_executed: 0,
    });
    Some(DocumentLayout {
        pages: Arc::from(prev.pages.clone()),
        bookmarks: prev.settlement.bookmarks.clone(),
        section_count: prev.visible_section_count,
        style_cache_token: shared.cascade.cache_token(),
        compat_mode_class: shared.compat.mode_class(),
        toc_entries: Arc::from(prev.settlement.toc_entries.clone()),
        caption_entries: Arc::from(prev.settlement.caption_entries.clone()),
        index_entries: Arc::from(prev.settlement.index_entries.clone()),
        cited_tags: Arc::from(prev.settlement.cited_tags.clone()),
        markup_mode: options.markup_mode,
        markup_filter: options.markup_filter.clone(),
        view_mode: options.view_mode,
        viewport_width_pt: effective_viewport_width_pt(options),
        paragraph_composer: options
            .paragraph_composer
            .unwrap_or_else(|| shared.compat.paragraph_composer()),
        page_background: crate::section::parse_page_background(pkg),
        mail_merge_skipped: prev.settlement.mail_merge_skipped,
        query_index: crate::model::LayoutQueryIndex::default(),
    })
}

fn is_layout_neutral_sidecar_part(pid: &PartId) -> bool {
    let key = rocx_store::part_name_key(pid.as_str());
    key.ends_with(".rels") || key == "word/people.xml"
}

fn is_layout_neutral_rel_type(rel_type: &str) -> bool {
    rel_type == rocx_store::REL_TYPE_PEOPLE
}

fn count_layout_relevant_rels(pkg: &OoxmlPackage) -> usize {
    pkg.relationships()
        .all()
        .filter(|r| !is_layout_neutral_rel_type(&r.rel_type))
        .count()
}

fn shared_parts_unchanged(
    pkg: &OoxmlPackage,
    main_part_id: &PartId,
    shared: &CachedSharedCatalogs,
) -> bool {
    if shared.main_part_id != *main_part_id
        || pkg.raw_parts().len() != shared.raw_parts_len
        || count_layout_relevant_rels(pkg) != shared.rels_len
    {
        return false;
    }
    let non_main_count = pkg
        .parts()
        .keys()
        .filter(|k| *k != main_part_id && !is_layout_neutral_sidecar_part(k))
        .count();
    if non_main_count != shared.non_main_xml_roots.len() {
        return false;
    }
    for (pid, cached_root) in &shared.non_main_xml_roots {
        let Some(part) = pkg.parts().get(pid) else {
            return false;
        };
        if !Arc::ptr_eq(&part.root, cached_root) {
            return false;
        }
    }
    true
}

struct SharedCatalogInputs<'a> {
    pkg: &'a OoxmlPackage,
    main_part_id: &'a PartId,
    blocks: &'a [StoryBlock],
    trailing_sect_pr: Option<&'a OoxmlElement>,
    mirror_margins: bool,
    gutter_at_top: bool,
    custom_mark_refs: &'a BTreeSet<(bool, i32)>,
    options: &'a LayoutOptions<'a>,
    measurer: &'a dyn TextMeasurer,
    change: Option<&'a ModelChange>,
}

fn resolve_shared_catalogs(
    inp: SharedCatalogInputs<'_>,
    cache: &mut IncrementalLayoutCache,
) -> Result<Arc<CachedSharedCatalogs>, LayoutError> {
    let SharedCatalogInputs {
        pkg,
        main_part_id,
        blocks,
        trailing_sect_pr,
        mirror_margins,
        gutter_at_top,
        custom_mark_refs,
        options,
        measurer,
        change,
    } = inp;
    let main_only_change = change.is_some_and(|mc| {
        mc.impact < ImpactClass::Global
            && !mc.touched_parts.is_empty()
            && mc
                .touched_parts
                .iter()
                .all(|p| p == main_part_id || is_layout_neutral_sidecar_part(p))
    });
    let options_base_digest = compute_options_probe_digest(
        options,
        measurer,
        false,
        bundled_hyphenator_registry().fingerprint(),
    );
    let hyphenation = read_hyphenation_settings(pkg);
    let markup_catalog = MarkupCatalog::from_package_for_mode(pkg, options.markup_mode);
    if main_only_change
        && let Some(shared) = cache.shared_catalogs.as_ref()
        && shared.mirror_margins == mirror_margins
        && shared.gutter_at_top == gutter_at_top
        && shared.options_base_digest == options_base_digest
        && shared.custom_mark_refs == *custom_mark_refs
        && shared.markup_catalog == markup_catalog
        && shared.hyphenation == hyphenation
        && shared_parts_unchanged(pkg, main_part_id, shared)
    {
        let probe_sections = group_blocks_into_sections(
            blocks,
            trailing_sect_pr,
            mirror_margins,
            gutter_at_top,
            &shared.theme,
            options,
        )?;
        let sec_digests: Vec<[u8; 32]> = probe_sections
            .iter()
            .map(|s| hash_section_spec_with_hyphenation(&s.spec, hyphenation))
            .collect();
        if sec_digests == shared.sec_spec_digests {
            return Ok(Arc::clone(shared));
        }
    }

    let compat = CompatibilityProfile::from_package(pkg);
    let theme = ThemeCatalog::from_package(pkg);
    let cascade = StyleCascade::from_package(pkg, &theme, &compat);
    let metadata = PackageMetadata::from_package(pkg);
    let bibliography = read_bibliography_from_package(pkg);
    let sections = group_blocks_into_sections(
        blocks,
        trailing_sect_pr,
        mirror_margins,
        gutter_at_top,
        &theme,
        options,
    )?;
    let section_specs: Vec<SectionSpec> = sections.iter().map(|s| s.spec.clone()).collect();
    let hf_catalog = build_hf_catalog(pkg, &section_specs, &theme, options)?;
    let note_catalog = NoteCatalog::from_package(pkg, options.markup_mode, &options.markup_filter)?;
    let style_meta = collect_style_catalog_meta(pkg);
    let env = compute_env_digests(EnvDigestInputs {
        pkg,
        main_part_id,
        compat: &compat,
        theme: &theme,
        cascade: &cascade,
        metadata: &metadata,
        bibliography: &bibliography,
        measurer,
        options,
        markup_catalog: &markup_catalog,
        hyphenation,
        style_meta: &style_meta,
        section_specs: &section_specs,
        hf_catalog: &hf_catalog,
        custom_mark_refs,
    });
    let mut non_main_xml_roots = BTreeMap::new();
    for (pid, part) in pkg.parts() {
        if pid != main_part_id && !is_layout_neutral_sidecar_part(pid) {
            non_main_xml_roots.insert(pid.clone(), Arc::clone(&part.root));
        }
    }
    let built = Arc::new(CachedSharedCatalogs {
        main_part_id: main_part_id.clone(),
        non_main_xml_roots,
        raw_parts_len: pkg.raw_parts().len(),
        rels_len: count_layout_relevant_rels(pkg),
        mirror_margins,
        gutter_at_top,
        options_base_digest,
        compat,
        theme,
        cascade,
        metadata,
        bibliography,
        note_catalog,
        style_meta,
        hf_catalog,
        markup_mode: options.markup_mode,
        markup_filter: options.markup_filter.clone(),
        markup_catalog,
        hyphenation,
        sec_spec_digests: env.sec_spec_digests,
        shaping_env_digest: env.shaping_env_digest,
        hf_parts_digest: env.hf_parts_digest,
        notes_parts_digest: env.notes_parts_digest,
        main_rels_digest: env.main_rels_digest,
        hf_dep_flags_by_part: env.hf_dep_flags_by_part,
        hf_styleref_targets: env.styleref_targets,
        custom_mark_refs: custom_mark_refs.clone(),
    });
    cache.shared_catalogs = Some(Arc::clone(&built));
    Ok(built)
}

struct PreparedSections<'a> {
    sections: Vec<crate::section::SectionStorySlice<'a>>,
    sec_spec_digests: Vec<[u8; 32]>,
    env: EnvDigests,
}

struct InitPassState {
    note_marks: ResolvedNoteMarks,
    fn_negotiation: FootnoteNegotiationState,
    prev_sec_page_counts: BTreeMap<usize, usize>,
    prev_settlement: FieldSettlementState,
    prev_hf_sig: Vec<(u64, u64)>,
    warm_start: bool,
}

fn build_sections_and_env<'a>(
    shared: &CachedSharedCatalogs,
    blocks: &'a [StoryBlock],
    trailing_sect_pr: Option<&'a OoxmlElement>,
    options: &LayoutOptions<'a>,
) -> Result<PreparedSections<'a>, LayoutError> {
    let sections = group_blocks_into_sections(
        blocks,
        trailing_sect_pr,
        shared.mirror_margins,
        shared.gutter_at_top,
        &shared.theme,
        options,
    )?;
    let sec_spec_digests: Vec<[u8; 32]> = sections
        .iter()
        .map(|s| hash_section_spec_with_hyphenation(&s.spec, shared.hyphenation))
        .collect();
    let env = EnvDigests {
        shaping_env_digest: shared.shaping_env_digest,
        hf_parts_digest: shared.hf_parts_digest,
        notes_parts_digest: shared.notes_parts_digest,
        main_rels_digest: shared.main_rels_digest,
        hyphenation: shared.hyphenation,
        sec_spec_digests: sec_spec_digests.clone(),
        section_specs: sections.iter().map(|s| s.spec.clone()).collect(),
        hf_dep_flags_by_part: shared.hf_dep_flags_by_part.clone(),
        styleref_targets: shared.hf_styleref_targets.clone(),
        locked_subdoc_rel_ids: options.locked_subdoc_rel_ids.clone(),
    };
    Ok(PreparedSections {
        sections,
        sec_spec_digests,
        env,
    })
}

fn init_incremental_pass_state(
    prev_snapshot: Option<&ConvergedLayoutState>,
    notes_reset: bool,
    allow_splicing: bool,
    curr_prewalk_sigs: &[(usize, NodeId, [u8; 32])],
    curr_sec_digests: &[[u8; 32]],
    section_specs: &[SectionSpec],
    compat: &CompatibilityProfile,
) -> InitPassState {
    let Some(prev) = prev_snapshot else {
        return InitPassState {
            note_marks: ResolvedNoteMarks::default(),
            fn_negotiation: FootnoteNegotiationState::default(),
            prev_sec_page_counts: BTreeMap::new(),
            prev_settlement: FieldSettlementState {
                total_pages: 1,
                ..FieldSettlementState::default()
            },
            prev_hf_sig: Vec::new(),
            warm_start: false,
        };
    };
    if notes_reset {
        return InitPassState {
            note_marks: ResolvedNoteMarks::default(),
            fn_negotiation: FootnoteNegotiationState::default(),
            prev_sec_page_counts: prev.section_page_counts.clone(),
            prev_settlement: prev.settlement.clone(),
            prev_hf_sig: prev.hf_heights_sig.clone(),
            warm_start: true,
        };
    }
    let safe_fn_prefix = if allow_splicing {
        compute_safe_fn_prefix_page(
            prev,
            curr_prewalk_sigs,
            curr_sec_digests,
            section_specs,
            compat,
        )
    } else {
        0
    };
    let mut fn_neg = prev.fn_negotiation.clone();
    fn_neg
        .page_reserves_pt
        .retain(|&page_idx, _| page_idx < safe_fn_prefix);
    fn_neg
        .page_max_body_y_pt
        .retain(|&page_idx, _| page_idx < safe_fn_prefix);
    fn_neg
        .col_reserves_pt
        .retain(|&(page_idx, _), _| page_idx < safe_fn_prefix);
    fn_neg
        .col_max_body_y_pt
        .retain(|&(page_idx, _), _| page_idx < safe_fn_prefix);
    fn_neg.warm_inherited_pages = fn_neg
        .page_reserves_pt
        .keys()
        .chain(fn_neg.page_max_body_y_pt.keys())
        .copied()
        .chain(fn_neg.col_reserves_pt.keys().map(|(p, _)| *p))
        .chain(fn_neg.col_max_body_y_pt.keys().map(|(p, _)| *p))
        .collect();
    InitPassState {
        note_marks: prev.note_marks.clone(),
        fn_negotiation: fn_neg,
        prev_sec_page_counts: prev.section_page_counts.clone(),
        prev_settlement: prev.settlement.clone(),
        prev_hf_sig: prev.hf_heights_sig.clone(),
        warm_start: true,
    }
}

struct UnsplicedPruneContext<'a> {
    prev: &'a ConvergedLayoutState,
    pre_reused: usize,
    splice_restored_fn_pages: &'a BTreeSet<usize>,
    invalidated_spliced_pages: &'a BTreeSet<usize>,
    settled: &'a FieldSettlementState,
    sec_page_counts: &'a BTreeMap<usize, usize>,
    hf_sig: &'a [(u64, u64)],
    styleref_targets: &'a StyleRefTargetSet,
}

fn remove_fn_neg_page(fn_neg: &mut FootnoteNegotiationState, page_idx: usize) {
    fn_neg.page_reserves_pt.remove(&page_idx);
    fn_neg.page_max_body_y_pt.remove(&page_idx);
    fn_neg.col_reserves_pt.retain(|&(p, _), _| p != page_idx);
    fn_neg.col_max_body_y_pt.retain(|&(p, _), _| p != page_idx);
    fn_neg.warm_inherited_pages.remove(&page_idx);
}

fn prune_fn_negotiation_for_unspliced_pass(
    ctx: &UnsplicedPruneContext<'_>,
    fn_neg: &mut FootnoteNegotiationState,
) {
    for &p_idx in ctx
        .splice_restored_fn_pages
        .iter()
        .chain(ctx.invalidated_spliced_pages.iter())
    {
        if p_idx >= ctx.pre_reused {
            remove_fn_neg_page(fn_neg, p_idx);
        }
    }
    let total_changed = ctx.settled.total_pages != ctx.prev.settlement.total_pages;
    let dyn_changed = ctx.settled.toc_entries != ctx.prev.settlement.toc_entries
        || ctx.settled.caption_entries != ctx.prev.settlement.caption_entries
        || ctx.settled.bookmarks != ctx.prev.settlement.bookmarks
        || ctx.settled.index_entries != ctx.prev.settlement.index_entries
        || ctx.settled.cited_tags != ctx.prev.settlement.cited_tags
        || !ctx
            .styleref_targets
            .matches(&ctx.prev.settlement, ctx.settled);
    let mut first_bad_prefix = None;
    for p_idx in 0..ctx.pre_reused {
        let Some(pr) = ctx.prev.page_records.get(p_idx) else {
            first_bad_prefix = Some(p_idx);
            break;
        };
        let sec_changed = ctx
            .sec_page_counts
            .get(&pr.section_index)
            .copied()
            .unwrap_or(1)
            != ctx
                .prev
                .section_page_counts
                .get(&pr.section_index)
                .copied()
                .unwrap_or(1);
        let hf_changed = ctx.hf_sig.get(p_idx) != Some(&pr.hf_sig);
        let page_invalid = ctx.invalidated_spliced_pages.contains(&p_idx)
            || hf_changed
            || (total_changed && pr.hf_depends_on_total_pages)
            || (sec_changed && pr.hf_depends_on_section_pages)
            || (dyn_changed && pr.hf_depends_on_dynamic_refs);
        if page_invalid {
            first_bad_prefix = Some(p_idx);
            break;
        }
    }
    if let Some(cutoff) = first_bad_prefix {
        fn_neg.page_reserves_pt.retain(|&p, _| p < cutoff);
        fn_neg.page_max_body_y_pt.retain(|&p, _| p < cutoff);
        fn_neg.col_reserves_pt.retain(|&(p, _), _| p < cutoff);
        fn_neg.col_max_body_y_pt.retain(|&(p, _), _| p < cutoff);
        fn_neg.warm_inherited_pages.retain(|&p| p < cutoff);
    }
}

fn compute_safe_fn_prefix_page(
    prev: &ConvergedLayoutState,
    curr_prewalk_sigs: &[(usize, NodeId, [u8; 32])],
    curr_sec_digests: &[[u8; 32]],
    section_specs: &[SectionSpec],
    compat: &CompatibilityProfile,
) -> usize {
    if prev.page_records.is_empty() || curr_sec_digests != prev.sec_spec_digests {
        return 0;
    }
    let min_blks = curr_prewalk_sigs.len().min(prev.prewalk_sigs.len());
    let mut first_blk_diff = min_blks;
    for idx in 0..min_blks {
        if curr_prewalk_sigs[idx] != prev.prewalk_sigs[idx] {
            first_blk_diff = idx;
            break;
        }
    }
    if first_blk_diff == 0 {
        return 0;
    }
    if first_blk_diff == curr_prewalk_sigs.len()
        && curr_prewalk_sigs.len() == prev.prewalk_sigs.len()
    {
        return prev.page_records.len();
    }
    let eff_blk = first_blk_diff.saturating_sub(1);
    let Some(&(_, target_nid, _)) = prev.prewalk_sigs.get(eff_blk) else {
        return 0;
    };
    let Some(first_dirty_item) = prev.item_sigs.iter().position(|s| s.node_id == target_nid) else {
        return 0;
    };
    let mut p = 0usize;
    for (idx, rec) in prev.page_records.iter().enumerate() {
        if rec.first_item_idx.is_some_and(|fi| fi <= first_dirty_item) {
            p = idx;
        }
    }
    if p > 0
        && let Some(rec) = prev.page_records.get(p)
        && rec.first_item_idx == Some(first_dirty_item)
        && prev.page_records.get(p - 1).is_some_and(|prev_rec| {
            !prev_rec.ended_by_explicit_break && prev_rec.section_index == rec.section_index
        })
    {
        p -= 1;
    }
    while p > 0 {
        let rec = &prev.page_records[p];
        let safe = rec.first_item_idx.is_some()
            && !rec.starts_mid_item
            && !rec.starts_on_toc_synth
            && !rec.has_committed_bands
            && !rec.is_blank_filler
            && rec.wrap_obstacles_entry_empty
            && !rec.receives_fn_overflow_from_prev
            && (!rec.is_continuous_balanced_section || rec.is_first_page_of_section)
            && !is_section_continuous_balanced(rec.section_index, section_specs, compat);
        if safe {
            break;
        }
        p -= 1;
    }
    p
}

fn collect_spliced_para_ids_on_page(pg: &PageLayout, out: &mut BTreeSet<NodeId>) {
    let mut paras = Vec::new();
    for col in pg.columns.iter() {
        for blk in col.blocks.iter() {
            collect_para_boxes_in_block(blk, &mut paras);
        }
    }
    for anchor in pg.floating_anchors.iter() {
        if let Some(db) = &anchor.drawing {
            for blk in db.textbox_blocks.iter() {
                collect_para_boxes_in_block(blk, &mut paras);
            }
        }
    }
    for blk in pg.footnotes.iter().chain(pg.endnotes.iter()) {
        collect_para_boxes_in_block(blk, &mut paras);
    }
    for p in paras {
        out.insert(p.paragraph_id);
    }
}

fn collect_para_proof_chunks(
    all_chunks: &[(NodeId, Vec<ProofChunkSpec>)],
    pages: &[Arc<PageLayout>],
) -> BTreeMap<NodeId, Vec<ProofChunkSpec>> {
    let mut para_ids = BTreeSet::new();
    for pg in pages {
        collect_spliced_para_ids_on_page(pg, &mut para_ids);
    }
    let mut out = BTreeMap::new();
    for (nid, chunks) in all_chunks {
        if !chunks.is_empty() && para_ids.contains(nid) {
            out.insert(*nid, chunks.clone());
        }
    }
    out
}

fn advance_endnote_sections(
    cur_sec: &mut usize,
    target_sec: usize,
    pass: &LayoutPassContext<'_>,
    pending: &mut Vec<i32>,
) {
    while *cur_sec < target_sec {
        let s_idx = *cur_sec;
        if let Some(sec) = pass.sections.get(s_idx)
            && !(sec.is_trailing_empty && sec.spec.break_type == SectionBreakType::Continuous)
        {
            let en_props = pass.note_catalog.resolve_endnote_props(&sec.spec);
            if en_props.pos == crate::notes::EndnotePos::SectEnd && !sec.spec.no_endnote {
                pending.clear();
            }
        }
        *cur_sec += 1;
    }
}

fn consume_page_endnote_sites(
    sites: &[(usize, i32)],
    cur_sec: &mut usize,
    pass: &LayoutPassContext<'_>,
    seen: &mut BTreeSet<i32>,
    pending: &mut Vec<i32>,
) {
    for &(site_sec, note_id) in sites {
        advance_endnote_sections(cur_sec, site_sec, pass, pending);
        if seen.insert(note_id) {
            pending.push(note_id);
        }
    }
}

fn item_has_floating_anchors(item: &PendingSectionItem) -> bool {
    match item {
        PendingSectionItem::Paragraph { para, .. } => !para.floating_anchors.is_empty(),
        PendingSectionItem::Table { .. } | PendingSectionItem::SubDocument { .. } => false,
    }
}

fn collect_element_node_ids(el: &OoxmlElement, out: &mut BTreeSet<NodeId>) {
    out.insert(el.id);
    for child in &el.children {
        if let OoxmlNode::Element(sub) = child {
            collect_element_node_ids(sub, out);
        }
    }
}

struct EnvDigestInputs<'a> {
    pkg: &'a OoxmlPackage,
    main_part_id: &'a PartId,
    compat: &'a CompatibilityProfile,
    theme: &'a ThemeCatalog,
    cascade: &'a StyleCascade,
    metadata: &'a PackageMetadata,
    bibliography: &'a BibliographyStore,
    measurer: &'a dyn TextMeasurer,
    options: &'a LayoutOptions<'a>,
    markup_catalog: &'a MarkupCatalog,
    hyphenation: HyphenationSettings,
    style_meta: &'a StyleCatalogMeta,
    section_specs: &'a [SectionSpec],
    hf_catalog: &'a HeaderFooterCatalog,
    custom_mark_refs: &'a BTreeSet<(bool, i32)>,
}

fn compute_env_digests(inp: EnvDigestInputs<'_>) -> EnvDigests {
    let mut h_shape = Sha256::new();
    h_shape.update(inp.cascade.cache_token());
    h_shape.update(inp.compat.stable_bits().to_le_bytes());
    inp.theme.update_hash(&mut h_shape);
    hash_style_meta(&mut h_shape, inp.style_meta);
    hash_metadata(&mut h_shape, inp.metadata);
    hash_bibliography(&mut h_shape, inp.bibliography);
    hash_layout_options(&mut h_shape, inp.options);
    h_shape.update(inp.markup_catalog.digest.to_le_bytes());
    hash_hyphenation_settings(&mut h_shape, inp.hyphenation);
    hash_measurer_probe(&mut h_shape, inp.measurer);

    let mut h_main_rels = Sha256::new();
    let mut h_hf = Sha256::new();
    let mut h_notes = Sha256::new();

    h_hf.update([u8::from(inp.hf_catalog.even_and_odd_headers)]);
    for rel in inp.pkg.relationships().all() {
        if is_layout_neutral_rel_type(&rel.rel_type) {
            continue;
        }
        let is_hf_rel = rel.owner.as_ref().is_some_and(is_hf_part_id);
        let is_note_rel = rel.owner.as_ref().is_some_and(is_notes_part_id);
        let is_main_rel = rel.owner.as_ref() == Some(inp.main_part_id);
        let target_h = if is_hf_rel {
            &mut h_hf
        } else if is_note_rel {
            &mut h_notes
        } else {
            &mut h_shape
        };
        hash_relationship(target_h, rel);
        if is_main_rel {
            hash_relationship(&mut h_main_rels, rel);
        }
    }

    for (pid, part) in inp.pkg.parts() {
        if pid == inp.main_part_id || is_layout_neutral_sidecar_part(pid) {
            continue;
        }
        let target_h = if is_hf_part_id(pid) {
            &mut h_hf
        } else if is_notes_part_id(pid) {
            &mut h_notes
        } else {
            &mut h_shape
        };
        hash_str(target_h, pid.as_str());
        hash_ooxml_subtree(&part.root, target_h);
    }

    for (pid, bytes) in inp.pkg.raw_parts() {
        hash_str(&mut h_shape, pid.as_str());
        hash_bytes(&mut h_shape, bytes);
    }

    for &cm in inp.custom_mark_refs {
        h_notes.update([u8::from(cm.0)]);
        h_notes.update(cm.1.to_le_bytes());
    }

    let sec_spec_digests = inp
        .section_specs
        .iter()
        .map(|s| hash_section_spec_with_hyphenation(s, inp.hyphenation))
        .collect();
    let mut hf_dep_flags_by_part = BTreeMap::new();
    let mut styleref_targets = StyleRefTargetSet::default();
    for (pid, part) in &inp.hf_catalog.parts {
        let mut flags = (false, false, false);
        for blk in &part.flow_blocks {
            match blk {
                StoryBlock::Paragraph(sp) => scan_hf_elem_deps(
                    &sp.element,
                    &mut flags,
                    &inp.style_meta.aliases,
                    &mut styleref_targets,
                ),
                StoryBlock::Table(tb) => scan_hf_elem_deps(
                    &tb.element,
                    &mut flags,
                    &inp.style_meta.aliases,
                    &mut styleref_targets,
                ),
                StoryBlock::SubDocument { .. } => {}
            }
        }
        hf_dep_flags_by_part.insert(pid.clone(), flags);
    }

    EnvDigests {
        shaping_env_digest: h_shape.finalize().into(),
        hf_parts_digest: h_hf.finalize().into(),
        notes_parts_digest: h_notes.finalize().into(),
        main_rels_digest: h_main_rels.finalize().into(),
        sec_spec_digests,
        section_specs: inp.section_specs.to_vec(),
        hf_dep_flags_by_part,
        styleref_targets,
        hyphenation: inp.hyphenation,
        locked_subdoc_rel_ids: inp.options.locked_subdoc_rel_ids.clone(),
    }
}

fn is_hf_part_id(pid: &PartId) -> bool {
    let s = pid.as_str();
    s.contains("/header") || s.contains("/footer")
}

fn is_notes_part_id(pid: &PartId) -> bool {
    let s = pid.as_str();
    s.ends_with("/footnotes.xml") || s.ends_with("/endnotes.xml")
}

fn record_styleref_instr(
    raw: &str,
    aliases: &BTreeMap<String, String>,
    targets: &mut StyleRefTargetSet,
) {
    if let crate::fields::FieldKind::StyleRef { style_name, .. } =
        crate::fields::parse_field_instruction(raw)
    {
        let key = style_name.trim().to_ascii_lowercase();
        let lookup = if matches!(
            key.as_str(),
            "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9"
        ) {
            format!("heading {key}")
        } else {
            key.clone()
        };
        if let Some(canon) = aliases
            .get(&lookup)
            .or_else(|| aliases.get(&format!("heading{key}")))
        {
            targets.keys.insert(canon.to_ascii_lowercase());
        }
        targets.keys.insert(lookup);
        targets.keys.insert(key);
    } else if raw.to_ascii_uppercase().contains("STYLEREF") {
        targets.opaque = true;
    }
}

fn collect_styleref_targets_in_el(
    el: &OoxmlElement,
    aliases: &BTreeMap<String, String>,
    targets: &mut StyleRefTargetSet,
) {
    if el.kind == NodeKind::InstrText {
        record_styleref_instr(&collect_plain_text(el), aliases, targets);
    } else if el.kind == NodeKind::FldSimple
        && let Some(instr) = el.wml_attr("instr")
    {
        record_styleref_instr(instr, aliases, targets);
    }
    for child in &el.children {
        if let OoxmlNode::Element(sub) = child {
            collect_styleref_targets_in_el(sub, aliases, targets);
        }
    }
}

fn hf_instr_depends_on_dynamic_refs(upper_instr: &str) -> bool {
    upper_instr.contains("REF")
        || upper_instr.contains("PAGEREF")
        || upper_instr.contains("STYLEREF")
        || upper_instr.contains("TOC")
        || upper_instr.contains("INDEX")
        || upper_instr.contains("CITATION")
}

fn scan_hf_instr_deps(
    raw: &str,
    flags: &mut (bool, bool, bool),
    aliases: &BTreeMap<String, String>,
    styleref_targets: &mut StyleRefTargetSet,
) {
    let up = raw.to_ascii_uppercase();
    if up.contains("NUMPAGES") {
        flags.0 = true;
    }
    if up.contains("SECTIONPAGES") {
        flags.1 = true;
    }
    if hf_instr_depends_on_dynamic_refs(&up) {
        flags.2 = true;
    }
    if up.contains("STYLEREF") {
        record_styleref_instr(raw, aliases, styleref_targets);
    }
}

fn scan_hf_elem_deps(
    el: &OoxmlElement,
    flags: &mut (bool, bool, bool),
    aliases: &BTreeMap<String, String>,
    styleref_targets: &mut StyleRefTargetSet,
) {
    if matches!(el.kind, NodeKind::InstrText | NodeKind::FldSimple) {
        let raw = collect_plain_text(el);
        scan_hf_instr_deps(&raw, flags, aliases, styleref_targets);
    }
    if el.kind == NodeKind::FldSimple
        && let Some(instr) = el.wml_attr("instr")
    {
        scan_hf_instr_deps(instr, flags, aliases, styleref_targets);
    }
    for child in &el.children {
        if let OoxmlNode::Element(sub) = child {
            scan_hf_elem_deps(sub, flags, aliases, styleref_targets);
        }
    }
}

fn collect_plain_text(el: &OoxmlElement) -> String {
    let mut out = String::new();
    for ch in &el.children {
        match ch {
            OoxmlNode::Text(t) => out.push_str(&t.value),
            OoxmlNode::Element(sub) => out.push_str(&collect_plain_text(sub)),
        }
    }
    out
}

struct PrewalkResult {
    sections: Vec<PrewalkedSection>,
    note_ref_blocks: BTreeMap<NodeId, [u8; 32]>,
    dynamic_para_ids: BTreeSet<NodeId>,
    doc_styleref_targets: StyleRefTargetSet,
    prewalk_sigs: Vec<(usize, NodeId, [u8; 32])>,
}

fn prewalk_with_cache(
    pkg: &OoxmlPackage,
    part_id: &PartId,
    shared: &CachedSharedCatalogs,
    sections: &[crate::section::SectionStorySlice<'_>],
    env: &EnvDigests,
    cache: &mut IncrementalLayoutCache,
    stats: &mut IncrementalLayoutStats,
) -> PrewalkResult {
    let cascade = &shared.cascade;
    let mode = shared.markup_mode;
    let track_comments = matches!(
        mode,
        MarkupViewMode::AllMarkup | MarkupViewMode::SimpleMarkup
    ) && shared.markup_filter.show_comments
        && !shared.markup_catalog.comment_authors.is_empty();
    let mut para_env_h = Sha256::new();
    para_env_h.update(cascade.cache_token());
    para_env_h.update(env.main_rels_digest);
    para_env_h.update([mode as u8]);
    para_env_h.update(shared.markup_filter.fingerprint().to_le_bytes());
    para_env_h.update(shared.markup_catalog.digest.to_le_bytes());
    hash_hyphenation_settings(&mut para_env_h, shared.hyphenation);
    let para_env_digest: [u8; 32] = para_env_h.finalize().into();

    let mut note_ref_blocks = BTreeMap::new();
    let mut dynamic_para_ids = BTreeSet::new();
    let mut doc_styleref_targets = StyleRefTargetSet::default();
    let mut out_sections = Vec::with_capacity(sections.len());
    let mut seen_elem_ids = BTreeSet::new();
    let mut pruned_prewalk_cache = false;
    let mut prewalk_sigs = Vec::new();
    let mut open_comments: Vec<String> = Vec::new();

    for (sec_idx, slice) in sections.iter().enumerate() {
        let mut pre_blocks = Vec::with_capacity(slice.blocks.len());
        for blk in slice.blocks {
            stats.total_blocks += 1;
            match blk {
                StoryBlock::Paragraph(sp) => {
                    seen_elem_ids.insert(sp.element.id);
                    let (ed, fl) = element_digest_cached(&mut cache.element_digests, &sp.element);
                    if fl.has_note_refs {
                        note_ref_blocks.insert(sp.element.id, ed);
                    }
                    if fl.has_dynamic_fields {
                        dynamic_para_ids.insert(sp.element.id);
                    }
                    if fl.has_styleref {
                        collect_styleref_targets_in_el(
                            &sp.element,
                            &shared.style_meta.aliases,
                            &mut doc_styleref_targets,
                        );
                    }
                    let extra_d = hash_para_enclosing_context(sp, &[]);
                    let cached_hit = cache.prewalk_cache.get(&sp.element.id).filter(|entry| {
                        (Arc::ptr_eq(&entry.element, &sp.element) || entry.subtree_digest == ed)
                            && entry.enclosing_sdts_digest == extra_d
                            && entry.para_env_digest == para_env_digest
                            && entry.incoming_open_comments == open_comments
                    });
                    if let Some(entry) = cached_hit {
                        stats.reused_prewalk_blocks += 1;
                        if track_comments {
                            open_comments = entry.outgoing_open_comments.clone();
                        }
                        let sig_d =
                            prewalk_sig_digest(ed, sp, &entry.prewalked.walked.comment_spans);
                        prewalk_sigs.push((sec_idx, sp.element.id, sig_d));
                        pre_blocks.push(PrewalkedBlock::Paragraph(Arc::clone(&entry.prewalked)));
                        continue;
                    }
                    stats.rebuilt_prewalk_blocks += 1;
                    let incoming_snap = if track_comments {
                        open_comments.clone()
                    } else {
                        Vec::new()
                    };
                    let effective_p_pr = effective_p_pr_for_mode(sp.p_pr.as_deref(), mode);
                    let style_id = effective_p_pr
                        .and_then(|p| find_wml_child(p, "pStyle"))
                        .and_then(|s| wml_attr(s, "val"));
                    let para_style = cascade.resolve_paragraph_for_markup_mode(
                        style_id,
                        sp.p_pr.as_deref(),
                        None,
                        mode,
                    );
                    let enclosing_block_rev = sp
                        .enclosing_block_rev
                        .as_ref()
                        .map(|(k, a)| (*k, a.as_deref()));
                    let walked = walk_paragraph_inlines_for_story(
                        pkg,
                        cascade,
                        &para_style,
                        sp,
                        MarkupWalkOptions {
                            mode,
                            filter: &shared.markup_filter,
                            catalog: Some(&shared.markup_catalog),
                            enclosing_block_rev,
                            block_allow_del_text: sp.block_allow_del_text,
                        },
                        &mut open_comments,
                    );
                    let outgoing_snap = if track_comments {
                        open_comments.clone()
                    } else {
                        Vec::new()
                    };
                    let outline_level = extract_outline_level(effective_p_pr);
                    let sig_d = prewalk_sig_digest(ed, sp, &walked.comment_spans);
                    prewalk_sigs.push((sec_idx, sp.element.id, sig_d));
                    let pre = Arc::new(PrewalkedParagraph {
                        story: sp.clone(),
                        para_style,
                        walked,
                        outline_level,
                    });
                    if cache.prewalk_cache.len() >= MAX_PREWALK_CACHE && !pruned_prewalk_cache {
                        pruned_prewalk_cache = true;
                        cache.prewalk_cache.retain(|k, _| seen_elem_ids.contains(k));
                    }
                    if cache.prewalk_cache.len() < MAX_PREWALK_CACHE
                        || cache.prewalk_cache.contains_key(&sp.element.id)
                    {
                        cache.prewalk_cache.insert(
                            sp.element.id,
                            CachedPrewalkEntry {
                                element: Arc::clone(&sp.element),
                                subtree_digest: ed,
                                enclosing_sdts_digest: extra_d,
                                para_env_digest,
                                incoming_open_comments: incoming_snap,
                                outgoing_open_comments: outgoing_snap,
                                prewalked: Arc::clone(&pre),
                            },
                        );
                    }
                    pre_blocks.push(PrewalkedBlock::Paragraph(pre));
                }
                StoryBlock::Table(tbl) => {
                    seen_elem_ids.insert(tbl.element.id);
                    let (ed, fl) = element_digest_cached(&mut cache.element_digests, &tbl.element);
                    let sig_d = prewalk_table_sig_digest(ed, tbl);
                    prewalk_sigs.push((sec_idx, tbl.element.id, sig_d));
                    if fl.has_note_refs {
                        note_ref_blocks.insert(tbl.element.id, ed);
                    }
                    if fl.has_dynamic_fields {
                        collect_element_node_ids(&tbl.element, &mut dynamic_para_ids);
                    }
                    if fl.has_styleref {
                        collect_styleref_targets_in_el(
                            &tbl.element,
                            &shared.style_meta.aliases,
                            &mut doc_styleref_targets,
                        );
                    }
                    pre_blocks.push(PrewalkedBlock::Table(tbl.clone()));
                }
                StoryBlock::SubDocument {
                    node_id,
                    rel_id,
                    target_path,
                } => {
                    seen_elem_ids.insert(*node_id);
                    let resolved_target = if target_path.is_empty() {
                        resolve_subdoc_target_from_pkg(pkg, part_id, rel_id)
                    } else {
                        target_path.clone()
                    };
                    let locked = env.locked_subdoc_rel_ids.contains(rel_id.as_str());
                    let mut h_sig = Sha256::new();
                    hash_str(&mut h_sig, rel_id);
                    hash_str(&mut h_sig, &resolved_target);
                    h_sig.update([u8::from(locked)]);
                    prewalk_sigs.push((sec_idx, *node_id, h_sig.finalize().into()));
                    pre_blocks.push(PrewalkedBlock::SubDocument(Arc::new(
                        PrewalkedSubDocument {
                            part_id: part_id.clone(),
                            node_id: *node_id,
                            rel_id: rel_id.clone(),
                            target_path: resolved_target,
                            locked,
                        },
                    )));
                }
            }
        }
        out_sections.push(PrewalkedSection {
            section_index: sec_idx,
            spec: slice.spec.clone(),
            is_trailing_empty: slice.is_trailing_empty,
            blocks: pre_blocks,
        });
    }

    if !pruned_prewalk_cache && cache.prewalk_cache.len() >= MAX_PREWALK_CACHE {
        cache.prewalk_cache.retain(|k, _| seen_elem_ids.contains(k));
    }
    if cache.element_digests.len() >= MAX_ELEMENT_DIGEST_CACHE {
        cache
            .element_digests
            .retain(|k, _| seen_elem_ids.contains(k));
    }
    PrewalkResult {
        sections: out_sections,
        note_ref_blocks,
        dynamic_para_ids,
        doc_styleref_targets,
        prewalk_sigs,
    }
}

fn dynamic_relative_order_converged(
    prev: &FieldSettlementState,
    curr: &FieldSettlementState,
    dynamic_para_ids: &BTreeSet<NodeId>,
) -> bool {
    if prev.paragraph_order == curr.paragraph_order || curr.bookmarks.is_empty() {
        return true;
    }
    for dyn_id in dynamic_para_ids {
        let Some(&curr_dyn_ord) = curr.paragraph_order.get(dyn_id) else {
            continue;
        };
        let Some(&prev_dyn_ord) = prev.paragraph_order.get(dyn_id) else {
            return false;
        };
        for bm in curr.bookmarks.values() {
            let Some(&curr_bm_ord) = curr.paragraph_order.get(&bm.paragraph_id) else {
                continue;
            };
            let Some(&prev_bm_ord) = prev.paragraph_order.get(&bm.paragraph_id) else {
                return false;
            };
            if prev_bm_ord.cmp(&prev_dyn_ord) != curr_bm_ord.cmp(&curr_dyn_ord) {
                return false;
            }
        }
    }
    true
}

fn settlement_converged_for_dynamic(
    prev: &FieldSettlementState,
    curr: &FieldSettlementState,
    dynamic_para_ids: &BTreeSet<NodeId>,
    deps: DocumentFieldDeps,
) -> bool {
    prev.total_pages == curr.total_pages
        && prev.bookmarks == curr.bookmarks
        && prev.blocked_ref_bookmarks == curr.blocked_ref_bookmarks
        && prev.toc_entries == curr.toc_entries
        && prev.caption_entries == curr.caption_entries
        && prev.index_entries == curr.index_entries
        && (!deps.has_toa || prev.ta_entries == curr.ta_entries)
        && prev.set_variables == curr.set_variables
        && (!deps.has_word_char_stats
            || (prev.total_words == curr.total_words && prev.total_chars == curr.total_chars))
        && prev.cited_tags == curr.cited_tags
        && dynamic_para_ids
            .iter()
            .all(|nid| prev.paragraph_pages.get(nid) == curr.paragraph_pages.get(nid))
        && dynamic_relative_order_converged(prev, curr, dynamic_para_ids)
}

fn element_digest_cached(
    cache: &mut BTreeMap<NodeId, CachedElementDigest>,
    el: &Arc<OoxmlElement>,
) -> ([u8; 32], BlockScanFlags) {
    if let Some(entry) = cache.get(&el.id)
        && Arc::ptr_eq(&entry.element, el)
    {
        return (entry.digest, entry.flags);
    }
    let mut h = Sha256::new();
    let flags = hash_ooxml_subtree(el, &mut h);
    let digest: [u8; 32] = h.finalize().into();
    cache.insert(
        el.id,
        CachedElementDigest {
            element: Arc::clone(el),
            digest,
            flags,
        },
    );
    (digest, flags)
}

fn hash_ooxml_subtree(el: &OoxmlElement, h: &mut Sha256) -> BlockScanFlags {
    let mut flags = BlockScanFlags::default();
    if matches!(
        el.kind,
        NodeKind::FldChar | NodeKind::FldSimple | NodeKind::InstrText
    ) {
        flags.has_dynamic_fields = true;
        if let Some(instr_upper) = el
            .wml_attr("instr")
            .map(str::to_ascii_uppercase)
            .or_else(|| {
                let t = collect_plain_text(el);
                (!t.is_empty()).then(|| t.to_ascii_uppercase())
            })
        {
            if instr_upper.contains("STYLEREF") {
                flags.has_styleref = true;
            }
            if instr_upper.contains("NUMWORDS") || instr_upper.contains("NUMCHARS") {
                flags.has_word_char_stats = true;
            }
        }
    }
    if matches!(el.kind, NodeKind::NoteReference | NodeKind::NoteRef) {
        flags.has_note_refs = true;
    }
    h.update([el.kind as u8]);
    h.update(el.id.0.to_le_bytes());
    hash_str(h, el.namespace.as_str());
    hash_str(h, el.local_name.as_ref());
    h.update((el.attributes.len() as u64).to_le_bytes());
    for attr in el.attributes.iter() {
        hash_str(h, attr.namespace.as_str());
        hash_str(h, attr.local_name.as_ref());
        hash_str(h, attr.value.as_ref());
    }
    h.update((el.children.len() as u64).to_le_bytes());
    for child in el.children.iter() {
        match child {
            OoxmlNode::Text(t) => {
                h.update([0]);
                hash_str(h, t.value.as_ref());
            }
            OoxmlNode::Element(sub) => {
                h.update([1]);
                let sub_f = hash_ooxml_subtree(sub, h);
                flags.has_dynamic_fields |= sub_f.has_dynamic_fields;
                flags.has_note_refs |= sub_f.has_note_refs;
                flags.has_styleref |= sub_f.has_styleref;
                flags.has_word_char_stats |= sub_f.has_word_char_stats;
            }
        }
    }
    flags
}

fn hash_enclosing_sdts(sdts: &[SdtMetadata]) -> [u8; 32] {
    let mut h = Sha256::new();
    h.update((sdts.len() as u64).to_le_bytes());
    for sdt in sdts {
        h.update(sdt.node_id.0.to_le_bytes());
        hash_opt_str(&mut h, sdt.alias.as_deref());
        hash_opt_str(&mut h, sdt.tag.as_deref());
        h.update([
            u8::from(sdt.showing_placeholder),
            u8::from(sdt.is_form_eligible),
            u8::from(sdt.block_has_picture),
        ]);
        hash_opt_str(&mut h, sdt.block_full_text.as_deref());
        h.update([match sdt.form_props.lock {
            rocx_store::ContentControlLock::Unlocked => 0,
            rocx_store::ContentControlLock::ContentLocked => 1,
            rocx_store::ContentControlLock::SdtLocked => 2,
            rocx_store::ContentControlLock::SdtContentLocked => 3,
        }]);
        hash_opt_str(&mut h, sdt.form_props.placeholder.as_deref());
        h.update([u8::from(sdt.form_props.required)]);
        match sdt.form_props.tab_index {
            None => h.update([0]),
            Some(t) => {
                h.update([1]);
                h.update(t.to_le_bytes());
            }
        }
        hash_form_validation_rule(&mut h, sdt.form_props.validation.as_ref());
        match &sdt.kind {
            SdtKind::PlainText => h.update([0]),
            SdtKind::RichText => h.update([1]),
            SdtKind::Checkbox { checked, glyph } => {
                h.update([2, u8::from(*checked)]);
                h.update((*glyph as u32).to_le_bytes());
            }
            SdtKind::Date { full_date, format } => {
                h.update([3]);
                hash_opt_str(&mut h, full_date.as_deref());
                hash_opt_str(&mut h, format.as_deref());
            }
            SdtKind::Dropdown {
                combo_box,
                display_text,
                items,
            } => {
                h.update([4, u8::from(*combo_box)]);
                hash_opt_str(&mut h, display_text.as_deref());
                h.update((items.len() as u64).to_le_bytes());
                for (disp, val) in items {
                    h.update((disp.len() as u64).to_le_bytes());
                    h.update(disp.as_bytes());
                    h.update((val.len() as u64).to_le_bytes());
                    h.update(val.as_bytes());
                }
            }
            SdtKind::Picture => h.update([5]),
            SdtKind::Group => h.update([6]),
            SdtKind::Equation => h.update([7]),
            SdtKind::Citation => h.update([8]),
            SdtKind::Bibliography => h.update([9]),
            SdtKind::DocPartObj => h.update([10]),
            SdtKind::DocPartList => h.update([11]),
            SdtKind::RepeatingSection => h.update([12]),
            SdtKind::RepeatingSectionItem => h.update([13]),
        }
    }
    h.finalize().into()
}

fn hash_form_validation_rule(h: &mut Sha256, rule: Option<&rocx_contracts::FormValidationRule>) {
    let Some(rule) = rule else {
        h.update([0]);
        return;
    };
    match rule {
        rocx_contracts::FormValidationRule::None => h.update([1]),
        rocx_contracts::FormValidationRule::Email => h.update([2]),
        rocx_contracts::FormValidationRule::Phone => h.update([3]),
        rocx_contracts::FormValidationRule::ZipCode => h.update([4]),
        rocx_contracts::FormValidationRule::NumberRange { min, max } => {
            h.update([5]);
            for v in [min, max] {
                match v {
                    None => h.update([0]),
                    Some(n) => {
                        h.update([1]);
                        h.update(n.to_bits().to_le_bytes());
                    }
                }
            }
        }
        rocx_contracts::FormValidationRule::Regex { pattern, message } => {
            h.update([6]);
            h.update((pattern.len() as u64).to_le_bytes());
            h.update(pattern.as_bytes());
            hash_opt_str(h, message.as_deref());
        }
    }
}

fn compute_dirty_item_bounds(curr: &[ItemSigRecord], prev: &[ItemSigRecord]) -> (usize, usize) {
    let min_len = curr.len().min(prev.len());
    let mut first_diff = min_len;
    for idx in 0..min_len {
        if curr[idx] != prev[idx] {
            first_diff = idx;
            break;
        }
    }
    if first_diff == min_len && curr.len() == prev.len() {
        return (curr.len(), 0);
    }
    // Include predecessor item for keepNext/contextualSpacing/pBdr coupling.
    let eff_first = first_diff.saturating_sub(1);

    let mut common_suffix = 0usize;
    while common_suffix < curr.len().saturating_sub(first_diff)
        && common_suffix < prev.len().saturating_sub(first_diff)
    {
        let ci = curr.len() - 1 - common_suffix;
        let pi = prev.len() - 1 - common_suffix;
        if curr[ci] == prev[pi] {
            common_suffix += 1;
        } else {
            break;
        }
    }
    // Include one neighbor past the changed span so next_para / border transitions converge cleanly.
    let raw_last = curr.len().saturating_sub(common_suffix);
    let eff_last = raw_last.min(curr.len().saturating_sub(1));
    (eff_first, eff_last)
}

fn choose_safe_prefix_skip_page(
    prev: &ConvergedLayoutState,
    first_dirty_item: usize,
    items: &[PendingSectionItem],
    pass: &LayoutPassContext<'_>,
) -> usize {
    let mut p = 0usize;
    for (idx, rec) in prev.page_records.iter().enumerate() {
        if rec.first_item_idx.is_some_and(|fi| fi <= first_dirty_item) {
            p = idx;
        }
    }
    // Walk backwards if dirty item is at the top of page p after a flow break so shrink can pull back onto p - 1.
    if p > 0
        && let Some(rec) = prev.page_records.get(p)
        && rec.first_item_idx == Some(first_dirty_item)
        && prev.page_records.get(p - 1).is_some_and(|prev_rec| {
            !prev_rec.ended_by_explicit_break && prev_rec.section_index == rec.section_index
        })
    {
        p -= 1;
    }

    while p > 0 {
        let rec = &prev.page_records[p];
        let Some(fi) = rec.first_item_idx else {
            p -= 1;
            continue;
        };
        let sec_ok = items
            .get(fi)
            .is_some_and(|it| item_section_index(it) == rec.section_index);
        let safe = sec_ok
            && !rec.starts_mid_item
            && !rec.starts_on_toc_synth
            && !rec.has_committed_bands
            && !rec.is_blank_filler
            && rec.wrap_obstacles_entry_empty
            && !rec.receives_fn_overflow_from_prev
            && (!rec.is_continuous_balanced_section || rec.is_first_page_of_section)
            && !is_section_continuous_balanced(
                rec.section_index,
                pass.section_specs,
                pass.read.compat,
            );
        if safe {
            break;
        }
        p -= 1;
    }
    p
}

const fn item_section_index(it: &PendingSectionItem) -> usize {
    match it {
        PendingSectionItem::Paragraph { section_index, .. }
        | PendingSectionItem::Table { section_index, .. }
        | PendingSectionItem::SubDocument { section_index, .. } => *section_index,
    }
}

fn is_ap_clean_fresh_page_top(ap: &ActiveColumnPage) -> bool {
    ap.cur_col_idx == 0
        && ap.col_blocks.iter().all(Vec::is_empty)
        && ap.committed_bands.is_empty()
        && !ap.is_blank_filler
        && ap.floating_anchors.is_empty()
        && ap.wrap_obstacles.is_empty()
        && ap.drop_cap_min_clear_y.is_none()
        && !ap.drop_cap_pair_active
        && ap.footnotes.is_empty()
        && ap.endnotes.is_empty()
        && ap.note_separators.is_empty()
        && ap.note_separator_blocks.is_empty()
        && ap.last_para_in_col.is_none()
}

fn make_stub_active_page(
    rec: &PageRecord,
    pg: &PageLayout,
    pass: &LayoutPassContext<'_>,
) -> ActiveColumnPage {
    let spec = pass
        .section_specs
        .get(rec.section_index)
        .cloned()
        .unwrap_or_else(|| SectionSpec::single_col_for_fragment(pg.width_pt));
    let num_cols = spec.columns.len().max(1);
    let mut ap = ActiveColumnPage::new_virtual(spec);
    ap.page_index = rec.page_index;
    ap.display_page_number = rec.display_page_number;
    ap.formatted_page_number = Arc::clone(&rec.formatted_page_number);
    ap.section_index = rec.section_index;
    ap.active_band_section_index = rec.active_band_section_index;
    ap.col_section_indices = vec![rec.active_band_section_index; num_cols];
    ap.section_page_index = rec.section_page_index;
    ap.is_blank_filler = rec.is_blank_filler;
    ap.footnotes = pg.footnotes.to_vec();
    ap.endnotes = pg.endnotes.to_vec();
    ap.note_separators = pg.note_separators.to_vec();
    ap.note_separator_blocks = pg.note_separator_blocks.to_vec();
    ap.receives_fn_overflow_from_prev = rec.receives_fn_overflow_from_prev;
    ap
}

fn make_stub_active_page_from_record(rec: &PageRecord, pg: &PageLayout) -> ActiveColumnPage {
    let mut spec = SectionSpec::single_col_for_fragment(pg.width_pt);
    spec.height_pt = pg.height_pt;
    let mut ap = ActiveColumnPage::new_virtual(spec);
    ap.page_index = rec.page_index;
    ap.display_page_number = rec.display_page_number;
    ap.formatted_page_number = Arc::clone(&rec.formatted_page_number);
    ap.section_index = rec.section_index;
    ap.active_band_section_index = rec.active_band_section_index;
    ap.section_page_index = rec.section_page_index;
    ap.is_blank_filler = rec.is_blank_filler;
    ap.footnotes = pg.footnotes.to_vec();
    ap.endnotes = pg.endnotes.to_vec();
    ap.note_separators = pg.note_separators.to_vec();
    ap.note_separator_blocks = pg.note_separator_blocks.to_vec();
    ap.receives_fn_overflow_from_prev = rec.receives_fn_overflow_from_prev;
    ap
}

fn make_fresh_entry_active_page(
    rec: &PageRecord,
    pass: &LayoutPassContext<'_>,
    oracle: PageMarginOracle<'_>,
) -> Result<ActiveColumnPage, LayoutError> {
    let raw_spec = pass
        .section_specs
        .get(rec.section_index)
        .cloned()
        .unwrap_or_else(|| SectionSpec::single_col_for_fragment(612.0));
    let num_cols = raw_spec.columns.len().max(1);
    let mut ap = ActiveColumnPage::new_virtual(raw_spec);
    ap.page_index = rec.page_index;
    ap.display_page_number = rec.display_page_number;
    ap.formatted_page_number = Arc::clone(&rec.formatted_page_number);
    ap.section_index = rec.section_index;
    ap.active_band_section_index = rec.section_index;
    ap.col_section_indices = vec![rec.section_index; num_cols];
    ap.section_page_index = rec.section_page_index;
    ap.is_blank_filler = rec.is_blank_filler;
    let res = oracle.resolve_open_margins(
        &ap.raw_spec,
        rec.section_index,
        rec.page_index,
        rec.section_page_index,
        rec.display_page_number,
        rec.is_blank_filler,
    )?;
    ap.spec.margin_left_pt = res.margin_left_pt;
    ap.spec.margin_right_pt = res.margin_right_pt;
    ap.spec.margin_top_pt = res.effective_top_pt;
    ap.spec.margin_bottom_pt = (ap.spec.height_pt - res.body_bottom_pt).max(0.0);
    ap.raw_eff_top_pt = res.effective_top_pt;
    ap.raw_eff_bottom_pt = res.effective_bottom_pt;
    ap.band_top_pt = res.effective_top_pt;
    ap.cursor_y = res.effective_top_pt;
    ap.cursor_v_x = initial_vertical_col_x(&ap.spec, 0);
    ap.v_band_top_pt = res.effective_top_pt;
    ap.v_band_bottom_pt = res.effective_top_pt;
    ap.last_flow_vertical = false;
    ap.last_vert_stacks_rl = ap.spec.text_direction.stacks_right_to_left();
    ap.wrap_obstacles = res.wrap_obstacles;
    ap.after_explicit_page_break = rec.entry_after_explicit_page_break;
    Ok(ap)
}

fn merge_trailing_settlement(
    old_q: usize,
    old_rec: &PageRecord,
    prev_full: &FieldSettlementState,
    prev_body_cited_tags: &[String],
    curr: &mut FieldSettlementState,
) {
    let toc_skip = old_rec.entry_settlement.toc_entries.len();
    if toc_skip <= prev_full.toc_entries.len() {
        curr.toc_entries
            .extend(prev_full.toc_entries[toc_skip..].iter().cloned());
    }
    let cap_skip = old_rec.entry_settlement.caption_entries.len();
    if cap_skip <= prev_full.caption_entries.len() {
        curr.caption_entries
            .extend(prev_full.caption_entries[cap_skip..].iter().cloned());
    }
    let idx_skip = old_rec.entry_settlement.index_entries.len();
    if idx_skip <= prev_full.index_entries.len() {
        curr.index_entries
            .extend(prev_full.index_entries[idx_skip..].iter().cloned());
    }
    let ta_skip = old_rec.entry_settlement.ta_entries.len();
    if ta_skip <= prev_full.ta_entries.len() {
        curr.ta_entries
            .extend(prev_full.ta_entries[ta_skip..].iter().cloned());
    }
    for (k, v) in &prev_full.set_variables {
        if old_rec.entry_settlement.set_variables.get(k) != Some(v) {
            curr.set_variables.insert(k.clone(), v.clone());
        }
    }
    let cite_skip = old_rec.entry_settlement.cited_tags.len();
    if cite_skip <= prev_body_cited_tags.len() {
        append_unique_cited_tags(curr, &prev_body_cited_tags[cite_skip..]);
    }
    for (id, name) in &prev_full.bookmark_id_to_name {
        curr.bookmark_id_to_name
            .entry(id.clone())
            .or_insert_with(|| name.clone());
    }
    for (k, v) in &prev_full.bookmarks {
        if v.page_index >= old_q {
            curr.bookmarks.insert(k.clone(), v.clone());
        } else if v.end_page_index >= old_q
            && let Some(existing) = curr.bookmarks.get_mut(k)
        {
            existing.end_page_index = v.end_page_index;
            existing.end_display_page_number = v.end_display_page_number.clone();
        }
    }
    let mut trailing_orders: Vec<(usize, NodeId)> = Vec::new();
    for (nid, info) in &prev_full.paragraph_pages {
        if info.page_index >= old_q {
            curr.paragraph_pages.insert(*nid, info.clone());
            if let Some(&ord) = prev_full.paragraph_order.get(nid) {
                trailing_orders.push((ord, *nid));
            }
        }
    }
    trailing_orders.sort_by_key(|&(ord, _)| ord);
    for (_, nid) in trailing_orders {
        let next_ord = curr.paragraph_order.len();
        curr.paragraph_order.entry(nid).or_insert(next_ord);
    }
    merge_style_occ_tail(
        &old_rec.entry_settlement.style_occurrences,
        &prev_full.style_occurrences,
        &mut curr.style_occurrences,
    );
    merge_style_occ_tail(
        &old_rec.entry_settlement.style_number_occurrences,
        &prev_full.style_number_occurrences,
        &mut curr.style_number_occurrences,
    );
}

fn merge_style_occ_tail(
    entry_map: &BTreeMap<String, Vec<(usize, String)>>,
    full_map: &BTreeMap<String, Vec<(usize, String)>>,
    out_map: &mut BTreeMap<String, Vec<(usize, String)>>,
) {
    for (sid, vec) in full_map {
        let skip = entry_map.get(sid).map_or(0, Vec::len);
        if skip < vec.len() {
            out_map
                .entry(sid.clone())
                .or_default()
                .extend(vec[skip..].iter().cloned());
        }
    }
}

fn build_single_block_reuse(
    item_sig: ItemSigRecord,
    item: &PendingSectionItem,
    next_para_opt: Option<&BuiltParagraphLines>,
    ap: &ActiveColumnPage,
    pre_ck: &PreItemCheckpoint,
    block: BlockBox,
    settlement: &FieldSettlementState,
) -> Option<SingleBlockReuseRecord> {
    if pre_ck.drop_cap_state_active
        || ap.drop_cap_min_clear_y.is_some()
        || ap.drop_cap_pair_active
        || next_para_opt.is_some_and(|np| {
            np.para_style.drop_cap.is_some()
                || np.para_style.frame_pr().is_some()
                || np.para_style.has_spec_vanish_mark()
        })
    {
        return None;
    }
    if let PendingSectionItem::Paragraph { para, .. } = item {
        if para.only_page_break
            || para.para_style.drop_cap.is_some()
            || para.para_style.frame_pr().is_some()
            || para.para_style.has_spec_vanish_mark()
            || para.run_in_from_prev_x.is_some()
            || para.reflow.has_section_break
            || para.para_style.page_break_before()
            || !para.floating_anchors.is_empty()
            || para.lines.iter().any(|l| {
                l.ended_by_page_break
                    || l.spacers
                        .iter()
                        .any(|s| s.kind == InlineSpacerKind::ColumnBreak)
            })
        {
            return None;
        }
        if pre_ck.pre_continued_border_para.is_some() {
            return None;
        }
        if let Some(prev_p) = pre_ck.pre_last_para_in_col.as_deref()
            && (should_collapse_contextual(prev_p, para) || border_group_matches(prev_p, para))
        {
            return None;
        }
    }

    let delta = extract_single_block_delta(&block, pre_ck, settlement);
    let col_bottom_pt = ap.spec.height_pt - ap.spec.margin_bottom_pt;
    Some(SingleBlockReuseRecord {
        item_sig,
        page_idx: pre_ck.page_idx,
        col_idx: pre_ck.col_idx,
        entry_cursor_y: pre_ck.cursor_y,
        post_cursor_y: ap.cursor_y,
        entry_vert: pre_ck.vert,
        post_vert: VerticalCursorState::from_page(ap),
        last_para_sig: compute_opt_para_sig(pre_ck.pre_last_para_in_col.as_deref()),
        next_para_sig: compute_opt_para_sig(next_para_opt),
        wrap_obstacles_sig: pre_ck.wrap_obstacles_sig,
        col_bottom_pt,
        entry_after_explicit_page_break: pre_ck.entry_after_explicit_page_break,
        entry_is_even_page: pre_ck.entry_is_even_page,
        block,
        settlement_delta: delta,
    })
}

fn collect_style_occ_delta(
    occ_map: &BTreeMap<String, Vec<(usize, String)>>,
    pre_lens: &[(String, usize)],
) -> Vec<(String, usize, String)> {
    let mut out = Vec::new();
    for (key, occs) in occ_map {
        let pre_len = pre_lens
            .iter()
            .find(|(k, _)| k == key)
            .map_or(0, |&(_, len)| len);
        for &(pg_idx, ref txt) in occs.get(pre_len..).unwrap_or(&[]) {
            out.push((key.clone(), pg_idx, txt.clone()));
        }
    }
    out
}

fn extract_single_block_delta(
    block: &BlockBox,
    pre_ck: &PreItemCheckpoint,
    settlement: &FieldSettlementState,
) -> SingleBlockSettlementDelta {
    let mut paras = Vec::new();
    collect_para_boxes_in_block(block, &mut paras);
    let mut para_pages = Vec::new();
    let mut ordered_nids: Vec<(usize, NodeId)> = Vec::new();
    for p in paras {
        if let Some(info) = settlement.paragraph_pages.get(&p.paragraph_id) {
            para_pages.push((p.paragraph_id, info.clone()));
        }
        if let Some(&ord) = settlement.paragraph_order.get(&p.paragraph_id) {
            ordered_nids.push((ord, p.paragraph_id));
        }
    }
    ordered_nids.sort_by_key(|&(ord, _)| ord);
    let para_orders = ordered_nids.into_iter().map(|(_, nid)| nid).collect();
    let style_occs =
        collect_style_occ_delta(&settlement.style_occurrences, &pre_ck.pre_style_occ_lens);
    let style_num_occs = collect_style_occ_delta(
        &settlement.style_number_occurrences,
        &pre_ck.pre_style_num_occ_lens,
    );
    SingleBlockSettlementDelta {
        para_pages,
        para_orders,
        style_occs,
        style_num_occs,
        bookmarks: Vec::new(),
        toc_entries: settlement
            .toc_entries
            .get(pre_ck.pre_toc_len..)
            .unwrap_or(&[])
            .to_vec(),
        caption_entries: settlement
            .caption_entries
            .get(pre_ck.pre_caption_len..)
            .unwrap_or(&[])
            .to_vec(),
        index_entries: settlement
            .index_entries
            .get(pre_ck.pre_index_len..)
            .unwrap_or(&[])
            .to_vec(),
        cited_tags: settlement
            .cited_tags
            .get(pre_ck.pre_cited_len..)
            .unwrap_or(&[])
            .to_vec(),
    }
}

fn collect_para_boxes_in_block<'a>(blk: &'a BlockBox, out: &mut Vec<&'a ParagraphBox>) {
    match blk {
        BlockBox::Paragraph(p) => {
            out.push(p.as_ref());
            for line in p.lines.iter() {
                for sp in line.spacers.iter() {
                    if let InlineSpacerKind::InlineDrawing(Some(db)) = &sp.kind {
                        for tb in db.textbox_blocks.iter() {
                            collect_para_boxes_in_block(tb, out);
                        }
                    }
                }
            }
        }
        BlockBox::Table(t) => {
            for row in t.rows.iter() {
                for cell in row.cells.iter() {
                    for cb in cell.blocks.iter() {
                        collect_para_boxes_in_block(cb, out);
                    }
                }
            }
        }
        BlockBox::SubDocument(_) => {}
    }
}

fn apply_single_block_settlement_delta(
    delta: &SingleBlockSettlementDelta,
    settlement: &mut FieldSettlementState,
) {
    for (nid, info) in &delta.para_pages {
        settlement.paragraph_pages.insert(*nid, info.clone());
    }
    for nid in &delta.para_orders {
        let ord = settlement.paragraph_order.len();
        settlement.paragraph_order.entry(*nid).or_insert(ord);
    }
    for (sid, page_idx, txt) in &delta.style_occs {
        settlement
            .style_occurrences
            .entry(sid.clone())
            .or_default()
            .push((*page_idx, txt.clone()));
    }
    for (sid, page_idx, txt) in &delta.style_num_occs {
        settlement
            .style_number_occurrences
            .entry(sid.clone())
            .or_default()
            .push((*page_idx, txt.clone()));
    }
    for (k, v) in &delta.bookmarks {
        settlement.bookmarks.insert(k.clone(), v.clone());
    }
    settlement
        .toc_entries
        .extend(delta.toc_entries.iter().cloned());
    settlement
        .caption_entries
        .extend(delta.caption_entries.iter().cloned());
    settlement
        .index_entries
        .extend(delta.index_entries.iter().cloned());
    append_unique_cited_tags(settlement, &delta.cited_tags);
}

fn count_item_note_sites(item: &PendingSectionItem) -> (usize, usize) {
    let mut fn_count = 0usize;
    let mut en_count = 0usize;
    if let PendingSectionItem::Paragraph { para, .. } = item {
        for line in &para.lines {
            for sp in line.spacers.iter() {
                if let InlineSpacerKind::NoteReference { is_footnote, .. } = sp.kind {
                    if is_footnote {
                        fn_count += 1;
                    } else {
                        en_count += 1;
                    }
                }
            }
        }
    }
    (fn_count, en_count)
}

fn page_ends_with_explicit_break(ap: &ActiveColumnPage) -> bool {
    for col in &ap.col_blocks {
        if let Some(BlockBox::Paragraph(last_p)) = col.last()
            && last_p.lines.last().is_some_and(|l| l.ended_by_page_break)
        {
            return true;
        }
    }
    false
}

fn page_hf_dep_flags(
    catalog: &HeaderFooterCatalog,
    section_index: usize,
    spec: &SectionSpec,
    section_page_index: usize,
    display_page_number: u32,
    by_part: &BTreeMap<PartId, (bool, bool, bool)>,
) -> (bool, bool, bool) {
    let (hdr_role, ftr_role) = crate::header_footer::select_hf_roles(
        spec,
        catalog.even_and_odd_headers,
        section_page_index,
        display_page_number,
    );
    let mut flags = (false, false, false);
    if let Some(slots) = catalog.section_slots.get(section_index) {
        for pid_opt in [
            slots[hdr_role as usize].as_ref(),
            slots[ftr_role as usize].as_ref(),
        ] {
            if let Some(pid) = pid_opt
                && let Some(&(t, s, d)) = by_part.get(pid)
            {
                flags.0 |= t;
                flags.1 |= s;
                flags.2 |= d;
            }
        }
    }
    flags
}

fn compute_item_neighbor_sig(item: &PendingSectionItem) -> u64 {
    match item {
        PendingSectionItem::Paragraph { para, .. } => compute_para_neighbor_sig(para),
        PendingSectionItem::Table { table, .. } => {
            let mut h = 0xcbf2_9ce4_8422_2325_u64;
            h ^= table.node_id().0;
            h = h.wrapping_mul(0x0100_0000_01b3);
            h ^= table.total_height_pt().to_bits();
            h.wrapping_mul(0x0100_0000_01b3)
        }
        PendingSectionItem::SubDocument { subdoc, .. } => {
            let mut h = 0xcbf2_9ce4_8422_2325_u64;
            h ^= subdoc.node_id.0;
            h = h.wrapping_mul(0x0100_0000_01b3);
            for &b in subdoc.target_path.as_bytes() {
                h ^= u64::from(b);
                h = h.wrapping_mul(0x0100_0000_01b3);
            }
            h ^= u64::from(subdoc.locked);
            h.wrapping_mul(0x0100_0000_01b3)
        }
    }
}

fn compute_opt_para_sig(p: Option<&BuiltParagraphLines>) -> u64 {
    p.map_or(0, compute_para_neighbor_sig)
}

fn compute_para_neighbor_sig(p: &BuiltParagraphLines) -> u64 {
    let mut h = 0xcbf2_9ce4_8422_2325_u64;
    let mix = |acc: &mut u64, bytes: &[u8]| {
        for &b in bytes {
            *acc ^= u64::from(b);
            *acc = acc.wrapping_mul(0x0100_0000_01b3);
        }
    };
    if let Some(sid) = p.style_id.as_deref() {
        mix(&mut h, sid.as_bytes());
    }
    mix(
        &mut h,
        &p.para_style.space_before_pt.to_bits().to_le_bytes(),
    );
    mix(&mut h, &p.para_style.space_after_pt.to_bits().to_le_bytes());
    if let Some(dc) = p.para_style.drop_cap.as_deref() {
        mix(&mut h, &[1, dc.mode as u8, dc.lines]);
        mix(&mut h, &dc.distance_pt.to_bits().to_le_bytes());
    } else {
        mix(&mut h, &[0]);
    }
    if let Some(fp) = p.para_style.frame_pr() {
        mix(
            &mut h,
            &[
                1,
                fp.h_rule as u8,
                fp.wrap as u8,
                fp.h_anchor as u8,
                fp.v_anchor as u8,
                u8::from(fp.lock_anchor),
                fp.x_align.map_or(255, |a| a as u8),
                fp.y_align.map_or(255, |a| a as u8),
            ],
        );
        for v in [
            fp.width_pt.unwrap_or(-1.0),
            fp.height_pt.unwrap_or(-1.0),
            fp.h_space_pt,
            fp.v_space_pt,
            fp.x_pt.unwrap_or(f64::NAN),
            fp.y_pt.unwrap_or(f64::NAN),
        ] {
            mix(&mut h, &v.to_bits().to_le_bytes());
        }
    } else {
        mix(&mut h, &[0]);
    }
    mix(
        &mut h,
        &[
            u8::from(p.para_style.keep_next()),
            u8::from(p.para_style.keep_lines()),
            u8::from(p.para_style.widow_control()),
            u8::from(p.para_style.page_break_before()),
            u8::from(p.para_style.contextual_spacing()),
            u8::from(p.para_style.mirror_indents()),
            u8::from(p.para_style.borders.is_some()),
            u8::from(p.only_page_break),
            p.para_style.text_direction() as u8,
            u8::from(p.para_style.has_explicit_text_direction()),
            p.vertical_mode as u8,
        ],
    );
    mix(&mut h, &p.para_style.indent_left_pt.to_bits().to_le_bytes());
    mix(
        &mut h,
        &p.para_style.indent_right_pt.to_bits().to_le_bytes(),
    );
    mix(&mut h, &p.empty_line_height_pt.to_bits().to_le_bytes());
    mix(&mut h, &(p.lines.len() as u64).to_le_bytes());
    for line in &p.lines {
        let has_col_brk = line
            .spacers
            .iter()
            .any(|s| s.kind == InlineSpacerKind::ColumnBreak);
        mix(&mut h, &line.rect.height().to_bits().to_le_bytes());
        mix(&mut h, &line.rect.width().to_bits().to_le_bytes());
        mix(
            &mut h,
            &[u8::from(line.ended_by_page_break), u8::from(has_col_brk)],
        );
    }
    h
}

fn hash_active_wrap_and_drop_cap(ap: &ActiveColumnPage) -> u64 {
    let mut h = hash_wrap_obstacles(&ap.wrap_obstacles);
    h ^= u64::from(ap.drop_cap_pair_active);
    h = h.wrapping_mul(0x0100_0000_01b3);
    if let Some(y) = ap.drop_cap_min_clear_y {
        h ^= 0x5a;
        h = h.wrapping_mul(0x0100_0000_01b3);
        h ^= y.to_bits();
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    h
}

fn hash_wrap_obstacles(obs: &[crate::drawing::WrapObstacle]) -> u64 {
    let mut h = 0xcbf2_9ce4_8422_2325_u64;
    let mix = |acc: &mut u64, bytes: &[u8]| {
        for &b in bytes {
            *acc ^= u64::from(b);
            *acc = acc.wrapping_mul(0x0100_0000_01b3);
        }
    };
    mix(&mut h, &(obs.len() as u64).to_le_bytes());
    for o in obs {
        mix(&mut h, &o.outer_rect.x0.to_bits().to_le_bytes());
        mix(&mut h, &o.outer_rect.y0.to_bits().to_le_bytes());
        mix(&mut h, &o.outer_rect.x1.to_bits().to_le_bytes());
        mix(&mut h, &o.outer_rect.y1.to_bits().to_le_bytes());
        mix(&mut h, &[o.wrap_kind as u8, o.wrap_text as u8]);
        mix(&mut h, &o.dist.left.to_bits().to_le_bytes());
        mix(&mut h, &o.dist.right.to_bits().to_le_bytes());
        mix(&mut h, &o.dist.top.to_bits().to_le_bytes());
        mix(&mut h, &o.dist.bottom.to_bits().to_le_bytes());
    }
    h
}

fn hash_str(h: &mut Sha256, s: &str) {
    h.update((s.len() as u64).to_le_bytes());
    h.update(s.as_bytes());
}

fn hash_bytes(h: &mut Sha256, b: &[u8]) {
    h.update((b.len() as u64).to_le_bytes());
    h.update(b);
}

fn hash_opt_str(h: &mut Sha256, opt: Option<&str>) {
    match opt {
        Some(s) => {
            h.update([1]);
            hash_str(h, s);
        }
        None => h.update([0]),
    }
}

fn hash_opt_f64(h: &mut Sha256, opt: Option<f64>) {
    match opt {
        Some(v) => {
            h.update([1]);
            h.update(v.to_bits().to_le_bytes());
        }
        None => h.update([0]),
    }
}

fn hash_style_meta(h: &mut Sha256, meta: &StyleCatalogMeta) {
    h.update((meta.aliases.len() as u64).to_le_bytes());
    for (k, v) in &meta.aliases {
        hash_str(h, k);
        hash_str(h, v);
    }
    h.update((meta.outline_levels.len() as u64).to_le_bytes());
    for (k, v) in &meta.outline_levels {
        hash_str(h, k);
        h.update([*v]);
    }
}

fn hash_metadata(h: &mut Sha256, m: &PackageMetadata) {
    hash_opt_str(h, m.title.as_deref());
    hash_opt_str(h, m.author.as_deref());
    hash_opt_str(h, m.subject.as_deref());
    hash_opt_str(h, m.keywords.as_deref());
    hash_opt_str(h, m.last_saved_by.as_deref());
    hash_opt_str(h, m.comments.as_deref());
    hash_opt_str(h, m.created.as_deref());
    hash_opt_str(h, m.modified.as_deref());
    hash_opt_str(h, m.last_printed.as_deref());
    hash_opt_str(h, m.revision.as_deref());
    hash_opt_str(h, m.attached_template.as_deref());
    h.update((m.doc_variables.len() as u64).to_le_bytes());
    for (k, v) in &m.doc_variables {
        hash_str(h, k);
        hash_str(h, v);
    }
    h.update((m.custom_properties.len() as u64).to_le_bytes());
    for (k, v) in &m.custom_properties {
        hash_str(h, k);
        hash_str(h, v);
    }
}

fn hash_layout_options(h: &mut Sha256, opts: &LayoutOptions<'_>) {
    hash_opt_str(h, opts.document_filename);
    match opts.reference_datetime {
        Some(dt) => {
            h.update([1]);
            h.update(dt.year.to_le_bytes());
            h.update([dt.month, dt.day, dt.hour, dt.minute, dt.second]);
        }
        None => h.update([0]),
    }
    h.update((opts.field_overrides.len() as u64).to_le_bytes());
    for (k, v) in &opts.field_overrides {
        hash_str(h, k);
        hash_str(h, v);
    }
    match opts.default_section_size {
        Some(sz) => {
            h.update([1]);
            h.update(sz.width.0.to_le_bytes());
            h.update(sz.height.0.to_le_bytes());
        }
        None => h.update([0]),
    }
    match opts.default_section_margins {
        Some(mar) => {
            h.update([1]);
            h.update(mar.top.0.to_le_bytes());
            h.update(mar.right.0.to_le_bytes());
            h.update(mar.bottom.0.to_le_bytes());
            h.update(mar.left.0.to_le_bytes());
        }
        None => h.update([0]),
    }
    h.update([opts.markup_mode as u8]);
    h.update(opts.markup_filter.fingerprint().to_le_bytes());
    h.update([opts.view_mode as u8]);
    match effective_viewport_width_pt(opts) {
        Some(width_pt) => {
            h.update([1]);
            h.update(width_pt.to_le_bytes());
        }
        None => h.update([0]),
    }
    match opts.paragraph_composer {
        Some(mode) => h.update([1, mode as u8]),
        None => h.update([0]),
    }
    h.update((opts.locked_subdoc_rel_ids.len() as u64).to_le_bytes());
    for rel_id in &opts.locked_subdoc_rel_ids {
        hash_str(h, rel_id);
    }
    match opts.user_identity {
        Some(uid) => {
            h.update([1]);
            hash_str(h, &uid.name);
            hash_str(h, &uid.initials);
        }
        None => h.update([0]),
    }
    hash_opt_str(h, opts.user_address);
    if let Some(mm) = opts.mail_merge_preview {
        h.update([1]);
        h.update(mm.record_number.to_le_bytes());
        h.update(mm.merge_seq.to_le_bytes());
        h.update((mm.records.len() as u64).to_le_bytes());
        for rec in &mm.records {
            h.update((rec.len() as u64).to_le_bytes());
            for (k, v) in rec {
                hash_str(h, k);
                hash_str(h, v);
            }
        }
        h.update((mm.field_map.len() as u64).to_le_bytes());
        for fm in &mm.field_map {
            hash_str(h, fm.canonical_name.as_deref().unwrap_or(""));
            hash_str(h, fm.mapped_name.as_deref().unwrap_or(""));
        }
    }
}

fn item_has_bookmark_markers(item: &PendingSectionItem) -> bool {
    match item {
        PendingSectionItem::Paragraph { para, .. } => {
            !para.bookmark_starts.is_empty()
                || !para.bookmark_ends.is_empty()
                || !para.bookmarks.is_empty()
        }
        PendingSectionItem::Table { table, .. } => table.has_bookmark_markers(),
        PendingSectionItem::SubDocument { .. } => false,
    }
}

fn hash_para_enclosing_context(sp: &StoryParagraph, comment_spans: &[ParaCommentSpan]) -> [u8; 32] {
    let base = hash_enclosing_sdts(&sp.enclosing_sdts);
    if sp.enclosing_block_rev.is_none()
        && !sp.block_allow_del_text
        && comment_spans.is_empty()
        && sp.leading_block_bookmarks.is_empty()
        && sp.trailing_block_bookmark_ends.is_empty()
    {
        return base;
    }
    let mut h = Sha256::new();
    h.update(base);
    h.update([u8::from(sp.block_allow_del_text)]);
    match &sp.enclosing_block_rev {
        Some((kind, author)) => {
            h.update([1, *kind as u8]);
            hash_opt_str(&mut h, author.as_deref());
        }
        None => h.update([0]),
    }
    h.update((sp.leading_block_bookmarks.len() as u64).to_le_bytes());
    for (id, name) in &sp.leading_block_bookmarks {
        hash_str(&mut h, id);
        hash_str(&mut h, name);
    }
    h.update((sp.trailing_block_bookmark_ends.len() as u64).to_le_bytes());
    for id in &sp.trailing_block_bookmark_ends {
        hash_str(&mut h, id);
    }
    h.update((comment_spans.len() as u64).to_le_bytes());
    for cs in comment_spans {
        hash_str(&mut h, &cs.comment_id);
        h.update(cs.utf16_start.to_le_bytes());
        h.update(cs.utf16_end.to_le_bytes());
        h.update([cs.author_color.0, u8::from(cs.is_start_paragraph)]);
    }
    h.finalize().into()
}

fn hash_table_enclosing_context(tbl: &StoryTable) -> [u8; 32] {
    if tbl.enclosing_block_rev.is_none() && !tbl.block_allow_del_text {
        return [0; 32];
    }
    let mut h = Sha256::new();
    h.update([u8::from(tbl.block_allow_del_text)]);
    match &tbl.enclosing_block_rev {
        Some((kind, author)) => {
            h.update([1, *kind as u8]);
            hash_opt_str(&mut h, author.as_deref());
        }
        None => h.update([0]),
    }
    h.finalize().into()
}

fn prewalk_table_sig_digest(ed: [u8; 32], tbl: &StoryTable) -> [u8; 32] {
    if tbl.enclosing_block_rev.is_none() && !tbl.block_allow_del_text {
        return ed;
    }
    let mut h = Sha256::new();
    h.update(ed);
    h.update(hash_table_enclosing_context(tbl));
    h.finalize().into()
}

fn prewalk_sig_digest(
    ed: [u8; 32],
    sp: &StoryParagraph,
    comment_spans: &[ParaCommentSpan],
) -> [u8; 32] {
    if sp.enclosing_block_rev.is_none()
        && !sp.block_allow_del_text
        && comment_spans.is_empty()
        && sp.leading_block_bookmarks.is_empty()
        && sp.trailing_block_bookmark_ends.is_empty()
    {
        return ed;
    }
    let mut h = Sha256::new();
    h.update(ed);
    h.update(hash_para_enclosing_context(sp, comment_spans));
    h.finalize().into()
}

fn hash_measurer_probe(h: &mut Sha256, measurer: &dyn TextMeasurer) {
    for fam in ["Calibri", "Times New Roman", "Arial"] {
        let (a, d, g) = measurer.font_line_metrics(fam, 11.0, false);
        let sw = measurer.space_width_pt(fam, 11.0);
        h.update(a.to_bits().to_le_bytes());
        h.update(d.to_bits().to_le_bytes());
        h.update(g.to_bits().to_le_bytes());
        h.update(sw.to_bits().to_le_bytes());
    }
    let spec = FontFallbackSpec {
        ascii: Some("Calibri"),
        h_ansi: Some("Calibri"),
        east_asia: None,
        cs: Some("Arial"),
        hint: None,
    };
    if let Ok(run) = measurer.shape_text(
        "Ag",
        &spec,
        false,
        Script::Latin,
        &ShapingOptions::default(),
    ) {
        h.update(run.width_pt.to_bits().to_le_bytes());
    }
}

fn hash_relationship(h: &mut Sha256, rel: &rocx_store::Relationship) {
    hash_opt_str(h, rel.owner.as_ref().map(PartId::as_str));
    hash_str(h, &rel.id);
    hash_str(h, &rel.rel_type);
    hash_str(h, &rel.raw_target);
    hash_opt_str(h, rel.resolved_target.as_ref().map(PartId::as_str));
    h.update((rel.order as u64).to_le_bytes());
}

fn table_uses_vertical_flow(tbl_el: &OoxmlElement, cascade: &StyleCascade) -> bool {
    if let Some(tbl_pr) = find_wml_child(tbl_el, "tblPr")
        && let Some(style_id) = find_wml_child(tbl_pr, "tblStyle").and_then(|s| wml_attr(s, "val"))
    {
        for (def, _) in cascade.table_style_chain_entries(Some(style_id)) {
            let direct_vert = def.tc_pr.iter().any(|p| {
                p.local_name == "textDirection"
                    && p.attributes
                        .get("val")
                        .and_then(|s| TextDirection::parse_wml(s))
                        .is_some_and(TextDirection::is_vertical_flow)
            });
            let cond_vert = def.tbl_style_pr.iter().any(|c| {
                c.tc_pr.iter().any(|p| {
                    p.local_name == "textDirection"
                        && p.attributes
                            .get("val")
                            .and_then(|s| TextDirection::parse_wml(s))
                            .is_some_and(TextDirection::is_vertical_flow)
                })
            });
            if direct_vert || cond_vert {
                return true;
            }
        }
    }
    let mut stack = vec![(tbl_el, 0usize)];
    let mut visited = 0usize;
    while let Some((el, depth)) = stack.pop() {
        visited += 1;
        if visited > 4096 || depth > 16 {
            break;
        }
        if el.is_wml("textDirection")
            && wml_attr(el, "val")
                .and_then(TextDirection::parse_wml)
                .is_some_and(TextDirection::is_vertical_flow)
        {
            return true;
        }
        for child in el.children.iter().rev() {
            if let OoxmlNode::Element(cel) = child {
                stack.push((cel, depth + 1));
            }
        }
    }
    false
}

fn hash_section_spec(spec: &SectionSpec) -> [u8; 32] {
    let mut h = Sha256::new();
    for f in [
        spec.width_pt,
        spec.height_pt,
        spec.margin_top_signed_pt,
        spec.margin_bottom_signed_pt,
        spec.margin_top_pt,
        spec.margin_bottom_pt,
        spec.margin_left_pt,
        spec.margin_right_pt,
        spec.gutter_pt,
        spec.header_distance_pt,
        spec.footer_distance_pt,
    ] {
        h.update(f.to_bits().to_le_bytes());
    }
    h.update([
        u8::from(spec.rtl_gutter),
        u8::from(spec.gutter_at_top),
        u8::from(spec.mirror_margins),
        u8::from(spec.title_pg),
        u8::from(spec.no_endnote),
        u8::from(spec.has_column_sep),
        u8::from(spec.bidi),
        spec.break_type as u8,
        spec.pg_num_fmt as u8,
        spec.pg_num_chap_style.unwrap_or(0),
        spec.pg_num_chap_sep as u8,
        spec.form_prot.map_or(0, |b| if b { 2 } else { 1 }),
        spec.v_align as u8,
    ]);
    if spec.text_direction != TextDirection::LrTb {
        h.update([spec.text_direction as u8]);
    }
    match spec.paper_src {
        Some(ps) => {
            h.update([1, u8::from(ps.first_page_tray.is_some()), u8::from(ps.other_pages_tray.is_some())]);
            h.update(ps.first_page_tray.unwrap_or(0).to_le_bytes());
            h.update(ps.other_pages_tray.unwrap_or(0).to_le_bytes());
        }
        None => h.update([0]),
    }
    match spec.line_numbering {
        Some(ln) => {
            h.update([1, ln.restart as u8, u8::from(ln.distance_twips.is_some())]);
            h.update(ln.count_by.to_le_bytes());
            h.update(ln.start.to_le_bytes());
            h.update(ln.distance_twips.unwrap_or(0).to_le_bytes());
        }
        None => h.update([0]),
    }
    h.update(spec.pg_num_start.unwrap_or(0).to_le_bytes());
    h.update([u8::from(spec.pg_num_start.is_some())]);
    hash_opt_f64(&mut h, spec.grid_pitch_pt);
    if spec.doc_grid_type != DocGridType::Default {
        h.update([spec.doc_grid_type as u8]);
    }
    if let Some(cs) = spec.char_space_raw {
        h.update([1]);
        h.update(cs.to_le_bytes());
    }
    h.update((spec.columns.len() as u64).to_le_bytes());
    for col in &spec.columns {
        h.update(col.x_offset_pt.to_bits().to_le_bytes());
        h.update(col.width_pt.to_bits().to_le_bytes());
    }
    hash_page_borders(&mut h, spec.page_borders.as_ref());
    for r in &spec.hf_rels {
        hash_opt_str(&mut h, r.as_deref());
    }
    hash_raw_note_pr(&mut h, &spec.footnote_pr);
    hash_raw_note_pr(&mut h, &spec.endnote_pr);
    h.finalize().into()
}

fn hash_hyphenation_settings(h: &mut Sha256, hs: HyphenationSettings) {
    h.update([u8::from(hs.auto_hyphenation), u8::from(hs.hyphenate_caps)]);
    h.update(hs.hyphenation_zone_twips.to_le_bytes());
    h.update(hs.consecutive_hyphen_limit.to_le_bytes());
    h.update([
        hs.min_word_length,
        hs.min_leading_chars,
        hs.min_trailing_chars,
        hs.across_page_rule as u8,
        u8::from(hs.word_spacing.enabled),
    ]);
    h.update(hs.word_spacing.min_pct.to_le_bytes());
    h.update(hs.word_spacing.desired_pct.to_le_bytes());
    h.update(hs.word_spacing.max_pct.to_le_bytes());
}

fn hash_section_spec_with_hyphenation(spec: &SectionSpec, hs: HyphenationSettings) -> [u8; 32] {
    let mut h = Sha256::new();
    h.update(hash_section_spec(spec));
    hash_hyphenation_settings(&mut h, hs);
    h.finalize().into()
}

fn hash_page_borders(h: &mut Sha256, pb: Option<&PageBordersSpec>) {
    match pb {
        Some(b) => {
            h.update([1, b.offset_from as u8, b.display as u8, b.z_order as u8]);
            hash_opt_border(h, b.top.as_ref());
            hash_opt_border(h, b.left.as_ref());
            hash_opt_border(h, b.bottom.as_ref());
            hash_opt_border(h, b.right.as_ref());
        }
        None => h.update([0]),
    }
}

fn hash_opt_border(h: &mut Sha256, edge: Option<&ResolvedBorderEdge>) {
    match edge {
        Some(e) => {
            h.update([1]);
            match e.color {
                Some(c) => h.update([1, c.r, c.g, c.b]),
                None => h.update([0]),
            }
            hash_str(h, &e.val);
            h.update(e.width_pt.to_bits().to_le_bytes());
            h.update(e.space_pt.to_bits().to_le_bytes());
        }
        None => h.update([0]),
    }
}

fn hash_raw_note_pr(h: &mut Sha256, nr: &RawNotePr) {
    hash_opt_str(h, nr.pos.as_deref());
    h.update([nr.num_fmt.map_or(255, |f| f as u8)]);
    h.update(nr.num_start.unwrap_or(0).to_le_bytes());
    h.update([u8::from(nr.num_start.is_some())]);
    hash_opt_str(h, nr.num_restart.as_deref());
}

fn hash_seq_counters(seq: &BTreeMap<String, u32>) -> u64 {
    let mut h = 0xcbf2_9ce4_8422_2325_u64;
    let mix = |acc: &mut u64, bytes: &[u8]| {
        for &b in bytes {
            *acc ^= u64::from(b);
            *acc = acc.wrapping_mul(0x0100_0000_01b3);
        }
    };
    mix(&mut h, &(seq.len() as u64).to_le_bytes());
    for (k, v) in seq {
        mix(&mut h, &(k.len() as u64).to_le_bytes());
        mix(&mut h, k.as_bytes());
        mix(&mut h, &v.to_le_bytes());
    }
    h
}

fn hash_toc_spec(h: &mut Sha256, spec: &TocSpec) {
    h.update([
        u8::from(spec.use_outline_levels),
        u8::from(spec.hyperlinked),
        u8::from(spec.hide_tab_in_web),
        u8::from(spec.include_tc),
        u8::from(spec.include_caption_label_and_number),
    ]);
    if let Some((a, b)) = spec.outline_range {
        h.update([1, a, b]);
    } else {
        h.update([0]);
    }
    if let Some((a, b)) = spec.omit_page_levels {
        h.update([1, a, b]);
    } else {
        h.update([0]);
    }
    hash_opt_str(h, spec.tc_identifier.as_deref());
    hash_opt_str(h, spec.caption_label.as_deref());
    h.update((spec.custom_styles.len() as u64).to_le_bytes());
    for (k, v) in &spec.custom_styles {
        hash_str(h, k);
        h.update([*v]);
    }
}

fn hash_toc_entry(h: &mut Sha256, e: &CollectedTocEntry) {
    h.update([e.level]);
    hash_opt_str(h, e.number_prefix.as_deref());
    hash_str(h, &e.title);
    hash_opt_str(h, e.bookmark.as_deref());
    h.update((e.page_index as u64).to_le_bytes());
    hash_str(h, &e.page_number);
    h.update(e.target_paragraph_id.0.to_le_bytes());
    hash_opt_str(h, e.tc_identifier.as_deref());
}

fn hash_caption_entry(h: &mut Sha256, c: &CollectedCaptionEntry) {
    hash_str(h, &c.label);
    h.update(c.seq_value.to_le_bytes());
    hash_str(h, &c.text);
    hash_opt_str(h, c.bookmark.as_deref());
    h.update((c.page_index as u64).to_le_bytes());
    hash_str(h, &c.page_number);
    h.update(c.paragraph_id.0.to_le_bytes());
}

fn hash_style_occ_map(h: &mut Sha256, map: &BTreeMap<String, Vec<(usize, String)>>) {
    h.update((map.len() as u64).to_le_bytes());
    for (sid, occs) in map {
        hash_str(h, sid);
        h.update((occs.len() as u64).to_le_bytes());
        for (pi, txt) in occs {
            h.update((*pi as u64).to_le_bytes());
            hash_str(h, txt);
        }
    }
}

fn hash_ta_entry(h: &mut Sha256, ta: &crate::fields::CollectedTaEntry) {
    hash_str(h, &ta.long_citation);
    hash_opt_str(h, ta.short_citation.as_deref());
    h.update([ta.category, u8::from(ta.bold_page), u8::from(ta.italic_page)]);
    hash_opt_str(h, ta.range_bookmark.as_deref());
    h.update((ta.page_index as u64).to_le_bytes());
    hash_str(h, &ta.page_number);
    h.update(ta.paragraph_id.0.to_le_bytes());
}

fn hash_settlement_for_block(h: &mut Sha256, st: &FieldSettlementState) {
    h.update((st.total_pages as u64).to_le_bytes());
    h.update((st.set_variables.len() as u64).to_le_bytes());
    for (k, v) in &st.set_variables {
        hash_str(h, k);
        hash_str(h, v);
    }
    h.update((st.ta_entries.len() as u64).to_le_bytes());
    for ta in &st.ta_entries {
        hash_ta_entry(h, ta);
    }
    h.update((st.toc_entries.len() as u64).to_le_bytes());
    for e in &st.toc_entries {
        hash_toc_entry(h, e);
    }
    h.update((st.caption_entries.len() as u64).to_le_bytes());
    for c in &st.caption_entries {
        hash_caption_entry(h, c);
    }
    h.update((st.index_entries.len() as u64).to_le_bytes());
    for ie in &st.index_entries {
        hash_str(h, &ie.text);
        hash_str(h, &ie.main_entry);
        hash_opt_str(h, ie.sub_entry.as_deref());
        hash_opt_str(h, ie.sub_sub_entry.as_deref());
        hash_opt_str(h, ie.cross_ref_text.as_deref());
        hash_opt_str(h, ie.range_bookmark.as_deref());
        h.update([u8::from(ie.bold_page), u8::from(ie.italic_page)]);
        hash_opt_str(h, ie.entry_type.as_deref());
        h.update((ie.page_index as u64).to_le_bytes());
        hash_str(h, &ie.page_number);
        h.update(ie.paragraph_id.0.to_le_bytes());
    }
    h.update((st.cited_tags.len() as u64).to_le_bytes());
    for tag in &st.cited_tags {
        hash_str(h, tag);
    }
    h.update((st.bookmarks.len() as u64).to_le_bytes());
    for (k, bm) in &st.bookmarks {
        hash_str(h, k);
        hash_str(h, bm.part_id.as_str());
        h.update(bm.paragraph_id.0.to_le_bytes());
        h.update((bm.page_index as u64).to_le_bytes());
        hash_str(h, &bm.display_page_number);
        h.update((bm.end_page_index as u64).to_le_bytes());
        hash_str(h, &bm.end_display_page_number);
        h.update([bm.outline_level.unwrap_or(0)]);
        hash_str(h, &bm.text);
    }
    h.update((st.bookmark_id_to_name.len() as u64).to_le_bytes());
    for (k, v) in &st.bookmark_id_to_name {
        hash_str(h, k);
        hash_str(h, v);
    }
    h.update((st.blocked_ref_bookmarks.len() as u64).to_le_bytes());
    for bm in &st.blocked_ref_bookmarks {
        hash_str(h, bm);
    }
    hash_style_occ_map(h, &st.style_occurrences);
    hash_style_occ_map(h, &st.style_number_occurrences);
    h.update((st.paragraph_pages.len() as u64).to_le_bytes());
    for (nid, pi) in &st.paragraph_pages {
        h.update(nid.0.to_le_bytes());
        h.update((pi.page_index as u64).to_le_bytes());
        h.update(pi.display_page_number.to_le_bytes());
        hash_str(h, &pi.formatted_page_number);
        h.update((pi.section_index as u64).to_le_bytes());
        h.update((pi.section_page_count as u64).to_le_bytes());
        h.update([pi.page_number_format as u8]);
    }
    h.update((st.paragraph_order.len() as u64).to_le_bytes());
    for (nid, ord) in &st.paragraph_order {
        h.update(nid.0.to_le_bytes());
        h.update((*ord as u64).to_le_bytes());
    }
}

fn hash_bibliography(h: &mut Sha256, bib: &BibliographyStore) {
    hash_str(h, bib.selected_style.as_id_str());
    h.update((bib.sources.len() as u64).to_le_bytes());
    for (tag, src) in &bib.sources {
        hash_str(h, tag);
        hash_str(h, src.source_type.as_ooxml_str());
        hash_str(h, &src.title);
        hash_str(h, &src.year);
        hash_str(h, &src.publisher);
        hash_str(h, &src.city);
        hash_str(h, &src.journal_name);
        hash_str(h, &src.volume);
        hash_str(h, &src.issue);
        hash_str(h, &src.pages);
        hash_str(h, &src.url);
        hash_str(h, &src.doi);
        hash_str(h, &src.access_date);
        h.update((src.authors.len() as u64).to_le_bytes());
        for a in &src.authors {
            hash_str(h, &a.first);
            hash_str(h, &a.middle);
            hash_str(h, &a.last);
            hash_opt_str(h, a.corporate.as_deref());
        }
    }
}

fn hash_note_marks(h: &mut Sha256, nm: &ResolvedNoteMarks) {
    h.update((nm.marks.len() as u64).to_le_bytes());
    for ((is_fn, id), lbl) in &nm.marks {
        h.update([u8::from(*is_fn)]);
        h.update(id.to_le_bytes());
        hash_str(h, lbl.as_ref());
    }
    h.update((nm.custom_marked.len() as u64).to_le_bytes());
    for (is_fn, id) in &nm.custom_marked {
        h.update([u8::from(*is_fn)]);
        h.update(id.to_le_bytes());
    }
}

#[cfg(test)]
mod tests;
