//! UAX #14 inline line breaking, per-line BiDi visual reordering, tab stops/leaders,
//! paragraph borders, contextual spacing, CJK spacing, proofing intervals, and pagination.

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::sync::{Arc, OnceLock};

use kurbo::Rect;
use rocx_contracts::{
    AuthorColorIndex, DocumentViewMode, DropCapMode, EmphasisMark, HyphenationAcrossPageRule,
    HyphenationSettings, LineNumberRestart, LineNumberingSpec, MarkupFilter, MarkupViewMode,
    NodeId, PageMargins, PageSize, ParagraphComposerMode, PartId, RevisionDecoration,
    ShapeStrokeDash, Twips, WordSpacingControl,
};
use rocx_fonts::script::FontFallbackSpec;
use rocx_fonts::{
    FontKey, GlyphSynthesis, ShapedRun, ShapingOptions, TextDirection, TextMeasurer,
    VerticalLayoutMode, VerticalOrientation, VerticalRunOrientation, authored_average_width_styled,
    resolve_char_run_orientation, uax50_vertical_orientation,
};
use rocx_fonts::{Script, char_script};
use rocx_proof::{
    HyphenationWordOptions, HyphenatorRegistry, LanguageTag, ProofEngine, ProofRunInput, ProofSpan,
};
use rocx_store::{
    BibliographyStore, DocumentProtectionEdit, NodeKind, OoxmlElement, OoxmlNode, OoxmlPackage,
    XmlNamespace, read_bibliography_from_package, read_document_protection,
    read_hyphenation_settings,
};
use unicode_bidi::{BidiInfo, Level};

/// Yields UAX #14 line-break byte offsets within `text` (excluding leading `0`).
pub(super) fn line_break_offsets(text: &str) -> impl Iterator<Item = usize> + '_ {
    icu_segmenter::LineSegmenter::new_auto(Default::default())
        .segment_str(text)
        .skip_while(|&b| b == 0)
}

use crate::LayoutError;
use crate::cascade::{
    CjkLocale, DropCapLayoutSpec, FrameAlign, FrameHAnchor, FrameHeightRule, FrameVAnchor,
    FrameWrap, KinsokuSettings, LineSpacing, LineSpacingRule, ParagraphAlignment,
    ParagraphTextAlignment, ResolvedBorderEdge, ResolvedFramePr, ResolvedParagraphStyle,
    ResolvedRunStyle, ResolvedTabStop, StyleCascade, TabStopAlignment, TabStopLeader,
    UnderlineStyle, VerticalAlign, effective_p_pr_for_mode,
};
use crate::compat::{CompatibilityModeClass, CompatibilityProfile, CompatibilityRule};
use crate::drawing::{
    AnchorResolveCtx, CropRectFraction, DrawingWrapKind, DrawingWrapPaddingPt, DrawingWrapText,
    ParsedAnchoredDrawing, ResolvedInlineDrawing, TextboxVAlign, WrapObstacle,
    available_segments_for_band, drawing_is_anchored, next_obstacle_clear_y,
    parse_anchored_drawing, parse_textbox_body_layout_props, resolve_anchor_placement,
    resolve_inline_drawing, resolve_inline_embedded_object, resolve_inline_embedded_object_preview,
    shift_attachment_card,
};
use crate::ea_ornaments::{
    EaLayoutEnv, OrnamentGroupAtom, RubyAtom, group_ea_ornament_atoms, layout_ruby_atom,
    orient_ruby_box_vertical,
};
use crate::fields::{
    CollectedTaEntry, CollectedTaField, FieldDateTime, FieldEvalCtx, FieldEvalRuntime,
    FieldSettlementState, MailMergePreviewData, PackageMetadata, ParagraphPageInfo,
    ResolvedInlinePiece, ToaRegion, ToaSpec, TocRegion, TocSpec, build_toa_entries,
    collect_ref_targets_from_tokens, compute_blocked_ref_bookmarks, detect_toa_regions,
    detect_toc_regions, format_number_or_picture, format_page_number_with_chapter,
    resolve_chapter_prefix, resolve_paragraph_tokens,
    resolve_paragraph_tokens_with_citation_positions,
};
use crate::header_footer::{
    HeaderFooterCatalog, HfLayoutCache, HfProofSink, ResolvePageHfArgs, build_hf_catalog,
    resolve_page_header_footer,
};
use crate::limits::{
    MAX_BOOKMARK_TEXT_BYTES, MAX_COLUMN_BALANCE_STEPS, MAX_DRAWING_EXTENT_PT, MAX_LAYOUT_PAGES,
    MAX_LINKED_TEXTBOX_CHAIN, MAX_NOTE_REFLOW_ATTEMPTS, MAX_PARAGRAPH_LINES,
    MAX_PARAGRAPH_SPACING_PT, MAX_TABLE_DEPTH, MAX_TABS_PER_LINE,
};
use crate::model::{
    AnchorPlacement, BlockBox, BookmarkPageLocation, BorderBox, BorderEdgeKind,
    CollectedCaptionEntry, CollectedIndexEntry, CollectedTocEntry, DocumentLayout, DrawingBox,
    FormattingMarkBox, FormattingMarkKind, GlyphPositionSlot, InlineAttachmentCard,
    InlineSpacerBox, InlineSpacerKind, LineBox, ListMarkerImage, MathLayoutBox, PageCommentAnchor,
    PageLayout, ParagraphBox, PositionedCommentHighlight, PositionedLanguageSpan,
    PositionedLineNumber, PositionedProofSpan, PositionedRun, PositionedRunExtras,
    PositionedRunKind, SdtControlBox, SectionColumnBox, ShadingBox, ShadingKind, SubDocumentBox,
    TabLeaderBox, TableBox,
};
use crate::notes::{
    BENEATH_TEXT_GAP_PT, EndnotePos, FootnoteNegotiationState, FootnotePos, NOTE_SEP_HEIGHT_PT,
    NoteCatalog, NoteRefSite, ParsedNoteEntry, ResolvedNoteMarks, build_note_separator_rule,
    collect_custom_mark_note_refs, collect_sites_in_block, derive_note_marks,
    ensure_overflow_page_budget, note_separator_rule_width,
};
use crate::numbering::{
    ListMarkerAlign, NumberFormat, NumberingResolver, NumberingSuffix, ResolvedListItem,
    ResolvedPicBullet,
};
use crate::omml::{OmmlLayoutContext, OmmlParaAlign, layout_omml_root, shift_math_layout_box};
pub(crate) use crate::section::SectionSpec;
use crate::section::{
    CharGridSpec, DocGridType, PageBordersZOrder, PageVerticalAlign, SectionBreakType,
    SectionStorySlice, apply_band_vertical_alignment, emit_column_separators, emit_page_borders,
    group_blocks_into_sections, is_section_continuous_balanced, parse_section_spec,
    read_section_settings, shift_blocks_xy, shift_drawing_box, shift_line_contents_xy, shift_rect,
};
use crate::table::{
    PreparedTable, TablePassServices, collect_table_cells_with_scope_for_scan,
    paginate_table_across_pages, prepare_table_for_pass,
};
use crate::text_effects::LegacyTextEffects;
use crate::theme::{RgbColor, ThemeCatalog};
use crate::walker::{
    InlineBreakKind, InlineToken, MarkupCatalog, MarkupWalkOptions, ParaChangeMarker,
    ParaCommentSpan, PositionalTabSpec, StoryBlock, StoryParagraph, StoryTable, WalkedParagraph,
    is_bidi_control_char, scan_paragraph_bookmarks_and_refs_for_mode,
    walk_paragraph_inlines_for_story, walk_story_blocks_for_mode,
    walk_story_blocks_with_package_for_mode, walk_table_cell_blocks_with_scope_for_mode,
};

pub(crate) const DEFAULT_FONT_FAMILY: &str = "Calibri";
const DEFAULT_LINE_HEIGHT_FALLBACK: f64 = 14.0;
const LEADER_GLYPH_CAP: usize = 8_192;

/// Minimum clamped canvas viewport width in typographic points for [`DocumentViewMode::WebLayout`].
pub const MIN_VIEWPORT_WIDTH_PT: f64 = 240.0;
/// Maximum clamped canvas viewport width in typographic points for [`DocumentViewMode::WebLayout`].
pub const MAX_VIEWPORT_WIDTH_PT: f64 = 4096.0;
const MIN_CONTINUOUS_SHEET_HEIGHT_PT: f64 = 240.0;

mod layout_document;
pub(crate) use self::layout_document::{
    bundled_hyphenator_registry, collect_story_toa_regions, collect_story_toc_regions,
    collect_style_catalog_meta, effective_viewport_width_pt, extract_outline_level,
    find_body_element, is_continuous_stream_mode, prewalk_story_slice_blocks,
    resolve_subdoc_target_from_pkg,
};

pub use self::layout_document::{
    collect_settled_field_values, layout_document_full, quantize_viewport_width_pt,
};

mod pending_items_depth;
pub use self::pending_items_depth::extract_paragraph_proof_runs;
use self::pending_items_depth::layout_story_blocks_unbounded_with_depth;
pub(crate) use self::pending_items_depth::{
    build_pending_items_for_blocks, collect_blocked_ref_bookmarks_for_mode,
    compute_package_byte_size_for_deps, layout_hf_textbox_content,
    layout_story_blocks_unbounded_with_frames, scan_document_field_deps,
};

mod single_pass_block;
pub use self::single_pass_block::strip_caption_label_and_number;
pub(crate) use self::single_pass_block::{
    advance_paragraph_marker, default_page_info, run_layout_pass,
};
use self::single_pass_block::{
    build_synthesized_toc_row, hf_frame_group_end, place_hf_floating_table, place_hf_frame_group,
};

mod paragraph_lines;
pub(crate) use self::paragraph_lines::build_paragraph_lines;
use self::paragraph_lines::{
    compute_empty_caret_x_rel, drop_cap_ref_body_line_h, effective_para_style_with_marker,
    has_right_tab_stop,
};

mod piece_atom;
use self::piece_atom::{
    apply_line_spacing_and_grid, compute_empty_line_metrics, effective_doc_grid_pitch,
    is_only_page_break, proof_chunk_from_piece, push_piece_as_atom, resolve_heading_level,
};
pub(crate) use self::piece_atom::{note_ref_run_style, resolve_note_ref_label};

mod consume_next_line;
use self::consume_next_line::{
    break_atoms_greedy_from, break_atoms_greedy_from_with_start, break_atoms_into_lines,
    consume_next_line_atoms,
};
pub(crate) use self::consume_next_line::{
    extract_hyphenatable_word, initial_line0_cursor_offset, is_ea_opening_punct,
    is_ea_overflow_punct, is_mid_hangul_word_break,
};

mod kinsoku_start_forbidden;
use self::kinsoku_start_forbidden::{
    apply_split_outcome, atom_fits_with_overflow_punct, line_atoms_trimmed_and_spaces_w,
    measure_text_spaces_w, next_immediate_text_atom, peek_cross_atom_kinsoku_split,
    resolve_line_top_punct_bonus, should_prefer_whole_word_break,
};
pub(crate) use self::kinsoku_start_forbidden::{
    collect_text_break_candidates, is_overflow_punct_enabled,
};

mod split_text_atom;
#[cfg(test)]
use self::consume_next_line::fast_prefix_definitely_overflows;
#[cfg(test)]
use self::split_text_atom::scan_linebreaks_for_split;
use self::split_text_atom::{
    char_grid_slot_advance, collect_cjk_grid_utf16_offsets, collect_hangul_utf16_offsets,
    desired_word_spacing_scale, desired_ws_text_delta, hangul_fixed_width_pt, is_east_asian_script,
    line_start_indent, line_start_rel, line_visual_horizontal_bounds, next_tab_stop_rel,
    primary_family_for_script, shape_slice, split_text_atom_at_width,
};
pub(crate) use self::split_text_atom::{
    effective_run_font_size, line_available_width, measure_text_advance, shape_slice_with_vertical,
    split_by_script, split_vertical_runs_in_slice,
};

mod line;
pub(crate) use self::line::cjk_boundary_gap;
use self::line::{
    apply_cjk_and_space_adjustments, balanced_space_width_pt, build_single_line_box_in_bounds,
    contains_rtl_char, materialize_line_boxes, materialize_line_boxes_with_start,
};

mod layout_rtl_tabbed;
use self::layout_rtl_tabbed::{
    align_tab_segment, compute_list_marker_metrics, compute_marker_pen_next,
    compute_pic_bullet_size_pt, emit_list_marker_on_line, layout_rtl_tabbed_segments,
    measurer_space_pt, merge_shifted_segment, push_glyph_formatting_marks,
    push_spacer_formatting_marks, push_tab_spacer_and_leader, push_unmapped_bidi_marks,
    resolve_tab_stop_for_atom, split_atoms_on_tabs, strip_trailing_space_underline,
};

mod bidi_visual_range;
use self::bidi_visual_range::{
    apply_top_line_punct_if_needed, compute_subrun_glyph_advance_and_pos, layout_visual_segment,
};

mod shaped_subruns;
pub(crate) use self::shaped_subruns::effective_line_alignment;
use self::shaped_subruns::{
    apply_post_segments_horizontal_alignment, balanced_ascii_space_target_pt, build_tab_leader,
    cjk_extra_width_only, emit_shaped_subruns, shift_run_x,
};

mod measure_pieces_min;
pub(crate) use self::measure_pieces_min::measure_pieces_min_max_width;
use self::measure_pieces_min::{
    apply_justification_slots, collect_eligible_word_spaces, compute_justified_space_extra,
    compute_line_vertical_metrics, justify_inter_glyph_runs, line_horizontal_bounds,
    prewarm_static_hf_cache, run_aligned_baseline_y, shift_line_horizontal_items,
    slot_orig_right_x, trimmed_line_content_max, trimmed_line_content_max_ignoring_trailing_tab,
    trimmed_line_content_min,
};

mod paginate_section_items;
use self::paginate_section_items::{
    band_max_bottom, binary_search_band_cap, build_band_slices_from_final_page,
    compute_items_word_and_char_counts, init_continuous_first_spec, paginate_section_items,
    partition_items_by_section, transition_continuous_stream_section, transition_section_page,
    try_pack_band_columns,
};

mod note;
pub(crate) use self::note::collect_page_all_endnote_sites;
use self::note::{
    balance_continuous_section_band, build_note_queue, collect_endnotes_from_pages,
    endnote_page_window, first_note_unit_height, pack_note_queue_into_height,
    total_note_queue_height,
};

mod flush_pending_endnotes;
use self::flush_pending_endnotes::{
    apply_resolved_note_separator, build_continuation_notice_layout, collect_all_body_note_sites,
    continuous_content_bottom, flush_pending_endnotes, pack_page_footnotes_and_record_tags,
    place_continuous_stream_footnotes, resolve_note_separator_layout,
};

mod place;
use self::place::negotiate_and_place_footnotes;

mod footnote_reservations;
use self::footnote_reservations::{
    apply_warm_or_fresh_key_eviction, clear_col_fn_state_for_page, clear_page_span_fn_state,
    clear_single_col_fn_state, clear_warm_page_fn_state, enter_column_section,
    finalize_pages_hf_and_borders, prune_stale_warm_fn_pages, update_key_fn_reserve,
};
pub(crate) use self::footnote_reservations::{
    collect_suppressed_line_para_ids, effective_counter_entering_page,
    should_reconcile_fn_after_field_shift,
};

mod balloon;
pub(crate) use self::balloon::advance_active_page_line_counter;
use self::balloon::{
    collect_columns_line_numbers, populate_page_comment_balloons, populate_page_markup,
};

mod paginate_frame_pr;
use self::paginate_frame_pr::{
    at_column_or_drop_cap_pair_top, collect_blocks_comments, paginate_drop_cap_paragraph,
    paginate_frame_pr_group, paginate_subdocument_item,
};

mod vertical;
pub(crate) use self::vertical::{
    advance_column_or_page_cursor, advance_column_or_page_with_oracle, at_column_top,
    initial_vertical_col_x, initial_vertical_x_for_mode, start_new_page_with_oracle,
};
use self::vertical::{
    fit_vertical_line_count, paginate_paragraph_item, place_vertical_paragraph_across_pages,
    stack_vertical_frag_lines,
};

mod across_page_step;
use self::across_page_step::{
    active_page, active_page_mut, emit_empty_or_single_para_on_current_col,
    place_paragraph_across_pages,
};
pub(crate) use self::across_page_step::{
    effective_para_style_for_page, resolve_sdt_controls_for_fragment,
};

mod place_empty_paragraph;
use self::place_empty_paragraph::{
    advance_fragment_page_break, advance_y_past_full_width_obstacles,
    apply_across_page_hyphen_rule, build_shifted_frag_lines, emit_paragraph_fragment_box,
    line_has_visible_non_ws, place_empty_paragraph_across_pages, resolve_p_anchors_with_checkpoint,
    resolve_paragraph_floating_anchors, rollback_page_anchors, slice_atoms_for_line_tail,
    top_line_collapse_delta,
};

mod reflow;
use self::reflow::{
    fill_reflow_column_bands, has_active_wrap_overlap, next_para_min_keep_height,
    next_para_overflows_after_reflow, place_paragraph_with_wrap_reflow, place_reflow_segment_line,
    reflow_segment_rel_bounds,
};

mod paragraph_decorations_suppression;
use self::paragraph_decorations_suppression::{
    adjust_wrap_reflow_widow_and_hyphen, build_wrap_reflow_column_fill,
    compute_inter_paragraph_gap_for_page, count_fitting_lines_with_compat,
    emit_wrap_reflow_frag_box, find_explicit_break_split, frag_suppress_top, line_has_column_break,
    read_wrap_reflow_col_geom, resolve_empty_reflow_frag, rollback_first_frag_and_retry,
    rollback_frag_and_advance_page, should_move_wrap_reflow_frag,
};
pub(crate) use self::paragraph_decorations_suppression::{
    build_paragraph_decorations, build_paragraph_decorations_with_suppression,
    compute_inter_paragraph_gap, count_fitting_lines, next_para_continues_border_group,
    para_bottom_border_pad_pt, para_top_border_pad_pt, should_collapse_contextual,
    translate_line_box,
};

mod record_settled_para;
pub(crate) use self::record_settled_para::{
    append_unique_cited_tags, attach_proofing_results, attr_twips_f64, border_group_matches,
    find_wml_child, push_unique_tags, record_settled_para_metadata, settlement_converged, wml_attr,
};
use self::record_settled_para::{is_visible_border, make_border_box, slice_resolved_pieces_from};

mod linked;
use self::linked::{
    build_part_txbx_index, evaluate_linked_source_blocks, fill_single_linked_box,
    find_descendant_local_el, find_direct_local_el, page_has_linked_textbox,
    visit_blocks_for_linked_collect, visit_drawing_for_linked_collect,
};

mod settle_stale_unlinked;
use self::settle_stale_unlinked::settle_linked_textboxes_in_pages;

/// Configuration options for a full or incremental layout pass.
#[derive(Debug, Clone, Default)]
pub struct LayoutOptions<'a> {
    /// Optional document filename for `FILENAME` fields.
    pub document_filename: Option<&'a str>,
    /// Optional deterministic timestamp for `DATE` / `TIME` fields.
    pub reference_datetime: Option<FieldDateTime>,
    /// Optional caller-supplied field evaluation overrides.
    pub field_overrides: BTreeMap<String, String>,
    /// Fallback page dimensions when `w:sectPr/w:pgSz` is absent (`PageSize::LETTER` default).
    pub default_section_size: Option<PageSize>,
    /// Fallback page margins when `w:sectPr/w:pgMar` is absent (`STANDARD_1_INCH` default).
    pub default_section_margins: Option<PageMargins>,
    /// Tracked-change / comment visualization mode (`NoMarkup` default).
    pub markup_mode: MarkupViewMode,
    /// Author & category visibility filter used in `AllMarkup` / `SimpleMarkup`.
    pub markup_filter: MarkupFilter,
    /// Document canvas view mode (`PrintLayout` default).
    pub view_mode: DocumentViewMode,
    /// Optional canvas viewport width in points used by [`DocumentViewMode::WebLayout`] (`240.0..=4096.0`).
    pub viewport_width_pt: Option<f64>,
    /// Optional paragraph line-breaking composer override (`None` inherits `word/settings.xml`).
    pub paragraph_composer: Option<ParagraphComposerMode>,
    /// Pre-probed media metadata computed in an isolated sandbox worker.
    pub preprobed_media: Option<&'a crate::drawing::MediaProbeMap>,
    /// When `true`, skips raw raster/SVG probing on unverified package parts.
    pub strict_sandbox_media: bool,
    /// Optional set of `<w:subDoc>` relationship IDs (`r:id`) marked locked by the active session.
    pub locked_subdoc_rel_ids: BTreeSet<String>,
    /// Optional author identity used for deterministic offline `USERNAME` / `USERINITIALS` fields.
    pub user_identity: Option<&'a rocx_contracts::AuthorIdentity>,
    /// Optional postal/address text used for deterministic offline `USERADDRESS` fields.
    pub user_address: Option<&'a str>,
    /// Optional active mail-merge record context for previewing `MERGEFIELD` / `NEXT` / `ADDRESSBLOCK` / `GREETINGLINE`.
    pub mail_merge_preview: Option<&'a MailMergePreviewData>,
}

/// Optional note mark & owning-note context for line measurement and breaking.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct NoteMarkContext<'a> {
    pub(crate) note_marks: Option<&'a ResolvedNoteMarks>,
    pub(crate) active_note_id: Option<(bool, i32)>,
}

static BUNDLED_HYPHENATORS: OnceLock<HyphenatorRegistry> = OnceLock::new();

mod story_flow;
pub use self::story_flow::ParagraphProofRun;
use self::story_flow::{
    BuildPassBlockState, SettledFieldMeta, SettledFieldWalkCtx, SynthTocRowArgs,
    UnboundedStoryResult, build_synthesized_toa_paragraphs, build_synthesized_toc_paragraphs,
};
pub(crate) use self::story_flow::{
    BuiltParagraphLines, CachedTocStyleOverride, DocumentFieldDeps, FlowBuildContext, FlowReadEnv,
    FrameAnchorEntry, HfFloatingTableEntry, HfFramePageGeom, HfUnboundedStoryResult,
    LayoutPassContext, LayoutPassResult, ParagraphReflowData, PendingSectionItem, PrewalkedBlock,
    PrewalkedParagraph, PrewalkedSection, PrewalkedSubDocument, ProofChunkSpec, StoryFragmentOpts,
    StyleCatalogMeta,
};

mod line_model;
use self::line_model::{
    AtomPushCtx, ConsumeLineOpts, ConsumedLineStep, LineSplitInputs, LogicalLineSpec,
    SegmentBuffers, SingleLineBounds, SplitTextOutcome, TabbedSegmentOut, TrimmedWidthAcc,
};
pub(crate) use self::line_model::{
    AttachmentCardAtom, BidiControlAtom, BreakAtom, BuildParagraphInput, DrawingAtom,
    EMPTY_KINSOKU_SETTINGS, HiddenAtom, LineAtom, LineBuildCtx, MathAtom, NoteRefAtom,
    NoteSeparatorAtom, SoftHyphenAtom, TabAtom, TextAtom,
};

mod line_marks;
use self::line_marks::{
    BidiVisualRangeInput, EligibleWordSpaces, JustificationSlot, LineAlignSpec, LineAlignTargets,
    LineMarkCollector, PointMarkRef, RunGlyphMarkRef, SegByteTarget, SegmentOut, SpacerMarkRef,
    SpanSlice, SubrunEmitSpec, TextMarkOffsets, TopLinePunctTargets, UnmappedBidiMarkRef,
    VisualEntry, collect_space_utf16_offsets,
};

mod page_flow;
use self::page_flow::paginate_and_settle;
pub(crate) use self::page_flow::{
    ActiveColumnPage, CommittedColumnBand, OpenMarginResolution, PageMarginOracle,
};

pub(crate) struct EndnoteTracking {
    pub(crate) pending: Vec<i32>,
    pub(crate) seen: BTreeSet<i32>,
}

struct SectionPaginateEnv<'a> {
    sec_items: &'a [PendingSectionItem],
    base_global_idx: usize,
    start_page_for_sec: usize,
    pg_brk_next: bool,
    next_section_starts_new_page: bool,
    compat: &'a CompatibilityProfile,
    custom_mark_refs: &'a BTreeSet<(bool, i32)>,
}

#[derive(Clone)]
enum BandSliceItem<'a> {
    Paragraph { para: Arc<BuiltParagraphLines> },
    Table(&'a PreparedTable),
    SubDocument(&'a PrewalkedSubDocument),
}

#[derive(Clone, Copy)]
struct BandPackCtx<'a> {
    compat: &'a CompatibilityProfile,
    fixed_spacing: bool,
    collect_tc: bool,
}

struct PendingNoteFrag {
    item: PendingSectionItem,
    line_start: usize,
}

struct PassSideOutputs<'a> {
    proof_chunks: &'a mut Vec<(NodeId, Vec<ProofChunkSpec>)>,
    comment_spans: Option<&'a mut BTreeMap<(PartId, NodeId), Vec<ParaCommentSpan>>>,
    settlement: &'a mut FieldSettlementState,
}

struct NoteSettlementSink<'a> {
    settlement: &'a mut FieldSettlementState,
    page_cited_tags: Option<&'a mut Vec<String>>,
}

struct PassFinalizeOutputs {
    proof_chunks: Vec<(NodeId, Vec<ProofChunkSpec>)>,
    comment_spans: BTreeMap<(PartId, NodeId), Vec<ParaCommentSpan>>,
}

struct EndnoteFlushCursor<'a> {
    sec_idx: usize,
    sec_page_idx: &'a mut usize,
    page_num_counter: &'a mut u32,
    oracle: PageMarginOracle<'a>,
}

struct FootnotePassOutcome {
    next_note_marks: ResolvedNoteMarks,
    next_fn_negotiation: FootnoteNegotiationState,
    needs_note_reflow: bool,
}

struct ResolvedNoteSeparatorLayout {
    rules: Vec<BorderBox>,
    blocks: Vec<BlockBox>,
    height_pt: f64,
}

struct FnPackTarget<'a> {
    p_idx: usize,
    avail_h: f64,
    eff_l: f64,
    content_w: f64,
    force_one: bool,
    compat: &'a CompatibilityProfile,
}

struct FnOverflowDrainCtx<'a> {
    sec_page_idx: &'a mut usize,
    page_num_counter: &'a mut u32,
    last_fn_sec_idx: usize,
    oracle: PageMarginOracle<'a>,
}

#[derive(Clone, Copy)]
struct PageFnSiteInput<'a> {
    p_idx: usize,
    page_sites: &'a [&'a NoteRefSite],
    was_warm_inherited: bool,
}

struct FnAreaTarget<'a, K> {
    key: K,
    p_idx: usize,
    was_warm_inherited: bool,
    had_overflow_in: bool,
    sites: &'a [&'a NoteRefSite],
    x0: f64,
    width: f64,
    occupied_bottom: f64,
    existing_reserve: f64,
    fn_pos: FootnotePos,
    page_info: &'a ParagraphPageInfo,
}

struct FnKeyMapsMut<'a, K> {
    reserves: &'a mut BTreeMap<K, f64>,
    max_body_y: &'a mut BTreeMap<K, f64>,
}

#[derive(Clone, Copy)]
struct FnEvictionBounds {
    eff_top: f64,
    raw_bottom: f64,
    line_y0: f64,
}

#[derive(Clone, Copy)]
struct FnReserveUpdate {
    was_warm_inherited: bool,
    existing_reserve: f64,
    desired_reserve: f64,
    actual_reserve: f64,
    occupied_bottom: f64,
    raw_bottom: f64,
}

pub(crate) struct FieldShiftCheck<'a> {
    pub(crate) prev: &'a FieldSettlementState,
    pub(crate) curr: &'a FieldSettlementState,
    pub(crate) prev_sec_counts: &'a BTreeMap<usize, usize>,
    pub(crate) curr_sec_counts: &'a BTreeMap<usize, usize>,
    pub(crate) prev_hf_sig: &'a [(u64, u64)],
    pub(crate) curr_hf_sig: &'a [(u64, u64)],
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) struct LineNumberCounterState {
    pub(crate) next_num: u32,
    pub(crate) has_active_run: bool,
    pub(crate) last_sec_idx: Option<usize>,
}

struct LineNumberPassCfg<'a> {
    section_specs: &'a [SectionSpec],
    suppressed: &'a BTreeSet<NodeId>,
    page_width_pt: f64,
    font_family: &'a Arc<str>,
    font_size_pt: f32,
    measurer: &'a dyn TextMeasurer,
}

struct CommentCollectOut {
    highlights: Vec<PositionedCommentHighlight>,
    anchors: Vec<PageCommentAnchor>,
    seen_anchors: BTreeSet<String>,
}

const BALLOON_FONT_SIZE_PT: f32 = 7.5;
const BALLOON_LINE_STEP_PT: f64 = 9.5;
const BALLOON_PARA_GAP_PT: f64 = 3.0;
const BALLOON_TEXT_WRAP_PT: f64 = 112.0;
const BALLOON_MAX_PARAGRAPHS: usize = 24;
const BALLOON_MAX_LINES: usize = 32;

#[derive(Clone)]
struct BalloonPiece {
    text: String,
    style: rocx_store::CommentRunStyle,
    hyperlink_target: Option<Arc<String>>,
    is_link: bool,
}

struct BalloonWrappedLine {
    indent_pt: f64,
    marker: Option<String>,
    pieces: Vec<BalloonPiece>,
    para_break_before: bool,
}

struct BalloonRunEmit<'a> {
    part_id: &'a PartId,
    text: &'a str,
    style: &'a rocx_store::CommentRunStyle,
    x_pt: f64,
    y_pt: f64,
    fallback_color: RgbColor,
    hyperlink_target: Option<Arc<String>>,
    is_link: bool,
}

const POINT_COMMENT_HIGHLIGHT_WIDTH_PT: f64 = 6.0;

const SUBDOC_CARD_HEIGHT_PT: f64 = 34.0;
const SUBDOC_CARD_GAP_PT: f64 = 6.0;

mod fragment_flow;
use self::fragment_flow::{
    AcrossPageBoundary, AcrossPageFragPlan, AcrossPageLoopState, AcrossPageOutcome,
    AnchorCheckpoint, BandAdvance, EmptyReflowOutcome, MoveWrapReflowCheck, ParaSecEndBehavior,
    ParagraphFragEmitParams, PoppedReflowLine, ReflowBandCtx, ReflowColumnFill, ReflowCursorState,
    ReflowLineStep, WholeFragCheck, WrapFragEmitMeta, WrapReflowAdjustCtx, WrapReflowBuffers,
    WrapReflowColGeom, WrapReflowCtx, WrapReflowLoopState, WrapReflowStep,
};
pub(crate) use self::fragment_flow::{PaginationCursor, ParagraphBorderSuppression};

struct PartTxbxIndex<'a> {
    drawings: BTreeMap<NodeId, &'a OoxmlElement>,
    head_chain_by_drawing: BTreeMap<NodeId, u32>,
    follower_by_drawing: BTreeMap<NodeId, (u32, u32)>,
}

#[derive(Clone)]
struct LinkedChainSlot {
    page_idx: usize,
    node_id: NodeId,
    seq: u32,
    rect: Rect,
}

struct SettledDrawingPatch {
    blocks: Arc<[BlockBox]>,
    linked_txbx_id: Option<u32>,
    linked_txbx_seq: Option<u32>,
    has_overflow: bool,
}

struct CollectedLinkedState {
    chains: BTreeMap<(PartId, u32), Vec<LinkedChainSlot>>,
    stale_unlinked: Vec<(usize, PartId, NodeId, Rect)>,
    seen: BTreeSet<(usize, NodeId)>,
}

enum LinkedSourceBlock {
    Paragraph(Box<LinkedSourcePara>),
    Other(StoryBlock),
}

struct LinkedSourcePara {
    pre: Arc<PrewalkedParagraph>,
    pieces: Vec<ResolvedInlinePiece>,
    marker: Option<ResolvedListItem>,
    tc_entries: Vec<(String, u8, Option<String>)>,
    xe_entries: Vec<crate::fields::CollectedXeField>,
    seq_entries: Vec<(String, u32)>,
    ta_entries: Vec<CollectedTaField>,
    self_stat_words: u64,
    self_stat_chars: u64,
    citation_positions: Vec<(usize, String)>,
    drop_cap_body_line_h_pt: Option<f64>,
}

struct LinkedFillCursor {
    blk_idx: usize,
    para_utf16_start: Option<u32>,
}

#[cfg(test)]
mod tests;
