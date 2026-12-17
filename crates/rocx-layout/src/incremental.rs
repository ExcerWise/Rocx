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
    LayoutOptions, LayoutPassContext, LineNumberCounterState, PageMarginOracle, PendingSectionItem,
    PrewalkedBlock, PrewalkedParagraph, PrewalkedSection, PrewalkedSubDocument, ProofChunkSpec,
    StyleCatalogMeta, advance_active_page_line_counter, append_unique_cited_tags,
    attach_proofing_results, border_group_matches, bundled_hyphenator_registry,
    collect_blocked_ref_bookmarks_for_mode, collect_page_all_endnote_sites,
    collect_story_toa_regions, collect_story_toc_regions, collect_style_catalog_meta,
    collect_suppressed_line_para_ids, compute_package_byte_size_for_deps,
    effective_counter_entering_page, effective_viewport_width_pt, extract_outline_level,
    find_body_element, find_wml_child, initial_vertical_col_x, push_unique_tags,
    resolve_subdoc_target_from_pkg, run_layout_pass, scan_document_field_deps,
    should_collapse_contextual, wml_attr,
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

mod block_key_hashes;

mod record_placed_item;

mod layout;
pub(crate) use self::layout::capture_pre_item_checkpoint;
pub use self::layout::layout_document_incremental;
use self::layout::{is_layout_neutral_rel_type, is_layout_neutral_sidecar_part};

mod prewalk_cache;
#[cfg(test)]
use self::prewalk_cache::scan_hf_elem_deps;
use self::prewalk_cache::{
    advance_endnote_sections, collect_para_proof_chunks, collect_plain_text,
    collect_spliced_para_ids_on_page, compute_env_digests, consume_page_endnote_sites,
    init_incremental_pass_state, item_has_floating_anchors, prewalk_with_cache,
    prune_fn_negotiation_for_unspliced_pass,
};

mod merge_trailing_settlement;
use self::merge_trailing_settlement::{
    apply_single_block_settlement_delta, build_single_block_reuse, choose_safe_prefix_skip_page,
    collect_para_boxes_in_block, compute_dirty_item_bounds, element_digest_cached,
    hash_enclosing_sdts, hash_ooxml_subtree, is_ap_clean_fresh_page_top, item_section_index,
    make_fresh_entry_active_page, make_stub_active_page, make_stub_active_page_from_record,
    merge_trailing_settlement, settlement_converged_for_dynamic,
};

mod hash;
use self::hash::{
    compute_item_neighbor_sig, compute_opt_para_sig, compute_para_neighbor_sig,
    count_item_note_sites, hash_active_wrap_and_drop_cap, hash_bibliography, hash_bytes,
    hash_caption_entry, hash_hyphenation_settings, hash_layout_options, hash_measurer_probe,
    hash_metadata, hash_note_marks, hash_opt_f64, hash_opt_str, hash_para_enclosing_context,
    hash_relationship, hash_section_spec, hash_section_spec_with_hyphenation, hash_seq_counters,
    hash_settlement_for_block, hash_str, hash_style_meta, hash_ta_entry,
    hash_table_enclosing_context, hash_toc_entry, hash_wrap_obstacles, item_has_bookmark_markers,
    page_ends_with_explicit_break, page_hf_dep_flags, prewalk_sig_digest, prewalk_table_sig_digest,
    table_uses_vertical_flow,
};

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

struct PrewalkResult {
    sections: Vec<PrewalkedSection>,
    note_ref_blocks: BTreeMap<NodeId, [u8; 32]>,
    dynamic_para_ids: BTreeSet<NodeId>,
    doc_styleref_targets: StyleRefTargetSet,
    prewalk_sigs: Vec<(usize, NodeId, [u8; 32])>,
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

#[cfg(test)]
mod tests;
