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
use rocx_proof::{
    HyphenationWordOptions, HyphenatorRegistry, LanguageTag, ProofEngine, ProofRunInput, ProofSpan,
};
use rocx_store::{
    BibliographyStore, DocumentProtectionEdit, NodeKind, OoxmlElement, OoxmlNode, OoxmlPackage,
    XmlNamespace, read_bibliography_from_package, read_document_protection,
    read_hyphenation_settings,
};
use unicode_bidi::{BidiInfo, Level};
use unicode_linebreak::{BreakOpportunity, linebreaks};
use unicode_script::{Script, UnicodeScript};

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
    compute_package_byte_size_for_deps, layout_story_blocks_unbounded_with_frames,
    scan_document_field_deps,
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
    resolve_line_top_punct_bonus, scan_linebreaks_for_split,
};
pub(crate) use self::kinsoku_start_forbidden::{
    collect_text_break_candidates, is_overflow_punct_enabled,
};

mod split_text_atom;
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

/// Immutable shared pass-level inputs for header/footer/note story building.
#[derive(Clone, Copy)]
pub(crate) struct FlowReadEnv<'a> {
    pub(crate) pkg: &'a OoxmlPackage,
    pub(crate) compat: &'a CompatibilityProfile,
    pub(crate) cascade: &'a StyleCascade,
    pub(crate) metadata: &'a PackageMetadata,
    pub(crate) measurer: &'a dyn TextMeasurer,
    pub(crate) options: &'a LayoutOptions<'a>,
    pub(crate) markup_catalog: &'a MarkupCatalog,
    pub(crate) style_meta: &'a StyleCatalogMeta,
    pub(crate) theme: &'a ThemeCatalog,
    pub(crate) bibliography: &'a BibliographyStore,
    pub(crate) hyphenation: HyphenationSettings,
    pub(crate) hyphenators: &'a HyphenatorRegistry,
    pub(crate) package_byte_size: Option<u64>,
}

impl<'a> FlowReadEnv<'a> {
    pub(crate) fn collect_comments_active(&self) -> bool {
        matches!(
            self.options.markup_mode,
            MarkupViewMode::AllMarkup | MarkupViewMode::SimpleMarkup
        ) && self.options.markup_filter.show_comments
            && !self.markup_catalog.comment_authors.is_empty()
    }
}

/// Mutable pass-level story building context used by `header_footer` and `notes`.
pub(crate) struct FlowBuildContext<'a> {
    pub(crate) read: FlowReadEnv<'a>,
    pub(crate) proof_chunks: &'a mut Vec<(NodeId, Vec<ProofChunkSpec>)>,
    pub(crate) comment_spans: Option<&'a mut BTreeMap<(PartId, NodeId), Vec<ParaCommentSpan>>>,
}

struct SettledFieldMeta<'a> {
    pkg: &'a OoxmlPackage,
    cascade: StyleCascade,
    metadata: PackageMetadata,
    bibliography: BibliographyStore,
    style_meta: StyleCatalogMeta,
    markup_catalog: MarkupCatalog,
    section_specs: Vec<SectionSpec>,
    prewalked: Vec<PrewalkedSection>,
    hf_catalog: HeaderFooterCatalog,
    note_catalog: NoteCatalog,
    settlement: FieldSettlementState,
    package_byte_size: Option<u64>,
}

struct SettledFieldWalkCtx<'a> {
    options: &'a LayoutOptions<'a>,
    meta: &'a SettledFieldMeta<'a>,
    seq_counters: &'a mut BTreeMap<String, u32>,
    field_runtime: &'a mut FieldEvalRuntime,
    out: &'a mut BTreeMap<NodeId, String>,
}

pub(crate) struct StyleCatalogMeta {
    pub(crate) aliases: BTreeMap<String, String>,
    pub(crate) outline_levels: BTreeMap<String, u8>,
}

#[derive(Debug, Clone)]
pub(crate) struct PrewalkedParagraph {
    pub(crate) story: StoryParagraph,
    pub(crate) para_style: ResolvedParagraphStyle,
    pub(crate) walked: WalkedParagraph,
    pub(crate) outline_level: Option<u8>,
}

#[derive(Clone)]
pub(crate) struct PrewalkedSubDocument {
    pub(crate) part_id: PartId,
    pub(crate) node_id: NodeId,
    pub(crate) rel_id: String,
    pub(crate) target_path: String,
    pub(crate) locked: bool,
}

#[derive(Clone)]
pub(crate) enum PrewalkedBlock {
    Paragraph(Arc<PrewalkedParagraph>),
    Table(StoryTable),
    SubDocument(Arc<PrewalkedSubDocument>),
}

pub(crate) struct PrewalkedSection {
    pub(crate) section_index: usize,
    pub(crate) spec: SectionSpec,
    pub(crate) is_trailing_empty: bool,
    pub(crate) blocks: Vec<PrewalkedBlock>,
}

#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct DocumentFieldDeps {
    pub(crate) has_filesize: bool,
    pub(crate) has_word_char_stats: bool,
    pub(crate) has_toa: bool,
}

pub(crate) struct LayoutPassContext<'a> {
    pub(crate) read: FlowReadEnv<'a>,
    pub(crate) sections: &'a [PrewalkedSection],
    pub(crate) section_specs: &'a [SectionSpec],
    pub(crate) toc_regions: &'a [(usize, TocRegion)],
    pub(crate) toa_regions: &'a [(usize, ToaRegion)],
    pub(crate) prev_settlement: &'a FieldSettlementState,
    pub(crate) prev_sec_page_counts: &'a BTreeMap<usize, usize>,
    pub(crate) hf_catalog: &'a HeaderFooterCatalog,
    pub(crate) hf_cache: &'a mut HfLayoutCache,
    pub(crate) note_catalog: &'a NoteCatalog,
    pub(crate) note_marks: &'a ResolvedNoteMarks,
    pub(crate) fn_negotiation: &'a FootnoteNegotiationState,
    pub(crate) custom_mark_refs: &'a BTreeSet<(bool, i32)>,
    pub(crate) is_pass_two: bool,
}

pub(crate) struct LayoutPassResult {
    pub(crate) pages: Vec<Arc<PageLayout>>,
    pub(crate) settlement: FieldSettlementState,
    pub(crate) proof_chunks: Vec<(NodeId, Vec<ProofChunkSpec>)>,
    pub(crate) section_page_counts: BTreeMap<usize, usize>,
    pub(crate) next_note_marks: ResolvedNoteMarks,
    pub(crate) next_fn_negotiation: FootnoteNegotiationState,
    pub(crate) needs_note_reflow: bool,
    pub(crate) hf_heights_sig: Vec<(u64, u64)>,
    pub(crate) spliced_invalidated: bool,
}

#[derive(Debug, Clone)]
pub(crate) struct ProofChunkSpec {
    pub(crate) text: String,
    pub(crate) lang: Option<Arc<str>>,
    pub(crate) no_proof: bool,
    pub(crate) logical_utf16_start: u32,
    pub(crate) logical_utf16_len: u32,
}

/// Field-aware proof run extracted from a paragraph identically to layout `ProofChunkSpec`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParagraphProofRun {
    /// Run text (`" "` for tabs and evaluated field results).
    pub text: String,
    /// Effective BCP-47 language tag, if present (`None` for tabs and field placeholders).
    pub lang: Option<String>,
    /// Whether proofing is suppressed (`w:noProof` or non-text field placeholder).
    pub no_proof: bool,
    /// Starting UTF-16 code-unit offset inside the paragraph's final projection.
    pub utf16_start: u32,
    /// Length in UTF-16 code units inside the paragraph's final projection.
    pub utf16_len: u32,
}

#[derive(Debug, Clone)]
pub(crate) struct ParagraphReflowData {
    pub(crate) atoms: Vec<LineAtom>,
    pub(crate) marker_resolved: Option<ResolvedListItem>,
    pub(crate) default_tab_stop_pt: f64,
    pub(crate) para_has_cjk: bool,
    pub(crate) effective_grid_pitch: Option<f64>,
    pub(crate) char_grid: CharGridSpec,
    pub(crate) default_ea_font_size_pt: f64,
    pub(crate) display_math_align: Option<OmmlParaAlign>,
    pub(crate) change_markers: Vec<ParaChangeMarker>,
    pub(crate) ppr_change_author: Option<AuthorColorIndex>,
    pub(crate) has_section_break: bool,
}

#[derive(Debug, Clone)]
pub(crate) struct BuiltParagraphLines {
    pub(crate) part_id: PartId,
    pub(crate) paragraph_id: NodeId,
    pub(crate) style_id: Option<Arc<str>>,
    pub(crate) para_style: ResolvedParagraphStyle,
    pub(crate) utf16_len: u32,
    pub(crate) is_rtl: bool,
    pub(crate) empty_line_height_pt: f64,
    pub(crate) empty_baseline_y_pt: f64,
    pub(crate) empty_caret_x_rel: f64,
    pub(crate) vertical_mode: VerticalLayoutMode,
    pub(crate) inline_budget_pt: f64,
    pub(crate) lines: Vec<LineBox>,
    pub(crate) sdt_controls: Vec<SdtControlBox>,
    pub(crate) only_page_break: bool,
    pub(crate) is_toc_synthesized: bool,
    pub(crate) heading_level: Option<u8>,
    pub(crate) visible_text: String,
    pub(crate) marker_text: Option<String>,
    pub(crate) toc_marker_text: Option<String>,
    pub(crate) bookmarks: Vec<(String, u32, u32)>,
    pub(crate) bookmark_texts: BTreeMap<String, String>,
    pub(crate) bookmark_starts: Vec<(String, String)>,
    pub(crate) bookmark_ends: Vec<String>,
    pub(crate) tc_entries: Vec<(String, u8, Option<String>)>,
    pub(crate) xe_entries: Vec<crate::fields::CollectedXeField>,
    pub(crate) seq_entries: Vec<(String, u32)>,
    pub(crate) ta_entries: Vec<CollectedTaField>,
    pub(crate) self_stat_words: u64,
    pub(crate) self_stat_chars: u64,
    pub(crate) citation_tags: Vec<String>,
    pub(crate) proof_chunks: Vec<ProofChunkSpec>,
    pub(crate) tbx_proof_chunks: Vec<(NodeId, Vec<ProofChunkSpec>)>,
    pub(crate) floating_anchors: Vec<ParsedAnchoredDrawing>,
    pub(crate) comment_spans: Vec<ParaCommentSpan>,
    pub(crate) tbx_comment_spans: Vec<((PartId, NodeId), Vec<ParaCommentSpan>)>,
    pub(crate) run_in_from_prev_x: Option<f64>,
    pub(crate) reflow: Box<ParagraphReflowData>,
}

impl BuiltParagraphLines {
    pub(crate) fn body_words_and_chars(&self) -> (u64, u64) {
        if self.is_toc_synthesized {
            return (0, 0);
        }
        let words = (self.visible_text.split_whitespace().count() as u64)
            .saturating_sub(self.self_stat_words);
        let chars = (self
            .visible_text
            .chars()
            .filter(|c| !c.is_whitespace())
            .count() as u64)
            .saturating_sub(self.self_stat_chars);
        (words, chars)
    }

    pub(crate) fn collect_comment_spans(
        &self,
        out: &mut BTreeMap<(PartId, NodeId), Vec<ParaCommentSpan>>,
    ) {
        if !self.comment_spans.is_empty() {
            out.insert(
                (self.part_id.clone(), self.paragraph_id),
                self.comment_spans.clone(),
            );
        }
        for (key, spans) in &self.tbx_comment_spans {
            out.insert(key.clone(), spans.clone());
        }
    }
}

#[derive(Clone)]
pub(crate) enum PendingSectionItem {
    Paragraph {
        section_index: usize,
        para: Arc<BuiltParagraphLines>,
    },
    Table {
        section_index: usize,
        table: Arc<PreparedTable>,
    },
    SubDocument {
        section_index: usize,
        subdoc: Arc<PrewalkedSubDocument>,
    },
}

/// Parameters controlling fragment layout inside `layout_story_blocks_unbounded`.
pub(crate) struct StoryFragmentOpts<'a> {
    pub(crate) part_id: &'a PartId,
    pub(crate) col_width: f64,
    pub(crate) page_info: &'a ParagraphPageInfo,
    pub(crate) settlement: &'a FieldSettlementState,
    pub(crate) is_pass_two: bool,
    pub(crate) note_ctx: NoteMarkContext<'a>,
    pub(crate) vertical_mode: VerticalLayoutMode,
    pub(crate) font_scale: f32,
    pub(crate) ln_spc_reduction: f32,
}

/// Positioned `w:framePr` anchor emitted from an unbounded story (such as a header or footer).
#[derive(Debug, Clone)]
pub(crate) struct FrameAnchorEntry {
    pub(crate) v_anchor: FrameVAnchor,
    pub(crate) placement: AnchorPlacement,
}

/// Page geometry supplied to header/footer unbounded layout so `w:framePr` anchors resolve accurately.
#[derive(Debug, Clone, Copy)]
pub(crate) struct HfFramePageGeom {
    pub(crate) page_width_pt: f64,
    pub(crate) page_height_pt: f64,
    pub(crate) eff_left_pt: f64,
    pub(crate) eff_right_pt: f64,
    pub(crate) margin_top_pt: f64,
    pub(crate) margin_bottom_pt: f64,
    pub(crate) display_page_number: u32,
}

/// Laid-out floating (`<w:tblpPr>`) table extracted from a header/footer story.
#[derive(Clone)]
pub(crate) struct HfFloatingTableEntry {
    pub(crate) block: BlockBox,
    pub(crate) v_anchor_is_text: bool,
}

struct UnboundedStoryResult {
    blocks: Vec<BlockBox>,
    height_pt: f64,
    cited_tags: Vec<String>,
    frame_anchors: Vec<FrameAnchorEntry>,
    float_tables: Vec<HfFloatingTableEntry>,
}

/// Header/footer unbounded story layout output, including flow blocks and floating anchors.
pub(crate) struct HfUnboundedStoryResult {
    pub(crate) blocks: Vec<BlockBox>,
    pub(crate) height_pt: f64,
    pub(crate) frame_anchors: Vec<FrameAnchorEntry>,
    pub(crate) float_tables: Vec<HfFloatingTableEntry>,
}

struct BuildPassBlockState<'a> {
    numbering: &'a mut NumberingResolver,
    seq_counters: &'a mut BTreeMap<String, u32>,
    field_runtime: &'a mut FieldEvalRuntime,
    built_items: &'a mut Vec<PendingSectionItem>,
    proof_chunks: &'a mut Vec<(NodeId, Vec<ProofChunkSpec>)>,
}

#[derive(Clone)]
pub(crate) struct CachedTocStyleOverride {
    pub(crate) tab_stops: Option<Arc<[ResolvedTabStop]>>,
    pub(crate) default_run_style: ResolvedRunStyle,
}

struct SynthTocRowArgs<'a> {
    anchor: &'a PrewalkedParagraph,
    cached_styles: &'a BTreeMap<String, CachedTocStyleOverride>,
    style_id: &'a str,
    number_prefix: Option<&'a str>,
    title: String,
    page_number: &'a str,
    bookmark: Option<&'a String>,
    hyperlinked: bool,
    omit_pg: bool,
    page_bold: bool,
    page_italic: bool,
    entry_separator: Option<&'a str>,
    col_width: f64,
    grid_pitch_pt: Option<f64>,
    pass: &'a LayoutPassContext<'a>,
}

fn build_synthesized_toc_paragraphs(
    anchor: &PrewalkedParagraph,
    cached_styles: &BTreeMap<String, CachedTocStyleOverride>,
    spec: &TocSpec,
    col_width: f64,
    grid_pitch_pt: Option<f64>,
    pass: &LayoutPassContext<'_>,
) -> Result<Vec<BuiltParagraphLines>, LayoutError> {
    let mut out = Vec::new();
    if let Some(ref want_label) = spec.caption_label {
        let omit_pg = spec
            .omit_page_levels
            .is_some_and(|(lo, hi)| 1 >= lo && 1 <= hi);
        for entry in &pass.prev_settlement.caption_entries {
            if !entry.label.eq_ignore_ascii_case(want_label) {
                continue;
            }
            let title = if spec.include_caption_label_and_number {
                entry.text.clone()
            } else {
                strip_caption_label_and_number(&entry.text, want_label)
            };
            out.push(build_synthesized_toc_row(SynthTocRowArgs {
                anchor,
                cached_styles,
                style_id: "TableOfFigures",
                number_prefix: None,
                title,
                page_number: &entry.page_number,
                bookmark: entry.bookmark.as_ref(),
                hyperlinked: spec.hyperlinked,
                omit_pg,
                page_bold: false,
                page_italic: false,
                entry_separator: None,
                col_width,
                grid_pitch_pt,
                pass,
            })?);
        }
        return Ok(out);
    }

    for entry in &pass.prev_settlement.toc_entries {
        if !toc_entry_matches_spec(entry, spec) {
            continue;
        }
        let toc_style_id = format!("TOC{}", entry.level.clamp(1, 9));
        let omit_pg = spec
            .omit_page_levels
            .is_some_and(|(lo, hi)| entry.level >= lo && entry.level <= hi);
        out.push(build_synthesized_toc_row(SynthTocRowArgs {
            anchor,
            cached_styles,
            style_id: &toc_style_id,
            number_prefix: entry.number_prefix.as_deref(),
            title: entry.title.clone(),
            page_number: &entry.page_number,
            bookmark: entry.bookmark.as_ref(),
            hyperlinked: spec.hyperlinked,
            omit_pg,
            page_bold: false,
            page_italic: false,
            entry_separator: None,
            col_width,
            grid_pitch_pt,
            pass,
        })?);
    }
    Ok(out)
}

fn build_synthesized_toa_paragraphs(
    anchor: &PrewalkedParagraph,
    cached_styles: &BTreeMap<String, CachedTocStyleOverride>,
    spec: &ToaSpec,
    col_width: f64,
    grid_pitch_pt: Option<f64>,
    pass: &LayoutPassContext<'_>,
) -> Result<Vec<BuiltParagraphLines>, LayoutError> {
    let groups = build_toa_entries(&pass.prev_settlement.ta_entries, spec);
    let mut out = Vec::new();
    for group in groups {
        if spec.include_heading {
            out.push(build_synthesized_toc_row(SynthTocRowArgs {
                anchor,
                cached_styles,
                style_id: "TOAHeading",
                number_prefix: None,
                title: group.heading,
                page_number: "",
                bookmark: None,
                hyperlinked: false,
                omit_pg: true,
                page_bold: false,
                page_italic: false,
                entry_separator: None,
                col_width,
                grid_pitch_pt,
                pass,
            })?);
        }
        for entry in group.entries {
            out.push(build_synthesized_toc_row(SynthTocRowArgs {
                anchor,
                cached_styles,
                style_id: "TableOfAuthorities",
                number_prefix: None,
                title: entry.long_citation,
                page_number: &entry.pages_text,
                bookmark: None,
                hyperlinked: false,
                omit_pg: entry.pages_text.is_empty(),
                page_bold: entry.bold_page,
                page_italic: entry.italic_page,
                entry_separator: Some(spec.separator.as_str()),
                col_width,
                grid_pitch_pt,
                pass,
            })?);
        }
    }
    Ok(out)
}

fn toc_entry_matches_spec(entry: &CollectedTocEntry, spec: &TocSpec) -> bool {
    if let Some(ref tc_id) = entry.tc_identifier {
        if !spec.include_tc {
            return false;
        }
        if let Some(ref want) = spec.tc_identifier
            && !want.eq_ignore_ascii_case(tc_id)
        {
            return false;
        }
        return true;
    }
    if let Some((lo, hi)) = spec.outline_range {
        entry.level >= lo && entry.level <= hi
    } else {
        !spec.custom_styles.is_empty()
    }
}

#[derive(Debug, Clone)]
pub(crate) enum LineAtom {
    Text(TextAtom),
    Hidden(HiddenAtom),
    Tab(TabAtom),
    SoftHyphen(SoftHyphenAtom),
    Break(BreakAtom),
    Drawing(DrawingAtom),
    AttachmentCard(AttachmentCardAtom),
    Math(MathAtom),
    Ruby(RubyAtom),
    OrnamentGroup(OrnamentGroupAtom),
    NoteRef(NoteRefAtom),
    NoteSeparator(NoteSeparatorAtom),
    BidiControl(BidiControlAtom),
}

#[derive(Debug, Clone)]
pub(crate) struct TextAtom {
    pub(crate) node_id: NodeId,
    pub(crate) text: String,
    pub(crate) utf16_start: u32,
    pub(crate) utf16_len: u32,
    pub(crate) style: ResolvedRunStyle,
    pub(crate) hyperlink: Option<Arc<str>>,
    pub(crate) kind: PositionedRunKind,
    pub(crate) revision_decoration: Option<RevisionDecoration>,
}

#[derive(Debug, Clone)]
pub(crate) struct HiddenAtom {
    pub(crate) node_id: NodeId,
    pub(crate) utf16_start: u32,
    pub(crate) utf16_len: u32,
    pub(crate) style: ResolvedRunStyle,
}

#[derive(Debug, Clone)]
pub(crate) struct TabAtom {
    pub(crate) node_id: NodeId,
    pub(crate) utf16_start: u32,
    pub(crate) utf16_len: u32,
    pub(crate) style: ResolvedRunStyle,
    pub(crate) positional: Option<PositionalTabSpec>,
}

#[derive(Debug, Clone)]
pub(crate) struct SoftHyphenAtom {
    pub(crate) node_id: NodeId,
    pub(crate) utf16_start: u32,
    pub(crate) utf16_len: u32,
}

#[derive(Debug, Clone)]
pub(crate) struct BreakAtom {
    pub(crate) node_id: NodeId,
    pub(crate) kind: InlineBreakKind,
    pub(crate) utf16_start: u32,
    pub(crate) utf16_len: u32,
    pub(crate) font_size_pt: f32,
}

#[derive(Debug, Clone)]
pub(crate) struct BidiControlAtom {
    pub(crate) utf16_start: u32,
    pub(crate) font_size_pt: f32,
}

#[derive(Debug, Clone)]
pub(crate) struct DrawingAtom {
    pub(crate) node_id: NodeId,
    pub(crate) utf16_start: u32,
    pub(crate) utf16_len: u32,
    pub(crate) width_pt: f64,
    pub(crate) height_pt: f64,
    pub(crate) resolved: Option<ResolvedInlineDrawing>,
}

#[derive(Debug, Clone)]
pub(crate) struct AttachmentCardAtom {
    pub(crate) node_id: NodeId,
    pub(crate) utf16_start: u32,
    pub(crate) utf16_len: u32,
    pub(crate) card: Arc<InlineAttachmentCard>,
}

#[derive(Debug, Clone)]
pub(crate) struct MathAtom {
    pub(crate) node_id: NodeId,
    pub(crate) utf16_start: u32,
    pub(crate) utf16_len: u32,
    pub(crate) is_display: bool,
    pub(crate) align: OmmlParaAlign,
    pub(crate) math: MathLayoutBox,
}

#[derive(Debug, Clone)]
pub(crate) struct NoteRefAtom {
    pub(crate) node_id: NodeId,
    pub(crate) note_id: i32,
    pub(crate) is_footnote: bool,
    pub(crate) custom_mark_follows: bool,
    pub(crate) is_note_ref_marker: bool,
    pub(crate) utf16_start: u32,
    pub(crate) utf16_len: u32,
    pub(crate) style: ResolvedRunStyle,
    pub(crate) hyperlink: Option<Arc<str>>,
    pub(crate) revision_decoration: Option<RevisionDecoration>,
}

#[derive(Debug, Clone)]
pub(crate) struct NoteSeparatorAtom {
    pub(crate) utf16_start: u32,
    pub(crate) utf16_len: u32,
    pub(crate) is_continuation: bool,
    pub(crate) style: ResolvedRunStyle,
}

pub(crate) struct BuildParagraphInput<'a> {
    pub(crate) pre: &'a PrewalkedParagraph,
    pub(crate) pieces: &'a [ResolvedInlinePiece],
    pub(crate) marker: Option<&'a ResolvedListItem>,
    pub(crate) tc_entries: Vec<(String, u8, Option<String>)>,
    pub(crate) xe_entries: Vec<crate::fields::CollectedXeField>,
    pub(crate) seq_entries: Vec<(String, u32)>,
    pub(crate) ta_entries: Vec<CollectedTaField>,
    pub(crate) self_stat_words: u64,
    pub(crate) self_stat_chars: u64,
    pub(crate) citation_positions: Vec<(usize, String)>,
    pub(crate) col_width: f64,
    pub(crate) cascade: &'a StyleCascade,
    pub(crate) compat: &'a CompatibilityProfile,
    pub(crate) measurer: &'a dyn TextMeasurer,
    pub(crate) style_meta: &'a StyleCatalogMeta,
    pub(crate) in_table_cell: bool,
    pub(crate) grid_pitch_pt: Option<f64>,
    pub(crate) char_grid: CharGridSpec,
    pub(crate) note_marks: Option<&'a ResolvedNoteMarks>,
    pub(crate) active_note_id: Option<(bool, i32)>,
    pub(crate) read_env: Option<FlowReadEnv<'a>>,
    pub(crate) textbox_depth: usize,
    pub(crate) drop_cap_body_line_h_pt: Option<f64>,
    pub(crate) page_info: Option<&'a ParagraphPageInfo>,
    pub(crate) settlement: &'a FieldSettlementState,
    pub(crate) is_pass_two: bool,
    pub(crate) no_wrap: bool,
    pub(crate) vertical_mode: VerticalLayoutMode,
    pub(crate) first_line_start_override: Option<f64>,
    pub(crate) anchor_rel_bounds: Option<(kurbo::Rect, kurbo::Rect)>,
}

struct AtomPushCtx<'a, 'b> {
    part_id: &'a PartId,
    paragraph_id: NodeId,
    measurer: &'a dyn TextMeasurer,
    read_env: Option<FlowReadEnv<'a>>,
    textbox_depth: usize,
    layout_tbx: Option<crate::drawing::TextboxLayoutFn<'b>>,
    floating_anchors: &'a mut Vec<ParsedAnchoredDrawing>,
    atoms: &'a mut Vec<LineAtom>,
    visible_text: &'a mut String,
    proof_chunks: &'a mut Vec<ProofChunkSpec>,
    web_layout: bool,
    ea_env: &'a EaLayoutEnv<'a>,
    anchor_rel_bounds: Option<(kurbo::Rect, kurbo::Rect)>,
}

pub(crate) struct LineBuildCtx<'a> {
    pub(crate) part_id: &'a PartId,
    pub(crate) paragraph_id: NodeId,
    pub(crate) para_style: &'a ResolvedParagraphStyle,
    pub(crate) marker: Option<&'a ResolvedListItem>,
    pub(crate) col_width: f64,
    pub(crate) default_tab_stop_pt: f64,
    pub(crate) compat: &'a CompatibilityProfile,
    pub(crate) measurer: &'a dyn TextMeasurer,
    pub(crate) empty_ascent_pt: f64,
    pub(crate) empty_height_pt: f64,
    pub(crate) para_has_cjk: bool,
    pub(crate) grid_pitch_pt: Option<f64>,
    pub(crate) char_grid: CharGridSpec,
    pub(crate) default_ea_font_size_pt: f64,
    pub(crate) kinsoku_settings: &'a KinsokuSettings,
    pub(crate) default_ea_lang: Option<&'a str>,
    pub(crate) note_marks: Option<&'a ResolvedNoteMarks>,
    pub(crate) active_note_id: Option<(bool, i32)>,
    pub(crate) display_math_align: Option<OmmlParaAlign>,
    pub(crate) change_markers: &'a [ParaChangeMarker],
    pub(crate) ppr_change_author: Option<AuthorColorIndex>,
    pub(crate) has_section_break: bool,
    pub(crate) no_wrap: bool,
    pub(crate) vertical_mode: VerticalLayoutMode,
    pub(crate) paragraph_composer: ParagraphComposerMode,
    pub(crate) hyphenation: HyphenationSettings,
    pub(crate) hyphenators: &'a HyphenatorRegistry,
}

pub(crate) static EMPTY_KINSOKU_SETTINGS: &KinsokuSettings = &KinsokuSettings {
    no_line_breaks_before: Vec::new(),
    no_line_breaks_after: Vec::new(),
    strict_first_and_last_chars: false,
};

impl LineBuildCtx<'_> {
    pub(crate) fn char_grid_pitch_pt(&self) -> Option<f64> {
        self.char_grid.char_pitch_pt(self.default_ea_font_size_pt)
    }

    pub(crate) const fn is_char_grid_active(&self, run_style: &ResolvedRunStyle) -> bool {
        self.char_grid.grid_type.uses_char_grid()
            && self.para_style.snap_to_grid()
            && run_style.snap_to_grid()
    }
}

struct LogicalLineSpec {
    atoms: Vec<LineAtom>,
    ended_manual: bool,
    ended_page: bool,
    had_emergency_break: bool,
}

#[derive(Clone, Copy)]
struct ConsumeLineOpts {
    line_idx: usize,
    avail: f64,
    line_start_override: Option<f64>,
    allow_auto_hyphen: bool,
}

struct ConsumedLineStep {
    atoms: Vec<LineAtom>,
    ended_manual: bool,
    ended_page: bool,
    ended_with_hyphen: bool,
    had_emergency_break: bool,
    replaced_atom: Option<(usize, LineAtom)>,
}

impl ConsumedLineStep {
    fn plain(atoms: Vec<LineAtom>, ended_manual: bool, ended_page: bool) -> Self {
        Self {
            atoms,
            ended_manual,
            ended_page,
            ended_with_hyphen: false,
            had_emergency_break: false,
            replaced_atom: None,
        }
    }
}

struct LineSplitInputs<'a> {
    cur_w: f64,
    boundary_gap: f64,
    avail: f64,
    rem: f64,
    line_idx: usize,
    allow_auto_hyphen: bool,
    prev_char: Option<char>,
    cur_atoms: &'a [LineAtom],
}

struct SplitTextOutcome {
    head: Option<TextAtom>,
    synthetic_hyphen: Option<TextAtom>,
    tail: Option<TextAtom>,
    had_emergency_break: bool,
}

#[derive(Default)]
struct TrimmedWidthAcc {
    w: f64,
    trimmed_w: f64,
    all_spaces_w: f64,
    internal_spaces_w: f64,
    prev_text_end: Option<(char, ResolvedRunStyle)>,
}

struct SingleLineBounds {
    line_index: usize,
    is_last_line: bool,
    ended_by_manual_break: bool,
    ended_by_page_break: bool,
    start_rel: f64,
    end_rel: f64,
}

#[derive(Default)]
struct SegmentBuffers {
    runs: Vec<PositionedRun>,
    spacers: Vec<InlineSpacerBox>,
    shadings: Vec<ShadingBox>,
    borders: Vec<BorderBox>,
    spaces: BTreeSet<(usize, usize)>,
    marks: LineMarkCollector,
}

struct TabbedSegmentOut<'a> {
    runs: &'a mut Vec<PositionedRun>,
    spacers: &'a mut Vec<InlineSpacerBox>,
    tab_leaders: &'a mut Vec<TabLeaderBox>,
    shadings: &'a mut Vec<ShadingBox>,
    inline_borders: &'a mut Vec<BorderBox>,
    word_space_glyphs: &'a mut BTreeSet<(usize, usize)>,
    marks: &'a mut LineMarkCollector,
    max_line_gap_pt: &'a mut f64,
}

#[derive(Clone, Copy)]
struct RunGlyphMarkRef {
    run_idx: usize,
    glyph_idx: usize,
    kind: FormattingMarkKind,
}

#[derive(Clone, Copy)]
struct UnmappedBidiMarkRef {
    run_idx: usize,
    fallback_glyph_idx: Option<usize>,
    is_rtl: bool,
    font_size_pt: f32,
}

#[derive(Clone, Copy)]
struct SpacerMarkRef {
    spacer_idx: usize,
    kind: FormattingMarkKind,
    font_size_pt: f32,
}

#[derive(Clone, Copy)]
struct PointMarkRef {
    kind: FormattingMarkKind,
    x_pt: f64,
    font_size_pt: f32,
}

#[derive(Default)]
struct LineMarkCollector {
    run_glyph_marks: Vec<RunGlyphMarkRef>,
    unmapped_bidi_marks: Vec<UnmappedBidiMarkRef>,
    spacer_marks: Vec<SpacerMarkRef>,
    point_marks: Vec<PointMarkRef>,
}

impl LineMarkCollector {
    fn merge_segment(&mut self, other: Self, run_base: usize, spacer_base: usize, shift: f64) {
        for m in other.run_glyph_marks {
            self.run_glyph_marks.push(RunGlyphMarkRef {
                run_idx: run_base + m.run_idx,
                glyph_idx: m.glyph_idx,
                kind: m.kind,
            });
        }
        for m in other.unmapped_bidi_marks {
            self.unmapped_bidi_marks.push(UnmappedBidiMarkRef {
                run_idx: run_base + m.run_idx,
                fallback_glyph_idx: m.fallback_glyph_idx,
                is_rtl: m.is_rtl,
                font_size_pt: m.font_size_pt,
            });
        }
        for m in other.spacer_marks {
            self.spacer_marks.push(SpacerMarkRef {
                spacer_idx: spacer_base + m.spacer_idx,
                kind: m.kind,
                font_size_pt: m.font_size_pt,
            });
        }
        for mut m in other.point_marks {
            m.x_pt += shift;
            self.point_marks.push(m);
        }
    }

    fn finalize(
        &self,
        ctx: &LineBuildCtx<'_>,
        runs: &[PositionedRun],
        spacers: &[InlineSpacerBox],
        x_bounds: (f64, f64),
        baseline_y_pt: f64,
        is_last_line: bool,
    ) -> Arc<[FormattingMarkBox]> {
        let mut out = Vec::with_capacity(
            self.run_glyph_marks.len()
                + self.unmapped_bidi_marks.len()
                + self.spacer_marks.len()
                + self.point_marks.len()
                + 2,
        );
        push_glyph_formatting_marks(&self.run_glyph_marks, runs, &mut out);
        push_unmapped_bidi_marks(&self.unmapped_bidi_marks, runs, baseline_y_pt, &mut out);
        push_spacer_formatting_marks(&self.spacer_marks, spacers, baseline_y_pt, &mut out);
        for m in &self.point_marks {
            out.push(FormattingMarkBox {
                kind: m.kind,
                x_pt: m.x_pt,
                baseline_y_pt,
                font_size_pt: f64::from(m.font_size_pt),
                advance_pt: 0.0,
            });
        }
        if is_last_line {
            let para_mark_x = if ctx.para_style.bidi() {
                x_bounds.0
            } else {
                x_bounds.1
            };
            let para_font_size =
                f64::from(effective_run_font_size(ctx.para_style.mark_run_style()));
            out.push(FormattingMarkBox {
                kind: FormattingMarkKind::ParagraphMark,
                x_pt: para_mark_x,
                baseline_y_pt,
                font_size_pt: para_font_size,
                advance_pt: 0.0,
            });
            if ctx.has_section_break {
                out.push(FormattingMarkBox {
                    kind: FormattingMarkKind::SectionBreak,
                    x_pt: para_mark_x,
                    baseline_y_pt,
                    font_size_pt: para_font_size,
                    advance_pt: 0.0,
                });
            }
        }
        out.sort_by(|a, b| {
            a.x_pt
                .total_cmp(&b.x_pt)
                .then_with(|| (a.kind as u8).cmp(&(b.kind as u8)))
        });
        Arc::from(out)
    }
}

struct SegmentOut<'a> {
    runs: &'a mut Vec<PositionedRun>,
    spacers: &'a mut Vec<InlineSpacerBox>,
    shadings: &'a mut Vec<ShadingBox>,
    inline_borders: &'a mut Vec<BorderBox>,
    word_space_glyphs: &'a mut BTreeSet<(usize, usize)>,
    marks: &'a mut LineMarkCollector,
    max_line_gap_pt: &'a mut f64,
    first_decimal_x_pt: &'a mut Option<f64>,
}

struct SpanSlice<'a> {
    byte_start: usize,
    utf16_start: u32,
    utf16_len: u32,
    style: &'a ResolvedRunStyle,
    hyperlink: Option<&'a Arc<str>>,
    kind: PositionedRunKind,
    revision_decoration: Option<RevisionDecoration>,
}

enum VisualEntry<'a> {
    Span(SpanSlice<'a>),
    Drawing(&'a DrawingAtom),
    AttachmentCard(&'a AttachmentCardAtom),
    Math(&'a MathAtom),
    Ruby(&'a RubyAtom),
    OrnamentGroup(&'a OrnamentGroupAtom),
    NoteRef(&'a NoteRefAtom),
    NoteSeparator(&'a NoteSeparatorAtom),
}

struct SegByteTarget<'a> {
    byte_start: usize,
    byte_end: usize,
    entry: VisualEntry<'a>,
}

struct BidiVisualRangeInput<'a> {
    ctx: &'a LineBuildCtx<'a>,
    seg_text: &'a str,
    targets: &'a [SegByteTarget<'a>],
    vis_range: std::ops::Range<usize>,
    is_rtl: bool,
    pen_x: f64,
}

struct SubrunEmitSpec<'a> {
    part_id: &'a PartId,
    paragraph_id: NodeId,
    text: &'a str,
    utf16_start: u32,
    source_utf16_len: u32,
    is_rtl: bool,
    x_pt: f64,
    style: &'a ResolvedRunStyle,
    hyperlink: Option<&'a Arc<str>>,
    kind: PositionedRunKind,
    revision_decoration: Option<RevisionDecoration>,
    para_style: &'a ResolvedParagraphStyle,
    para_has_cjk: bool,
    compat: &'a CompatibilityProfile,
    hyphenation: HyphenationSettings,
    char_grid: CharGridSpec,
    default_ea_font_size_pt: f64,
    vertical_orientation: VerticalRunOrientation,
}

struct TopLinePunctTargets<'a> {
    runs: &'a mut [PositionedRun],
    spacers: &'a mut [InlineSpacerBox],
    shadings: &'a mut [ShadingBox],
    inline_borders: &'a mut [BorderBox],
    point_marks: &'a mut [PointMarkRef],
}

#[derive(Default)]
struct TextMarkOffsets {
    spaces: Vec<u32>,
    nbsps: Vec<u32>,
    bidis: Vec<u32>,
}

fn collect_space_utf16_offsets(text: &str, include_nbsp: bool) -> Vec<u32> {
    let mut out = Vec::new();
    let mut u16 = 0u32;
    for ch in text.chars() {
        if ch == ' ' || (include_nbsp && ch == '\u{00A0}') {
            out.push(u16);
        }
        u16 += ch.len_utf16() as u32;
    }
    out
}

struct LineAlignSpec {
    align: ParagraphAlignment,
    is_rtl: bool,
    start_rel: f64,
    end_rel: f64,
    is_last_line: bool,
    ended_by_manual_break: bool,
    ended_by_page_break: bool,
    unstretched_manual_breaks: bool,
    page_break_lines_stretch: bool,
    forget_last_tab_alignment: bool,
    allow_justified_shrink: bool,
    word_spacing: WordSpacingControl,
}

struct LineAlignTargets<'a> {
    runs: &'a mut [PositionedRun],
    spacers: &'a mut [InlineSpacerBox],
    shadings: &'a mut [ShadingBox],
    inline_borders: &'a mut [BorderBox],
    point_marks: &'a mut [PointMarkRef],
    tab_leaders: &'a mut [TabLeaderBox],
    list_bullet_image: Option<&'a mut ListMarkerImage>,
}

struct EligibleWordSpaces {
    spaces: BTreeSet<(usize, usize)>,
    effective_end: f64,
    left_trim: f64,
}

#[derive(Debug, Clone, Copy)]
struct JustificationSlot {
    run_idx: usize,
    glyph_idx: usize,
    orig_right_x: f64,
    delta_x: f64,
}

/// Completed continuous-section column band living above the active band on the same sheet.
pub(crate) struct CommittedColumnBand {
    pub(crate) section_index: usize,
    pub(crate) col_section_indices: Vec<usize>,
    pub(crate) spec: SectionSpec,
    pub(crate) top_y_pt: f64,
    pub(crate) max_bottom_pt: f64,
    pub(crate) col_blocks: Vec<Vec<BlockBox>>,
}

/// Read-only margin & header/footer resolver evaluated whenever a page opens.
#[derive(Clone, Copy)]
pub(crate) struct PageMarginOracle<'a> {
    pub(crate) read: FlowReadEnv<'a>,
    pub(crate) hf_catalog: &'a HeaderFooterCatalog,
    pub(crate) hf_cache: &'a HfLayoutCache,
    pub(crate) fn_negotiation: &'a FootnoteNegotiationState,
    pub(crate) prev_settlement: &'a FieldSettlementState,
    pub(crate) sec_page_counts_hint: &'a BTreeMap<usize, usize>,
    pub(crate) note_marks: &'a ResolvedNoteMarks,
    pub(crate) is_pass_two: bool,
}

pub(crate) struct OpenMarginResolution {
    pub(crate) margin_left_pt: f64,
    pub(crate) margin_right_pt: f64,
    pub(crate) effective_top_pt: f64,
    pub(crate) effective_bottom_pt: f64,
    pub(crate) body_bottom_pt: f64,
    pub(crate) col_bottom_limits: Vec<f64>,
    pub(crate) wrap_obstacles: Vec<WrapObstacle>,
}

impl PageMarginOracle<'_> {
    pub(crate) fn resolve_open_margins(
        self,
        raw_spec: &SectionSpec,
        section_index: usize,
        page_index: usize,
        section_page_index: usize,
        display_page_number: u32,
        is_blank_filler: bool,
    ) -> Result<OpenMarginResolution, LayoutError> {
        let sec_count = self
            .sec_page_counts_hint
            .get(&section_index)
            .copied()
            .unwrap_or(1);
        let (formatted_page_number, chapter_prefix) = format_page_number_with_chapter(
            display_page_number,
            raw_spec,
            page_index,
            self.prev_settlement,
            &self.read.style_meta.aliases,
        );
        let page_info = ParagraphPageInfo {
            page_index,
            display_page_number,
            formatted_page_number,
            section_index,
            section_page_count: sec_count,
            page_number_format: raw_spec.pg_num_fmt,
            chapter_prefix,
        };
        let hf_out = resolve_page_header_footer(
            ResolvePageHfArgs {
                catalog: self.hf_catalog,
                cache: crate::header_footer::HfCacheAccess::ReadOnly(self.hf_cache),
                section_index,
                spec: raw_spec,
                section_page_index,
                page_info: &page_info,
                settlement: self.prev_settlement,
                is_pass_two: self.is_pass_two,
                is_blank_filler,
            },
            self.read,
            None,
        )?;
        let min_bottom = hf_out.effective_top_pt + 18.0;
        let eff_body_bottom = self
            .fn_negotiation
            .effective_body_bottom(page_index, hf_out.effective_bottom_pt)
            .max(min_bottom);
        let num_cols = raw_spec.columns.len().max(1);
        let col_bottom_limits = (0..num_cols)
            .map(|c_idx| {
                self.fn_negotiation
                    .effective_col_bottom(page_index, c_idx, hf_out.effective_bottom_pt)
                    .max(min_bottom)
            })
            .collect();
        Ok(OpenMarginResolution {
            margin_left_pt: hf_out.margin_left_pt,
            margin_right_pt: hf_out.margin_right_pt,
            effective_top_pt: hf_out.effective_top_pt,
            effective_bottom_pt: hf_out.effective_bottom_pt,
            body_bottom_pt: eff_body_bottom,
            col_bottom_limits,
            wrap_obstacles: hf_out.wrap_obstacles,
        })
    }
}

pub(crate) struct ActiveColumnPage {
    pub(crate) page_index: usize,
    pub(crate) display_page_number: u32,
    pub(crate) formatted_page_number: Arc<str>,
    pub(crate) section_index: usize,
    pub(crate) active_band_section_index: usize,
    pub(crate) col_section_indices: Vec<usize>,
    pub(crate) section_page_index: usize,
    pub(crate) spec: SectionSpec,
    pub(crate) raw_spec: SectionSpec,
    pub(crate) band_top_pt: f64,
    pub(crate) raw_eff_top_pt: f64,
    pub(crate) raw_eff_bottom_pt: f64,
    pub(crate) col_bottom_limits: Vec<f64>,
    pub(crate) is_blank_filler: bool,
    pub(crate) cur_col_idx: usize,
    pub(crate) cursor_y: f64,
    pub(crate) cursor_v_x: f64,
    pub(crate) v_band_top_pt: f64,
    pub(crate) v_band_bottom_pt: f64,
    pub(crate) last_flow_vertical: bool,
    pub(crate) last_vert_stacks_rl: bool,
    pub(crate) col_blocks: Vec<Vec<BlockBox>>,
    pub(crate) committed_bands: Vec<CommittedColumnBand>,
    pub(crate) last_para_in_col: Option<Arc<BuiltParagraphLines>>,
    pub(crate) continued_border_para: Option<Arc<BuiltParagraphLines>>,
    pub(crate) footnotes: Vec<BlockBox>,
    pub(crate) endnotes: Vec<BlockBox>,
    pub(crate) note_separators: Vec<BorderBox>,
    pub(crate) note_separator_blocks: Vec<BlockBox>,
    pub(crate) floating_anchors: Vec<AnchorPlacement>,
    pub(crate) wrap_obstacles: Vec<WrapObstacle>,
    pub(crate) receives_fn_overflow_from_prev: bool,
    pub(crate) drop_cap_min_clear_y: Option<f64>,
    pub(crate) drop_cap_pair_active: bool,
    pub(crate) after_explicit_page_break: bool,
}

impl ActiveColumnPage {
    pub(crate) fn col_top_pt(&self) -> f64 {
        self.band_top_pt
    }

    pub(crate) fn col_bottom_pt(&self) -> f64 {
        let spec_bottom = self.spec.height_pt - self.spec.margin_bottom_pt;
        self.col_bottom_limits
            .get(self.cur_col_idx)
            .copied()
            .map_or(spec_bottom, |c| c.min(spec_bottom))
    }

    pub(crate) fn sync_for_horizontal_flow(&mut self) {
        if self.last_flow_vertical {
            self.cursor_y = self.cursor_y.max(self.v_band_bottom_pt);
            self.v_band_top_pt = self.cursor_y;
            self.v_band_bottom_pt = self.cursor_y;
            self.cursor_v_x = initial_vertical_col_x(&self.spec, self.cur_col_idx);
            self.last_flow_vertical = false;
            self.last_vert_stacks_rl = self.spec.text_direction.stacks_right_to_left();
        }
    }

    pub(crate) fn sync_for_vertical_flow(&mut self, stacks_rl: bool) {
        let at_top = at_column_top(Some(self));
        if at_top {
            self.v_band_top_pt = self.band_top_pt;
            self.v_band_bottom_pt = self.band_top_pt;
            self.cursor_v_x = initial_vertical_x_for_mode(&self.spec, self.cur_col_idx, stacks_rl);
        } else if !self.last_flow_vertical {
            self.v_band_top_pt = self.cursor_y;
            self.v_band_bottom_pt = self.cursor_y;
            self.cursor_v_x = initial_vertical_x_for_mode(&self.spec, self.cur_col_idx, stacks_rl);
        } else if self.last_vert_stacks_rl != stacks_rl {
            self.v_band_top_pt = self.v_band_bottom_pt;
            self.cursor_v_x = initial_vertical_x_for_mode(&self.spec, self.cur_col_idx, stacks_rl);
        }
        self.last_flow_vertical = true;
        self.last_vert_stacks_rl = stacks_rl;
    }

    pub(crate) fn new_virtual(spec: SectionSpec) -> Self {
        let top = spec.margin_top_pt;
        let bottom = (spec.height_pt - spec.margin_bottom_pt).max(top + 18.0);
        let num_cols = spec.columns.len().max(1);
        let col_blocks = vec![Vec::new(); num_cols];
        let cursor_v_x = initial_vertical_col_x(&spec, 0);
        let last_vert_stacks_rl = spec.text_direction.stacks_right_to_left();
        Self {
            page_index: 0,
            display_page_number: 1,
            formatted_page_number: Arc::from("1"),
            section_index: 0,
            active_band_section_index: 0,
            col_section_indices: vec![0; num_cols],
            section_page_index: 0,
            raw_spec: spec.clone(),
            spec,
            band_top_pt: top,
            raw_eff_top_pt: top,
            raw_eff_bottom_pt: bottom,
            col_bottom_limits: vec![bottom; num_cols],
            is_blank_filler: false,
            cur_col_idx: 0,
            cursor_y: top,
            cursor_v_x,
            v_band_top_pt: top,
            v_band_bottom_pt: top,
            last_flow_vertical: false,
            last_vert_stacks_rl,
            col_blocks,
            committed_bands: Vec::new(),
            last_para_in_col: None,
            continued_border_para: None,
            footnotes: Vec::new(),
            endnotes: Vec::new(),
            note_separators: Vec::new(),
            note_separator_blocks: Vec::new(),
            floating_anchors: Vec::new(),
            wrap_obstacles: Vec::new(),
            receives_fn_overflow_from_prev: false,
            drop_cap_min_clear_y: None,
            drop_cap_pair_active: false,
            after_explicit_page_break: false,
        }
    }
}

fn paginate_and_settle(
    pass: &mut LayoutPassContext<'_>,
    items: Vec<PendingSectionItem>,
    seq_counters: BTreeMap<String, u32>,
    field_runtime: FieldEvalRuntime,
    mut proof_chunks: Vec<(NodeId, Vec<ProofChunkSpec>)>,
    mut hooks: Option<&mut crate::incremental::IncrementalRunHooks<'_>>,
) -> Result<LayoutPassResult, LayoutError> {
    let is_continuous = is_continuous_stream_mode(pass.read.options.view_mode);
    if !is_continuous {
        prewarm_static_hf_cache(pass)?;
    }

    let mut pass_comment_spans = BTreeMap::new();
    let collect_comments = pass.read.collect_comments_active();
    if collect_comments {
        for item in &items {
            match item {
                PendingSectionItem::Paragraph { para, .. } => {
                    para.collect_comment_spans(&mut pass_comment_spans);
                }
                PendingSectionItem::Table { table, .. } => {
                    table.collect_comment_spans(&mut pass_comment_spans);
                }
                PendingSectionItem::SubDocument { .. } => {}
            }
        }
    }

    let fixed_spacing = pass
        .read
        .compat
        .applies(CompatibilityRule::FixedParagraphSpacing);
    let pg_brk_next = pass
        .read
        .compat
        .applies(CompatibilityRule::PageBreakMarkOnNextPage);

    let oracle = PageMarginOracle {
        read: pass.read,
        hf_catalog: pass.hf_catalog,
        hf_cache: pass.hf_cache,
        fn_negotiation: pass.fn_negotiation,
        prev_settlement: pass.prev_settlement,
        sec_page_counts_hint: pass.prev_sec_page_counts,
        note_marks: pass.note_marks,
        is_pass_two: pass.is_pass_two,
    };

    let first_spec = pass.sections.first().map_or_else(
        || {
            parse_section_spec(
                None,
                false,
                false,
                &ThemeCatalog::default(),
                &LayoutOptions::default(),
            )
        },
        |s| s.spec.clone(),
    );

    let sec_ranges = partition_items_by_section(pass.sections.len(), &items);

    let prefix_plan = hooks
        .as_deref_mut()
        .map(|h| h.prepare_pagination(pass, &items, &sec_ranges, oracle))
        .transpose()?
        .flatten();

    let (
        mut pages_in_prog,
        mut settlement,
        mut endnotes,
        mut page_num_counter,
        mut sec_page_idx,
        resume_sec_idx,
        resume_sec_item_offset,
        mut last_content_sec_idx,
        start_page,
    ) = if let Some(plan) = prefix_plan {
        proof_chunks.extend(plan.prefix_proof_chunks);
        (
            plan.prefix_pages,
            plan.settlement,
            EndnoteTracking {
                pending: plan.pending_endnotes,
                seen: plan.seen_endnotes,
            },
            plan.page_num_counter,
            plan.sec_page_idx,
            plan.resume_sec_idx,
            plan.resume_sec_item_offset,
            plan.last_content_sec_idx,
            plan.start_page,
        )
    } else {
        let mut init_pages = Vec::new();
        let stream_first =
            init_continuous_first_spec(&first_spec, pass.section_specs, is_continuous);
        let init_page_num = stream_first.pg_num_start.unwrap_or(1);
        start_new_page_with_oracle(
            &mut init_pages,
            &stream_first,
            0,
            0,
            init_page_num,
            false,
            (!is_continuous).then_some(oracle),
        )?;
        (
            init_pages,
            FieldSettlementState {
                seq_counters,
                blocked_ref_bookmarks: pass.prev_settlement.blocked_ref_bookmarks.clone(),
                ..FieldSettlementState::default()
            },
            EndnoteTracking {
                pending: Vec::new(),
                seen: BTreeSet::new(),
            },
            init_page_num,
            0usize,
            0usize,
            0usize,
            0usize,
            0usize,
        )
    };
    settlement.blocked_ref_bookmarks = pass.prev_settlement.blocked_ref_bookmarks.clone();
    settlement.set_variables = field_runtime.set_variables;
    settlement.mail_merge_skipped = field_runtime.mail_merge_skipped;
    let (doc_words, doc_chars) = compute_items_word_and_char_counts(&items);
    settlement.total_words = doc_words;
    settlement.total_chars = doc_chars;

    let any_toc_includes_tc = pass.toc_regions.iter().any(|(_, r)| r.spec.include_tc);
    let has_any_toc = !pass.toc_regions.is_empty();
    let collect_tc = any_toc_includes_tc || !has_any_toc;
    let mut spliced_trailing = false;

    for sec_idx in resume_sec_idx..pass.sections.len() {
        let sec = &pass.sections[sec_idx];
        let sec_spec = &sec.spec;
        let range = sec_ranges[sec_idx].clone();
        let sec_item_start = if sec_idx == resume_sec_idx {
            resume_sec_item_offset
        } else {
            0
        };
        let base_global_idx = range.start + sec_item_start;
        let sec_items = &items[base_global_idx..range.end];

        if sec.is_trailing_empty
            && (is_continuous || sec_spec.break_type == SectionBreakType::Continuous)
        {
            continue;
        }
        last_content_sec_idx = sec_idx;

        if (sec_idx > resume_sec_idx || (start_page == 0 && sec_idx > 0)) && sec_idx > 0 {
            let prev_idx = sec_idx - 1;
            let prev_spec = &pass.sections[prev_idx].spec;
            if is_continuous {
                transition_continuous_stream_section(&mut pages_in_prog, sec_spec, sec_idx);
            } else {
                let prev_en = pass.note_catalog.resolve_endnote_props(prev_spec);
                if prev_en.pos == EndnotePos::SectEnd
                    && !prev_spec.no_endnote
                    && !endnotes.pending.is_empty()
                {
                    let mut sect_outputs = PassSideOutputs {
                        proof_chunks: &mut proof_chunks,
                        comment_spans: collect_comments.then_some(&mut pass_comment_spans),
                        settlement: &mut settlement,
                    };
                    let _ = flush_pending_endnotes(
                        pass,
                        &mut pages_in_prog,
                        &mut endnotes.pending,
                        EndnoteFlushCursor {
                            sec_idx: prev_idx,
                            sec_page_idx: &mut sec_page_idx,
                            page_num_counter: &mut page_num_counter,
                            oracle,
                        },
                        &mut sect_outputs,
                    )?;
                }

                transition_section_page(
                    &mut pages_in_prog,
                    prev_spec,
                    sec_spec,
                    sec_idx,
                    &mut sec_page_idx,
                    &mut page_num_counter,
                    oracle,
                )?;
            }
        }

        let start_page_before_sec = pages_in_prog.len().saturating_sub(1);
        let next_section_starts_new_page = pass.sections.get(sec_idx + 1).is_some_and(|next_s| {
            !next_s.is_trailing_empty
                && !is_continuous
                && (next_s.spec.break_type != SectionBreakType::Continuous
                    || (next_s.spec.width_pt - sec_spec.width_pt).abs() > 1.0
                    || (next_s.spec.height_pt - sec_spec.height_pt).abs() > 1.0)
        });
        let spliced = paginate_section_items(
            &mut pages_in_prog,
            SectionPaginateEnv {
                sec_items,
                base_global_idx,
                start_page_for_sec: start_page_before_sec,
                pg_brk_next,
                next_section_starts_new_page,
                compat: pass.read.compat,
                custom_mark_refs: pass.custom_mark_refs,
            },
            PaginationCursor {
                sec_spec,
                sec_idx,
                sec_page_idx: &mut sec_page_idx,
                page_num_counter: &mut page_num_counter,
                fixed_spacing,
                collect_tc,
                oracle: (!is_continuous).then_some(oracle),
                virtual_unbounded: is_continuous,
            },
            &mut settlement,
            &mut endnotes,
            hooks.as_deref_mut(),
        )?;

        if spliced {
            spliced_trailing = true;
            if let Some(h) = hooks.as_deref() {
                last_content_sec_idx = h.spliced_last_content_sec_idx();
                proof_chunks.extend(h.spliced_suffix_proof_chunks());
            }
            break;
        }

        if is_section_continuous_balanced(sec_idx, pass.section_specs, pass.read.compat)
            && !sec_items.is_empty()
        {
            balance_continuous_section_band(
                &mut pages_in_prog,
                &items[range],
                pass.read.compat,
                fixed_spacing,
                collect_tc,
            )?;
        }

        collect_endnotes_from_pages(
            &pages_in_prog[start_page_before_sec..],
            sec_idx,
            pass.custom_mark_refs,
            &mut endnotes.seen,
            &mut endnotes.pending,
        );
    }

    if let Some(h) = hooks.as_deref_mut()
        && !spliced_trailing
    {
        h.record_doc_end_before_footnotes(
            &endnotes.pending,
            last_content_sec_idx,
            &settlement.cited_tags,
        );
    }

    let mut side_outputs = PassSideOutputs {
        proof_chunks: &mut proof_chunks,
        comment_spans: collect_comments.then_some(&mut pass_comment_spans),
        settlement: &mut settlement,
    };
    let fn_outcome = negotiate_and_place_footnotes(
        pass,
        &mut pages_in_prog,
        &mut sec_page_idx,
        &mut page_num_counter,
        oracle,
        &mut side_outputs,
        hooks.as_deref_mut(),
    )?;

    if !endnotes.pending.is_empty() {
        let placed_en_tags = flush_pending_endnotes(
            pass,
            &mut pages_in_prog,
            &mut endnotes.pending,
            EndnoteFlushCursor {
                sec_idx: last_content_sec_idx,
                sec_page_idx: &mut sec_page_idx,
                page_num_counter: &mut page_num_counter,
                oracle,
            },
            &mut side_outputs,
        )?;
        if let Some(h) = hooks.as_deref_mut() {
            h.record_doc_end_en_cited_tags(&placed_en_tags);
        }
    } else if spliced_trailing && let Some(h) = hooks.as_deref() {
        append_unique_cited_tags(&mut settlement, h.spliced_doc_end_en_cited_tags());
    }

    if let Some(h) = hooks.as_deref_mut() {
        h.snapshot_pages_before_finalize(&pages_in_prog, pass);
    }

    finalize_pages_hf_and_borders(
        pass,
        pages_in_prog,
        &mut settlement,
        fn_outcome,
        PassFinalizeOutputs {
            proof_chunks,
            comment_spans: pass_comment_spans,
        },
        hooks,
    )
}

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

#[derive(Clone, Copy, Default)]
struct ParaSecEndBehavior {
    suppress_trailing_page_break: bool,
    absorb_empty_sec_term_overflow: bool,
}

pub(crate) struct PaginationCursor<'a> {
    pub(crate) sec_spec: &'a SectionSpec,
    pub(crate) sec_idx: usize,
    pub(crate) sec_page_idx: &'a mut usize,
    pub(crate) page_num_counter: &'a mut u32,
    pub(crate) fixed_spacing: bool,
    pub(crate) collect_tc: bool,
    pub(crate) oracle: Option<PageMarginOracle<'a>>,
    pub(crate) virtual_unbounded: bool,
}

struct AcrossPageLoopState<'a> {
    cur_lines: Cow<'a, [LineBox]>,
    cur_lines_mirrored: bool,
    suppressed_boundary_lines: BTreeSet<usize>,
    across_page_rule: HyphenationAcrossPageRule,
    compat: &'a CompatibilityProfile,
    line_start: usize,
    total_lines: usize,
    recorded_start: bool,
    first_anchors_ck: Option<AnchorCheckpoint>,
}

struct AcrossPageFragPlan {
    col_w: f64,
    is_top: bool,
    frag_y0: f64,
    space_before_col: f64,
    ctx_applied: bool,
    move_whole_to_next: bool,
    take: usize,
    frag_break_kind: Option<bool>,
}

struct WholeFragCheck<'a> {
    p: &'a BuiltParagraphLines,
    next_para: Option<&'a BuiltParagraphLines>,
    rem_lines: &'a [LineBox],
    avail_h: f64,
    fitting: usize,
    is_top: bool,
    fixed_spacing: bool,
    explicit_break_before_end: Option<(usize, bool)>,
}

struct ParagraphFragEmitParams<'a> {
    p: &'a Arc<BuiltParagraphLines>,
    next_para: Option<&'a BuiltParagraphLines>,
    content_rect: Rect,
    is_first_frag: bool,
    is_final_frag: bool,
    space_before_col: f64,
    ctx_applied: bool,
    collect_tc: bool,
    swap_borders_facing_pages: bool,
    frag_lines: Vec<LineBox>,
}

struct AcrossPageBoundary {
    boundary_idx: usize,
    take: usize,
    is_top: bool,
    col_w: f64,
}

enum AcrossPageOutcome {
    Keep,
    UpdatedLines { new_total: usize },
    DecrementTake,
    AdvanceToNext,
}

#[derive(Clone, Copy)]
struct AnchorCheckpoint {
    anchors_len: usize,
    obstacles_len: usize,
}

struct ReflowBandCtx<'a> {
    line_ctx: LineBuildCtx<'a>,
    col_x0: f64,
    col_w: f64,
    est_h: f64,
}

enum BandAdvance {
    Emitted(f64),
    SkippedTo(f64),
}

struct ReflowLineStep {
    atom_cursor_before: usize,
    replaced_atom: Option<(usize, LineAtom)>,
    line_idx_before: usize,
    consecutive_hyphens_before: u16,
    band_y: f64,
    seg_idx: usize,
}

enum WrapReflowStep {
    Done,
    RetryAfterMoveFirstFrag,
}

struct ReflowCursorState<'a> {
    work_atoms: &'a mut [LineAtom],
    atom_cursor: usize,
    logical_line_idx: usize,
    consecutive_hyphens: u16,
    suppress_hyphen_once: bool,
}

struct ReflowColumnFill<'a> {
    band: ReflowBandCtx<'a>,
    col_bottom: f64,
    is_top: bool,
    start_y: f64,
}

impl ReflowBandCtx<'_> {
    fn col_width_val(&self) -> f64 {
        self.col_w
    }
}

struct WrapReflowCtx<'a> {
    p: &'a Arc<BuiltParagraphLines>,
    next_para: Option<&'a BuiltParagraphLines>,
    orcl: PageMarginOracle<'a>,
}

struct WrapReflowBuffers<'a> {
    work_atoms: &'a mut [LineAtom],
    state: &'a mut WrapReflowLoopState,
    frag_lines: Vec<LineBox>,
    checkpoints: Vec<ReflowLineStep>,
    cur_y: f64,
}

#[derive(Default)]
struct WrapReflowLoopState {
    atom_cursor: usize,
    logical_line_idx: usize,
    consecutive_hyphens: u16,
    first_frag_emitted: bool,
    recorded_start: bool,
}

impl WrapReflowLoopState {
    fn cursor_tuple(&self) -> (usize, usize, u16) {
        (
            self.atom_cursor,
            self.logical_line_idx,
            self.consecutive_hyphens,
        )
    }

    fn restore_tuple(&mut self, t: (usize, usize, u16)) {
        self.atom_cursor = t.0;
        self.logical_line_idx = t.1;
        self.consecutive_hyphens = t.2;
    }

    fn sync_from(&mut self, s: &ReflowCursorState<'_>) {
        self.atom_cursor = s.atom_cursor;
        self.logical_line_idx = s.logical_line_idx;
        self.consecutive_hyphens = s.consecutive_hyphens;
    }
}

enum EmptyReflowOutcome {
    KeepGoing,
    ContinueLoop,
    ReturnStep(WrapReflowStep),
}

struct WrapFragEmitMeta {
    is_first_frag: bool,
    collect_tc: bool,
    swap_borders_facing_pages: bool,
}

struct WrapReflowColGeom {
    col_x0: f64,
    col_w: f64,
    col_bottom: f64,
    is_top: bool,
    sb_col: f64,
    ctx_a: bool,
    start_y: f64,
}

struct MoveWrapReflowCheck<'a> {
    p: &'a BuiltParagraphLines,
    next_para: Option<&'a BuiltParagraphLines>,
    geom: &'a WrapReflowColGeom,
    frag_lines: &'a [LineBox],
    cur_y: f64,
    obstacles: &'a [WrapObstacle],
    compat: &'a CompatibilityProfile,
    cursor: &'a PaginationCursor<'a>,
    is_first_frag: bool,
    all_consumed: bool,
    single_line_rem: bool,
    need_page_break: bool,
}

struct PoppedReflowLine {
    line: LineBox,
    ck: ReflowLineStep,
    modified_atom: Option<(usize, LineAtom)>,
}

struct WrapReflowAdjustCtx {
    start_y: f64,
    widow_control: bool,
    single_line_rem: bool,
    need_page_break: bool,
    virtual_unbounded: bool,
    across_page_rule: HyphenationAcrossPageRule,
    is_top: bool,
}

#[derive(Clone, Copy, Default)]
pub(crate) struct ParagraphBorderSuppression {
    pub(crate) suppress_top: bool,
    pub(crate) suppress_bottom: bool,
    pub(crate) allow_between: bool,
    pub(crate) is_even_page: bool,
    pub(crate) swap_borders_facing_pages: bool,
    pub(crate) suppress_contextual_collapse: bool,
}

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
