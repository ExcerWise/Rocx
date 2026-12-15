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
    ResolvedInlinePiece, ToaRegion,
    ToaSpec, TocRegion, TocSpec, build_toa_entries, collect_ref_targets_from_tokens,
    compute_blocked_ref_bookmarks, detect_toa_regions, detect_toc_regions,
    format_number_or_picture, format_page_number_with_chapter, resolve_chapter_prefix,
    resolve_paragraph_tokens, resolve_paragraph_tokens_with_citation_positions,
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
    PageLayout,
    ParagraphBox, PositionedCommentHighlight, PositionedLanguageSpan, PositionedLineNumber,
    PositionedProofSpan, PositionedRun, PositionedRunExtras, PositionedRunKind, SdtControlBox,
    SectionColumnBox, ShadingBox, ShadingKind,
    SubDocumentBox, TabLeaderBox, TableBox,
};
use crate::text_effects::LegacyTextEffects;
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

/// Clamps and quantizes an optional canvas viewport width in points to `240..=4096`.
#[must_use]
pub fn quantize_viewport_width_pt(raw: Option<f64>) -> Option<u32> {
    let val = raw?;
    if !val.is_finite() {
        return None;
    }
    Some(
        val.clamp(MIN_VIEWPORT_WIDTH_PT, MAX_VIEWPORT_WIDTH_PT)
            .round() as u32,
    )
}

pub(crate) fn effective_viewport_width_pt(options: &LayoutOptions<'_>) -> Option<u32> {
    if options.view_mode == DocumentViewMode::WebLayout {
        quantize_viewport_width_pt(options.viewport_width_pt)
    } else {
        None
    }
}

pub(crate) const fn is_continuous_stream_mode(mode: DocumentViewMode) -> bool {
    matches!(mode, DocumentViewMode::WebLayout | DocumentViewMode::Draft)
}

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

pub(crate) fn bundled_hyphenator_registry() -> &'static HyphenatorRegistry {
    BUNDLED_HYPHENATORS.get_or_init(HyphenatorRegistry::with_bundled_packs)
}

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

/// Performs full multi-pass Word-faithful layout of `pkg` using `measurer` and optional `proof`.
pub fn layout_document_full(
    pkg: &OoxmlPackage,
    measurer: &dyn TextMeasurer,
    proof: Option<&mut ProofEngine>,
    options: &LayoutOptions<'_>,
) -> Result<DocumentLayout, LayoutError> {
    layout_document_internal(pkg, measurer, proof, options).map(|(doc, _)| doc)
}

/// Computes full layout and returns `(DocumentLayout, settled_field_values_by_node_id)` for field updates.
pub fn collect_settled_field_values(
    pkg: &OoxmlPackage,
    measurer: &dyn TextMeasurer,
    options: &LayoutOptions<'_>,
) -> Result<(DocumentLayout, BTreeMap<NodeId, String>), LayoutError> {
    let (layout, meta) = layout_document_internal(pkg, measurer, None, options)?;
    let mut seq_counters: BTreeMap<String, u32> = BTreeMap::new();
    let mut field_runtime = FieldEvalRuntime::default();
    let mut out: BTreeMap<NodeId, String> = BTreeMap::new();
    let mut ctx = SettledFieldWalkCtx {
        options,
        meta: &meta,
        seq_counters: &mut seq_counters,
        field_runtime: &mut field_runtime,
        out: &mut out,
    };

    for sec in &meta.prewalked {
        for blk in &sec.blocks {
            collect_block_settled_fields(blk, &sec.spec, sec.section_index, None, &mut ctx);
        }
    }
    collect_hf_settled_fields(&layout, options, &meta, ctx.out);
    collect_note_settled_fields(options, &meta, ctx.out);
    Ok((layout, out))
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

fn collect_para_settled_fields(
    walked: &WalkedParagraph,
    para_id: NodeId,
    page_info: &ParagraphPageInfo,
    ctx: &mut SettledFieldWalkCtx<'_>,
) {
    let mut extra_tc = Vec::new();
    let mut extra_xe = Vec::new();
    let mut extra_seq = Vec::new();
    let mut extra_citations = Vec::new();
    let mut eval_ctx = FieldEvalCtx {
        metadata: &ctx.meta.metadata,
        settlement: &ctx.meta.settlement,
        page_info,
        current_paragraph_id: Some(para_id),
        document_filename: ctx.options.document_filename,
        reference_datetime: ctx.options.reference_datetime,
        field_overrides: &ctx.options.field_overrides,
        style_aliases: &ctx.meta.style_meta.aliases,
        is_pass_two: true,
        seq_counters: ctx.seq_counters,
        extra_tc_entries: &mut extra_tc,
        extra_xe_entries: &mut extra_xe,
        extra_seq_entries: &mut extra_seq,
        table_formula_results: None,
        bibliography: Some(&ctx.meta.bibliography),
        extra_citation_tags: &mut extra_citations,
        user_identity: ctx.options.user_identity,
        user_address: ctx.options.user_address,
        package_byte_size: ctx.meta.package_byte_size,
        current_outline_level: None,
        mail_merge_preview: ctx.options.mail_merge_preview,
        runtime: ctx.field_runtime,
    };
    for piece in resolve_paragraph_tokens(walked, &mut eval_ctx) {
        if let ResolvedInlinePiece::Text {
            node_id,
            text,
            kind: PositionedRunKind::FieldResult,
            ..
        } = piece
        {
            ctx.out.entry(node_id).or_default().push_str(&text);
        }
    }
}

fn collect_block_settled_fields(
    blk: &PrewalkedBlock,
    spec: &SectionSpec,
    section_index: usize,
    page_info_override: Option<&ParagraphPageInfo>,
    ctx: &mut SettledFieldWalkCtx<'_>,
) {
    match blk {
        PrewalkedBlock::Paragraph(pre) => {
            let owned_info;
            let page_info = if let Some(ov) = page_info_override {
                ov
            } else {
                owned_info = default_page_info(
                    &ctx.meta.settlement,
                    pre.story.element.id,
                    spec,
                    section_index,
                );
                &owned_info
            };
            collect_para_settled_fields(&pre.walked, pre.story.element.id, page_info, ctx);
        }
        PrewalkedBlock::Table(story_tbl) => {
            collect_table_settled_fields(
                story_tbl,
                spec,
                section_index,
                page_info_override,
                ctx,
            );
        }
        PrewalkedBlock::SubDocument(_) => {}
    }
}

fn collect_table_settled_fields(
    story_tbl: &StoryTable,
    spec: &SectionSpec,
    section_index: usize,
    page_info_override: Option<&ParagraphPageInfo>,
    ctx: &mut SettledFieldWalkCtx<'_>,
) {
    let mut dummy_comments = Vec::new();
    for (tc, tc_scope) in collect_table_cells_with_scope_for_scan(
        &story_tbl.element,
        &story_tbl.mce_scope,
        ctx.options.markup_mode,
        &ctx.options.markup_filter,
    ) {
        let cell_blocks = walk_table_cell_blocks_with_scope_for_mode(
            &story_tbl.part_id,
            &tc,
            ctx.options.markup_mode,
            &ctx.options.markup_filter,
            &tc_scope,
        );
        let prewalked = prewalk_story_slice_blocks(
            ctx.meta.pkg,
            &story_tbl.part_id,
            &ctx.meta.cascade,
            &cell_blocks,
            (ctx.options, &ctx.meta.markup_catalog, &mut dummy_comments),
        );
        for cb in &prewalked {
            collect_block_settled_fields(cb, spec, section_index, page_info_override, ctx);
        }
    }
}

fn collect_hf_settled_fields(
    layout: &DocumentLayout,
    options: &LayoutOptions<'_>,
    meta: &SettledFieldMeta<'_>,
    out: &mut BTreeMap<NodeId, String>,
) {
    let mut visited_parts = BTreeSet::new();
    for page in layout.pages.iter() {
        let sec_idx = page
            .section_index
            .min(meta.section_specs.len().saturating_sub(1));
        let Some(spec) = meta.section_specs.get(sec_idx) else {
            continue;
        };
        let page_info = ParagraphPageInfo {
            page_index: page.page_index,
            display_page_number: page.display_page_number,
            formatted_page_number: page.formatted_page_number.to_string(),
            section_index: page.section_index,
            section_page_count: page.section_page_count,
            page_number_format: spec.pg_num_fmt,
            chapter_prefix: resolve_chapter_prefix(
                spec.pg_num_chap_style,
                spec.pg_num_chap_sep,
                page.page_index,
                &meta.settlement,
                &meta.style_meta.aliases,
            ),
        };
        for hf in page.headers.iter().chain(page.footers.iter()) {
            if !visited_parts.insert(hf.part_id.clone()) {
                continue;
            }
            let Some(parsed) = meta.hf_catalog.parts.get(&hf.part_id) else {
                continue;
            };
            let mut dummy_comments = Vec::new();
            let prewalked = prewalk_story_slice_blocks(
                meta.pkg,
                &hf.part_id,
                &meta.cascade,
                &parsed.flow_blocks,
                (options, &meta.markup_catalog, &mut dummy_comments),
            );
            let mut seq_counters = BTreeMap::new();
            let mut field_runtime = FieldEvalRuntime {
                set_variables: meta.settlement.set_variables.clone(),
                ..Default::default()
            };
            let mut ctx = SettledFieldWalkCtx {
                options,
                meta,
                seq_counters: &mut seq_counters,
                field_runtime: &mut field_runtime,
                out,
            };
            for blk in &prewalked {
                collect_block_settled_fields(
                    blk,
                    spec,
                    page.section_index,
                    Some(&page_info),
                    &mut ctx,
                );
            }
        }
    }
}

fn collect_note_settled_fields(
    options: &LayoutOptions<'_>,
    meta: &SettledFieldMeta<'_>,
    out: &mut BTreeMap<NodeId, String>,
) {
    let Some(spec) = meta.section_specs.first() else {
        return;
    };
    let pairs: [(
        Option<&PartId>,
        &BTreeMap<i32, crate::notes::ParsedNoteEntry>,
    ); 2] = [
        (
            meta.note_catalog.footnotes_part.as_ref(),
            &meta.note_catalog.footnotes,
        ),
        (
            meta.note_catalog.endnotes_part.as_ref(),
            &meta.note_catalog.endnotes,
        ),
    ];
    for (part_opt, notes_map) in pairs {
        let Some(part_id) = part_opt else {
            continue;
        };
        let mut seq_counters = BTreeMap::new();
        let mut field_runtime = FieldEvalRuntime {
            set_variables: meta.settlement.set_variables.clone(),
            ..Default::default()
        };
        let mut ctx = SettledFieldWalkCtx {
            options,
            meta,
            seq_counters: &mut seq_counters,
            field_runtime: &mut field_runtime,
            out,
        };
        for note in notes_map.values() {
            let mut dummy_comments = Vec::new();
            let prewalked = prewalk_story_slice_blocks(
                meta.pkg,
                part_id,
                &meta.cascade,
                &note.blocks,
                (options, &meta.markup_catalog, &mut dummy_comments),
            );
            for blk in &prewalked {
                collect_block_settled_fields(blk, spec, 0, None, &mut ctx);
            }
        }
    }
}

fn layout_document_internal<'a>(
    pkg: &'a OoxmlPackage,
    measurer: &dyn TextMeasurer,
    proof: Option<&mut ProofEngine>,
    options: &LayoutOptions<'_>,
) -> Result<(DocumentLayout, SettledFieldMeta<'a>), LayoutError> {
    let compat = CompatibilityProfile::from_package(pkg);
    let theme = ThemeCatalog::from_package(pkg);
    let cascade = StyleCascade::from_package(pkg, &theme, &compat);
    let metadata = PackageMetadata::from_package(pkg);
    let bibliography = read_bibliography_from_package(pkg);
    let (mirror_margins, gutter_at_top) = read_section_settings(pkg);
    let hyphenation = read_hyphenation_settings(pkg);
    let hyphenators = match proof.as_ref() {
        Some(engine) => engine.hyphenators(),
        None => bundled_hyphenator_registry(),
    };
    let markup_catalog = MarkupCatalog::from_package_for_mode(pkg, options.markup_mode);

    let main_part_id = pkg.main_part_id().clone();
    let main_part = pkg.main_part();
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
    let sections = group_blocks_into_sections(
        &blocks,
        trailing_sect_pr.as_deref(),
        mirror_margins,
        gutter_at_top,
        &theme,
        options,
    )?;
    let section_specs: Vec<SectionSpec> = sections.iter().map(|s| s.spec.clone()).collect();
    let hf_catalog = build_hf_catalog(pkg, &section_specs, &theme, options)?;
    let note_catalog = NoteCatalog::from_package(pkg, options.markup_mode, &options.markup_filter)?;
    let style_meta = collect_style_catalog_meta(pkg);

    let prewalked = prewalk_paragraphs(
        pkg,
        &main_part_id,
        &cascade,
        &sections,
        options,
        &markup_catalog,
    );
    let toc_regions = collect_story_toc_regions(&prewalked);
    let toa_regions = collect_story_toa_regions(&prewalked);
    let field_deps = scan_document_field_deps(&prewalked, &hf_catalog);
    let package_byte_size = compute_package_byte_size_for_deps(pkg, field_deps);
    let blocked_ref_bookmarks = collect_blocked_ref_bookmarks_for_mode(
        &prewalked,
        options.markup_mode,
        &options.markup_filter,
    );

    let mut hf_cache = HfLayoutCache::default();
    let mut note_marks = ResolvedNoteMarks::default();
    let mut fn_negotiation = FootnoteNegotiationState::default();
    let mut prev_sec_page_counts = BTreeMap::new();
    let mut prev_settlement = FieldSettlementState {
        total_pages: 1,
        blocked_ref_bookmarks,
        ..FieldSettlementState::default()
    };
    let mut final_pages: Vec<Arc<PageLayout>> = Vec::new();
    let mut final_proof_inputs: Vec<(NodeId, Vec<ProofChunkSpec>)> = Vec::new();
    let mut settled_state = prev_settlement.clone();
    let mut prev_hf_sig: Vec<(u64, u64)> = Vec::new();

    for pass_idx in 0..MAX_NOTE_REFLOW_ATTEMPTS {
        let is_pass_two = pass_idx > 0;
        let pass_res = run_layout_pass(
            LayoutPassContext {
                read: FlowReadEnv {
                    pkg,
                    compat: &compat,
                    cascade: &cascade,
                    metadata: &metadata,
                    measurer,
                    options,
                    markup_catalog: &markup_catalog,
                    style_meta: &style_meta,
                    theme: &theme,
                    bibliography: &bibliography,
                    hyphenation,
                    hyphenators,
                    package_byte_size,
                },
                sections: &prewalked,
                section_specs: &section_specs,
                toc_regions: &toc_regions,
                toa_regions: &toa_regions,
                prev_settlement: &prev_settlement,
                prev_sec_page_counts: &prev_sec_page_counts,
                hf_catalog: &hf_catalog,
                hf_cache: &mut hf_cache,
                note_catalog: &note_catalog,
                note_marks: &note_marks,
                fn_negotiation: &fn_negotiation,
                custom_mark_refs: &custom_mark_refs,
                is_pass_two,
            },
            None,
        )?;

        settled_state = pass_res.settlement;
        final_pages = pass_res.pages;
        final_proof_inputs = pass_res.proof_chunks;

        let fields_ok = pass_idx > 0 && settlement_converged(&prev_settlement, &settled_state);
        let marks_ok = pass_res.next_note_marks == note_marks;
        let fn_ok = !pass_res.needs_note_reflow;
        let hf_ok = pass_idx > 0 && pass_res.hf_heights_sig == prev_hf_sig;

        if fields_ok && marks_ok && fn_ok && hf_ok {
            break;
        }
        let field_shift = should_reconcile_fn_after_field_shift(
            pass_idx,
            &FieldShiftCheck {
                prev: &prev_settlement,
                curr: &settled_state,
                prev_sec_counts: &prev_sec_page_counts,
                curr_sec_counts: &pass_res.section_page_counts,
                prev_hf_sig: &prev_hf_sig,
                curr_hf_sig: &pass_res.hf_heights_sig,
            },
        );
        prev_settlement = settled_state.clone();
        note_marks = pass_res.next_note_marks;
        fn_negotiation = pass_res.next_fn_negotiation;
        if field_shift {
            fn_negotiation.mark_all_warm_inherited();
        }
        prev_sec_page_counts = pass_res.section_page_counts;
        prev_hf_sig = pass_res.hf_heights_sig;
    }

    if let Some(engine) = proof {
        attach_proofing_results(engine, &final_proof_inputs, &mut final_pages)?;
    }

    let visible_section_count = sections
        .iter()
        .filter(|s| !(s.is_trailing_empty && s.spec.break_type == SectionBreakType::Continuous))
        .count()
        .max(1);
    let doc_layout = DocumentLayout {
        pages: Arc::from(final_pages),
        bookmarks: settled_state.bookmarks.clone(),
        section_count: visible_section_count,
        style_cache_token: cascade.cache_token(),
        compat_mode_class: compat.mode_class(),
        toc_entries: Arc::from(settled_state.toc_entries.clone()),
        caption_entries: Arc::from(settled_state.caption_entries.clone()),
        index_entries: Arc::from(settled_state.index_entries.clone()),
        cited_tags: Arc::from(settled_state.cited_tags.clone()),
        markup_mode: options.markup_mode,
        markup_filter: options.markup_filter.clone(),
        view_mode: options.view_mode,
        viewport_width_pt: effective_viewport_width_pt(options),
        paragraph_composer: options
            .paragraph_composer
            .unwrap_or_else(|| compat.paragraph_composer()),
        page_background: crate::section::parse_page_background(pkg),
        mail_merge_skipped: settled_state.mail_merge_skipped,
        query_index: crate::model::LayoutQueryIndex::default(),
    };
    let meta = SettledFieldMeta {
        pkg,
        cascade,
        metadata,
        bibliography,
        style_meta,
        markup_catalog,
        section_specs,
        prewalked,
        hf_catalog,
        note_catalog,
        settlement: settled_state,
        package_byte_size,
    };
    Ok((doc_layout, meta))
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

pub(crate) fn find_body_element(root: &OoxmlElement) -> Option<&OoxmlElement> {
    if root.kind == NodeKind::Body {
        return Some(root);
    }
    for child in &root.children {
        if let OoxmlNode::Element(el) = child
            && el.kind == NodeKind::Body
        {
            return Some(el);
        }
    }
    None
}

pub(crate) fn prewalk_story_slice_blocks(
    pkg: &OoxmlPackage,
    part_id: &PartId,
    cascade: &StyleCascade,
    blocks: &[StoryBlock],
    markup_ctx: (&LayoutOptions<'_>, &MarkupCatalog, &mut Vec<String>),
) -> Vec<PrewalkedBlock> {
    let (options, markup_catalog, open_comments) = markup_ctx;
    let mode = options.markup_mode;
    let mut blks = Vec::with_capacity(blocks.len());
    for blk in blocks {
        match blk {
            StoryBlock::Paragraph(sp) => {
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
                        filter: &options.markup_filter,
                        catalog: Some(markup_catalog),
                        enclosing_block_rev,
                        block_allow_del_text: sp.block_allow_del_text,
                    },
                    open_comments,
                );
                let outline_level = extract_outline_level(effective_p_pr);
                blks.push(PrewalkedBlock::Paragraph(Arc::new(PrewalkedParagraph {
                    story: sp.clone(),
                    para_style,
                    walked,
                    outline_level,
                })));
            }
            StoryBlock::Table(tbl) => blks.push(PrewalkedBlock::Table(tbl.clone())),
            StoryBlock::SubDocument {
                node_id,
                rel_id,
                target_path,
            } => {
                let resolved_target = if target_path.is_empty() {
                    resolve_subdoc_target_from_pkg(pkg, part_id, rel_id)
                } else {
                    target_path.clone()
                };
                blks.push(PrewalkedBlock::SubDocument(Arc::new(
                    PrewalkedSubDocument {
                        part_id: part_id.clone(),
                        node_id: *node_id,
                        rel_id: rel_id.clone(),
                        target_path: resolved_target,
                        locked: options.locked_subdoc_rel_ids.contains(rel_id.as_str()),
                    },
                )));
            }
        }
    }
    blks
}

pub(crate) fn resolve_subdoc_target_from_pkg(
    pkg: &OoxmlPackage,
    part_id: &PartId,
    rel_id: &str,
) -> String {
    pkg.relationships()
        .find_by_id(Some(part_id), rel_id)
        .filter(|rel| {
            rel.rel_type == rocx_store::REL_TYPE_SUBDOCUMENT
                && rel.target_mode == rocx_store::TargetMode::External
        })
        .map_or_else(String::new, |rel| rel.raw_target.clone())
}

pub(crate) fn collect_style_catalog_meta(pkg: &OoxmlPackage) -> StyleCatalogMeta {
    let mut aliases = BTreeMap::new();
    let mut outline_levels = BTreeMap::new();
    let styles_part = pkg
        .parts()
        .iter()
        .find(|(id, _)| id.as_str() == "word/styles.xml" || id.as_str().ends_with("/styles.xml"))
        .map(|(_, p)| p);
    let Some(part) = styles_part else {
        return StyleCatalogMeta {
            aliases,
            outline_levels,
        };
    };
    for child in &part.root.children {
        let OoxmlNode::Element(style) = child else {
            continue;
        };
        if style.namespace != XmlNamespace::Wml || style.local_name.as_ref() != "style" {
            continue;
        }
        let Some(style_id) = wml_attr(style, "styleId") else {
            continue;
        };
        aliases.insert(style_id.to_ascii_lowercase(), style_id.to_owned());
        if let Some(name_el) = find_wml_child(style, "name")
            && let Some(name_val) = wml_attr(name_el, "val")
        {
            aliases.insert(name_val.to_ascii_lowercase(), style_id.to_owned());
        }
        if let Some(p_pr) = find_wml_child(style, "pPr")
            && let Some(ol_el) = find_wml_child(p_pr, "outlineLvl")
            && let Some(lvl) = wml_attr(ol_el, "val").and_then(|v| v.parse::<u8>().ok())
            && lvl < 9
        {
            outline_levels.insert(style_id.to_ascii_lowercase(), lvl + 1);
        }
    }
    StyleCatalogMeta {
        aliases,
        outline_levels,
    }
}

fn prewalk_paragraphs(
    pkg: &OoxmlPackage,
    part_id: &PartId,
    cascade: &StyleCascade,
    sections: &[SectionStorySlice<'_>],
    options: &LayoutOptions<'_>,
    markup_catalog: &MarkupCatalog,
) -> Vec<PrewalkedSection> {
    let mut out = Vec::with_capacity(sections.len());
    let mut open_comments = Vec::new();
    for (sec_idx, slice) in sections.iter().enumerate() {
        let blks = prewalk_story_slice_blocks(
            pkg,
            part_id,
            cascade,
            slice.blocks,
            (options, markup_catalog, &mut open_comments),
        );
        out.push(PrewalkedSection {
            section_index: sec_idx,
            spec: slice.spec.clone(),
            is_trailing_empty: slice.is_trailing_empty,
            blocks: blks,
        });
    }
    out
}

pub(crate) fn extract_outline_level(p_pr: Option<&OoxmlElement>) -> Option<u8> {
    let ol = find_wml_child(p_pr?, "outlineLvl")?;
    let val = wml_attr(ol, "val")?.parse::<u8>().ok()?;
    if val < 9 { Some(val + 1) } else { None }
}

pub(crate) fn collect_story_toc_regions(sections: &[PrewalkedSection]) -> Vec<(usize, TocRegion)> {
    let mut token_slices: Vec<&[InlineToken]> = Vec::new();
    let mut map_indices: Vec<(usize, usize)> = Vec::new();
    for sec in sections {
        for (b_idx, blk) in sec.blocks.iter().enumerate() {
            if let PrewalkedBlock::Paragraph(p) = blk {
                token_slices.push(&p.walked.tokens);
                map_indices.push((sec.section_index, b_idx));
            }
        }
    }
    let raw = detect_toc_regions(&token_slices);
    let mut per_section = Vec::new();
    for reg in raw {
        if let Some(&(sec_idx, start_p)) = map_indices.get(reg.start_para_idx)
            && let Some(&(end_sec, end_p)) = map_indices.get(reg.end_para_idx)
            && sec_idx == end_sec
        {
            per_section.push((
                sec_idx,
                TocRegion {
                    start_para_idx: start_p,
                    end_para_idx: end_p,
                    spec: reg.spec,
                },
            ));
        }
    }
    per_section
}

pub(crate) fn collect_story_toa_regions(sections: &[PrewalkedSection]) -> Vec<(usize, ToaRegion)> {
    let mut token_slices: Vec<&[InlineToken]> = Vec::new();
    let mut map_indices: Vec<(usize, usize)> = Vec::new();
    for sec in sections {
        for (b_idx, blk) in sec.blocks.iter().enumerate() {
            if let PrewalkedBlock::Paragraph(p) = blk {
                token_slices.push(&p.walked.tokens);
                map_indices.push((sec.section_index, b_idx));
            }
        }
    }
    let raw = detect_toa_regions(&token_slices);
    let mut per_section = Vec::new();
    for reg in raw {
        if let Some(&(sec_idx, start_p)) = map_indices.get(reg.start_para_idx)
            && let Some(&(end_sec, end_p)) = map_indices.get(reg.end_para_idx)
            && sec_idx == end_sec
        {
            per_section.push((
                sec_idx,
                ToaRegion {
                    start_para_idx: start_p,
                    end_para_idx: end_p,
                    spec: reg.spec,
                },
            ));
        }
    }
    per_section
}

#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct DocumentFieldDeps {
    pub(crate) has_filesize: bool,
    pub(crate) has_word_char_stats: bool,
    pub(crate) has_toa: bool,
}

fn contains_ascii_ci(haystack: &str, needle_upper: &str) -> bool {
    let hb = haystack.as_bytes();
    let nb = needle_upper.as_bytes();
    if nb.is_empty() || hb.len() < nb.len() {
        return false;
    }
    hb.windows(nb.len()).any(|w| w.eq_ignore_ascii_case(nb))
}

fn scan_element_field_deps(root: &OoxmlElement, deps: &mut DocumentFieldDeps) {
    let mut stack = vec![root];
    while let Some(el) = stack.pop() {
        if deps.has_filesize && deps.has_word_char_stats && deps.has_toa {
            return;
        }
        let mut instr_buf: Option<String> = None;
        if matches!(el.kind, NodeKind::FldSimple)
            && let Some(instr) = el.wml_attr("instr")
        {
            instr_buf = Some(instr.to_owned());
        } else if matches!(el.kind, NodeKind::InstrText) {
            let mut s = String::new();
            for ch in &el.children {
                if let OoxmlNode::Text(t) = ch {
                    s.push_str(&t.value);
                }
            }
            if !s.is_empty() {
                instr_buf = Some(s);
            }
        }
        if let Some(txt) = instr_buf {
            deps.has_filesize |= contains_ascii_ci(&txt, "FILESIZE");
            deps.has_word_char_stats |=
                contains_ascii_ci(&txt, "NUMWORDS") || contains_ascii_ci(&txt, "NUMCHARS");
            deps.has_toa |= contains_ascii_ci(&txt, "TOA");
        }
        for ch in &el.children {
            if let OoxmlNode::Element(sub) = ch {
                stack.push(sub);
            }
        }
    }
}

fn scan_paragraph_instr_tokens(tokens: &[InlineToken], deps: &mut DocumentFieldDeps) {
    let mut active_instr = String::new();
    for tok in tokens {
        match tok {
            InlineToken::FldSimple { instr, .. } => {
                deps.has_filesize |= contains_ascii_ci(instr, "FILESIZE");
                deps.has_word_char_stats |=
                    contains_ascii_ci(instr, "NUMWORDS") || contains_ascii_ci(instr, "NUMCHARS");
                deps.has_toa |= contains_ascii_ci(instr, "TOA");
            }
            InlineToken::InstrText { text, .. } => active_instr.push_str(text),
            InlineToken::FldChar {
                kind: crate::walker::FldCharKind::Separate | crate::walker::FldCharKind::End,
                ..
            } if !active_instr.is_empty() => {
                deps.has_filesize |= contains_ascii_ci(&active_instr, "FILESIZE");
                deps.has_word_char_stats |= contains_ascii_ci(&active_instr, "NUMWORDS")
                    || contains_ascii_ci(&active_instr, "NUMCHARS");
                deps.has_toa |= contains_ascii_ci(&active_instr, "TOA");
                active_instr.clear();
            }
            _ => {}
        }
    }
}

pub(crate) fn scan_document_field_deps(
    sections: &[PrewalkedSection],
    hf_catalog: &HeaderFooterCatalog,
) -> DocumentFieldDeps {
    let mut deps = DocumentFieldDeps::default();
    for sec in sections {
        for blk in &sec.blocks {
            match blk {
                PrewalkedBlock::Paragraph(p) => {
                    scan_paragraph_instr_tokens(&p.walked.tokens, &mut deps);
                    scan_element_field_deps(&p.story.element, &mut deps);
                }
                PrewalkedBlock::Table(t) => scan_element_field_deps(&t.element, &mut deps),
                PrewalkedBlock::SubDocument(_) => {}
            }
            if deps.has_filesize && deps.has_word_char_stats && deps.has_toa {
                return deps;
            }
        }
    }
    for part in hf_catalog.parts.values() {
        for blk in &part.flow_blocks {
            match blk {
                StoryBlock::Paragraph(p) => scan_element_field_deps(&p.element, &mut deps),
                StoryBlock::Table(t) => scan_element_field_deps(&t.element, &mut deps),
                StoryBlock::SubDocument { .. } => {}
            }
            if deps.has_filesize && deps.has_word_char_stats && deps.has_toa {
                return deps;
            }
        }
    }
    deps
}

pub(crate) fn compute_package_byte_size_for_deps(
    pkg: &OoxmlPackage,
    deps: DocumentFieldDeps,
) -> Option<u64> {
    if deps.has_filesize {
        pkg.to_bytes().ok().map(|b| b.len() as u64)
    } else {
        None
    }
}
/// reachability to cycles, or `REF` chain depths exceeding `MAX_FIELD_EXPANSION_DEPTH`.
pub(crate) fn collect_blocked_ref_bookmarks_for_mode(
    sections: &[PrewalkedSection],
    mode: MarkupViewMode,
    filter: &MarkupFilter,
) -> BTreeSet<String> {
    let mut edges: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for sec in sections {
        for blk in &sec.blocks {
            match blk {
                PrewalkedBlock::Paragraph(p) => {
                    if !p.walked.bookmark_spans.is_empty() {
                        let mut targets = BTreeSet::new();
                        collect_ref_targets_from_tokens(&p.walked.tokens, &mut targets);
                        for (bm_name, _, _) in &p.walked.bookmark_spans {
                            edges
                                .entry(bm_name.clone())
                                .or_default()
                                .extend(targets.iter().cloned());
                        }
                    }
                }
                PrewalkedBlock::Table(tbl) => {
                    collect_table_bookmark_ref_edges(tbl, 0, mode, filter, &mut edges);
                }
                PrewalkedBlock::SubDocument(_) => {}
            }
        }
    }
    compute_blocked_ref_bookmarks(&edges)
}

fn collect_table_bookmark_ref_edges(
    tbl: &StoryTable,
    depth: usize,
    mode: MarkupViewMode,
    filter: &MarkupFilter,
    edges: &mut BTreeMap<String, BTreeSet<String>>,
) {
    if depth >= MAX_TABLE_DEPTH {
        return;
    }
    for (cell, cell_scope) in
        collect_table_cells_with_scope_for_scan(&tbl.element, &tbl.mce_scope, mode, filter)
    {
        for blk in walk_table_cell_blocks_with_scope_for_mode(
            &tbl.part_id,
            &cell,
            mode,
            filter,
            &cell_scope,
        ) {
            match blk {
                StoryBlock::Paragraph(sp) => {
                    let (bms, targets) =
                        scan_paragraph_bookmarks_and_refs_for_mode(&sp.element, mode, filter);
                    for bm_name in bms {
                        edges
                            .entry(bm_name)
                            .or_default()
                            .extend(targets.iter().cloned());
                    }
                }
                StoryBlock::Table(nested) => {
                    collect_table_bookmark_ref_edges(&nested, depth + 1, mode, filter, edges);
                }
                StoryBlock::SubDocument { .. } => {}
            }
        }
    }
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

/// Resolves inline field tokens in `walked` and produces proof runs whose `hash_paragraph_runs`
/// digest matches [`layout_document_full`].
#[must_use]
pub fn extract_paragraph_proof_runs(
    pkg: &OoxmlPackage,
    walked: &WalkedParagraph,
    paragraph_id: NodeId,
    options: &LayoutOptions<'_>,
) -> Vec<ParagraphProofRun> {
    let metadata = PackageMetadata::from_package(pkg);
    let style_meta = collect_style_catalog_meta(pkg);
    let bibliography = read_bibliography_from_package(pkg);
    let settlement = FieldSettlementState::default();
    let page_info = ParagraphPageInfo {
        page_index: 0,
        display_page_number: 1,
        formatted_page_number: "1".to_owned(),
        section_index: 0,
        section_page_count: 1,
        page_number_format: NumberFormat::Decimal,
        chapter_prefix: None,
    };
    let mut seq_counters = BTreeMap::new();
    let mut field_runtime = FieldEvalRuntime::default();
    let mut extra_tc = Vec::new();
    let mut extra_xe = Vec::new();
    let mut extra_seq = Vec::new();
    let mut extra_citations = Vec::new();
    let mut eval_ctx = FieldEvalCtx {
        metadata: &metadata,
        settlement: &settlement,
        page_info: &page_info,
        current_paragraph_id: Some(paragraph_id),
        document_filename: options.document_filename,
        reference_datetime: options.reference_datetime,
        field_overrides: &options.field_overrides,
        style_aliases: &style_meta.aliases,
        is_pass_two: true,
        seq_counters: &mut seq_counters,
        extra_tc_entries: &mut extra_tc,
        extra_xe_entries: &mut extra_xe,
        extra_seq_entries: &mut extra_seq,
        table_formula_results: None,
        bibliography: Some(&bibliography),
        extra_citation_tags: &mut extra_citations,
        user_identity: options.user_identity,
        user_address: options.user_address,
        package_byte_size: None,
        current_outline_level: None,
        mail_merge_preview: options.mail_merge_preview,
        runtime: &mut field_runtime,
    };
    resolve_paragraph_tokens(walked, &mut eval_ctx)
        .iter()
        .filter_map(proof_chunk_from_piece)
        .map(|chunk| ParagraphProofRun {
            text: chunk.text,
            lang: chunk.lang.as_deref().map(str::to_owned),
            no_proof: chunk.no_proof,
            utf16_start: chunk.logical_utf16_start,
            utf16_len: chunk.logical_utf16_len,
        })
        .collect()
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

pub(crate) fn build_pending_items_for_blocks(
    blocks: &[StoryBlock],
    section_index: usize,
    opts: StoryFragmentOpts<'_>,
    env: &mut FlowBuildContext<'_>,
) -> Result<Vec<PendingSectionItem>, LayoutError> {
    build_pending_items_with_depth(blocks, section_index, opts, env, 0)
}

fn build_pending_items_with_depth(
    blocks: &[StoryBlock],
    section_index: usize,
    opts: StoryFragmentOpts<'_>,
    env: &mut FlowBuildContext<'_>,
    textbox_depth: usize,
) -> Result<Vec<PendingSectionItem>, LayoutError> {
    if blocks.is_empty() {
        return Ok(Vec::new());
    }
    let mut open_comments = Vec::new();
    let prewalked = prewalk_story_slice_blocks(
        env.read.pkg,
        opts.part_id,
        env.read.cascade,
        blocks,
        (
            env.read.options,
            env.read.markup_catalog,
            &mut open_comments,
        ),
    );
    let mut numbering =
        NumberingResolver::from_package(env.read.pkg, env.read.compat, env.read.cascade);
    let mut seq_counters: BTreeMap<String, u32> = BTreeMap::new();
    let mut field_runtime = FieldEvalRuntime {
        set_variables: opts.settlement.set_variables.clone(),
        ..Default::default()
    };
    let mut items = Vec::with_capacity(prewalked.len());
    let sec_spec = SectionSpec::single_col_for_fragment(opts.col_width);
    let container_v_mode = opts.vertical_mode;

    for (blk_idx, blk) in prewalked.iter().enumerate() {
        match blk {
            PrewalkedBlock::Paragraph(pre) => {
                let marker = advance_paragraph_marker(&pre.para_style, &mut numbering);
                let mut extra_tc = Vec::new();
                let mut extra_xe = Vec::new();
                let mut extra_seq = Vec::new();
                let mut extra_citations = Vec::new();
                let mut eval_ctx = FieldEvalCtx {
                    metadata: env.read.metadata,
                    settlement: opts.settlement,
                    page_info: opts.page_info,
                    current_paragraph_id: Some(pre.story.element.id),
                    document_filename: env.read.options.document_filename,
                    reference_datetime: env.read.options.reference_datetime,
                    field_overrides: &env.read.options.field_overrides,
                    style_aliases: &env.read.style_meta.aliases,
                    is_pass_two: opts.is_pass_two,
                    seq_counters: &mut seq_counters,
                    extra_tc_entries: &mut extra_tc,
                    extra_xe_entries: &mut extra_xe,
                    extra_seq_entries: &mut extra_seq,
                    table_formula_results: None,
                    bibliography: Some(env.read.bibliography),
                    extra_citation_tags: &mut extra_citations,
                    user_identity: env.read.options.user_identity,
                    user_address: env.read.options.user_address,
                    package_byte_size: env.read.package_byte_size,
                    current_outline_level: pre.outline_level,
                    mail_merge_preview: env.read.options.mail_merge_preview,
                    runtime: &mut field_runtime,
                };
                let (mut pieces, citation_positions) =
                    resolve_paragraph_tokens_with_citation_positions(&pre.walked, &mut eval_ctx);
                let extra_ta = std::mem::take(&mut field_runtime.extra_ta_entries);
                let self_stat_words = std::mem::take(&mut field_runtime.self_stat_words);
                let self_stat_chars = std::mem::take(&mut field_runtime.self_stat_chars);
                let scaled_pre;
                let eff_pre = if (opts.font_scale - 1.0).abs() > 1e-4
                    || opts.ln_spc_reduction.abs() > 1e-4
                {
                    let mut p = (**pre).clone();
                    scale_para_for_autofit(&mut p.para_style, opts.font_scale, opts.ln_spc_reduction);
                    scale_pieces_font_size(&mut pieces, opts.font_scale);
                    scaled_pre = p;
                    &scaled_pre
                } else {
                    pre.as_ref()
                };
                let drop_cap_body_line_h_pt = drop_cap_ref_body_line_h(
                    &eff_pre.para_style,
                    prewalked.get(blk_idx + 1),
                    env.read.measurer,
                    None,
                );
                let built = build_paragraph_lines(BuildParagraphInput {
                    pre: eff_pre,
                    pieces: &pieces,
                    marker: marker.as_ref(),
                    tc_entries: extra_tc,
                    xe_entries: extra_xe,
                    seq_entries: extra_seq,
                    ta_entries: extra_ta,
                    self_stat_words,
                    self_stat_chars,
                    citation_positions,
                    col_width: opts.col_width,
                    cascade: env.read.cascade,
                    compat: env.read.compat,
                    measurer: env.read.measurer,
                    style_meta: env.read.style_meta,
                    in_table_cell: false,
                    grid_pitch_pt: None,
                    char_grid: CharGridSpec::default(),
                    note_marks: opts.note_ctx.note_marks,
                    active_note_id: opts.note_ctx.active_note_id,
                    read_env: Some(env.read),
                    page_info: Some(opts.page_info),
                    settlement: opts.settlement,
                    is_pass_two: opts.is_pass_two,
                    no_wrap: false,
                    vertical_mode: container_v_mode,
                    textbox_depth,
                    drop_cap_body_line_h_pt,
                    first_line_start_override: None,
                    anchor_rel_bounds: None,
                })?;
                env.proof_chunks
                    .push((pre.story.element.id, built.proof_chunks.clone()));
                env.proof_chunks
                    .extend(built.tbx_proof_chunks.iter().cloned());
                if let Some(map) = env.comment_spans.as_deref_mut() {
                    built.collect_comment_spans(map);
                }
                items.push(PendingSectionItem::Paragraph {
                    section_index,
                    para: Arc::new(built),
                });
            }
            PrewalkedBlock::Table(story_tbl) => {
                let mut services = TablePassServices {
                    pkg: env.read.pkg,
                    compat: env.read.compat,
                    cascade: env.read.cascade,
                    metadata: env.read.metadata,
                    measurer: env.read.measurer,
                    options: env.read.options,
                    markup_catalog: env.read.markup_catalog,
                    style_meta: env.read.style_meta,
                    theme: env.read.theme,
                    bibliography: env.read.bibliography,
                    hyphenation: env.read.hyphenation,
                    hyphenators: env.read.hyphenators,
                    package_byte_size: env.read.package_byte_size,
                    prev_settlement: opts.settlement,
                    note_marks: opts.note_ctx.note_marks,
                    active_note_id: opts.note_ctx.active_note_id,
                    is_pass_two: opts.is_pass_two,
                    section_index,
                    section_spec: &sec_spec,
                    numbering: &mut numbering,
                    seq_counters: &mut seq_counters,
                    field_runtime: &mut field_runtime,
                    proof_chunks: env.proof_chunks,
                };
                if let Some(prepared) =
                    prepare_table_for_pass(story_tbl, opts.col_width, 0, &mut services)?
                {
                    if let Some(map) = env.comment_spans.as_deref_mut() {
                        prepared.collect_comment_spans(map);
                    }
                    items.push(PendingSectionItem::Table {
                        section_index,
                        table: Arc::new(prepared),
                    });
                }
            }
            PrewalkedBlock::SubDocument(subdoc) => {
                items.push(PendingSectionItem::SubDocument {
                    section_index,
                    subdoc: Arc::clone(subdoc),
                });
            }
        }
    }
    Ok(items)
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

fn scale_para_for_autofit(
    para: &mut ResolvedParagraphStyle,
    font_scale: f32,
    ln_spc_reduction: f32,
) {
    let fs = font_scale.clamp(0.05, 2.0);
    let sp_mult = (1.0 - f64::from(ln_spc_reduction)).clamp(0.05, 1.0);
    para.default_run_style.font_size_pt =
        (para.default_run_style.font_size_pt * fs).clamp(1.0, 400.0);
    para.space_before_pt *= f64::from(fs);
    para.space_after_pt *= f64::from(fs);
    match para.line_spacing.rule {
        LineSpacingRule::Auto => {
            para.line_spacing.value = (para.line_spacing.value * sp_mult).max(24.0);
        }
        LineSpacingRule::Exact | LineSpacingRule::AtLeast => {
            para.line_spacing.value =
                (para.line_spacing.value * f64::from(fs) * sp_mult).max(1.0);
        }
    }
}

fn scale_pieces_font_size(pieces: &mut [ResolvedInlinePiece], font_scale: f32) {
    let fs = font_scale.clamp(0.05, 2.0);
    for piece in pieces {
        let style = match piece {
            ResolvedInlinePiece::Text { style, .. }
            | ResolvedInlinePiece::Hidden { style, .. }
            | ResolvedInlinePiece::Tab { style, .. }
            | ResolvedInlinePiece::Break { style, .. }
            | ResolvedInlinePiece::SoftHyphen { style, .. }
            | ResolvedInlinePiece::Drawing { style, .. }
            | ResolvedInlinePiece::Math { style, .. }
            | ResolvedInlinePiece::AttachmentCard { style, .. }
            | ResolvedInlinePiece::Ruby { style, .. }
            | ResolvedInlinePiece::NoteReference { style, .. }
            | ResolvedInlinePiece::NoteSeparator { style, .. }
            | ResolvedInlinePiece::BidiControl { style, .. }
            | ResolvedInlinePiece::Barcode { style, .. } => style,
        };
        style.font_size_pt = (style.font_size_pt * fs).clamp(1.0, 400.0);
    }
}

/// Header/footer unbounded story layout output, including flow blocks and floating anchors.
pub(crate) struct HfUnboundedStoryResult {
    pub(crate) blocks: Vec<BlockBox>,
    pub(crate) height_pt: f64,
    pub(crate) frame_anchors: Vec<FrameAnchorEntry>,
    pub(crate) float_tables: Vec<HfFloatingTableEntry>,
}

/// Evaluates and lays out header/footer story blocks, preserving `w:framePr` and floating-table anchors.
pub(crate) fn layout_story_blocks_unbounded_with_frames(
    blocks: &[StoryBlock],
    opts: StoryFragmentOpts<'_>,
    env: &mut FlowBuildContext<'_>,
    frame_geom: HfFramePageGeom,
) -> Result<HfUnboundedStoryResult, LayoutError> {
    let out = layout_story_blocks_unbounded_with_depth(blocks, opts, env, 0, Some(frame_geom))?;
    Ok(HfUnboundedStoryResult {
        blocks: out.blocks,
        height_pt: out.height_pt,
        frame_anchors: out.frame_anchors,
        float_tables: out.float_tables,
    })
}

fn layout_story_blocks_unbounded_with_depth(
    blocks: &[StoryBlock],
    opts: StoryFragmentOpts<'_>,
    env: &mut FlowBuildContext<'_>,
    textbox_depth: usize,
    frame_geom: Option<HfFramePageGeom>,
) -> Result<UnboundedStoryResult, LayoutError> {
    if blocks.is_empty() {
        return Ok(UnboundedStoryResult {
            blocks: Vec::new(),
            height_pt: 0.0,
            cited_tags: Vec::new(),
            frame_anchors: Vec::new(),
            float_tables: Vec::new(),
        });
    }
    let col_width = opts.col_width;
    let container_v_mode = opts.vertical_mode;
    let items = build_pending_items_with_depth(blocks, 0, opts, env, textbox_depth)?;
    let mut sec_spec = SectionSpec::single_col_for_fragment(col_width);
    if container_v_mode.is_vertical_flow() {
        sec_spec.text_direction = match container_v_mode {
            VerticalLayoutMode::VerticalUax50Rl | VerticalLayoutMode::StackedUprightRl => {
                TextDirection::TbRl
            }
            VerticalLayoutMode::VerticalRotatedCwRl => TextDirection::TbRlV,
            VerticalLayoutMode::VerticalRotatedCcwLr => TextDirection::BtLr,
            _ => TextDirection::TbLrV,
        };
        sec_spec.width_pt = 100_000.0;
        sec_spec.height_pt = col_width.max(18.0);
        if let Some(col0) = sec_spec.columns.first_mut() {
            col0.width_pt = 100_000.0;
        }
    } else {
        sec_spec.height_pt = 100_000.0;
    }
    let fixed_spacing = env
        .read
        .compat
        .applies(CompatibilityRule::FixedParagraphSpacing);
    let mut v_pages = vec![ActiveColumnPage::new_virtual(sec_spec.clone())];
    let mut dummy_sec_page = 0usize;
    let mut dummy_page_num = 1u32;
    let mut local_settlement = FieldSettlementState::default();
    let mut frame_anchors = Vec::new();
    let mut float_tables = Vec::new();
    let mut idx = 0usize;
    while idx < items.len() {
        if let Some(geom) = frame_geom
            && let Some(group_end) = hf_frame_group_end(&items, idx)
        {
            let flow_cursor_y = v_pages.last().map_or(0.0, |ap| ap.cursor_y);
            place_hf_frame_group(
                &items[idx..group_end],
                geom,
                col_width,
                flow_cursor_y,
                fixed_spacing,
                env.read.compat,
                &mut local_settlement,
                &mut frame_anchors,
            )?;
            idx = group_end;
            continue;
        }
        match &items[idx] {
            PendingSectionItem::Paragraph { para: p, .. } => {
                let next_p = items.get(idx + 1).and_then(|n| match n {
                    PendingSectionItem::Paragraph { para, .. } => Some(para.as_ref()),
                    PendingSectionItem::Table { .. } | PendingSectionItem::SubDocument { .. } => {
                        None
                    }
                });
                place_paragraph_across_pages(
                    &mut v_pages,
                    PaginationCursor {
                        sec_spec: &sec_spec,
                        sec_idx: 0,
                        sec_page_idx: &mut dummy_sec_page,
                        page_num_counter: &mut dummy_page_num,
                        fixed_spacing,
                        collect_tc: false,
                        oracle: None,
                        virtual_unbounded: true,
                    },
                    p,
                    next_p,
                    false,
                    &mut local_settlement,
                )?;
            }
            PendingSectionItem::Table { table, .. } => {
                if let Some(geom) = frame_geom
                    && table.is_floating()
                {
                    let flow_cursor_y = v_pages.last().map_or(0.0, |ap| ap.cursor_y);
                    float_tables.extend(place_hf_floating_table(
                        table,
                        geom,
                        col_width,
                        flow_cursor_y,
                        fixed_spacing,
                        env.read.compat,
                        &mut local_settlement,
                    )?);
                    idx += 1;
                    continue;
                }
                if let Some(ap) = v_pages.last_mut() {
                    ap.drop_cap_pair_active = false;
                    if let Some(clear_y) = ap.drop_cap_min_clear_y.take() {
                        ap.cursor_y = ap.cursor_y.max(clear_y);
                    }
                }
                paginate_table_across_pages(
                    &mut v_pages,
                    PaginationCursor {
                        sec_spec: &sec_spec,
                        sec_idx: 0,
                        sec_page_idx: &mut dummy_sec_page,
                        page_num_counter: &mut dummy_page_num,
                        fixed_spacing,
                        collect_tc: false,
                        oracle: None,
                        virtual_unbounded: true,
                    },
                    table,
                    env.read.compat,
                    &mut local_settlement,
                )?;
            }
            PendingSectionItem::SubDocument { subdoc, .. } => {
                paginate_subdocument_item(
                    &mut v_pages,
                    PaginationCursor {
                        sec_spec: &sec_spec,
                        sec_idx: 0,
                        sec_page_idx: &mut dummy_sec_page,
                        page_num_counter: &mut dummy_page_num,
                        fixed_spacing,
                        collect_tc: false,
                        oracle: None,
                        virtual_unbounded: true,
                    },
                    subdoc,
                    env.read.compat,
                )?;
            }
        }
        idx += 1;
    }
    let mut blks = v_pages
        .into_iter()
        .next()
        .map(|mut ap| std::mem::take(&mut ap.col_blocks[0]))
        .unwrap_or_default();
    if container_v_mode.is_vertical_flow() && container_v_mode.stacks_right_to_left() {
        let min_x = blks
            .iter()
            .map(|b| b.rect().x0)
            .fold(f64::INFINITY, f64::min);
        if min_x.is_finite() {
            crate::section::shift_blocks_xy(&mut blks, -min_x, 0.0);
        }
    }
    let total_h = blks.iter().map(|b| b.rect().y1).fold(0.0_f64, f64::max);
    Ok(UnboundedStoryResult {
        blocks: blks,
        height_pt: total_h,
        cited_tags: local_settlement.cited_tags,
        frame_anchors,
        float_tables,
    })
}

fn place_hf_floating_table(
    table: &PreparedTable,
    geom: HfFramePageGeom,
    col_width: f64,
    flow_cursor_y: f64,
    fixed_spacing: bool,
    compat: &CompatibilityProfile,
    settlement: &mut FieldSettlementState,
) -> Result<Vec<HfFloatingTableEntry>, LayoutError> {
    if !table.is_floating() {
        return Ok(Vec::new());
    }
    let mut spec = SectionSpec::single_col_for_fragment(col_width);
    spec.width_pt = geom.page_width_pt;
    spec.height_pt = geom.page_height_pt;
    spec.margin_left_pt = geom.eff_left_pt;
    spec.margin_right_pt = geom.eff_right_pt;
    spec.margin_top_pt = geom.margin_top_pt;
    spec.margin_bottom_pt = geom.margin_bottom_pt;
    let mut ap = ActiveColumnPage::new_virtual(spec.clone());
    ap.display_page_number = geom.display_page_number;
    ap.cursor_y = flow_cursor_y;
    let mut tbl_pages = vec![ap];
    let mut tbl_sec_page = 0usize;
    let mut tbl_page_num = geom.display_page_number;
    paginate_table_across_pages(
        &mut tbl_pages,
        PaginationCursor {
            sec_spec: &spec,
            sec_idx: 0,
            sec_page_idx: &mut tbl_sec_page,
            page_num_counter: &mut tbl_page_num,
            fixed_spacing,
            collect_tc: false,
            oracle: None,
            virtual_unbounded: true,
        },
        table,
        compat,
        settlement,
    )?;
    let v_anchor_is_text = table.is_float_vert_anchor_text();
    let mut out = Vec::new();
    for page in tbl_pages {
        for block in page.col_blocks.into_iter().flatten() {
            out.push(HfFloatingTableEntry {
                block,
                v_anchor_is_text,
            });
        }
    }
    Ok(out)
}

fn hf_frame_group_end(items: &[PendingSectionItem], start: usize) -> Option<usize> {
    let PendingSectionItem::Paragraph { para: first_p, .. } = &items[start] else {
        return None;
    };
    if first_p.para_style.drop_cap.is_some() {
        return None;
    }
    let fp = first_p.para_style.frame_pr()?;
    let mut end = start + 1;
    while end < items.len() {
        if let PendingSectionItem::Paragraph { para: np, .. } = &items[end]
            && np.para_style.drop_cap.is_none()
            && !np.para_style.page_break_before()
            && np.para_style.frame_pr() == Some(fp)
        {
            end += 1;
        } else {
            break;
        }
    }
    Some(end)
}

#[allow(clippy::too_many_arguments)]
fn place_hf_frame_group(
    group: &[PendingSectionItem],
    geom: HfFramePageGeom,
    col_width: f64,
    flow_cursor_y: f64,
    fixed_spacing: bool,
    compat: &CompatibilityProfile,
    settlement: &mut FieldSettlementState,
    out: &mut Vec<FrameAnchorEntry>,
) -> Result<(), LayoutError> {
    let PendingSectionItem::Paragraph { para: first_p, .. } = &group[0] else {
        return Ok(());
    };
    let Some(fp) = first_p.para_style.frame_pr() else {
        return Ok(());
    };
    let mut spec = SectionSpec::single_col_for_fragment(col_width);
    spec.width_pt = geom.page_width_pt;
    spec.height_pt = geom.page_height_pt;
    spec.margin_left_pt = geom.eff_left_pt;
    spec.margin_right_pt = geom.eff_right_pt;
    spec.margin_top_pt = geom.margin_top_pt;
    spec.margin_bottom_pt = geom.margin_bottom_pt;
    let mut ap = ActiveColumnPage::new_virtual(spec.clone());
    ap.display_page_number = geom.display_page_number;
    ap.cursor_y = flow_cursor_y;
    let mut frame_pages = vec![ap];
    let mut frame_sec_page = 0usize;
    let mut frame_page_num = geom.display_page_number;
    paginate_frame_pr_group(
        &mut frame_pages,
        PaginationCursor {
            sec_spec: &spec,
            sec_idx: 0,
            sec_page_idx: &mut frame_sec_page,
            page_num_counter: &mut frame_page_num,
            fixed_spacing,
            collect_tc: false,
            oracle: None,
            virtual_unbounded: true,
        },
        group,
        fp,
        compat,
        settlement,
    )?;
    for page in frame_pages {
        for placement in page.floating_anchors {
            out.push(FrameAnchorEntry {
                v_anchor: fp.v_anchor,
                placement,
            });
        }
    }
    Ok(())
}

struct BuildPassBlockState<'a> {
    numbering: &'a mut NumberingResolver,
    seq_counters: &'a mut BTreeMap<String, u32>,
    field_runtime: &'a mut FieldEvalRuntime,
    built_items: &'a mut Vec<PendingSectionItem>,
    proof_chunks: &'a mut Vec<(NodeId, Vec<ProofChunkSpec>)>,
}

fn build_single_pass_block(
    pass: &LayoutPassContext<'_>,
    sec: &PrewalkedSection,
    sec_col_width: f64,
    blk: &PrewalkedBlock,
    next_blk: Option<&PrewalkedBlock>,
    state: &mut BuildPassBlockState<'_>,
    mut hooks: Option<&mut crate::incremental::IncrementalRunHooks<'_>>,
) -> Result<(), LayoutError> {
    if let Some(h) = hooks.as_deref_mut()
        && !matches!(
            state.built_items.last(),
            Some(PendingSectionItem::Paragraph { para: prev_p, .. })
                if prev_p.para_style.has_spec_vanish_mark()
        )
        && let Some(reused) = h.try_reuse_built_item(crate::incremental::BuiltItemQueryArgs {
            section_index: sec.section_index,
            col_width: sec_col_width,
            grid_pitch_pt: sec.spec.grid_pitch_pt,
            blk,
            numbering: state.numbering,
            seq_counters: state.seq_counters,
            field_runtime: state.field_runtime,
            pass,
        })
    {
        if let Some(num_snap) = reused.post_numbering {
            state.numbering.restore(num_snap);
        }
        if let Some(seq_map) = reused.post_seq_counters {
            *state.seq_counters = seq_map;
        }
        if let Some(rt) = reused.post_field_runtime {
            *state.field_runtime = rt;
        }
        state.proof_chunks.extend(reused.proof_chunks);
        state.built_items.push(reused.item);
        return Ok(());
    }

    let pre_num_snap = hooks.as_ref().map(|_| state.numbering.snapshot());
    let pre_seq_snap = hooks.as_ref().map(|_| state.seq_counters.clone());
    let pre_rt_snap = hooks.as_ref().map(|_| state.field_runtime.clone());
    let chunks_start = state.proof_chunks.len();

    let built_item = match blk {
        PrewalkedBlock::Paragraph(pre) => {
            let marker = advance_paragraph_marker(&pre.para_style, state.numbering);
            let page_info = default_page_info(
                pass.prev_settlement,
                pre.story.element.id,
                &sec.spec,
                sec.section_index,
            );
            let mut extra_tc = Vec::new();
            let mut extra_xe = Vec::new();
            let mut extra_seq = Vec::new();
            let mut extra_citations = Vec::new();
            let mut eval_ctx = FieldEvalCtx {
                metadata: pass.read.metadata,
                settlement: pass.prev_settlement,
                page_info: &page_info,
                current_paragraph_id: Some(pre.story.element.id),
                document_filename: pass.read.options.document_filename,
                reference_datetime: pass.read.options.reference_datetime,
                field_overrides: &pass.read.options.field_overrides,
                style_aliases: &pass.read.style_meta.aliases,
                is_pass_two: pass.is_pass_two,
                seq_counters: state.seq_counters,
                extra_tc_entries: &mut extra_tc,
                extra_xe_entries: &mut extra_xe,
                extra_seq_entries: &mut extra_seq,
                table_formula_results: None,
                bibliography: Some(pass.read.bibliography),
                extra_citation_tags: &mut extra_citations,
                user_identity: pass.read.options.user_identity,
                user_address: pass.read.options.user_address,
                package_byte_size: pass.read.package_byte_size,
                current_outline_level: pre.outline_level,
                mail_merge_preview: pass.read.options.mail_merge_preview,
                runtime: state.field_runtime,
            };
            let (pieces, citation_positions) =
                resolve_paragraph_tokens_with_citation_positions(&pre.walked, &mut eval_ctx);
            let extra_ta = std::mem::take(&mut state.field_runtime.extra_ta_entries);
            let self_stat_words = std::mem::take(&mut state.field_runtime.self_stat_words);
            let self_stat_chars = std::mem::take(&mut state.field_runtime.self_stat_chars);
            let drop_cap_body_line_h_pt = drop_cap_ref_body_line_h(
                &pre.para_style,
                next_blk,
                pass.read.measurer,
                sec.spec.grid_pitch_pt,
            );
            let eff_v_mode = if pre.para_style.has_explicit_text_direction() {
                pre.para_style.text_direction().to_layout_mode()
            } else {
                sec.spec.text_direction.to_layout_mode()
            };
            let para_col_width = if eff_v_mode.is_vertical_flow() {
                sec.spec.content_height_pt()
            } else {
                pre.para_style
                    .frame_pr()
                    .and_then(|fp| fp.width_pt)
                    .map_or(sec_col_width, |w| w.clamp(18.0, 2000.0))
            };
            let first_line_start_override = match state.built_items.last() {
                Some(PendingSectionItem::Paragraph { para: prev_p, .. })
                    if prev_p.para_style.has_spec_vanish_mark()
                        && !prev_p.vertical_mode.is_vertical_flow()
                        && !eff_v_mode.is_vertical_flow()
                        && pre.para_style.drop_cap.is_none() =>
                {
                    prev_p.lines.last().and_then(|l| {
                        (!l.ended_by_manual_break
                            && !l.ended_by_page_break
                            && l.rect.x1 + 2.0 < para_col_width)
                            .then_some(l.rect.x1)
                    })
                }
                _ => None,
            };
            let built = Arc::new(build_paragraph_lines(BuildParagraphInput {
                pre,
                pieces: &pieces,
                marker: marker.as_ref(),
                tc_entries: extra_tc,
                xe_entries: extra_xe,
                seq_entries: extra_seq,
                ta_entries: extra_ta,
                self_stat_words,
                self_stat_chars,
                citation_positions,
                col_width: para_col_width,
                cascade: pass.read.cascade,
                compat: pass.read.compat,
                measurer: pass.read.measurer,
                style_meta: pass.read.style_meta,
                in_table_cell: false,
                grid_pitch_pt: sec.spec.grid_pitch_pt,
                char_grid: sec.spec.char_grid_spec(),
                note_marks: Some(pass.note_marks),
                active_note_id: None,
                read_env: Some(pass.read),
                textbox_depth: 0,
                drop_cap_body_line_h_pt,
                page_info: Some(&page_info),
                settlement: pass.prev_settlement,
                is_pass_two: pass.is_pass_two,
                no_wrap: false,
                vertical_mode: eff_v_mode,
                first_line_start_override,
                anchor_rel_bounds: Some(sec.spec.page_and_margin_rects()),
            })?);
            state
                .proof_chunks
                .push((pre.story.element.id, built.proof_chunks.clone()));
            state
                .proof_chunks
                .extend(built.tbx_proof_chunks.iter().cloned());
            Some(PendingSectionItem::Paragraph {
                section_index: sec.section_index,
                para: built,
            })
        }
        PrewalkedBlock::Table(story_tbl) => {
            let mut services = TablePassServices {
                pkg: pass.read.pkg,
                compat: pass.read.compat,
                cascade: pass.read.cascade,
                metadata: pass.read.metadata,
                measurer: pass.read.measurer,
                options: pass.read.options,
                markup_catalog: pass.read.markup_catalog,
                style_meta: pass.read.style_meta,
                theme: pass.read.theme,
                bibliography: pass.read.bibliography,
                hyphenation: pass.read.hyphenation,
                hyphenators: pass.read.hyphenators,
                package_byte_size: pass.read.package_byte_size,
                prev_settlement: pass.prev_settlement,
                note_marks: Some(pass.note_marks),
                active_note_id: None,
                is_pass_two: pass.is_pass_two,
                section_index: sec.section_index,
                section_spec: &sec.spec,
                numbering: state.numbering,
                seq_counters: state.seq_counters,
                field_runtime: state.field_runtime,
                proof_chunks: state.proof_chunks,
            };
            prepare_table_for_pass(story_tbl, sec_col_width, 0, &mut services)?.map(|prepared| {
                PendingSectionItem::Table {
                    section_index: sec.section_index,
                    table: Arc::new(prepared),
                }
            })
        }
        PrewalkedBlock::SubDocument(subdoc) => Some(PendingSectionItem::SubDocument {
            section_index: sec.section_index,
            subdoc: Arc::clone(subdoc),
        }),
    };

    if let Some(item) = built_item {
        if let (Some(h), Some(p_num), Some(p_seq), Some(p_rt)) =
            (hooks, pre_num_snap, pre_seq_snap, pre_rt_snap)
        {
            h.record_built_item(crate::incremental::BuiltItemRecordArgs {
                section_index: sec.section_index,
                col_width: sec_col_width,
                grid_pitch_pt: sec.spec.grid_pitch_pt,
                block: blk,
                pre_numbering: p_num,
                pre_seq: p_seq,
                pre_field_runtime: p_rt,
                item: &item,
                added_proof_chunks: &state.proof_chunks[chunks_start..],
                post_numbering: state.numbering,
                post_seq: state.seq_counters,
                post_field_runtime: state.field_runtime,
                pass,
            });
        }
        state.built_items.push(item);
    }
    Ok(())
}

pub(crate) fn run_layout_pass(
    mut pass: LayoutPassContext<'_>,
    mut hooks: Option<&mut crate::incremental::IncrementalRunHooks<'_>>,
) -> Result<LayoutPassResult, LayoutError> {
    let mut numbering =
        NumberingResolver::from_package(pass.read.pkg, pass.read.compat, pass.read.cascade);
    let mut seq_counters: BTreeMap<String, u32> = BTreeMap::new();
    let mut field_runtime = FieldEvalRuntime::default();
    let mut built_items: Vec<PendingSectionItem> = Vec::new();
    let mut proof_chunks: Vec<(NodeId, Vec<ProofChunkSpec>)> = Vec::new();

    for sec in pass.sections {
        let sec_col_width = sec.spec.columns.first().map_or(468.0, |c| c.width_pt);
        let sec_tocs: Vec<&TocRegion> = pass
            .toc_regions
            .iter()
            .filter(|(s, _)| *s == sec.section_index)
            .map(|(_, r)| r)
            .collect();
        let sec_toas: Vec<&ToaRegion> = pass
            .toa_regions
            .iter()
            .filter(|(s, _)| *s == sec.section_index)
            .map(|(_, r)| r)
            .collect();

        let mut b_idx = 0usize;
        while b_idx < sec.blocks.len() {
            if let Some(toc_reg) = sec_tocs.iter().find(|r| r.start_para_idx == b_idx) {
                if let Some(PrewalkedBlock::Paragraph(anchor_para)) = sec.blocks.get(b_idx)
                    && pass.is_pass_two
                {
                    let region_end = toc_reg.end_para_idx.min(sec.blocks.len().saturating_sub(1));
                    let cached_styles = collect_cached_toc_style_overrides(
                        &sec.blocks[toc_reg.start_para_idx..=region_end],
                    );
                    let synths = build_synthesized_toc_paragraphs(
                        anchor_para,
                        &cached_styles,
                        &toc_reg.spec,
                        sec_col_width,
                        sec.spec.grid_pitch_pt,
                        &pass,
                    )?;
                    for s in synths {
                        let s_arc = Arc::new(s);
                        if let Some(h) = hooks.as_deref_mut() {
                            h.record_toc_synth_item(crate::incremental::TocSynthRecordArgs {
                                section_index: sec.section_index,
                                col_width: sec_col_width,
                                grid_pitch_pt: sec.spec.grid_pitch_pt,
                                anchor_para,
                                cached_styles: &cached_styles,
                                toc_spec: &toc_reg.spec,
                                pass: &pass,
                                built: &s_arc,
                            });
                        }
                        built_items.push(PendingSectionItem::Paragraph {
                            section_index: sec.section_index,
                            para: s_arc,
                        });
                    }
                }
                b_idx = toc_reg.end_para_idx + 1;
                continue;
            }
            if let Some(toa_reg) = sec_toas.iter().find(|r| r.start_para_idx == b_idx) {
                if let Some(PrewalkedBlock::Paragraph(anchor_para)) = sec.blocks.get(b_idx)
                    && pass.is_pass_two
                {
                    let region_end = toa_reg.end_para_idx.min(sec.blocks.len().saturating_sub(1));
                    let cached_styles = collect_cached_toc_style_overrides(
                        &sec.blocks[toa_reg.start_para_idx..=region_end],
                    );
                    let synths = build_synthesized_toa_paragraphs(
                        anchor_para,
                        &cached_styles,
                        &toa_reg.spec,
                        sec_col_width,
                        sec.spec.grid_pitch_pt,
                        &pass,
                    )?;
                    for s in synths {
                        let s_arc = Arc::new(s);
                        if let Some(h) = hooks.as_deref_mut() {
                            h.record_toa_synth_item(crate::incremental::ToaSynthRecordArgs {
                                section_index: sec.section_index,
                                col_width: sec_col_width,
                                grid_pitch_pt: sec.spec.grid_pitch_pt,
                                anchor_para,
                                cached_styles: &cached_styles,
                                toa_spec: &toa_reg.spec,
                                pass: &pass,
                                built: &s_arc,
                            });
                        }
                        built_items.push(PendingSectionItem::Paragraph {
                            section_index: sec.section_index,
                            para: s_arc,
                        });
                    }
                }
                b_idx = toa_reg.end_para_idx + 1;
                continue;
            }

            if let Some(blk) = sec.blocks.get(b_idx) {
                let mut state = BuildPassBlockState {
                    numbering: &mut numbering,
                    seq_counters: &mut seq_counters,
                    field_runtime: &mut field_runtime,
                    built_items: &mut built_items,
                    proof_chunks: &mut proof_chunks,
                };
                build_single_pass_block(
                    &pass,
                    sec,
                    sec_col_width,
                    blk,
                    sec.blocks.get(b_idx + 1),
                    &mut state,
                    hooks.as_deref_mut(),
                )?;
            }
            b_idx += 1;
        }
    }

    paginate_and_settle(
        &mut pass,
        built_items,
        seq_counters,
        field_runtime,
        proof_chunks,
        hooks,
    )
}

pub(crate) fn default_page_info(
    prev_settlement: &FieldSettlementState,
    para_id: NodeId,
    spec: &SectionSpec,
    section_index: usize,
) -> ParagraphPageInfo {
    prev_settlement
        .paragraph_pages
        .get(&para_id)
        .cloned()
        .unwrap_or_else(|| ParagraphPageInfo {
            page_index: 0,
            display_page_number: spec.pg_num_start.unwrap_or(1),
            formatted_page_number: format_number_or_picture(
                spec.pg_num_start.unwrap_or(1),
                spec.pg_num_fmt,
                None,
            ),
            section_index,
            section_page_count: 1,
            page_number_format: spec.pg_num_fmt,
            chapter_prefix: None,
        })
}

pub(crate) fn advance_paragraph_marker(
    para_style: &ResolvedParagraphStyle,
    numbering: &mut NumberingResolver,
) -> Option<ResolvedListItem> {
    let num_id = para_style.num_id.as_deref()?;
    let ilvl = para_style.ilvl.unwrap_or(0);
    numbering.advance_with_inherited(num_id, ilvl, &para_style.default_run_style)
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

fn collect_cached_toc_style_overrides(
    region_blocks: &[PrewalkedBlock],
) -> BTreeMap<String, CachedTocStyleOverride> {
    let mut out: BTreeMap<String, CachedTocStyleOverride> = BTreeMap::new();
    for blk in region_blocks {
        if let PrewalkedBlock::Paragraph(p) = blk
            && let Some(ref sid) = p.para_style.style_id
        {
            let key = sid.to_ascii_lowercase();
            let tabs = (!p.para_style.tab_stops.is_empty())
                .then(|| Arc::clone(&p.para_style.tab_stops));
            out.entry(key)
                .and_modify(|existing| {
                    if existing.tab_stops.is_none() && tabs.is_some() {
                        existing.tab_stops = tabs.clone();
                    }
                })
                .or_insert_with(|| CachedTocStyleOverride {
                    tab_stops: tabs,
                    default_run_style: p.para_style.mark_run_style().clone(),
                });
        }
    }
    out
}

/// Strips a case-insensitive caption label, optional chapter/sequence number, and separator
/// prefix from `text` when synthesizing or updating Table of Figures (`\a`) entries.
#[must_use]
pub fn strip_caption_label_and_number(text: &str, label: &str) -> String {
    let trimmed = text.trim();
    let label_trimmed = label.trim();
    if label_trimmed.is_empty() || trimmed.len() < label_trimmed.len() {
        return trimmed.to_owned();
    }
    let Some(prefix) = trimmed.get(..label_trimmed.len()) else {
        return trimmed.to_owned();
    };
    if !prefix.eq_ignore_ascii_case(label_trimmed) {
        return trimmed.to_owned();
    }
    let mut rest = trimmed[label_trimmed.len()..].trim_start();
    let bytes = rest.as_bytes();
    let mut idx = 0usize;
    let mut saw_digit = false;
    while idx < bytes.len() {
        let b = bytes[idx];
        if b.is_ascii_digit() {
            saw_digit = true;
            idx += 1;
        } else if saw_digit
            && matches!(b, b'-' | b'.')
            && bytes.get(idx + 1).is_some_and(u8::is_ascii_digit)
        {
            idx += 1;
        } else {
            break;
        }
    }
    if saw_digit {
        rest = &rest[idx..];
        rest = rest
            .trim_start()
            .trim_start_matches([':', '.', '-', '–', '—'])
            .trim_start();
    }
    if rest.is_empty() {
        trimmed.to_owned()
    } else {
        rest.to_owned()
    }
}

fn build_synthesized_toc_row(
    args: SynthTocRowArgs<'_>,
) -> Result<BuiltParagraphLines, LayoutError> {
    let style_lookup = args
        .pass
        .read
        .style_meta
        .aliases
        .get(&args.style_id.to_ascii_lowercase())
        .map(String::as_str);
    let mut p_style = args
        .pass
        .read
        .cascade
        .resolve_paragraph(style_lookup, None, None);

    if let Some(cached) = args.cached_styles.get(&args.style_id.to_ascii_lowercase()) {
        if let Some(ref cached_stops) = cached.tab_stops {
            p_style.tab_stops = Arc::clone(cached_stops);
        }
        p_style.default_run_style = cached.default_run_style.clone();
    }

    let max_right = (args.col_width - p_style.indent_right_pt).max(72.0);
    let mut stops = p_style.tab_stops.to_vec();
    for stop in &mut stops {
        if stop.alignment == TabStopAlignment::Right {
            stop.position_pt = stop.position_pt.min(max_right);
        }
    }
    if !args.omit_pg && !has_right_tab_stop(&stops) {
        stops.push(ResolvedTabStop {
            position_pt: max_right,
            alignment: TabStopAlignment::Right,
            leader: TabStopLeader::Dot,
        });
    }
    let number_prefix = args.number_prefix.filter(|s| !s.is_empty());
    if number_prefix.is_some() {
        let has_leading_left = stops.iter().any(|s| {
            matches!(s.alignment, TabStopAlignment::Left | TabStopAlignment::Num)
                && s.position_pt < max_right - 1.0
        });
        if !has_leading_left {
            let pos = if p_style.indent_hanging_pt > 0.0 {
                p_style.indent_left_pt
            } else {
                (p_style.indent_left_pt + 24.0)
                    .min((max_right - 24.0).max(p_style.indent_left_pt + 6.0))
            };
            stops.push(ResolvedTabStop {
                position_pt: pos,
                alignment: TabStopAlignment::Left,
                leader: TabStopLeader::None,
            });
        }
    } else if !args.omit_pg {
        stops.retain(|s| {
            matches!(
                s.alignment,
                TabStopAlignment::Right | TabStopAlignment::Bar | TabStopAlignment::Clear
            )
        });
    }
    stops.sort_by(|a, b| a.position_pt.total_cmp(&b.position_pt));
    p_style.tab_stops = Arc::from(stops);

    let link = if args.hyperlinked {
        args.bookmark.map(|bm| Arc::from(format!("#{bm}")))
    } else {
        None
    };
    let mut pieces = Vec::with_capacity(5);
    if let Some(num) = number_prefix {
        pieces.push(ResolvedInlinePiece::Text {
            node_id: args.anchor.story.element.id,
            text: num.to_owned(),
            utf16_start: 0,
            utf16_len: 0,
            style: p_style.default_run_style.clone(),
            hyperlink: link.clone(),
            kind: PositionedRunKind::FieldResult,
            no_proof: true,
            revision_decoration: None,
        });
        pieces.push(ResolvedInlinePiece::Tab {
            node_id: args.anchor.story.element.id,
            utf16_start: 0,
            utf16_len: 0,
            style: p_style.default_run_style.clone(),
            hyperlink: link.clone(),
            positional: None,
            revision_decoration: None,
        });
    }
    pieces.push(ResolvedInlinePiece::Text {
        node_id: args.anchor.story.element.id,
        text: args.title,
        utf16_start: 0,
        utf16_len: 0,
        style: p_style.default_run_style.clone(),
        hyperlink: link.clone(),
        kind: PositionedRunKind::FieldResult,
        no_proof: true,
        revision_decoration: None,
    });
    if !args.omit_pg {
        match args.entry_separator {
            None | Some("\t") => {
                pieces.push(ResolvedInlinePiece::Tab {
                    node_id: args.anchor.story.element.id,
                    utf16_start: 0,
                    utf16_len: 0,
                    style: p_style.default_run_style.clone(),
                    hyperlink: link.clone(),
                    positional: None,
                    revision_decoration: None,
                });
            }
            Some("") => {}
            Some(sep) => {
                pieces.push(ResolvedInlinePiece::Text {
                    node_id: args.anchor.story.element.id,
                    text: sep.to_owned(),
                    utf16_start: 0,
                    utf16_len: 0,
                    style: p_style.default_run_style.clone(),
                    hyperlink: link.clone(),
                    kind: PositionedRunKind::FieldResult,
                    no_proof: true,
                    revision_decoration: None,
                });
            }
        }
        let mut pg_style = p_style.default_run_style.clone();
        if args.page_bold {
            pg_style.set_bold(true);
        }
        if args.page_italic {
            pg_style.set_italic(true);
        }
        pieces.push(ResolvedInlinePiece::Text {
            node_id: args.anchor.story.element.id,
            text: args.page_number.to_owned(),
            utf16_start: 0,
            utf16_len: 0,
            style: pg_style,
            hyperlink: link,
            kind: PositionedRunKind::FieldResult,
            no_proof: true,
            revision_decoration: None,
        });
    }

    let synth_pre = PrewalkedParagraph {
        story: StoryParagraph {
            part_id: args.anchor.story.part_id.clone(),
            element: Arc::clone(&args.anchor.story.element),
            p_pr: None,
            sect_pr: None,
            enclosing_sdts: Vec::new(),
            enclosing_block_rev: None,
            block_allow_del_text: false,
            leading_block_bookmarks: Vec::new(),
            trailing_block_bookmark_ends: Vec::new(),
            mce_scope: args.anchor.story.mce_scope.clone(),
        },
        para_style: p_style,
        walked: WalkedParagraph::default(),
        outline_level: None,
    };
    let mut built = build_paragraph_lines(BuildParagraphInput {
        pre: &synth_pre,
        pieces: &pieces,
        marker: None,
        tc_entries: Vec::new(),
        xe_entries: Vec::new(),
        seq_entries: Vec::new(),
        ta_entries: Vec::new(),
        self_stat_words: 0,
        self_stat_chars: 0,
        citation_positions: Vec::new(),
        col_width: args.col_width,
        cascade: args.pass.read.cascade,
        compat: args.pass.read.compat,
        measurer: args.pass.read.measurer,
        style_meta: args.pass.read.style_meta,
        in_table_cell: false,
        grid_pitch_pt: args.grid_pitch_pt,
        char_grid: CharGridSpec::default(),
        note_marks: Some(args.pass.note_marks),
        active_note_id: None,
        read_env: Some(args.pass.read),
        textbox_depth: 0,
        drop_cap_body_line_h_pt: None,
        page_info: None,
        settlement: args.pass.prev_settlement,
        is_pass_two: args.pass.is_pass_two,
        no_wrap: false,
        vertical_mode: VerticalLayoutMode::Horizontal,
        first_line_start_override: None,
        anchor_rel_bounds: None,
    })?;
    built.is_toc_synthesized = true;
    Ok(built)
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

fn has_right_tab_stop(stops: &[ResolvedTabStop]) -> bool {
    stops.iter().any(|s| s.alignment == TabStopAlignment::Right)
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

fn drop_cap_ref_body_line_h(
    drop_style: &ResolvedParagraphStyle,
    next_blk: Option<&PrewalkedBlock>,
    measurer: &dyn TextMeasurer,
    grid_pitch_pt: Option<f64>,
) -> Option<f64> {
    drop_style.drop_cap.as_ref()?;
    let ref_style = match next_blk {
        Some(PrewalkedBlock::Paragraph(np)) if np.para_style.drop_cap.is_none() => &np.para_style,
        _ => drop_style,
    };
    let rs = &ref_style.default_run_style;
    let fam = rs.font_family.as_deref().unwrap_or(DEFAULT_FONT_FAMILY);
    let size = f64::from(rs.font_size_pt.max(1.0));
    let (asc_raw, desc_raw, gap_raw) = measurer.font_line_metrics(fam, size, rs.is_bold());
    let asc = if asc_raw > 0.0 { asc_raw } else { size * 0.8 };
    let desc = if desc_raw > 0.0 { desc_raw } else { size * 0.2 };
    let natural = (asc + desc + gap_raw.max(0.0)).max(1.0);
    let gp = if ref_style.line_spacing.rule == LineSpacingRule::Exact || !ref_style.snap_to_grid() {
        None
    } else {
        grid_pitch_pt
    };
    let (h, _) =
        apply_line_spacing_and_grid(&ref_style.line_spacing, natural, asc, desc, false, gp);
    Some(h)
}

fn normalize_drop_cap_style(
    base: &ResolvedParagraphStyle,
    dc: &DropCapLayoutSpec,
    target_total_h: f64,
    measurer: &dyn TextMeasurer,
) -> ResolvedParagraphStyle {
    let _ = dc;
    let mut out = base.clone();
    out.alignment = ParagraphAlignment::Left;
    out.indent_left_pt = 0.0;
    out.indent_right_pt = 0.0;
    out.indent_first_line_pt = 0.0;
    out.indent_hanging_pt = 0.0;
    out.space_before_pt = 0.0;
    out.space_after_pt = 0.0;
    out.line_spacing = LineSpacing::default();
    out.num_id = None;
    out.ilvl = None;
    out.borders = None;
    out.shading_color = None;
    out.shading_pattern = None;
    let fam = out
        .default_run_style
        .font_family
        .as_deref()
        .unwrap_or(DEFAULT_FONT_FAMILY);
    let scaled = scaled_drop_cap_pt(
        fam,
        out.default_run_style.is_bold(),
        target_total_h,
        measurer,
    );
    out.default_run_style.font_size_pt = scaled;
    out.default_run_style.extras_mut().font_size_cs_pt = Some(scaled);
    out
}

fn scaled_drop_cap_pt(
    family: &str,
    bold: bool,
    target_total_h: f64,
    measurer: &dyn TextMeasurer,
) -> f32 {
    let (u_asc, u_desc, u_lead) = measurer.font_line_metrics(family, 100.0, bold);
    let unit_h_per_pt = ((u_asc + u_desc + u_lead) / 100.0).max(0.05);
    ((target_total_h / unit_h_per_pt) as f32).clamp(1.0, 1000.0)
}

fn scale_drop_cap_pieces<'a>(
    pieces: &'a [ResolvedInlinePiece],
    target_total_h: Option<f64>,
    measurer: &dyn TextMeasurer,
) -> Cow<'a, [ResolvedInlinePiece]> {
    let Some(target_h) = target_total_h else {
        return Cow::Borrowed(pieces);
    };
    let mut cloned = pieces.to_vec();
    for piece in &mut cloned {
        match piece {
            ResolvedInlinePiece::Text { style, .. } | ResolvedInlinePiece::Hidden { style, .. } => {
                let fam = style.font_family.as_deref().unwrap_or(DEFAULT_FONT_FAMILY);
                let scaled = scaled_drop_cap_pt(fam, style.is_bold(), target_h, measurer);
                style.font_size_pt = scaled;
                style.extras_mut().font_size_cs_pt = Some(scaled);
            }
            _ => {}
        }
    }
    Cow::Owned(cloned)
}

fn merge_inline_and_tbx_citations(
    inline_positions: &[(usize, String)],
    tbx_positions: &[(usize, String)],
) -> Vec<String> {
    let mut merged = Vec::with_capacity(inline_positions.len() + tbx_positions.len());
    let mut i = 0usize;
    let mut t = 0usize;
    while i < inline_positions.len() || t < tbx_positions.len() {
        let take_inline = match (inline_positions.get(i), tbx_positions.get(t)) {
            (Some((ip, _)), Some((tp, _))) => *ip <= *tp,
            (Some(_), None) => true,
            (None, Some(_)) => false,
            (None, None) => break,
        };
        let tag = if take_inline {
            let tag = &inline_positions[i].1;
            i += 1;
            tag
        } else {
            let tag = &tbx_positions[t].1;
            t += 1;
            tag
        };
        if !merged.iter().any(|existing| existing == tag) {
            merged.push(tag.clone());
        }
    }
    merged
}

pub(crate) fn build_paragraph_lines(
    input: BuildParagraphInput<'_>,
) -> Result<BuiltParagraphLines, LayoutError> {
    let BuildParagraphInput {
        pre,
        pieces,
        marker,
        tc_entries,
        xe_entries,
        seq_entries,
        ta_entries,
        self_stat_words,
        self_stat_chars,
        citation_positions,
        col_width,
        cascade,
        compat,
        measurer,
        style_meta,
        in_table_cell,
        grid_pitch_pt,
        char_grid,
        note_marks,
        active_note_id,
        read_env,
        textbox_depth,
        drop_cap_body_line_h_pt,
        page_info,
        settlement,
        is_pass_two,
        no_wrap,
        vertical_mode: input_vertical_mode,
        first_line_start_override,
        anchor_rel_bounds,
    } = input;
    let base_para_style = effective_para_style_with_marker(&pre.para_style, marker);
    let vertical_mode = if base_para_style.has_explicit_text_direction() {
        base_para_style.text_direction().to_layout_mode()
    } else {
        input_vertical_mode
    };
    let drop_cap_target_h = base_para_style.drop_cap.as_ref().map(|dc| {
        let ref_h = drop_cap_body_line_h_pt.unwrap_or_else(|| {
            compute_empty_line_metrics(&base_para_style, compat, measurer, grid_pitch_pt).0
        });
        f64::from(dc.lines) * ref_h
    });
    let mut para_style = match (base_para_style.drop_cap.as_ref(), drop_cap_target_h) {
        (Some(dc), Some(target_h)) => {
            normalize_drop_cap_style(&base_para_style, dc, target_h, measurer)
        }
        _ => base_para_style,
    };
    let char_indent_unit = char_grid.char_indent_unit_pt(
        f64::from(para_style.default_run_style.font_size_pt),
        cascade.default_ea_font_size_pt(),
    );
    para_style.apply_char_unit_indents(char_indent_unit);
    let is_rtl = para_style.bidi();
    let part_id = pre.story.part_id.clone();
    let paragraph_id = pre.story.element.id;

    let mut atoms = Vec::new();
    let mut floating_anchors = Vec::new();
    let mut visible_text = String::new();
    let mut proof_chunks = Vec::new();
    let mut tbx_proof_chunks: Vec<(NodeId, Vec<ProofChunkSpec>)> = Vec::new();
    let mut tbx_comment_map: BTreeMap<(PartId, NodeId), Vec<ParaCommentSpan>> = BTreeMap::new();
    let default_page_info = ParagraphPageInfo {
        page_index: 0,
        display_page_number: 1,
        formatted_page_number: "1".to_owned(),
        section_index: 0,
        section_page_count: 1,
        page_number_format: NumberFormat::Decimal,
        chapter_prefix: None,
    };
    let effective_page_info = page_info.unwrap_or(&default_page_info);
    let active_piece_idx = std::cell::Cell::new(0usize);
    let mut tbx_citation_tags: Vec<(usize, String)> = Vec::new();
    let mut layout_tbx = |txbx_content: &OoxmlElement,
                          params: crate::drawing::TextboxLayoutParams|
     -> Vec<BlockBox> {
        let Some(env_read) = read_env else {
            return Vec::new();
        };
        let (story_blocks, _) = walk_story_blocks_for_mode(
            &part_id,
            txbx_content,
            env_read.options.markup_mode,
            &env_read.options.markup_filter,
        );
        let collect_comments = env_read.collect_comments_active();
        let mut flow_ctx = FlowBuildContext {
            read: env_read,
            proof_chunks: &mut tbx_proof_chunks,
            comment_spans: collect_comments.then_some(&mut tbx_comment_map),
        };
        match layout_story_blocks_unbounded_with_depth(
            &story_blocks,
            StoryFragmentOpts {
                part_id: &part_id,
                col_width: params.inner_w,
                page_info: effective_page_info,
                settlement,
                is_pass_two,
                note_ctx: NoteMarkContext::default(),
                vertical_mode: params.vert_mode,
                font_scale: params.font_scale,
                ln_spc_reduction: params.ln_spc_reduction,
            },
            &mut flow_ctx,
            params.next_depth,
            None,
        ) {
                Ok(out) => {
                    let piece_idx = active_piece_idx.get();
                    for tag in out.cited_tags {
                        tbx_citation_tags.push((piece_idx, tag));
                    }
                    out.blocks
                }
                Err(_) => Vec::new(),
            }
        };

    {
        let ea_env = EaLayoutEnv {
            part_id: &part_id,
            paragraph_id,
            compat,
            measurer,
            vertical_mode,
            is_rtl,
        };
        let web_layout =
            read_env.is_some_and(|r| r.options.view_mode == DocumentViewMode::WebLayout);
        let mut push_ctx = AtomPushCtx {
            part_id: &part_id,
            paragraph_id,
            measurer,
            read_env,
            textbox_depth,
            layout_tbx: Some(&mut layout_tbx),
            floating_anchors: &mut floating_anchors,
            atoms: &mut atoms,
            visible_text: &mut visible_text,
            proof_chunks: &mut proof_chunks,
            web_layout,
            ea_env: &ea_env,
            anchor_rel_bounds,
        };
        let scaled_pieces = scale_drop_cap_pieces(pieces, drop_cap_target_h, measurer);
        for (piece_idx, piece) in scaled_pieces.as_ref().iter().enumerate() {
            active_piece_idx.set(piece_idx);
            push_piece_as_atom(piece, &mut push_ctx)?;
        }
        group_ea_ornament_atoms(&mut atoms, &ea_env)?;
    }
    let citation_tags = merge_inline_and_tbx_citations(&citation_positions, &tbx_citation_tags);

    let tbx_comment_spans: Vec<_> = tbx_comment_map.into_iter().collect();

    let only_page_break = is_only_page_break(&atoms);

    let para_has_cjk = atoms.iter().any(|atom| match atom {
        LineAtom::Text(t) => t.text.chars().any(|c| is_east_asian_script(c.script())),
        _ => false,
    });

    let markup_mode = read_env.map_or(MarkupViewMode::NoMarkup, |r| r.options.markup_mode);
    let has_explicit_jc = effective_p_pr_for_mode(pre.story.p_pr.as_deref(), markup_mode)
        .is_some_and(|ppr| find_wml_child(ppr, "jc").is_some());
    let display_math_align = if has_explicit_jc {
        None
    } else {
        atoms.iter().find_map(|atom| match atom {
            LineAtom::Math(m) if m.is_display => Some(m.align),
            _ => None,
        })
    };

    let heading_level = resolve_heading_level(pre, &para_style, style_meta);
    let effective_grid_pitch = if para_style.drop_cap.is_some() {
        None
    } else {
        effective_doc_grid_pitch(&para_style, grid_pitch_pt, in_table_cell, compat)
    };
    let (mut empty_h, mut empty_asc) =
        compute_empty_line_metrics(&para_style, compat, measurer, effective_grid_pitch);
    if para_style.has_spec_vanish_mark() {
        para_style.space_after_pt = 0.0;
        if atoms.is_empty() {
            empty_h = 0.0;
            empty_asc = 0.0;
        }
    }
    let char_grid_pitch_pt = char_grid.char_pitch_pt(cascade.default_ea_font_size_pt());
    let empty_caret_x_rel =
        compute_empty_caret_x_rel(&para_style, col_width, char_grid_pitch_pt);

    let has_section_break = pre.story.sect_pr.is_some();
    let paragraph_composer = read_env
        .and_then(|r| r.options.paragraph_composer)
        .unwrap_or_else(|| compat.paragraph_composer());
    let hyphenation = read_env.map_or_else(HyphenationSettings::default, |r| r.hyphenation);
    let hyphenators = match read_env {
        Some(r) => r.hyphenators,
        None => bundled_hyphenator_registry(),
    };
    let line_ctx = LineBuildCtx {
        part_id: &part_id,
        paragraph_id,
        para_style: &para_style,
        marker,
        col_width,
        default_tab_stop_pt: cascade.default_tab_stop_pt(),
        compat,
        measurer,
        empty_ascent_pt: empty_asc,
        empty_height_pt: empty_h,
        para_has_cjk,
        grid_pitch_pt: effective_grid_pitch,
        char_grid,
        default_ea_font_size_pt: cascade.default_ea_font_size_pt(),
        kinsoku_settings: cascade.kinsoku_settings(),
        default_ea_lang: cascade.default_east_asia_lang(),
        note_marks,
        active_note_id,
        display_math_align,
        change_markers: &pre.walked.change_markers,
        ppr_change_author: pre.walked.ppr_change_author,
        has_section_break,
        no_wrap,
        vertical_mode,
        paragraph_composer,
        hyphenation,
        hyphenators,
    };
    let (lines, run_in_from_prev_x) = if let Some(x_end) = first_line_start_override {
        let suppressed = BTreeSet::new();
        let (candidate, emergency_flags) =
            break_atoms_greedy_from_with_start(&line_ctx, &atoms, 0, &suppressed, Some(x_end))?;
        let emergency_first = emergency_flags.first().copied().unwrap_or(false);
        if !emergency_first && candidate.first().is_some_and(|l| l.rect.x1 <= col_width + 0.5) {
            (candidate, Some(x_end))
        } else {
            (break_atoms_into_lines(&line_ctx, &atoms)?, None)
        }
    } else {
        (break_atoms_into_lines(&line_ctx, &atoms)?, None)
    };
    if run_in_from_prev_x.is_some() {
        para_style.space_before_pt = 0.0;
    }
    let marker_text = marker
        .filter(|m| m.num_fmt != NumberFormat::Bullet)
        .map(|m| {
            m.marker_text
                .trim()
                .trim_end_matches(['.', ':', ')'])
                .trim()
                .to_owned()
        })
        .filter(|s| !s.is_empty());
    let toc_marker_text = marker
        .filter(|m| !matches!(m.num_fmt, NumberFormat::Bullet | NumberFormat::None))
        .map(|m| m.marker_text.trim().to_owned())
        .filter(|s| !s.is_empty());
    let bookmark_texts = compute_bookmark_texts(
        &pre.walked.bookmark_spans,
        pieces,
        &visible_text,
        pre.walked.total_utf16_len,
    );

    let mut bookmark_starts = pre.story.leading_block_bookmarks.clone();
    bookmark_starts.extend(pre.walked.bookmark_start_ids.iter().cloned());
    let mut bookmark_ends = pre.walked.bookmark_end_ids.clone();
    bookmark_ends.extend(pre.story.trailing_block_bookmark_ends.iter().cloned());

    let has_picture = pre
        .walked
        .tokens
        .iter()
        .any(|t| matches!(t, crate::walker::InlineToken::Drawing { .. }));
    let mut built_sdt_controls: Vec<SdtControlBox> = pre
        .story
        .enclosing_sdts
        .iter()
        .filter(|m| m.is_form_eligible)
        .map(|m| {
            m.to_control_box(
                m.block_full_text.as_deref().unwrap_or(&visible_text),
                m.block_has_picture || has_picture,
            )
        })
        .collect();
    built_sdt_controls.extend(pre.walked.sdt_controls.iter().cloned());

    Ok(BuiltParagraphLines {
        part_id,
        paragraph_id,
        style_id: para_style.style_id.as_deref().map(Arc::from),
        para_style,
        utf16_len: pre.walked.total_utf16_len,
        is_rtl,
        empty_line_height_pt: empty_h,
        empty_baseline_y_pt: empty_asc,
        empty_caret_x_rel,
        vertical_mode,
        inline_budget_pt: col_width,
        lines,
        sdt_controls: built_sdt_controls,
        only_page_break,
        is_toc_synthesized: false,
        heading_level,
        visible_text,
        marker_text,
        toc_marker_text,
        bookmarks: pre.walked.bookmark_spans.clone(),
        bookmark_texts,
        bookmark_starts,
        bookmark_ends,
        tc_entries,
        xe_entries,
        seq_entries,
        ta_entries,
        self_stat_words,
        self_stat_chars,
        citation_tags,
        proof_chunks,
        tbx_proof_chunks,
        floating_anchors,
        comment_spans: pre.walked.comment_spans.clone(),
        tbx_comment_spans,
        run_in_from_prev_x,
        reflow: Box::new(ParagraphReflowData {
            atoms,
            marker_resolved: marker.cloned(),
            default_tab_stop_pt: cascade.default_tab_stop_pt(),
            para_has_cjk,
            effective_grid_pitch,
            char_grid,
            default_ea_font_size_pt: cascade.default_ea_font_size_pt(),
            display_math_align,
            change_markers: pre.walked.change_markers.clone(),
            ppr_change_author: pre.walked.ppr_change_author,
            has_section_break,
        }),
    })
}

fn slice_utf16_subrange(text: &str, start_u16: usize, end_u16: usize) -> String {
    let mut out = String::new();
    let mut pos = 0usize;
    for ch in text.chars() {
        let len = ch.len_utf16();
        let next = pos + len;
        if next > start_u16 && pos < end_u16 {
            out.push(ch);
        }
        pos = next;
    }
    out
}

fn extract_bookmark_span_text(
    bm_s: u32,
    bm_e: u32,
    pieces: &[ResolvedInlinePiece],
    visible_text: &str,
    total_utf16_len: u32,
) -> String {
    if bm_s == bm_e || (bm_s == 0 && bm_e >= total_utf16_len) {
        return visible_text.trim().to_owned();
    }
    let mut buf = String::new();
    for piece in pieces {
        match piece {
            ResolvedInlinePiece::Text {
                text,
                utf16_start,
                utf16_len,
                ..
            } => {
                if *utf16_len == 0 {
                    if *utf16_start >= bm_s && *utf16_start < bm_e {
                        buf.push_str(text);
                    }
                    continue;
                }
                let p_start = *utf16_start;
                let p_end = p_start.saturating_add(*utf16_len);
                if p_start >= bm_e || p_end <= bm_s {
                    continue;
                }
                if p_start >= bm_s && p_end <= bm_e {
                    buf.push_str(text);
                } else {
                    let text_u16 = text.encode_utf16().count();
                    if text_u16 == *utf16_len as usize {
                        let lo = bm_s.saturating_sub(p_start) as usize;
                        let hi = bm_e.saturating_sub(p_start).min(*utf16_len) as usize;
                        buf.push_str(&slice_utf16_subrange(text, lo, hi));
                    } else {
                        buf.push_str(text);
                    }
                }
            }
            ResolvedInlinePiece::Tab {
                utf16_start,
                utf16_len,
                ..
            } => {
                let p_end = utf16_start.saturating_add((*utf16_len).max(1));
                if *utf16_start < bm_e && p_end > bm_s {
                    buf.push('\t');
                }
            }
            _ => {}
        }
    }
    buf.trim().to_owned()
}

fn compute_bookmark_texts(
    bookmarks: &[(String, u32, u32)],
    pieces: &[ResolvedInlinePiece],
    visible_text: &str,
    total_utf16_len: u32,
) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    for (name, s, e) in bookmarks {
        let text = extract_bookmark_span_text(*s, *e, pieces, visible_text, total_utf16_len);
        out.insert(name.clone(), text);
    }
    out
}

fn compute_empty_caret_x_rel(
    para_style: &ResolvedParagraphStyle,
    col_width: f64,
    char_grid_pitch_pt: Option<f64>,
) -> f64 {
    let (start_rel, end_rel) =
        line_visual_horizontal_bounds(para_style, col_width, 0, char_grid_pitch_pt);
    match effective_line_alignment(para_style) {
        ParagraphAlignment::Center => start_rel + (end_rel - start_rel) * 0.5,
        ParagraphAlignment::Right => end_rel,
        ParagraphAlignment::Both
        | ParagraphAlignment::Distribute
        | ParagraphAlignment::LowKashida
        | ParagraphAlignment::MediumKashida
        | ParagraphAlignment::HighKashida
        | ParagraphAlignment::ThaiDistribute
            if para_style.bidi() =>
        {
            end_rel
        }
        _ => start_rel,
    }
}

fn effective_para_style_with_marker(
    base: &ResolvedParagraphStyle,
    marker: Option<&ResolvedListItem>,
) -> ResolvedParagraphStyle {
    let mut out = base.clone();
    if let Some(m) = marker {
        if m.indent.stated_left && !base.indent_left_overrides_num() {
            out.indent_left_pt = m.indent.left_pt;
        }
        if m.indent.stated_right && !base.indent_right_overrides_num() {
            out.indent_right_pt = m.indent.right_pt;
        }
        if m.indent.stated_first_line_offset && !base.indent_first_line_overrides_num() {
            out.indent_hanging_pt = m.indent.hanging_pt;
            out.indent_first_line_pt = m.indent.first_line_pt;
        }
    }
    out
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

fn piece_web_hidden_span(piece: &ResolvedInlinePiece) -> Option<(NodeId, u32, u32, ResolvedRunStyle)> {
    match piece {
        ResolvedInlinePiece::Text { node_id, utf16_start, utf16_len, style, .. }
        | ResolvedInlinePiece::Tab { node_id, utf16_start, utf16_len, style, .. }
        | ResolvedInlinePiece::Break { node_id, utf16_start, utf16_len, style, .. }
        | ResolvedInlinePiece::SoftHyphen { node_id, utf16_start, utf16_len, style, .. }
        | ResolvedInlinePiece::Math { node_id, utf16_start, utf16_len, style, .. }
        | ResolvedInlinePiece::AttachmentCard { node_id, utf16_start, utf16_len, style, .. }
        | ResolvedInlinePiece::Ruby { node_id, utf16_start, utf16_len, style, .. }
        | ResolvedInlinePiece::NoteReference { node_id, utf16_start, utf16_len, style, .. }
        | ResolvedInlinePiece::NoteSeparator { node_id, utf16_start, utf16_len, style, .. }
            if style.is_web_hidden() =>
        {
            Some((*node_id, *utf16_start, *utf16_len, style.clone()))
        }
        ResolvedInlinePiece::Drawing {
            node_id,
            is_anchored: false,
            utf16_start,
            utf16_len,
            style,
            ..
        }
        | ResolvedInlinePiece::Barcode {
            node_id,
            utf16_start,
            utf16_len,
            style,
            ..
        } if style.is_web_hidden() => Some((*node_id, *utf16_start, *utf16_len, style.clone())),
        _ => None,
    }
}

fn proof_chunk_from_piece(piece: &ResolvedInlinePiece) -> Option<ProofChunkSpec> {
    match piece {
        ResolvedInlinePiece::Text {
            text,
            utf16_start,
            utf16_len,
            style,
            kind,
            no_proof,
            ..
        } => Some(if *kind == PositionedRunKind::Text {
            ProofChunkSpec {
                text: text.clone(),
                lang: style.lang.as_deref().map(Arc::from),
                no_proof: *no_proof || style.no_proof(),
                logical_utf16_start: *utf16_start,
                logical_utf16_len: *utf16_len,
            }
        } else {
            ProofChunkSpec {
                text: " ".to_owned(),
                lang: None,
                no_proof: true,
                logical_utf16_start: *utf16_start,
                logical_utf16_len: *utf16_len,
            }
        }),
        ResolvedInlinePiece::Tab {
            utf16_start,
            utf16_len,
            ..
        } => Some(ProofChunkSpec {
            text: " ".to_owned(),
            lang: None,
            no_proof: true,
            logical_utf16_start: *utf16_start,
            logical_utf16_len: *utf16_len,
        }),
        _ => None,
    }
}

fn push_piece_as_atom(
    piece: &ResolvedInlinePiece,
    ctx: &mut AtomPushCtx<'_, '_>,
) -> Result<(), LayoutError> {
    if ctx.web_layout
        && let Some((node_id, utf16_start, utf16_len, style)) = piece_web_hidden_span(piece)
    {
        ctx.atoms.push(LineAtom::Hidden(HiddenAtom {
            node_id,
            utf16_start,
            utf16_len,
            style,
        }));
        return Ok(());
    }
    if let Some(chunk) = proof_chunk_from_piece(piece) {
        ctx.proof_chunks.push(chunk);
    }
    match piece {
        ResolvedInlinePiece::Text {
            node_id,
            text,
            utf16_start,
            utf16_len,
            style,
            hyperlink,
            kind,
            revision_decoration,
            ..
        } => {
            ctx.visible_text.push_str(text);
            ctx.atoms.push(LineAtom::Text(TextAtom {
                node_id: *node_id,
                text: text.clone(),
                utf16_start: *utf16_start,
                utf16_len: *utf16_len,
                style: style.clone(),
                hyperlink: hyperlink.clone(),
                kind: *kind,
                revision_decoration: *revision_decoration,
            }));
        }
        ResolvedInlinePiece::Hidden {
            node_id,
            utf16_start,
            utf16_len,
            style,
        } => {
            ctx.atoms.push(LineAtom::Hidden(HiddenAtom {
                node_id: *node_id,
                utf16_start: *utf16_start,
                utf16_len: *utf16_len,
                style: style.clone(),
            }));
        }
        ResolvedInlinePiece::Tab {
            node_id,
            utf16_start,
            utf16_len,
            style,
            positional,
            ..
        } => {
            ctx.visible_text.push('\t');
            ctx.atoms.push(LineAtom::Tab(TabAtom {
                node_id: *node_id,
                utf16_start: *utf16_start,
                utf16_len: *utf16_len,
                style: style.clone(),
                positional: *positional,
            }));
        }
        ResolvedInlinePiece::SoftHyphen {
            node_id,
            utf16_start,
            utf16_len,
            ..
        } => {
            ctx.atoms.push(LineAtom::SoftHyphen(SoftHyphenAtom {
                node_id: *node_id,
                utf16_start: *utf16_start,
                utf16_len: *utf16_len,
            }));
        }
        ResolvedInlinePiece::Break {
            node_id,
            kind,
            utf16_start,
            utf16_len,
            style,
            ..
        } => {
            ctx.atoms.push(LineAtom::Break(BreakAtom {
                node_id: *node_id,
                kind: *kind,
                utf16_start: *utf16_start,
                utf16_len: *utf16_len,
                font_size_pt: effective_run_font_size(style),
            }));
        }
        ResolvedInlinePiece::Drawing {
            node_id,
            element,
            is_anchored,
            utf16_start,
            utf16_len,
            style,
            ..
        } => {
            let pkg_opt = ctx.read_env.map(|r| r.pkg);
            let default_theme = ThemeCatalog::default();
            let theme = ctx.read_env.map_or(&default_theme, |r| r.theme);
            let preprobed_media = ctx.read_env.and_then(|r| r.options.preprobed_media);
            let strict_sandbox_media = ctx.read_env.is_some_and(|r| r.options.strict_sandbox_media);
            let anchored = *is_anchored || drawing_is_anchored(element);
            if anchored {
                if let Some(parsed) = parse_anchored_drawing(
                    element,
                    ctx.part_id,
                    pkg_opt,
                    theme,
                    crate::drawing::DrawingResolveOptions {
                        measurer: Some(ctx.measurer),
                        textbox_depth: ctx.textbox_depth,
                        layout_tbx: ctx.layout_tbx.as_mut().map(|f| &mut **f as _),
                        preprobed_media,
                        strict_sandbox_media,
                        anchor_rel_bounds: ctx.anchor_rel_bounds,
                        anchor_extent_override: (None, None),
                    },
                ) {
                    ctx.floating_anchors.push(parsed);
                }
                ctx.atoms.push(LineAtom::Hidden(HiddenAtom {
                    node_id: *node_id,
                    utf16_start: *utf16_start,
                    utf16_len: *utf16_len,
                    style: style.clone(),
                }));
            } else if let Some(resolved) = resolve_inline_drawing(
                element,
                ctx.part_id,
                pkg_opt,
                theme,
                crate::drawing::DrawingResolveOptions {
                    measurer: Some(ctx.measurer),
                    textbox_depth: ctx.textbox_depth,
                    layout_tbx: ctx.layout_tbx.as_mut().map(|f| &mut **f as _),
                    preprobed_media,
                    strict_sandbox_media,
                    ..Default::default()
                },
            ) {
                ctx.atoms.push(LineAtom::Drawing(DrawingAtom {
                    node_id: *node_id,
                    utf16_start: *utf16_start,
                    utf16_len: *utf16_len,
                    width_pt: resolved.occupied_w_pt,
                    height_pt: resolved.occupied_h_pt,
                    resolved: Some(resolved),
                }));
            } else if element.is_wml("pict") {
                ctx.atoms.push(LineAtom::Hidden(HiddenAtom {
                    node_id: *node_id,
                    utf16_start: *utf16_start,
                    utf16_len: *utf16_len,
                    style: style.clone(),
                }));
            } else {
                let (w, h) = extract_inline_drawing_extent(element);
                ctx.atoms.push(LineAtom::Drawing(DrawingAtom {
                    node_id: *node_id,
                    utf16_start: *utf16_start,
                    utf16_len: *utf16_len,
                    width_pt: w,
                    height_pt: h,
                    resolved: None,
                }));
            }
        }
        ResolvedInlinePiece::AttachmentCard {
            node_id,
            element,
            utf16_start,
            utf16_len,
            ..
        } => {
            let pkg_opt = ctx.read_env.map(|r| r.pkg);
            let preprobed_media = ctx.read_env.and_then(|r| r.options.preprobed_media);
            let strict_sandbox_media = ctx.read_env.is_some_and(|r| r.options.strict_sandbox_media);
            if let Some(resolved) = resolve_inline_embedded_object_preview(
                element,
                ctx.part_id,
                pkg_opt,
                preprobed_media,
                strict_sandbox_media,
            ) {
                ctx.atoms.push(LineAtom::Drawing(DrawingAtom {
                    node_id: *node_id,
                    utf16_start: *utf16_start,
                    utf16_len: *utf16_len,
                    width_pt: resolved.occupied_w_pt,
                    height_pt: resolved.occupied_h_pt,
                    resolved: Some(resolved),
                }));
            } else {
                let card = resolve_inline_embedded_object(element, ctx.part_id, pkg_opt, ctx.measurer);
                ctx.atoms.push(LineAtom::AttachmentCard(AttachmentCardAtom {
                    node_id: *node_id,
                    utf16_start: *utf16_start,
                    utf16_len: *utf16_len,
                    card,
                }));
            }
        }
        ResolvedInlinePiece::Math {
            node_id,
            element,
            is_display,
            utf16_start,
            utf16_len,
            style,
            revision_decoration,
        } => {
            let mut res = layout_omml_root(
                element,
                OmmlLayoutContext {
                    part_id: ctx.part_id,
                    paragraph_id: ctx.paragraph_id,
                    utf16_offset: *utf16_start,
                    base_style: style,
                    measurer: ctx.measurer,
                },
            );
            if revision_decoration.is_some() {
                for r in Arc::make_mut(&mut res.math.runs) {
                    r.revision_decoration = *revision_decoration;
                }
            }
            ctx.atoms.push(LineAtom::Math(MathAtom {
                node_id: *node_id,
                utf16_start: *utf16_start,
                utf16_len: *utf16_len,
                is_display: *is_display,
                align: res.align,
                math: res.math,
            }));
        }
        ResolvedInlinePiece::Ruby {
            node_id,
            data,
            utf16_start,
            style,
            revision_decoration,
            ..
        } => {
            let mut ruby_atom = layout_ruby_atom(*node_id, *utf16_start, data, style, ctx.ea_env)?;
            if let Some(rev) = *revision_decoration {
                for r in Arc::make_mut(&mut ruby_atom.ruby.base_runs) {
                    r.revision_decoration = Some(rev);
                }
                for r in Arc::make_mut(&mut ruby_atom.ruby.rt_runs) {
                    r.revision_decoration = Some(rev);
                }
            }
            ctx.visible_text.push_str(&ruby_atom.ruby.base_text);
            ctx.atoms.push(LineAtom::Ruby(ruby_atom));
        }
        ResolvedInlinePiece::NoteReference {
            node_id,
            note_id,
            is_footnote,
            custom_mark_follows,
            is_note_ref_marker,
            utf16_start,
            utf16_len,
            style,
            hyperlink,
            revision_decoration,
        } => {
            ctx.atoms.push(LineAtom::NoteRef(NoteRefAtom {
                node_id: *node_id,
                note_id: *note_id,
                is_footnote: *is_footnote,
                custom_mark_follows: *custom_mark_follows,
                is_note_ref_marker: *is_note_ref_marker,
                utf16_start: *utf16_start,
                utf16_len: *utf16_len,
                style: style.clone(),
                hyperlink: hyperlink.clone(),
                revision_decoration: *revision_decoration,
            }));
        }
        ResolvedInlinePiece::NoteSeparator {
            is_continuation,
            utf16_start,
            utf16_len,
            style,
            ..
        } => {
            ctx.atoms.push(LineAtom::NoteSeparator(NoteSeparatorAtom {
                utf16_start: *utf16_start,
                utf16_len: *utf16_len,
                is_continuation: *is_continuation,
                style: style.clone(),
            }));
        }
        ResolvedInlinePiece::BidiControl {
            utf16_start, style, ..
        } => {
            ctx.atoms.push(LineAtom::BidiControl(BidiControlAtom {
                utf16_start: *utf16_start,
                font_size_pt: effective_run_font_size(style),
            }));
        }
        ResolvedInlinePiece::Barcode {
            node_id,
            spec,
            utf16_start,
            utf16_len,
            style,
            ..
        } => {
            if let Some(resolved) = build_inline_barcode_drawing(*node_id, ctx.part_id, spec) {
                ctx.atoms.push(LineAtom::Drawing(DrawingAtom {
                    node_id: *node_id,
                    utf16_start: *utf16_start,
                    utf16_len: *utf16_len,
                    width_pt: resolved.occupied_w_pt,
                    height_pt: resolved.occupied_h_pt,
                    resolved: Some(resolved),
                }));
            } else {
                ctx.atoms.push(LineAtom::Hidden(HiddenAtom {
                    node_id: *node_id,
                    utf16_start: *utf16_start,
                    utf16_len: *utf16_len,
                    style: style.clone(),
                }));
            }
        }
    }
    Ok(())
}

fn append_rect_to_bezpath(path: &mut kurbo::BezPath, x: f64, y: f64, w: f64, h: f64) {
    if w <= 0.0 || h <= 0.0 {
        return;
    }
    path.move_to((x, y));
    path.line_to((x + w, y));
    path.line_to((x + w, y + h));
    path.line_to((x, y + h));
    path.close_path();
}

fn build_inline_barcode_drawing(
    node_id: NodeId,
    part_id: &PartId,
    spec: &rocx_store::BarcodeSpec,
) -> Option<ResolvedInlineDrawing> {
    let geom = rocx_store::encode_barcode_vector_geometry(spec).ok()?;
    let w = geom.width_pt.clamp(8.0, MAX_DRAWING_EXTENT_PT);
    let h = geom.height_pt.clamp(8.0, MAX_DRAWING_EXTENT_PT);
    let sx = w / geom.view_width.max(1.0);
    let sy = h / geom.view_height.max(1.0);
    let fg_color = RgbColor::from_hex(&geom.fg_hex).unwrap_or(RgbColor::new(0, 0, 0));
    let bg_color = geom.bg_hex.as_deref().and_then(RgbColor::from_hex);

    let mut fg_path = kurbo::BezPath::new();
    for &(rx, ry, rw, rh) in geom.rects.iter().chain(geom.label_rects.iter()) {
        append_rect_to_bezpath(&mut fg_path, rx * sx, ry * sy, rw * sx, rh * sy);
    }

    let mut shapes = Vec::new();
    if let Some(bg) = bg_color {
        let mut bg_path = kurbo::BezPath::new();
        append_rect_to_bezpath(&mut bg_path, 0.0, 0.0, w, h);
        shapes.push(crate::smartart::DiagramShapeBox {
            rect: Rect::new(0.0, 0.0, w, h),
            vector_path: Some(bg_path),
            fill_color: Some(bg),
            stroke_color: None,
            stroke_width_pt: 0.0,
            stroke_dash: ShapeStrokeDash::Solid,
            runs: Vec::new(),
            image: None,
            shape_fill: None,
            text_warp: None,
            style_extras: None,
        });
    }
    if !fg_path.elements().is_empty() {
        shapes.push(crate::smartart::DiagramShapeBox {
            rect: Rect::new(0.0, 0.0, w, h),
            vector_path: Some(fg_path),
            fill_color: Some(fg_color),
            stroke_color: None,
            stroke_width_pt: 0.0,
            stroke_dash: ShapeStrokeDash::Solid,
            runs: Vec::new(),
            image: None,
            shape_fill: None,
            text_warp: None,
            style_extras: None,
        });
    }

    let drawing = DrawingBox {
        node_id,
        part_id: part_id.clone(),
        embed_rel_id: None,
        rect: Rect::new(0.0, 0.0, w, h),
        rotation_deg: 0.0,
        flip_h: false,
        flip_v: false,
        opacity: 1.0,
        crop: CropRectFraction::default(),
        vector_path: None,
        fill_color: None,
        stroke_color: None,
        stroke_width_pt: 0.0,
        textbox_blocks: Arc::from(Vec::new()),
        image_effects: None,
        stroke_dash: ShapeStrokeDash::Solid,
        linked_txbx_id: None,
        linked_txbx_seq: None,
        has_overflow: false,
        diagram_shapes: Arc::from(shapes),
        attachment_card: None,
        shape_fill: None,
        text_warp: None,
        style_extras: None,
    };

    Some(ResolvedInlineDrawing {
        occupied_w_pt: w,
        occupied_h_pt: h,
        box_offset_x_pt: 0.0,
        box_offset_y_pt: 0.0,
        drawing,
    })
}

fn extract_inline_drawing_extent(drawing: &OoxmlElement) -> (f64, f64) {
    let mut stack = vec![drawing];
    while let Some(el) = stack.pop() {
        if el.local_name.as_ref() == "extent"
            && let (Some(cx), Some(cy)) = (
                el.attributes
                    .iter()
                    .find(|a| a.local_name.as_ref() == "cx")
                    .and_then(|a| a.value.parse::<f64>().ok()),
                el.attributes
                    .iter()
                    .find(|a| a.local_name.as_ref() == "cy")
                    .and_then(|a| a.value.parse::<f64>().ok()),
            )
        {
            return (
                (cx / 12_700.0).clamp(0.0, 2_000.0),
                (cy / 12_700.0).clamp(0.0, 2_000.0),
            );
        }
        for child in &el.children {
            if let OoxmlNode::Element(c) = child {
                stack.push(c);
            }
        }
    }
    (0.0, 0.0)
}

fn is_only_page_break(atoms: &[LineAtom]) -> bool {
    let mut saw_page_break = false;
    for atom in atoms {
        match atom {
            LineAtom::Break(b) if b.kind == InlineBreakKind::Page => saw_page_break = true,
            LineAtom::Hidden(_) => {}
            _ => return false,
        }
    }
    saw_page_break
}

fn resolve_heading_level(
    pre: &PrewalkedParagraph,
    para_style: &ResolvedParagraphStyle,
    style_meta: &StyleCatalogMeta,
) -> Option<u8> {
    if let Some(ol) = pre.outline_level {
        return Some(ol);
    }
    let sid = para_style.style_id.as_deref()?.to_ascii_lowercase();
    if let Some(&ol) = style_meta.outline_levels.get(&sid) {
        return Some(ol);
    }
    if let Some(rest) = sid.strip_prefix("heading")
        && let Ok(lvl) = rest.trim().parse::<u8>()
        && (1..=9).contains(&lvl)
    {
        return Some(lvl);
    }
    None
}

fn effective_doc_grid_pitch(
    para_style: &ResolvedParagraphStyle,
    grid_pitch_pt: Option<f64>,
    in_table_cell: bool,
    compat: &CompatibilityProfile,
) -> Option<f64> {
    let pitch = grid_pitch_pt.filter(|p| *p > 0.0)?;
    if para_style.line_spacing.rule == LineSpacingRule::Exact || !para_style.snap_to_grid() {
        return None;
    }
    if in_table_cell && !compat.applies(CompatibilityRule::AdjustLineHeightInTable) {
        return None;
    }
    Some(pitch)
}

fn compute_empty_line_metrics(
    para_style: &ResolvedParagraphStyle,
    compat: &CompatibilityProfile,
    measurer: &dyn TextMeasurer,
    grid_pitch_pt: Option<f64>,
) -> (f64, f64) {
    let rs = para_style.mark_run_style();
    let fam = rs.font_family.as_deref().unwrap_or(DEFAULT_FONT_FAMILY);
    let size = f64::from(rs.font_size_pt.max(1.0));
    let (asc_raw, desc_raw, gap_raw) = measurer.font_line_metrics(fam, size, rs.is_bold());
    let mut asc = if asc_raw > 0.0 { asc_raw } else { size * 0.8 };
    let mut desc = if desc_raw > 0.0 { desc_raw } else { size * 0.2 };
    let gap = if compat.applies(CompatibilityRule::NoLeading)
        || compat.applies(CompatibilityRule::SuppressTopSpacingWP)
    {
        0.0
    } else {
        gap_raw.max(0.0)
    };
    let mut natural = if asc_raw > 0.0 || desc_raw > 0.0 {
        (asc + desc + gap).max(1.0)
    } else {
        (asc + desc + gap).max(DEFAULT_LINE_HEIGHT_FALLBACK * (size / 11.0))
    };
    if compat.applies(CompatibilityRule::TruncateFontHeightsLikeWP6) {
        asc = asc.floor().max(1.0);
        desc = desc.floor().max(0.0);
        natural = natural.floor().max(1.0);
    }
    apply_line_spacing_and_grid(
        &para_style.line_spacing,
        natural,
        asc,
        desc,
        compat.applies(CompatibilityRule::PreserveExactLineBaseline),
        grid_pitch_pt,
    )
}

fn apply_line_spacing_and_grid(
    spacing: &LineSpacing,
    natural_h: f64,
    ascent: f64,
    descent: f64,
    preserve_exact_baseline: bool,
    grid_pitch_pt: Option<f64>,
) -> (f64, f64) {
    if let Some(pitch) = grid_pitch_pt
        && pitch > 0.0
        && spacing.rule != LineSpacingRule::Exact
    {
        let pitches = ((natural_h - 0.001) / pitch).ceil().max(1.0);
        let snapped = pitches * pitch;
        if spacing.rule == LineSpacingRule::AtLeast && spacing.value > snapped {
            let h = spacing.value;
            let baseline = ascent + h - snapped + (snapped - natural_h) * 0.5;
            return (h, baseline);
        }
        let mult = if spacing.rule == LineSpacingRule::Auto {
            (spacing.value / 240.0).max(0.1)
        } else {
            1.0
        };
        let h = pitches.max(mult) * pitch;
        let baseline = ascent + (h - natural_h) * 0.5;
        return (h, baseline);
    }
    apply_line_spacing_rule(spacing, natural_h, ascent, descent, preserve_exact_baseline)
}

fn apply_line_spacing_rule(
    spacing: &LineSpacing,
    natural_h: f64,
    ascent: f64,
    descent: f64,
    preserve_exact_baseline: bool,
) -> (f64, f64) {
    match spacing.rule {
        LineSpacingRule::Auto => {
            let mult = (spacing.value / 240.0).max(0.1);
            let h = (natural_h * mult).max(ascent + descent);
            (h, ascent)
        }
        LineSpacingRule::Exact => {
            let h = spacing.value.max(1.0);
            let baseline = if preserve_exact_baseline {
                ascent.min(h)
            } else {
                (h * 0.8).min(h).max(ascent.min(h))
            };
            (h, baseline)
        }
        LineSpacingRule::AtLeast => {
            let h = natural_h.max(spacing.value);
            (h, ascent)
        }
    }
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

pub(crate) fn resolve_note_ref_label(
    nr: &NoteRefAtom,
    note_marks: Option<&ResolvedNoteMarks>,
    active_note_id: Option<(bool, i32)>,
) -> String {
    if nr.custom_mark_follows {
        return String::new();
    }
    let lookup = if nr.is_note_ref_marker {
        active_note_id
    } else {
        Some((nr.is_footnote, nr.note_id))
    };
    if let Some((is_fn, id)) = lookup {
        if let Some(marks) = note_marks
            && let Some(resolved) = marks.label_for(is_fn, id)
        {
            return resolved.to_owned();
        }
        return id.to_string();
    }
    nr.note_id.to_string()
}

pub(crate) fn note_ref_run_style(nr: &NoteRefAtom) -> ResolvedRunStyle {
    let mut style = nr.style.clone();
    if !nr.is_note_ref_marker && style.vertical_align == VerticalAlign::Baseline {
        style.vertical_align = VerticalAlign::Superscript;
    }
    style
}

struct LogicalLineSpec {
    atoms: Vec<LineAtom>,
    ended_manual: bool,
    ended_page: bool,
    had_emergency_break: bool,
}

fn break_atoms_into_lines(
    ctx: &LineBuildCtx<'_>,
    atoms: &[LineAtom],
) -> Result<Vec<LineBox>, LayoutError> {
    if atoms.is_empty() {
        return if ctx.marker.is_some() {
            materialize_line_boxes(ctx, &[(Vec::new(), false, false)])
        } else {
            Ok(Vec::new())
        };
    }

    if ctx.paragraph_composer == ParagraphComposerMode::MultiLine
        && let Some(composed_lines) = crate::composer::compose_atoms_multi_line(ctx, atoms)?
    {
        if composed_lines.len() >= MAX_PARAGRAPH_LINES {
            return Err(LayoutError::ResourceLimitExceeded(format!(
                "paragraph exceeded {MAX_PARAGRAPH_LINES} lines"
            )));
        }
        return materialize_line_boxes(ctx, &composed_lines);
    }

    let suppressed = BTreeSet::new();
    let (lines, _) = break_atoms_greedy_from(ctx, atoms, 0, &suppressed)?;
    Ok(lines)
}

fn break_atoms_greedy_from(
    ctx: &LineBuildCtx<'_>,
    atoms: &[LineAtom],
    line_idx_base: usize,
    suppressed_lines: &BTreeSet<usize>,
) -> Result<(Vec<LineBox>, Vec<bool>), LayoutError> {
    break_atoms_greedy_from_with_start(ctx, atoms, line_idx_base, suppressed_lines, None)
}

fn break_atoms_greedy_from_with_start(
    ctx: &LineBuildCtx<'_>,
    atoms: &[LineAtom],
    line_idx_base: usize,
    suppressed_lines: &BTreeSet<usize>,
    first_line_start_override: Option<f64>,
) -> Result<(Vec<LineBox>, Vec<bool>), LayoutError> {
    if atoms.is_empty() {
        return if line_idx_base == 0 && ctx.marker.is_some() {
            let lines = materialize_line_boxes_with_start(
                ctx,
                &[(Vec::new(), false, false)],
                0,
                first_line_start_override,
            )?;
            Ok((lines, vec![false]))
        } else {
            Ok((Vec::new(), Vec::new()))
        };
    }

    let mut work: Vec<LineAtom> = atoms.to_vec();
    let mut logical_lines: Vec<LogicalLineSpec> = Vec::new();
    let mut line_idx = line_idx_base;
    let mut atom_idx = 0usize;
    let mut consecutive_hyphens: u16 = 0;

    while atom_idx < work.len() {
        let mut avail = line_available_width(ctx, line_idx);
        let line_start_override = if line_idx == 0 {
            if let Some(over_x) = first_line_start_override {
                let (base_start, _) = line_visual_horizontal_bounds(
                    ctx.para_style,
                    ctx.col_width,
                    0,
                    ctx.char_grid_pitch_pt(),
                );
                avail = (avail - (over_x - base_start).max(0.0)).max(1.0);
                Some(over_x.max(base_start))
            } else {
                None
            }
        } else {
            None
        };
        let limit = ctx.hyphenation.consecutive_hyphen_limit;
        let allow_auto_hyphen = ctx.hyphenation.auto_hyphenation
            && !ctx.para_style.suppress_auto_hyphens()
            && !suppressed_lines.contains(&line_idx)
            && (limit == 0 || consecutive_hyphens < limit);
        let step = consume_next_line_atoms(
            ctx,
            &mut work,
            &mut atom_idx,
            ConsumeLineOpts {
                line_idx,
                avail,
                line_start_override,
                allow_auto_hyphen,
            },
        )?;
        if step.ended_with_hyphen {
            consecutive_hyphens = consecutive_hyphens.saturating_add(1);
        } else {
            consecutive_hyphens = 0;
        }
        logical_lines.push(LogicalLineSpec {
            atoms: step.atoms,
            ended_manual: step.ended_manual,
            ended_page: step.ended_page,
            had_emergency_break: step.had_emergency_break,
        });
        line_idx += 1;
        if line_idx >= MAX_PARAGRAPH_LINES {
            return Err(LayoutError::ResourceLimitExceeded(format!(
                "paragraph exceeded {MAX_PARAGRAPH_LINES} lines"
            )));
        }
    }

    let tuples: Vec<(Vec<LineAtom>, bool, bool)> = logical_lines
        .iter()
        .map(|l| (l.atoms.clone(), l.ended_manual, l.ended_page))
        .collect();
    let emergency_flags: Vec<bool> = logical_lines
        .iter()
        .map(|l| l.had_emergency_break)
        .collect();
    let boxes = materialize_line_boxes_with_start(
        ctx,
        &tuples,
        line_idx_base,
        first_line_start_override,
    )?;
    Ok((boxes, emergency_flags))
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

fn consume_next_line_atoms(
    ctx: &LineBuildCtx<'_>,
    work: &mut [LineAtom],
    atom_idx: &mut usize,
    opts: ConsumeLineOpts,
) -> Result<ConsumedLineStep, LayoutError> {
    let ConsumeLineOpts {
        line_idx,
        avail,
        line_start_override,
        allow_auto_hyphen,
    } = opts;
    let mut cur: Vec<LineAtom> = Vec::new();
    let mut cur_w = if line_idx == 0 {
        initial_line0_cursor_offset(ctx)?
    } else {
        0.0
    };
    let mut prev_text_end: Option<(char, ResolvedRunStyle)> = None;
    let mut top_punct_checked = false;

    while *atom_idx < work.len() {
        match work[*atom_idx].clone() {
            LineAtom::Break(brk) => {
                cur.push(LineAtom::Break(brk.clone()));
                *atom_idx += 1;
                return Ok(ConsumedLineStep::plain(
                    cur,
                    brk.kind == InlineBreakKind::Line,
                    brk.kind == InlineBreakKind::Page,
                ));
            }
            LineAtom::Hidden(h) => {
                cur.push(LineAtom::Hidden(h));
                *atom_idx += 1;
            }
            LineAtom::SoftHyphen(sh) => {
                cur.push(LineAtom::SoftHyphen(sh));
                *atom_idx += 1;
            }
            LineAtom::BidiControl(bc) => {
                cur.push(LineAtom::BidiControl(bc));
                *atom_idx += 1;
            }
            LineAtom::Tab(tab) => {
                let next_w = advance_cur_w_for_tab(
                    ctx,
                    &tab,
                    line_idx,
                    cur_w,
                    avail,
                    &work[*atom_idx + 1..],
                    line_start_override,
                )?;
                if should_wrap_overflowing_tab(
                    ctx,
                    &cur,
                    cur_w,
                    next_w,
                    avail,
                    &work[*atom_idx + 1..],
                )? {
                    return Ok(ConsumedLineStep::plain(cur, false, false));
                }
                cur_w = next_w;
                cur.push(LineAtom::Tab(tab));
                prev_text_end = None;
                *atom_idx += 1;
            }
            LineAtom::Drawing(d) => {
                if !cur.is_empty() && cur_w + d.width_pt > avail + 1e-6 {
                    return Ok(ConsumedLineStep::plain(cur, false, false));
                }
                cur_w += d.width_pt;
                prev_text_end = None;
                cur.push(LineAtom::Drawing(d));
                *atom_idx += 1;
            }
            LineAtom::AttachmentCard(c) => {
                let w = c.card.rect.width();
                if !cur.is_empty() && cur_w + w > avail + 1e-6 {
                    return Ok(ConsumedLineStep::plain(cur, false, false));
                }
                cur_w += w;
                prev_text_end = None;
                cur.push(LineAtom::AttachmentCard(c));
                *atom_idx += 1;
            }
            LineAtom::Math(m) => {
                let w = m.math.rect.width();
                if !cur.is_empty() && cur_w + w > avail + 1e-6 {
                    return Ok(ConsumedLineStep::plain(cur, false, false));
                }
                cur_w += w;
                prev_text_end = None;
                cur.push(LineAtom::Math(m));
                *atom_idx += 1;
            }
            LineAtom::Ruby(rb) => {
                let w = rb.ruby.inline_width_pt;
                if !cur.is_empty() && cur_w + w > avail + 1e-6 {
                    return Ok(ConsumedLineStep::plain(cur, false, false));
                }
                cur_w += w;
                prev_text_end = None;
                cur.push(LineAtom::Ruby(rb));
                *atom_idx += 1;
            }
            LineAtom::OrnamentGroup(og) => {
                let w = og.width_pt;
                if !cur.is_empty() && cur_w + w > avail + 1e-6 {
                    return Ok(ConsumedLineStep::plain(cur, false, false));
                }
                cur_w += w;
                prev_text_end = None;
                cur.push(LineAtom::OrnamentGroup(og));
                *atom_idx += 1;
            }
            LineAtom::NoteRef(nr) => {
                let label = resolve_note_ref_label(&nr, ctx.note_marks, ctx.active_note_id);
                let nr_style = note_ref_run_style(&nr);
                let w = if label.is_empty() {
                    0.0
                } else {
                    measure_text_advance(ctx, &label, &nr_style)?
                };
                if !cur.is_empty() && cur_w + w > avail + 1e-6 {
                    return Ok(ConsumedLineStep::plain(cur, false, false));
                }
                cur_w += w;
                prev_text_end = None;
                cur.push(LineAtom::NoteRef(nr));
                *atom_idx += 1;
            }
            LineAtom::NoteSeparator(ns) => {
                let w = note_separator_rule_width(ctx.col_width, ns.is_continuation);
                if !cur.is_empty() && cur_w + w > avail + 1e-6 {
                    return Ok(ConsumedLineStep::plain(cur, false, false));
                }
                cur_w += w;
                prev_text_end = None;
                cur.push(LineAtom::NoteSeparator(ns));
                *atom_idx += 1;
            }
            LineAtom::Text(txt) => {
                let boundary_gap = prev_text_end
                    .as_ref()
                    .and_then(|(pc, ps)| {
                        txt.text.chars().next().map(|fc| {
                            cjk_boundary_gap(
                                *pc,
                                ps,
                                fc,
                                &txt.style,
                                ctx.para_style,
                                ctx.compat,
                                ctx.char_grid.grid_type,
                            )
                        })
                    })
                    .unwrap_or(0.0);
                if !top_punct_checked {
                    top_punct_checked = true;
                    cur_w -= resolve_line_top_punct_bonus(ctx, line_idx, &cur, &txt)?;
                }
                let full_w = measure_text_advance(ctx, &txt.text, &txt.style)?;
                let fit_w = if ctx.compat.applies(CompatibilityRule::WrapTrailSpaces) {
                    full_w
                } else {
                    measure_text_advance(ctx, txt.text.trim_end_matches(' '), &txt.style)?
                };
                let fits_line = cur_w + boundary_gap + fit_w <= avail + 1e-6
                    || txt.text.is_empty()
                    || atom_fits_with_overflow_punct(
                        ctx,
                        &txt,
                        cur_w + boundary_gap,
                        fit_w,
                        avail,
                    )?;
                if fits_line {
                    if let Some(split) = peek_cross_atom_kinsoku_split(
                        ctx,
                        work,
                        *atom_idx,
                        &txt,
                        (cur_w + boundary_gap, fit_w, avail),
                    )? {
                        return apply_split_outcome(work, atom_idx, cur, split);
                    }
                    cur_w += boundary_gap + full_w;
                    if let Some(last_ch) = txt.text.chars().last() {
                        prev_text_end = Some((last_ch, txt.style.clone()));
                    }
                    cur.push(LineAtom::Text(txt));
                    *atom_idx += 1;
                } else {
                    let rem = (avail - cur_w - boundary_gap).max(0.0);
                    let split = split_text_atom_at_width(
                        ctx,
                        &txt,
                        LineSplitInputs {
                            cur_w,
                            boundary_gap,
                            avail,
                            rem,
                            line_idx,
                            allow_auto_hyphen,
                            prev_char: prev_text_end.as_ref().map(|(c, _)| *c),
                            cur_atoms: &cur,
                        },
                    )?;
                    return apply_split_outcome(work, atom_idx, cur, split);
                }
            }
        }
    }

    Ok(ConsumedLineStep::plain(cur, false, false))
}

pub(crate) fn initial_line0_cursor_offset(ctx: &LineBuildCtx<'_>) -> Result<f64, LayoutError> {
    let Some(marker) = ctx.marker else {
        return Ok(0.0);
    };
    if marker.marker_text.is_empty() && marker.pic_bullet.is_none() {
        return Ok(0.0);
    }
    let start_rel = line_start_rel(ctx, 0);
    let pen_next = if let Some(ref pb) = marker.pic_bullet {
        let (w, _) = compute_pic_bullet_size_pt(pb, &marker.marker_run_style);
        compute_marker_pen_next(ctx, marker, start_rel, w).0
    } else {
        compute_list_marker_metrics(ctx, marker, start_rel)?.0
    };
    Ok((pen_next - start_rel).max(0.0))
}

fn has_visible_content_before_break(atoms: &[LineAtom]) -> bool {
    for atom in atoms {
        match atom {
            LineAtom::Break(_) => return false,
            LineAtom::Drawing(_)
            | LineAtom::AttachmentCard(_)
            | LineAtom::Math(_)
            | LineAtom::Ruby(_)
            | LineAtom::OrnamentGroup(_)
            | LineAtom::NoteRef(_)
            | LineAtom::NoteSeparator(_) => return true,
            LineAtom::Text(t) if !t.text.trim().is_empty() => return true,
            _ => {}
        }
    }
    false
}

fn should_wrap_overflowing_tab(
    ctx: &LineBuildCtx<'_>,
    cur: &[LineAtom],
    cur_w: f64,
    next_w: f64,
    avail: f64,
    following_atoms: &[LineAtom],
) -> Result<bool, LayoutError> {
    if cur.is_empty() || cur_w <= 1e-6 {
        return Ok(false);
    }
    if next_w > avail + 1e-6 && has_visible_content_before_break(following_atoms) {
        return Ok(true);
    }
    Ok(
        measure_first_unbreakable_after_tab(ctx, following_atoms)?
            .is_some_and(|w| next_w + w > avail + 1e-6),
    )
}

fn first_linebreak_after_non_space(
    text: &str,
    prior_has_non_space: bool,
    word_wrap: bool,
) -> Option<usize> {
    for (byte_idx, kind) in linebreaks(text) {
        if byte_idx == 0 || byte_idx >= text.len() {
            continue;
        }
        if kind == BreakOpportunity::Mandatory && text[..byte_idx].ends_with('\n') {
            continue;
        }
        if word_wrap && is_mid_hangul_word_break(text, byte_idx) {
            continue;
        }
        if prior_has_non_space || text[..byte_idx].chars().any(|c| c != ' ') {
            return Some(byte_idx);
        }
    }
    None
}

fn measure_first_unbreakable_after_tab(
    ctx: &LineBuildCtx<'_>,
    following_atoms: &[LineAtom],
) -> Result<Option<f64>, LayoutError> {
    let mut total_w = 0.0_f64;
    let mut seen_non_space = false;
    let mut prev_text: Option<(char, ResolvedRunStyle)> = None;
    let word_wrap = ctx.para_style.word_wrap()
        && !ctx.compat.applies(CompatibilityRule::UseWord97LineBreakRules);

    for atom in following_atoms {
        match atom {
            LineAtom::Hidden(_) | LineAtom::SoftHyphen(_) | LineAtom::BidiControl(_) => {}
            LineAtom::Tab(_) | LineAtom::Break(_) => break,
            LineAtom::Drawing(d) => {
                if !seen_non_space {
                    total_w += d.width_pt;
                    seen_non_space = true;
                }
                break;
            }
            LineAtom::AttachmentCard(c) => {
                if !seen_non_space {
                    total_w += c.card.rect.width();
                    seen_non_space = true;
                }
                break;
            }
            LineAtom::Math(m) => {
                if !seen_non_space {
                    total_w += m.math.rect.width();
                    seen_non_space = true;
                }
                break;
            }
            LineAtom::Ruby(rb) => {
                if !seen_non_space {
                    total_w += rb.ruby.inline_width_pt;
                    seen_non_space = true;
                }
                break;
            }
            LineAtom::OrnamentGroup(og) => {
                if !seen_non_space {
                    total_w += og.width_pt;
                    seen_non_space = true;
                }
                break;
            }
            LineAtom::NoteRef(nr) => {
                if !seen_non_space {
                    let label = resolve_note_ref_label(nr, ctx.note_marks, ctx.active_note_id);
                    if !label.is_empty() {
                        total_w += measure_text_advance(ctx, &label, &note_ref_run_style(nr))?;
                        seen_non_space = true;
                    }
                }
                if seen_non_space {
                    break;
                }
            }
            LineAtom::NoteSeparator(ns) => {
                if !seen_non_space {
                    total_w += note_separator_rule_width(ctx.col_width, ns.is_continuation);
                    seen_non_space = true;
                }
                break;
            }
            LineAtom::Text(txt) => {
                if txt.text.is_empty() {
                    continue;
                }
                if !seen_non_space && txt.text.starts_with(' ') {
                    return Ok(None);
                }
                let gap = prev_text
                    .as_ref()
                    .and_then(|(pc, ps)| {
                        txt.text.chars().next().map(|fc| {
                            cjk_boundary_gap(
                                *pc,
                                ps,
                                fc,
                                &txt.style,
                                ctx.para_style,
                                ctx.compat,
                                ctx.char_grid.grid_type,
                            )
                        })
                    })
                    .unwrap_or(0.0);
                if let Some(split_b) =
                    first_linebreak_after_non_space(&txt.text, seen_non_space, word_wrap)
                {
                    let slice = txt.text[..split_b].trim_end_matches(' ');
                    if !slice.is_empty() {
                        total_w += gap + measure_text_advance(ctx, slice, &txt.style)?;
                        seen_non_space = true;
                    }
                    break;
                }
                let has_non_space_atom = txt.text.chars().any(|c| c != ' ');
                if has_non_space_atom && txt.text.ends_with(' ') {
                    let trimmed = txt.text.trim_end_matches(' ');
                    total_w += gap + measure_text_advance(ctx, trimmed, &txt.style)?;
                    seen_non_space = true;
                    break;
                }
                if has_non_space_atom {
                    seen_non_space = true;
                }
                total_w += gap + measure_text_advance(ctx, &txt.text, &txt.style)?;
                if let Some(last_ch) = txt.text.chars().last() {
                    prev_text = Some((last_ch, txt.style.clone()));
                }
            }
        }
    }

    Ok(seen_non_space.then_some(total_w))
}

fn advance_cur_w_for_tab(
    ctx: &LineBuildCtx<'_>,
    tab: &TabAtom,
    line_idx: usize,
    cur_w: f64,
    avail: f64,
    following_atoms: &[LineAtom],
    line_start_override: Option<f64>,
) -> Result<f64, LayoutError> {
    let line_start = line_start_override.unwrap_or_else(|| line_start_rel(ctx, line_idx));
    let line_end = line_start + avail;
    let pen_abs = cur_w + line_start;
    let stop = resolve_tab_stop_for_atom(tab, pen_abs, ctx);
    let stop_pos = if stop.alignment == TabStopAlignment::Right && tab.positional.is_none() {
        stop.position_pt.min(line_end)
    } else {
        stop.position_pt
    };
    let seg_start_abs = match stop.alignment {
        TabStopAlignment::Left
        | TabStopAlignment::Num
        | TabStopAlignment::Clear
        | TabStopAlignment::Bar => stop_pos.max(pen_abs),
        TabStopAlignment::Center => {
            let (seg_w, _) = measure_following_tab_segment(ctx, following_atoms, false)?;
            (stop_pos - seg_w * 0.5).max(pen_abs)
        }
        TabStopAlignment::Right => {
            let (seg_w, _) = measure_following_tab_segment(ctx, following_atoms, false)?;
            (stop_pos - seg_w).max(pen_abs)
        }
        TabStopAlignment::Decimal => {
            let (seg_w, dec_off) = measure_following_tab_segment(ctx, following_atoms, true)?;
            let offset = dec_off.unwrap_or(seg_w);
            (stop_pos - offset).max(pen_abs)
        }
    };
    Ok((seg_start_abs - line_start).max(cur_w))
}

fn measure_following_tab_segment(
    ctx: &LineBuildCtx<'_>,
    following_atoms: &[LineAtom],
    find_decimal: bool,
) -> Result<(f64, Option<f64>), LayoutError> {
    let mut seg_w = 0.0_f64;
    let mut dec_off: Option<f64> = None;
    let mut prev_text: Option<(char, ResolvedRunStyle)> = None;

    for atom in following_atoms {
        match atom {
            LineAtom::Tab(_) | LineAtom::Break(_) => break,
            LineAtom::Hidden(_) | LineAtom::SoftHyphen(_) | LineAtom::BidiControl(_) => {}
            LineAtom::Drawing(d) => {
                seg_w += d.width_pt;
                prev_text = None;
            }
            LineAtom::AttachmentCard(c) => {
                seg_w += c.card.rect.width();
                prev_text = None;
            }
            LineAtom::Math(m) => {
                seg_w += m.math.rect.width();
                prev_text = None;
            }
            LineAtom::Ruby(rb) => {
                seg_w += rb.ruby.inline_width_pt;
                prev_text = None;
            }
            LineAtom::OrnamentGroup(og) => {
                seg_w += og.width_pt;
                prev_text = None;
            }
            LineAtom::NoteRef(nr) => {
                let label = nr.note_id.to_string();
                seg_w += measure_text_advance(ctx, &label, &nr.style)?;
                prev_text = None;
            }
            LineAtom::NoteSeparator(ns) => {
                seg_w += note_separator_rule_width(ctx.col_width, ns.is_continuation);
                prev_text = None;
            }
            LineAtom::Text(txt) => {
                let gap = prev_text
                    .as_ref()
                    .and_then(|(pc, ps)| {
                        txt.text.chars().next().map(|fc| {
                            cjk_boundary_gap(
                                *pc,
                                ps,
                                fc,
                                &txt.style,
                                ctx.para_style,
                                ctx.compat,
                                ctx.char_grid.grid_type,
                            )
                        })
                    })
                    .unwrap_or(0.0);
                if find_decimal
                    && dec_off.is_none()
                    && let Some(dot_byte) = memchr::memchr(b'.', txt.text.as_bytes())
                {
                    let before_dot = &txt.text[..dot_byte];
                    let before_w = measure_text_advance(ctx, before_dot, &txt.style)?;
                    dec_off = Some(seg_w + gap + before_w);
                }
                let w = measure_text_advance(ctx, &txt.text, &txt.style)?;
                seg_w += gap + w;
                if let Some(last_ch) = txt.text.chars().last() {
                    prev_text = Some((last_ch, txt.style.clone()));
                }
            }
        }
    }

    Ok((seg_w, dec_off))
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

/// Extracts the maximal alphabetic/hyphenated word span inside `slice`, trimming outer punctuation and spaces.
pub(crate) fn extract_hyphenatable_word(slice: &str) -> Option<(usize, &str)> {
    let trimmed_end = slice.trim_end_matches(' ');
    if trimmed_end.is_empty() {
        return None;
    }
    let start = trimmed_end
        .char_indices()
        .find(|&(_, ch)| ch.is_alphabetic())
        .map(|(i, _)| i)?;
    let end = trimmed_end
        .char_indices()
        .rfind(|&(_, ch)| ch.is_alphabetic())
        .map(|(i, ch)| i + ch.len_utf8())?;
    if start >= end {
        return None;
    }
    let core = &trimmed_end[start..end];
    if !core
        .chars()
        .all(|ch| ch.is_alphabetic() || matches!(ch, '-' | '\'' | '’' | '\u{00AD}'))
    {
        return None;
    }
    Some((start, core))
}

pub(crate) fn is_mid_hangul_word_break(text: &str, byte_idx: usize) -> bool {
    let Some(prev) = text[..byte_idx].chars().next_back() else {
        return false;
    };
    let Some(next) = text[byte_idx..].chars().next() else {
        return false;
    };
    prev.script() == Script::Hangul && next.script() == Script::Hangul
}

pub(crate) fn is_ea_opening_punct(ch: char) -> bool {
    matches!(
        ch,
        '「' | '『' | '（' | '【' | '〈' | '《' | '〔' | '｛' | '［' | '〘' | '〖' | '〝' | '‘' | '“'
    )
}

pub(crate) fn is_ea_overflow_punct(ch: char) -> bool {
    matches!(
        ch,
        '、' | '。'
            | '，'
            | '．'
            | '！'
            | '？'
            | '：'
            | '；'
            | '」'
            | '』'
            | '）'
            | '】'
            | '〉'
            | '》'
            | '〕'
            | '｝'
            | '］'
            | '・'
            | '…'
            | '‥'
            | '〜'
            | '～'
    )
}

fn is_cjk_kinsoku_candidate_char(ch: char) -> bool {
    is_east_asian_script(ch.script())
        || is_ea_overflow_punct(ch)
        || is_ea_opening_punct(ch)
        || matches!(
            ch,
            'ー' | 'ｰ'
                | 'ゝ'
                | 'ゞ'
                | 'ヽ'
                | 'ヾ'
                | '々'
                | '〻'
                | '￥'
                | '＄'
                | '₩'
                | '￦'
                | '〒'
                | '＃'
        )
}

pub(crate) fn is_overflow_punct_enabled(ctx: &LineBuildCtx<'_>) -> bool {
    let word97 = ctx.compat.applies(CompatibilityRule::UseWord97LineBreakRules);
    ctx.para_style.overflow_punct()
        && !ctx.compat.applies(CompatibilityRule::DoNotWrapTextWithPunct)
        && !word97
}

fn is_asian_break_rules_active(ctx: &LineBuildCtx<'_>) -> bool {
    let word97 = ctx.compat.applies(CompatibilityRule::UseWord97LineBreakRules);
    ctx.compat.applies(CompatibilityRule::UseAsianBreakRules) || (ctx.para_style.kinsoku() && !word97)
}

pub(crate) fn resolve_run_cjk_locale<'a>(
    style: &'a ResolvedRunStyle,
    para_style: &'a ResolvedParagraphStyle,
    doc_ea_lang: Option<&'a str>,
    ch_hint: Option<char>,
) -> (CjkLocale, Option<&'a str>) {
    let raw_tag = style
        .lang_east_asia()
        .or_else(|| {
            style
                .lang
                .as_deref()
                .filter(|t| CjkLocale::from_lang_tag(t).is_some())
        })
        .or_else(|| para_style.default_run_style.lang_east_asia())
        .or_else(|| {
            para_style
                .default_run_style
                .lang
                .as_deref()
                .filter(|t| CjkLocale::from_lang_tag(t).is_some())
        })
        .or(doc_ea_lang);
    if let Some(tag) = raw_tag
        && let Some(loc) = CjkLocale::from_lang_tag(tag)
    {
        return (loc, Some(tag));
    }
    let fallback = match ch_hint.map(|ch| ch.script()) {
        Some(Script::Hiragana | Script::Katakana) => CjkLocale::JaJp,
        Some(Script::Hangul) => CjkLocale::KoKr,
        _ => CjkLocale::Generic,
    };
    (fallback, raw_tag)
}

fn is_default_kinsoku_start_forbidden(ch: char, locale: CjkLocale) -> bool {
    if matches!(
        ch,
        '。' | '、'
            | '，'
            | '．'
            | '」'
            | '』'
            | '）'
            | '】'
            | '〉'
            | '》'
            | '〕'
            | '｝'
            | '］'
            | '！'
            | '？'
            | '：'
            | '；'
            | '・'
            | '’'
            | '”'
            | '…'
            | '‥'
            | '〜'
            | '～'
            | '％'
            | '‰'
            | '°'
            | '′'
            | '″'
            | '℃'
    ) {
        return true;
    }
    match locale {
        CjkLocale::JaJp | CjkLocale::Generic => matches!(
            ch,
            'ー' | 'ｰ'
                | '･'
                | 'ゝ'
                | 'ゞ'
                | 'ヽ'
                | 'ヾ'
                | '々'
                | '〻'
                | 'ぁ'
                | 'ぃ'
                | 'ぅ'
                | 'ぇ'
                | 'ぉ'
                | 'っ'
                | 'ゃ'
                | 'ゅ'
                | 'ょ'
                | 'ゎ'
                | 'ゕ'
                | 'ゖ'
                | 'ァ'
                | 'ィ'
                | 'ゥ'
                | 'ェ'
                | 'ォ'
                | 'ッ'
                | 'ャ'
                | 'ュ'
                | 'ョ'
                | 'ヮ'
                | 'ヵ'
                | 'ヶ'
                | '〙'
                | '〗'
                | '»'
                | '›'
                | '｠'
                | '‐'
        ),
        CjkLocale::ZhCn => matches!(ch, '·' | '—'),
        CjkLocale::ZhTw => matches!(
            ch,
            '·' | '—' | '︶' | '︸' | '︹' | '︺' | '︿' | '﹀' | '︽' | '︾' | '﹁' | '﹂' | '﹃' | '﹄'
        ),
        CjkLocale::KoKr => matches!(ch, '·'),
    }
}

fn is_default_kinsoku_end_forbidden(ch: char, locale: CjkLocale) -> bool {
    if matches!(
        ch,
        '「' | '『' | '（' | '【' | '〈' | '《' | '〔' | '｛' | '［' | '‘' | '“'
    ) {
        return true;
    }
    match locale {
        CjkLocale::JaJp | CjkLocale::Generic => {
            matches!(ch, '〘' | '〖' | '«' | '‹' | '｟' | '〝' | '￥' | '＄' | '£' | '€' | '〒' | '＃')
        }
        CjkLocale::ZhCn => matches!(ch, '￥' | '＄' | '£' | '€' | '№'),
        CjkLocale::ZhTw => matches!(
            ch,
            '︵' | '︷' | '︹' | '︿' | '︽' | '﹁' | '﹃' | '￥' | '＄' | '£' | '€'
        ),
        CjkLocale::KoKr => matches!(ch, '₩' | '￦' | '￥' | '＄' | '£' | '€'),
    }
}

pub(crate) fn is_kinsoku_break_forbidden(
    ctx: &LineBuildCtx<'_>,
    prev_ch: char,
    prev_style: &ResolvedRunStyle,
    next_ch: char,
    next_style: &ResolvedRunStyle,
) -> bool {
    if !is_asian_break_rules_active(ctx) {
        return false;
    }
    let (end_loc, end_tag) =
        resolve_run_cjk_locale(prev_style, ctx.para_style, ctx.default_ea_lang, Some(prev_ch));
    let end_forbid = if let Some(custom) = ctx.kinsoku_settings.end_forbidden_override(end_loc, end_tag)
    {
        custom.contains(prev_ch)
    } else {
        is_default_kinsoku_end_forbidden(prev_ch, end_loc)
    };
    if end_forbid {
        return true;
    }
    let (start_loc, start_tag) =
        resolve_run_cjk_locale(next_style, ctx.para_style, ctx.default_ea_lang, Some(next_ch));
    if let Some(custom) = ctx
        .kinsoku_settings
        .start_forbidden_override(start_loc, start_tag)
    {
        custom.contains(next_ch)
    } else {
        is_default_kinsoku_start_forbidden(next_ch, start_loc)
    }
}

pub(crate) fn collect_text_break_candidates<'a>(
    ctx: &LineBuildCtx<'_>,
    text: &str,
    style_at_byte: impl Fn(usize) -> &'a ResolvedRunStyle,
) -> Vec<usize> {
    let word97 = ctx.compat.applies(CompatibilityRule::UseWord97LineBreakRules);
    let word_wrap = ctx.para_style.word_wrap() && !word97;
    let asian_rules = is_asian_break_rules_active(ctx);
    let mut out = Vec::new();
    for (byte_idx, kind) in linebreaks(text) {
        if byte_idx == 0 || byte_idx >= text.len() {
            continue;
        }
        if kind == BreakOpportunity::Mandatory && text[..byte_idx].ends_with('\n') {
            continue;
        }
        if word_wrap && is_mid_hangul_word_break(text, byte_idx) {
            continue;
        }
        let Some(prev_ch) = text[..byte_idx].chars().next_back() else {
            continue;
        };
        let Some(next_ch) = text[byte_idx..].chars().next() else {
            continue;
        };
        let prev_style = style_at_byte(byte_idx.saturating_sub(1));
        let next_style = style_at_byte(byte_idx);
        if is_kinsoku_break_forbidden(ctx, prev_ch, prev_style, next_ch, next_style) {
            continue;
        }
        out.push(byte_idx);
    }
    let has_override = !ctx.kinsoku_settings.no_line_breaks_before.is_empty()
        || !ctx.kinsoku_settings.no_line_breaks_after.is_empty();
    if !asian_rules || has_override {
        for (byte_idx, next_ch) in text.char_indices().skip(1) {
            let Some(prev_ch) = text[..byte_idx].chars().next_back() else {
                continue;
            };
            if !(is_cjk_kinsoku_candidate_char(prev_ch) && is_cjk_kinsoku_candidate_char(next_ch)) {
                continue;
            }
            if word_wrap && is_mid_hangul_word_break(text, byte_idx) {
                continue;
            }
            let prev_style = style_at_byte(byte_idx.saturating_sub(1));
            let next_style = style_at_byte(byte_idx);
            if !is_kinsoku_break_forbidden(ctx, prev_ch, prev_style, next_ch, next_style)
                && let Err(pos) = out.binary_search(&byte_idx)
            {
                out.insert(pos, byte_idx);
            }
        }
    }
    out
}

fn next_immediate_text_atom(atoms: &[LineAtom]) -> Option<&TextAtom> {
    for atom in atoms {
        match atom {
            LineAtom::Hidden(_) | LineAtom::SoftHyphen(_) | LineAtom::BidiControl(_) => continue,
            LineAtom::Text(nt) if nt.text.is_empty() => continue,
            LineAtom::Text(nt) => return Some(nt),
            _ => return None,
        }
    }
    None
}

fn resolve_line_top_punct_bonus(
    ctx: &LineBuildCtx<'_>,
    line_idx: usize,
    cur: &[LineAtom],
    txt: &TextAtom,
) -> Result<f64, LayoutError> {
    let has_marker_prefix = line_idx == 0
        && ctx
            .marker
            .is_some_and(|m| !m.marker_text.is_empty() || m.pic_bullet.is_some());
    if has_marker_prefix
        || cur.iter().any(atom_has_visible_width)
        || !ctx.para_style.top_line_punct()
        || ctx.para_style.bidi()
        || ctx.vertical_mode != VerticalLayoutMode::Horizontal
    {
        return Ok(0.0);
    }
    if let Some(first_ch) = txt.text.chars().next()
        && is_ea_opening_punct(first_ch)
    {
        let mut buf = [0u8; 4];
        let adv = measure_text_advance(ctx, first_ch.encode_utf8(&mut buf), &txt.style)?;
        return Ok((adv * 0.5).max(0.0));
    }
    Ok(0.0)
}

fn atom_has_visible_width(atom: &LineAtom) -> bool {
    match atom {
        LineAtom::Hidden(_) | LineAtom::SoftHyphen(_) | LineAtom::BidiControl(_) => false,
        LineAtom::Text(t) => !t.text.is_empty(),
        _ => true,
    }
}

fn atom_fits_with_overflow_punct(
    ctx: &LineBuildCtx<'_>,
    txt: &TextAtom,
    cur_used_w: f64,
    fit_w: f64,
    avail: f64,
) -> Result<bool, LayoutError> {
    if !is_overflow_punct_enabled(ctx) {
        return Ok(false);
    }
    let trimmed = if ctx.compat.applies(CompatibilityRule::WrapTrailSpaces) {
        txt.text.as_str()
    } else {
        txt.text.trim_end_matches(' ')
    };
    let Some(last_ch) = trimmed.chars().next_back() else {
        return Ok(false);
    };
    if !is_ea_overflow_punct(last_ch) {
        return Ok(false);
    }
    let prefix = &trimmed[..trimmed.len() - last_ch.len_utf8()];
    let prefix_w = measure_text_advance(ctx, prefix, &txt.style)?;
    let punct_w = (fit_w - prefix_w).max(0.0);
    let max_hang = f64::from(effective_run_font_size(&txt.style)) * 1.05;
    Ok(cur_used_w + prefix_w <= avail + 1e-6 && punct_w <= max_hang + 1e-6)
}

fn apply_split_outcome(
    work: &mut [LineAtom],
    atom_idx: &mut usize,
    mut cur: Vec<LineAtom>,
    split: SplitTextOutcome,
) -> Result<ConsumedLineStep, LayoutError> {
    let ended_with_hyphen = split.synthetic_hyphen.is_some();
    if let Some(head) = split.head {
        cur.push(LineAtom::Text(head));
    }
    if let Some(syn_hyphen) = split.synthetic_hyphen {
        cur.push(LineAtom::Text(syn_hyphen));
    }
    let replaced_atom = if let Some(tail) = split.tail
        && !tail.text.is_empty()
    {
        let orig = std::mem::replace(&mut work[*atom_idx], LineAtom::Text(tail));
        Some((*atom_idx, orig))
    } else {
        *atom_idx += 1;
        None
    };
    Ok(ConsumedLineStep {
        atoms: cur,
        ended_manual: false,
        ended_page: false,
        ended_with_hyphen,
        had_emergency_break: split.had_emergency_break,
        replaced_atom,
    })
}

fn peek_cross_atom_kinsoku_split(
    ctx: &LineBuildCtx<'_>,
    work: &[LineAtom],
    atom_idx: usize,
    txt: &TextAtom,
    (used_before, fit_w, avail): (f64, f64, f64),
) -> Result<Option<SplitTextOutcome>, LayoutError> {
    if !is_asian_break_rules_active(ctx) || txt.text.chars().count() < 2 {
        return Ok(None);
    }
    let Some(next_txt) = next_immediate_text_atom(&work[atom_idx + 1..]) else {
        return Ok(None);
    };
    let Some(last_ch) = txt.text.chars().next_back() else {
        return Ok(None);
    };
    let Some(next_ch) = next_txt.text.chars().next() else {
        return Ok(None);
    };
    if !is_kinsoku_break_forbidden(ctx, last_ch, &txt.style, next_ch, &next_txt.style) {
        return Ok(None);
    }
    let gap = cjk_boundary_gap(
        last_ch,
        &txt.style,
        next_ch,
        &next_txt.style,
        ctx.para_style,
        ctx.compat,
        ctx.char_grid.grid_type,
    );
    let rem_after = (avail - used_before - fit_w - gap).max(0.0);
    let next_cands = collect_text_break_candidates(ctx, &next_txt.text, |_| &next_txt.style);
    let next_first_end = next_cands.first().copied().unwrap_or(next_txt.text.len());
    let next_first_slice = &next_txt.text[..next_first_end];
    let next_first_w = measure_text_advance(ctx, next_first_slice, &next_txt.style)?;
    let next_fits = next_first_w <= rem_after + 1e-6
        || (next_first_end == next_txt.text.len()
            && atom_fits_with_overflow_punct(
                ctx,
                next_txt,
                used_before + fit_w + gap,
                next_first_w,
                avail,
            )?);
    if next_fits {
        return Ok(None);
    }
    let cur_cands = collect_text_break_candidates(ctx, &txt.text, |_| &txt.style);
    let Some(split_at) = cur_cands.last().copied() else {
        return Ok(None);
    };
    let head_str = &txt.text[..split_at];
    let tail_str = &txt.text[split_at..];
    let head_u16 = head_str.encode_utf16().count() as u32;
    let tail_u16 = tail_str.encode_utf16().count() as u32;
    Ok(Some(SplitTextOutcome {
        head: Some(TextAtom {
            node_id: txt.node_id,
            text: head_str.to_owned(),
            utf16_start: txt.utf16_start,
            utf16_len: head_u16.min(txt.utf16_len),
            style: txt.style.clone(),
            hyperlink: txt.hyperlink.clone(),
            kind: txt.kind,
            revision_decoration: txt.revision_decoration,
        }),
        synthetic_hyphen: None,
        tail: Some(TextAtom {
            node_id: txt.node_id,
            text: tail_str.to_owned(),
            utf16_start: txt.utf16_start.saturating_add(head_u16),
            utf16_len: tail_u16,
            style: txt.style.clone(),
            hyperlink: txt.hyperlink.clone(),
            kind: txt.kind,
            revision_decoration: txt.revision_decoration,
        }),
        had_emergency_break: false,
    }))
}

fn scan_linebreaks_for_split(
    ctx: &LineBuildCtx<'_>,
    txt: &TextAtom,
    remaining_w: f64,
) -> Result<(Option<usize>, Option<usize>), LayoutError> {
    let mut best_fit: Option<usize> = None;
    let mut overflow_end: Option<usize> = None;
    let wrap_trail = ctx.compat.applies(CompatibilityRule::WrapTrailSpaces);
    let allow_hang = is_overflow_punct_enabled(ctx);
    let max_hang_w = f64::from(effective_run_font_size(&txt.style)) * 1.05;

    for byte_idx in collect_text_break_candidates(ctx, &txt.text, |_| &txt.style) {
        let cand = if wrap_trail {
            &txt.text[..byte_idx]
        } else {
            txt.text[..byte_idx].trim_end_matches(' ')
        };
        let w = measure_text_advance(ctx, cand, &txt.style)?;
        let fits = if w <= remaining_w + 1e-6 {
            true
        } else if allow_hang
            && let Some(last_ch) = cand.chars().next_back()
            && is_ea_overflow_punct(last_ch)
        {
            let without_last = &cand[..cand.len() - last_ch.len_utf8()];
            let w_before = measure_text_advance(ctx, without_last, &txt.style)?;
            let punct_w = (w - w_before).max(0.0);
            w_before <= remaining_w + 1e-6 && punct_w <= max_hang_w + 1e-6
        } else {
            false
        };
        if fits {
            best_fit = Some(byte_idx);
        } else {
            overflow_end = Some(byte_idx);
            break;
        }
    }
    Ok((best_fit, overflow_end))
}

fn measure_text_spaces_w(
    ctx: &LineBuildCtx<'_>,
    text: &str,
    style: &ResolvedRunStyle,
) -> Result<f64, LayoutError> {
    let count = text.bytes().filter(|&b| b == b' ').count();
    if count == 0 {
        return Ok(0.0);
    }
    Ok(measure_text_advance(ctx, " ", style)? * count as f64)
}

#[derive(Default)]
struct TrimmedWidthAcc {
    w: f64,
    trimmed_w: f64,
    all_spaces_w: f64,
    internal_spaces_w: f64,
    prev_text_end: Option<(char, ResolvedRunStyle)>,
}

fn find_last_non_trailing_space_text_idx(atoms: &[LineAtom]) -> Option<usize> {
    atoms.iter().rposition(
        |atom| matches!(atom, LineAtom::Text(t) if !t.text.trim_end_matches(' ').is_empty()),
    )
}

fn accumulate_trimmed_atom_width(
    ctx: &LineBuildCtx<'_>,
    atom: &LineAtom,
    idx: usize,
    last_text_idx: Option<usize>,
    acc: &mut TrimmedWidthAcc,
) -> Result<(), LayoutError> {
    match atom {
        LineAtom::Tab(_) => acc.prev_text_end = None,
        LineAtom::Drawing(d) => {
            acc.w += d.width_pt;
            acc.prev_text_end = None;
        }
        LineAtom::AttachmentCard(c) => {
            acc.w += c.card.rect.width();
            acc.prev_text_end = None;
        }
        LineAtom::Math(m) => {
            acc.w += m.math.rect.width();
            acc.prev_text_end = None;
        }
        LineAtom::Ruby(rb) => {
            acc.w += rb.ruby.inline_width_pt;
            acc.prev_text_end = None;
        }
        LineAtom::OrnamentGroup(og) => {
            acc.w += og.width_pt;
            acc.prev_text_end = None;
        }
        LineAtom::NoteRef(nr) => {
            let label = resolve_note_ref_label(nr, ctx.note_marks, ctx.active_note_id);
            if !label.is_empty() {
                acc.w += measure_text_advance(ctx, &label, &note_ref_run_style(nr))?;
            }
            acc.prev_text_end = None;
        }
        LineAtom::NoteSeparator(ns) => {
            acc.w += note_separator_rule_width(ctx.col_width, ns.is_continuation);
            acc.prev_text_end = None;
        }
        LineAtom::Text(t) => accumulate_trimmed_text_atom(ctx, t, idx, last_text_idx, acc)?,
        LineAtom::Hidden(_)
        | LineAtom::SoftHyphen(_)
        | LineAtom::Break(_)
        | LineAtom::BidiControl(_) => {}
    }
    Ok(())
}

fn accumulate_trimmed_text_atom(
    ctx: &LineBuildCtx<'_>,
    t: &TextAtom,
    idx: usize,
    last_text_idx: Option<usize>,
    acc: &mut TrimmedWidthAcc,
) -> Result<(), LayoutError> {
    let gap = acc
        .prev_text_end
        .as_ref()
        .and_then(|(pc, ps)| {
            t.text.chars().next().map(|fc| {
                cjk_boundary_gap(
                    *pc,
                    ps,
                    fc,
                    &t.style,
                    ctx.para_style,
                    ctx.compat,
                    ctx.char_grid.grid_type,
                )
            })
        })
        .unwrap_or(0.0);
    let tw = measure_text_advance(ctx, &t.text, &t.style)?;
    let sp_all = measure_text_spaces_w(ctx, &t.text, &t.style)?;
    acc.all_spaces_w += sp_all;
    if Some(idx) == last_text_idx {
        let trimmed = if ctx.compat.applies(CompatibilityRule::WrapTrailSpaces) {
            t.text.as_str()
        } else {
            t.text.trim_end_matches(' ')
        };
        let tr_w = measure_text_advance(ctx, trimmed, &t.style)?;
        acc.trimmed_w = acc.w + gap + tr_w;
        acc.internal_spaces_w += measure_text_spaces_w(ctx, trimmed, &t.style)?;
    } else if last_text_idx.is_none_or(|li| idx < li) {
        acc.internal_spaces_w += sp_all;
        acc.trimmed_w = acc.w + gap + tw;
    }
    acc.w += gap + tw;
    if let Some(last_ch) = t.text.chars().last() {
        acc.prev_text_end = Some((last_ch, t.style.clone()));
    }
    Ok(())
}

fn line_atoms_trimmed_and_spaces_w(
    ctx: &LineBuildCtx<'_>,
    atoms: &[LineAtom],
    line_idx: usize,
) -> Result<(f64, f64, f64), LayoutError> {
    let init_w = if line_idx == 0 {
        initial_line0_cursor_offset(ctx)?
    } else {
        0.0
    };
    let last_text_idx = find_last_non_trailing_space_text_idx(atoms);
    let mut acc = TrimmedWidthAcc {
        w: init_w,
        trimmed_w: init_w,
        ..TrimmedWidthAcc::default()
    };
    for (idx, atom) in atoms.iter().enumerate() {
        accumulate_trimmed_atom_width(ctx, atom, idx, last_text_idx, &mut acc)?;
    }
    Ok((acc.trimmed_w, acc.internal_spaces_w, acc.all_spaces_w))
}

fn should_trigger_auto_hyphen(
    ctx: &LineBuildCtx<'_>,
    txt: &TextAtom,
    split_in: &LineSplitInputs<'_>,
    best_fit: Option<usize>,
) -> Result<bool, LayoutError> {
    if !split_in.allow_auto_hyphen || txt.kind != PositionedRunKind::Text {
        return Ok(false);
    }
    if best_fit.is_none()
        && split_in.prev_char.is_some_and(char::is_alphabetic)
        && !txt.text.starts_with(' ')
    {
        return Ok(false);
    }
    let has_prior = !split_in.cur_atoms.is_empty();
    if !has_prior && best_fit.is_none() {
        return Ok(true);
    }
    let (used_before_pt, internal_spaces_w) = if let Some(b) = best_fit {
        let prefix_trimmed = txt.text[..b].trim_end_matches(' ');
        if prefix_trimmed.is_empty() {
            let (tr_w, int_sp, _) =
                line_atoms_trimmed_and_spaces_w(ctx, split_in.cur_atoms, split_in.line_idx)?;
            (tr_w, int_sp)
        } else {
            let (_, _, all_sp) =
                line_atoms_trimmed_and_spaces_w(ctx, split_in.cur_atoms, split_in.line_idx)?;
            let prefix_w = measure_text_advance(ctx, prefix_trimmed, &txt.style)?;
            let prefix_sp = measure_text_spaces_w(ctx, prefix_trimmed, &txt.style)?;
            (
                split_in.cur_w + split_in.boundary_gap + prefix_w,
                all_sp + prefix_sp,
            )
        }
    } else {
        let (tr_w, int_sp, _) =
            line_atoms_trimmed_and_spaces_w(ctx, split_in.cur_atoms, split_in.line_idx)?;
        (tr_w, int_sp)
    };
    let slack_pt = (split_in.avail - used_before_pt).max(0.0);
    let zone_pt = f64::from(ctx.hyphenation.hyphenation_zone_twips) / 20.0;
    if slack_pt > zone_pt + 1e-6 {
        return Ok(true);
    }
    let is_justified = effective_line_alignment(ctx.para_style) == ParagraphAlignment::Both;
    if is_justified && ctx.hyphenation.word_spacing.enabled && internal_spaces_w > 1e-6 {
        let desired_pct = f64::from(ctx.hyphenation.word_spacing.desired_pct.max(1));
        let base_sp = internal_spaces_w * (100.0 / desired_pct);
        let max_sp = base_sp * (f64::from(ctx.hyphenation.word_spacing.max_pct) / 100.0);
        let max_stretch = (max_sp - internal_spaces_w).max(0.0);
        if slack_pt > max_stretch + 1e-6 {
            return Ok(true);
        }
    }
    Ok(false)
}

fn find_auto_hyphen_split_byte(
    ctx: &LineBuildCtx<'_>,
    txt: &TextAtom,
    split_in: &LineSplitInputs<'_>,
    best_fit: Option<usize>,
    overflow_end: Option<usize>,
) -> Result<Option<usize>, LayoutError> {
    if !should_trigger_auto_hyphen(ctx, txt, split_in, best_fit)? {
        return Ok(None);
    }
    let seg_start = best_fit.unwrap_or(0);
    let seg_end = overflow_end.unwrap_or(txt.text.len());
    let Some((word_rel_start, word)) = extract_hyphenatable_word(&txt.text[seg_start..seg_end])
    else {
        return Ok(None);
    };
    let lang_tag = LanguageTag::from_ooxml(txt.style.lang.as_deref());
    let Some(hyph) = ctx.hyphenators.resolve(&lang_tag) else {
        return Ok(None);
    };
    let word_opts = HyphenationWordOptions {
        min_word_length: ctx.hyphenation.min_word_length,
        min_leading_chars: ctx.hyphenation.min_leading_chars,
        min_trailing_chars: ctx.hyphenation.min_trailing_chars,
        hyphenate_caps: ctx.hyphenation.hyphenate_caps,
    };
    let splits = hyph.hyphenate_word(word, word_opts);
    if splits.is_empty() {
        return Ok(None);
    }
    let hyphen_w = measure_text_advance(ctx, "-", &txt.style)?;
    for rel_split in splits.into_iter().rev() {
        let abs_split = seg_start + word_rel_start + rel_split;
        if abs_split == 0 || abs_split >= txt.text.len() || txt.text[..abs_split].ends_with('-') {
            continue;
        }
        let prefix_w = measure_text_advance(ctx, &txt.text[..abs_split], &txt.style)?;
        if prefix_w + hyphen_w <= split_in.rem + 1e-6 {
            return Ok(Some(abs_split));
        }
    }
    Ok(None)
}

fn wrap_trail_space_split(
    ctx: &LineBuildCtx<'_>,
    txt: &TextAtom,
    remaining_w: f64,
) -> Result<Option<usize>, LayoutError> {
    if !ctx.compat.applies(CompatibilityRule::WrapTrailSpaces) || !txt.text.ends_with(' ') {
        return Ok(None);
    }
    let trimmed_end = txt.text.trim_end_matches(' ').len();
    if trimmed_end == 0 || trimmed_end >= txt.text.len() {
        return Ok(None);
    }
    let trimmed_w = measure_text_advance(ctx, &txt.text[..trimmed_end], &txt.style)?;
    if trimmed_w > remaining_w + 1e-6 {
        return Ok(None);
    }
    let mut fit_idx = trimmed_end;
    for (i, _) in txt.text[trimmed_end..].char_indices().skip(1) {
        let abs = trimmed_end + i;
        if measure_text_advance(ctx, &txt.text[..abs], &txt.style)? <= remaining_w + 1e-6 {
            fit_idx = abs;
        } else {
            break;
        }
    }
    Ok(Some(fit_idx))
}

fn split_text_atom_at_width(
    ctx: &LineBuildCtx<'_>,
    txt: &TextAtom,
    split_in: LineSplitInputs<'_>,
) -> Result<SplitTextOutcome, LayoutError> {
    let (best_fit, overflow_end) = scan_linebreaks_for_split(ctx, txt, split_in.rem)?;
    let has_prior_on_line = !split_in.cur_atoms.is_empty();

    let auto_hyphen_split =
        find_auto_hyphen_split_byte(ctx, txt, &split_in, best_fit, overflow_end)?;
    let trail_space_split = if auto_hyphen_split.is_none() && best_fit.is_none() {
        wrap_trail_space_split(ctx, txt, split_in.rem)?
    } else {
        None
    };
    let mut emit_synthetic_hyphen = false;
    let mut had_emergency_break = false;

    let split_at = if let Some(h_split) = auto_hyphen_split {
        emit_synthetic_hyphen = true;
        h_split
    } else if let Some(b) = best_fit.or(trail_space_split) {
        b
    } else if has_prior_on_line {
        return Ok(SplitTextOutcome {
            head: None,
            synthetic_hyphen: None,
            tail: Some(txt.clone()),
            had_emergency_break: false,
        });
    } else {
        had_emergency_break = true;
        // Emergency break inside single overlong unbreakable word.
        let mut fallback = txt
            .text
            .char_indices()
            .nth(1)
            .map_or(txt.text.len(), |(i, _)| i);
        for (i, _) in txt.text.char_indices().skip(1) {
            let w = measure_text_advance(ctx, &txt.text[..i], &txt.style)?;
            if w > split_in.rem + 1e-6 {
                break;
            }
            fallback = i;
        }
        fallback
    };

    let head_str = &txt.text[..split_at];
    let tail_str = &txt.text[split_at..];
    let head_u16 = head_str.encode_utf16().count() as u32;
    let tail_u16 = tail_str.encode_utf16().count() as u32;

    let (head_len, tail_start, tail_len) = if txt.kind == PositionedRunKind::Text {
        (
            head_u16.min(txt.utf16_len),
            txt.utf16_start.saturating_add(head_u16),
            tail_u16,
        )
    } else {
        let clamped_head = head_u16.min(txt.utf16_len);
        (
            clamped_head,
            txt.utf16_start.saturating_add(clamped_head),
            txt.utf16_len.saturating_sub(clamped_head),
        )
    };

    let head = TextAtom {
        node_id: txt.node_id,
        text: head_str.to_owned(),
        utf16_start: txt.utf16_start,
        utf16_len: head_len,
        style: txt.style.clone(),
        hyperlink: txt.hyperlink.clone(),
        kind: txt.kind,
        revision_decoration: txt.revision_decoration,
    };
    let synthetic_hyphen = emit_synthetic_hyphen.then(|| TextAtom {
        node_id: txt.node_id,
        text: "-".to_owned(),
        utf16_start: tail_start,
        utf16_len: 0,
        style: txt.style.clone(),
        hyperlink: txt.hyperlink.clone(),
        kind: PositionedRunKind::SyntheticHyphen,
        revision_decoration: txt.revision_decoration,
    });
    let tail = TextAtom {
        node_id: txt.node_id,
        text: tail_str.to_owned(),
        utf16_start: tail_start,
        utf16_len: tail_len,
        style: txt.style.clone(),
        hyperlink: txt.hyperlink.clone(),
        kind: txt.kind,
        revision_decoration: txt.revision_decoration,
    };
    Ok(SplitTextOutcome {
        head: Some(head),
        synthetic_hyphen,
        tail: Some(tail),
        had_emergency_break,
    })
}

fn line_start_indent(para_style: &ResolvedParagraphStyle, line_index: usize) -> f64 {
    if line_index == 0 {
        para_style.indent_left_pt + para_style.indent_first_line_pt
            - para_style.indent_hanging_pt
    } else {
        para_style.indent_left_pt
    }
}

fn line_visual_horizontal_bounds(
    para_style: &ResolvedParagraphStyle,
    col_width: f64,
    line_index: usize,
    char_grid_pitch_pt: Option<f64>,
) -> (f64, f64) {
    let start_indent = line_start_indent(para_style, line_index);
    let end_indent = para_style.indent_right_pt;
    let (mut left, mut right) = if para_style.bidi() {
        let l = end_indent;
        let r = (col_width - start_indent).max(l + 12.0);
        (l, r)
    } else {
        let l = start_indent;
        let r = (col_width - end_indent).max(l + 12.0);
        (l, r)
    };
    if let Some(char_pitch) = char_grid_pitch_pt
        && char_pitch > 0.0
        && para_style.snap_to_grid()
        && para_style.adjust_right_ind()
    {
        let raw_w = (right - left).max(12.0);
        let snapped_w = ((raw_w + 1e-6) / char_pitch).floor() * char_pitch;
        if snapped_w >= 12.0 && snapped_w < raw_w - 1e-6 {
            if para_style.bidi() {
                left = right - snapped_w;
            } else {
                right = left + snapped_w;
            }
        }
    }
    (left, right)
}

fn line_start_rel(ctx: &LineBuildCtx<'_>, line_index: usize) -> f64 {
    line_start_indent(ctx.para_style, line_index)
}

pub(crate) fn line_available_width(ctx: &LineBuildCtx<'_>, line_index: usize) -> f64 {
    let (wrap_col_w, pitch) = if ctx.no_wrap {
        (ctx.col_width.max(10_000.0), None)
    } else {
        (ctx.col_width, ctx.char_grid_pitch_pt())
    };
    let (start, end) = line_visual_horizontal_bounds(ctx.para_style, wrap_col_w, line_index, pitch);
    (end - start).max(12.0)
}

fn next_tab_stop_rel(
    abs_rel_x: f64,
    para_style: &ResolvedParagraphStyle,
    default_tab_stop_pt: f64,
) -> f64 {
    for stop in para_style.tab_stops.iter() {
        if !matches!(
            stop.alignment,
            TabStopAlignment::Clear | TabStopAlignment::Bar
        ) && stop.position_pt > abs_rel_x + 1e-6
        {
            return stop.position_pt;
        }
    }
    let step = default_tab_stop_pt.max(6.0);
    ((abs_rel_x / step + 1e-9).floor() + 1.0) * step
}

pub(crate) fn measure_text_advance(
    ctx: &LineBuildCtx<'_>,
    text: &str,
    style: &ResolvedRunStyle,
) -> Result<f64, LayoutError> {
    if text.is_empty() {
        return Ok(0.0);
    }
    if ctx.vertical_mode == VerticalLayoutMode::Horizontal {
        return measure_text_advance_horizontal(ctx, text, style);
    }
    measure_text_advance_vertical(ctx, text, style)
}

fn measure_text_advance_horizontal(
    ctx: &LineBuildCtx<'_>,
    text: &str,
    style: &ResolvedRunStyle,
) -> Result<f64, LayoutError> {
    let mut total = 0.0_f64;
    let is_rtl = ctx.para_style.bidi() && contains_rtl_char(text);
    let mut prev_last_char: Option<char> = None;
    for (seg_text, script) in split_by_script(text) {
        if let (Some(prev_ch), Some(first_ch)) = (prev_last_char, seg_text.chars().next()) {
            total += cjk_boundary_gap(
                prev_ch,
                style,
                first_ch,
                style,
                ctx.para_style,
                ctx.compat,
                ctx.char_grid.grid_type,
            );
        }
        let shaped = shape_slice(seg_text, style, is_rtl, script, ctx.compat, ctx.measurer)?;
        total += apply_cjk_and_space_adjustments(ctx, seg_text, &shaped, style);
        if let Some(last_ch) = seg_text.chars().last() {
            prev_last_char = Some(last_ch);
        }
    }
    Ok(total)
}

fn measure_text_advance_vertical(
    ctx: &LineBuildCtx<'_>,
    text: &str,
    style: &ResolvedRunStyle,
) -> Result<f64, LayoutError> {
    let mut total = 0.0_f64;
    let is_rtl = ctx.para_style.bidi() && contains_rtl_char(text);
    let mut prev_last_char: Option<char> = None;

    for (seg_text, script) in split_by_script(text) {
        let sub_runs =
            split_vertical_runs_in_slice(seg_text, style, script, ctx.vertical_mode, ctx.measurer);
        for (_, piece, run_orient) in sub_runs {
            if let (Some(prev_ch), Some(first_ch)) = (prev_last_char, piece.chars().next()) {
                total += cjk_boundary_gap(
                    prev_ch,
                    style,
                    first_ch,
                    style,
                    ctx.para_style,
                    ctx.compat,
                    ctx.char_grid.grid_type,
                );
            }
            let shaped = shape_slice_with_vertical(
                piece,
                style,
                is_rtl,
                script,
                ctx.compat,
                ctx.measurer,
                run_orient.is_upright_vertical(),
            )?;
            total += if shaped.is_vertical {
                shaped.vertical_advance_pt()
            } else {
                apply_cjk_and_space_adjustments(ctx, piece, &shaped, style)
            };
            if let Some(last_ch) = piece.chars().last() {
                prev_last_char = Some(last_ch);
            }
        }
    }
    Ok(total)
}

fn shape_slice(
    text: &str,
    style: &ResolvedRunStyle,
    is_rtl: bool,
    script: Script,
    compat: &CompatibilityProfile,
    measurer: &dyn TextMeasurer,
) -> Result<ShapedRun, LayoutError> {
    shape_slice_with_vertical(text, style, is_rtl, script, compat, measurer, false)
}

pub(crate) fn shape_slice_with_vertical(
    text: &str,
    style: &ResolvedRunStyle,
    is_rtl: bool,
    script: Script,
    compat: &CompatibilityProfile,
    measurer: &dyn TextMeasurer,
    vertical: bool,
) -> Result<ShapedRun, LayoutError> {
    let size = effective_run_font_size(style);
    let primary = primary_family_for_script(style, script);
    let spec = FontFallbackSpec {
        ascii: style.font_family.as_deref().or(Some(primary)),
        h_ansi: style.font_family.as_deref().or(Some(primary)),
        east_asia: style.font_family_east_asia.as_deref(),
        cs: style.font_family_cs(),
        hint: None,
    };
    let mut opts = ShapingOptions {
        font_size_pt: f64::from(size),
        char_scale_pct: f64::from(style.horizontal_scale_pct),
        tracking_pt: f64::from(style.letter_spacing_pt),
        optional_ligatures: compat.applies(CompatibilityRule::OptionalLigatures)
            || style.optional_ligatures(),
        kerning_min_pt: if style.kerning_enabled() {
            Some(f64::from(style.kerning_min_pt))
        } else {
            None
        },
        bold: style.is_bold(),
        italic: style.is_italic(),
        small_caps: style.is_small_caps(),
        all_caps: style.is_caps(),
        opentype: style.opentype(),
        vertical,
        ..ShapingOptions::default()
    };
    if let Some(vars) = style.variations() {
        opts.with_variations(vars.as_ref());
    }
    let cow_text: Cow<'_, str> =
        if compat.applies(CompatibilityRule::DoNotLeaveBackslashAlone) && text.contains('\\') {
            Cow::Owned(text.replace('\\', "\u{00A5}"))
        } else {
            Cow::Borrowed(text)
        };
    measurer
        .shape_text(&cow_text, &spec, is_rtl, script, &opts)
        .map_err(|e| LayoutError::InvalidDefinition(e.to_string()))
}

pub(crate) fn split_vertical_runs_in_slice<'a>(
    text: &'a str,
    style: &ResolvedRunStyle,
    script: Script,
    mode: VerticalLayoutMode,
    measurer: &dyn TextMeasurer,
) -> Vec<(usize, &'a str, VerticalRunOrientation)> {
    if text.is_empty() {
        return Vec::new();
    }
    if !mode.uses_uax50() {
        let uniform = resolve_char_run_orientation(' ', mode, false);
        return vec![(0, text, uniform)];
    }
    let primary = primary_family_for_script(style, script);
    let spec = FontFallbackSpec {
        ascii: style.font_family.as_deref().or(Some(primary)),
        h_ansi: style.font_family.as_deref().or(Some(primary)),
        east_asia: style.font_family_east_asia.as_deref(),
        cs: style.font_family_cs(),
        hint: None,
    };
    let check_opts = ShapingOptions {
        font_size_pt: f64::from(effective_run_font_size(style)),
        bold: style.is_bold(),
        italic: style.is_italic(),
        ..ShapingOptions::default()
    };
    let mut out = Vec::new();
    let mut seg_start = 0usize;
    let mut cur_orient: Option<VerticalRunOrientation> = None;
    for (idx, ch) in text.char_indices() {
        let tr_subst = if uax50_vertical_orientation(ch) == VerticalOrientation::TransformedRotated
        {
            measurer.supports_vert_subst(ch, &spec, script, &check_opts)
        } else {
            false
        };
        let orient = resolve_char_run_orientation(ch, mode, tr_subst);
        if let Some(prev) = cur_orient
            && prev != orient
        {
            out.push((seg_start, &text[seg_start..idx], prev));
            seg_start = idx;
        }
        cur_orient = Some(orient);
    }
    if let Some(last) = cur_orient {
        out.push((seg_start, &text[seg_start..], last));
    }
    out
}

pub(crate) fn effective_run_font_size(style: &ResolvedRunStyle) -> f32 {
    let base = style.font_size_pt.max(1.0);
    match style.vertical_align {
        VerticalAlign::Baseline => base,
        VerticalAlign::Superscript | VerticalAlign::Subscript => (base * 0.65).max(1.0),
    }
}

fn is_east_asian_script(sc: Script) -> bool {
    matches!(
        sc,
        Script::Han | Script::Hiragana | Script::Katakana | Script::Hangul | Script::Bopomofo
    )
}

fn primary_family_for_script(style: &ResolvedRunStyle, script: Script) -> &str {
    if is_east_asian_script(script) {
        style
            .font_family_east_asia
            .as_deref()
            .or(style.font_family.as_deref())
            .unwrap_or(DEFAULT_FONT_FAMILY)
    } else if matches!(
        script,
        Script::Arabic | Script::Hebrew | Script::Syriac | Script::Thaana
    ) {
        style
            .font_family_cs()
            .or(style.font_family.as_deref())
            .unwrap_or(DEFAULT_FONT_FAMILY)
    } else {
        style.font_family.as_deref().unwrap_or(DEFAULT_FONT_FAMILY)
    }
}

pub(crate) fn split_by_script(text: &str) -> Vec<(&str, Script)> {
    if text.is_empty() {
        return Vec::new();
    }
    let mut out = Vec::new();
    let mut start = 0usize;
    let mut cur_script = None;
    for (idx, ch) in text.char_indices() {
        let sc = ch.script();
        if matches!(sc, Script::Common | Script::Inherited) {
            continue;
        }
        match cur_script {
            None => cur_script = Some(sc),
            Some(prev) if prev != sc => {
                if idx > start {
                    out.push((&text[start..idx], prev));
                    start = idx;
                }
                cur_script = Some(sc);
            }
            Some(_) => {}
        }
    }
    if start < text.len() {
        out.push((&text[start..], cur_script.unwrap_or(Script::Latin)));
    }
    out
}

fn desired_word_spacing_scale(
    para_style: &ResolvedParagraphStyle,
    hyphenation: HyphenationSettings,
) -> Option<f64> {
    if hyphenation.word_spacing.enabled
        && effective_line_alignment(para_style) == ParagraphAlignment::Both
        && hyphenation.word_spacing.desired_pct != 100
    {
        Some(f64::from(hyphenation.word_spacing.desired_pct) / 100.0)
    } else {
        None
    }
}

fn effective_space_advance_pt(
    raw_adv: f64,
    is_ascii_space: bool,
    balanced_target: Option<f64>,
) -> f64 {
    if is_ascii_space && let Some(target) = balanced_target {
        target
    } else {
        raw_adv.max(0.0)
    }
}

fn desired_ws_text_delta(
    ctx: &LineBuildCtx<'_>,
    text: &str,
    shaped: &ShapedRun,
    style: &ResolvedRunStyle,
    balanced_target: Option<f64>,
    ws_scale: f64,
) -> f64 {
    let ascii_space_u16 = collect_space_utf16_offsets(text, false);
    let word_space_u16 = collect_space_utf16_offsets(text, true);
    let mut delta = 0.0_f64;
    if !shaped.glyphs.is_empty() {
        for g in &shaped.glyphs {
            if word_space_u16.binary_search(&g.cluster_utf16).is_ok() {
                let is_ascii_sp = ascii_space_u16.binary_search(&g.cluster_utf16).is_ok();
                let adv = effective_space_advance_pt(g.x_advance_pt, is_ascii_sp, balanced_target);
                delta += adv * (ws_scale - 1.0);
            }
        }
        return delta;
    }
    if !word_space_u16.is_empty() {
        let fam = style.font_family.as_deref().unwrap_or(DEFAULT_FONT_FAMILY);
        let raw_sp = measurer_space_pt(ctx.measurer, fam, style);
        for &u16_off in &word_space_u16 {
            let is_ascii_sp = ascii_space_u16.binary_search(&u16_off).is_ok();
            let adv = effective_space_advance_pt(raw_sp, is_ascii_sp, balanced_target);
            delta += adv * (ws_scale - 1.0);
        }
    }
    delta
}

fn hangul_fixed_width_pt(style: &ResolvedRunStyle) -> f64 {
    f64::from(effective_run_font_size(style)) * (f64::from(style.horizontal_scale_pct) / 100.0)
}

fn collect_hangul_utf16_offsets(text: &str) -> Vec<u32> {
    let mut out = Vec::new();
    let mut u16 = 0u32;
    for ch in text.chars() {
        if ch.script() == Script::Hangul {
            out.push(u16);
        }
        u16 += ch.len_utf16() as u32;
    }
    out
}

fn is_cjk_grid_char(ch: char, style: &ResolvedRunStyle, para_has_cjk: bool) -> bool {
    is_east_asian_script(ch.script())
        || ('\u{3000}'..='\u{303F}').contains(&ch)
        || ('\u{FF01}'..='\u{FF60}').contains(&ch)
        || ('\u{FFE0}'..='\u{FFE6}').contains(&ch)
        || ((style.east_asian_font_authored() || para_has_cjk)
            && matches!(
                ch,
                '\u{2014}' | '\u{2018}' | '\u{2019}' | '\u{201C}' | '\u{201D}' | '\u{2025}' | '\u{2026}'
            ))
}

fn collect_cjk_grid_utf16_offsets(
    text: &str,
    style: &ResolvedRunStyle,
    para_has_cjk: bool,
) -> Vec<u32> {
    let mut out = Vec::new();
    let mut u16 = 0u32;
    for ch in text.chars() {
        if is_cjk_grid_char(ch, style, para_has_cjk) {
            out.push(u16);
        }
        u16 += ch.len_utf16() as u32;
    }
    out
}

fn char_grid_slot_advance(
    char_grid: CharGridSpec,
    base_ea_size_pt: f64,
    style: &ResolvedRunStyle,
) -> Option<f64> {
    let pitch = char_grid.char_pitch_pt(base_ea_size_pt)?;
    let run_em = f64::from(effective_run_font_size(style))
        * (f64::from(style.horizontal_scale_pct) / 100.0);
    let slots = ((run_em - 0.01) / base_ea_size_pt.max(1.0))
        .ceil()
        .max(1.0);
    Some(slots * pitch)
}

fn apply_cjk_and_space_adjustments(
    ctx: &LineBuildCtx<'_>,
    text: &str,
    shaped: &ShapedRun,
    style: &ResolvedRunStyle,
) -> f64 {
    let base_w = shaped.width_pt;
    let mut delta = 0.0_f64;

    let char_grid_slot = if ctx.is_char_grid_active(style) {
        let offs = collect_cjk_grid_utf16_offsets(text, style, ctx.para_has_cjk);
        let slot = char_grid_slot_advance(ctx.char_grid, ctx.default_ea_font_size_pt, style);
        slot.filter(|_| !offs.is_empty()).map(|s| (offs, s))
    } else {
        None
    };
    if let Some((ref grid_u16, slot_w)) = char_grid_slot {
        if !shaped.glyphs.is_empty() {
            for g in &shaped.glyphs {
                if grid_u16.binary_search(&g.cluster_utf16).is_ok() {
                    delta += slot_w - g.x_advance_pt;
                }
            }
        } else {
            delta += grid_u16.len() as f64 * slot_w - base_w;
        }
    } else if ctx.compat.applies(CompatibilityRule::DisplayHangulFixedWidth) {
        let hangul_u16 = collect_hangul_utf16_offsets(text);
        if !hangul_u16.is_empty() {
            let em_w = hangul_fixed_width_pt(style);
            if !shaped.glyphs.is_empty() {
                for g in &shaped.glyphs {
                    if hangul_u16.binary_search(&g.cluster_utf16).is_ok() {
                        delta += em_w - g.x_advance_pt;
                    }
                }
            } else {
                delta += hangul_u16.len() as f64 * em_w - base_w;
            }
        }
    }

    let balanced_target = balanced_ascii_space_target_pt(style, ctx.para_has_cjk, ctx.compat);
    if let Some(target) = balanced_target {
        if !shaped.glyphs.is_empty() {
            let ascii_space_u16 = collect_space_utf16_offsets(text, false);
            for g in &shaped.glyphs {
                if ascii_space_u16.binary_search(&g.cluster_utf16).is_ok() {
                    delta += target - g.x_advance_pt;
                }
            }
        } else {
            let space_count = text.bytes().filter(|&b| b == b' ').count() as f64;
            if space_count > 0.0 {
                let fam = style.font_family.as_deref().unwrap_or(DEFAULT_FONT_FAMILY);
                let raw_space = measurer_space_pt(ctx.measurer, fam, style);
                delta += space_count * (target - raw_space);
            }
        }
    }

    if let Some(ws_scale) = desired_word_spacing_scale(ctx.para_style, ctx.hyphenation) {
        delta += desired_ws_text_delta(ctx, text, shaped, style, balanced_target, ws_scale);
    }

    delta += cjk_extra_width_only(
        text,
        style,
        ctx.para_style,
        ctx.compat,
        ctx.char_grid.grid_type,
    );

    (base_w + delta).max(0.0)
}

pub(crate) fn cjk_boundary_gap(
    left_char: char,
    left_style: &ResolvedRunStyle,
    right_char: char,
    right_style: &ResolvedRunStyle,
    para_style: &ResolvedParagraphStyle,
    compat: &CompatibilityProfile,
    doc_grid_type: DocGridType,
) -> f64 {
    if doc_grid_type == DocGridType::SnapToChars && para_style.snap_to_grid() {
        return 0.0;
    }
    let a_ea = is_east_asian_script(left_char.script());
    let b_ea = is_east_asian_script(right_char.script());
    let a_lat_dig = left_char.is_ascii_alphanumeric();
    let b_lat_dig = right_char.is_ascii_alphanumeric();
    let active = (a_ea && b_lat_dig && should_autospace(para_style, right_char))
        || (a_lat_dig && b_ea && should_autospace(para_style, left_char));
    if !active {
        return 0.0;
    }
    let ea_style = if a_ea { left_style } else { right_style };
    if !ea_style.east_asian_font_authored() {
        return 0.0;
    }
    let left_size = f64::from(effective_run_font_size(left_style));
    if a_ea {
        left_size * 0.25
    } else if compat.applies(CompatibilityRule::BalanceSingleByteDoubleByteWidth) {
        balanced_space_width_pt(left_style) * 0.5
    } else {
        left_size * 0.25
    }
}

fn balanced_space_width_pt(style: &ResolvedRunStyle) -> f64 {
    let size = f64::from(effective_run_font_size(style));
    if style.east_asian_font_authored() {
        size * 0.5
    } else {
        let fam = style.font_family.as_deref().unwrap_or(DEFAULT_FONT_FAMILY);
        let avg = authored_average_width_styled(fam, style.is_bold(), style.is_italic())
            .map_or(1024.0, f64::from);
        (size * avg) / 2048.0
    }
}

fn should_autospace(para_style: &ResolvedParagraphStyle, ascii_ch: char) -> bool {
    if ascii_ch.is_ascii_digit() {
        para_style.auto_space_dn()
    } else {
        para_style.auto_space_de()
    }
}

fn contains_rtl_char(text: &str) -> bool {
    text.chars().any(|c| {
        matches!(
            c.script(),
            Script::Hebrew | Script::Arabic | Script::Syriac | Script::Thaana
        )
    })
}

fn materialize_line_boxes(
    ctx: &LineBuildCtx<'_>,
    logical_lines: &[(Vec<LineAtom>, bool, bool)],
) -> Result<Vec<LineBox>, LayoutError> {
    materialize_line_boxes_from(ctx, logical_lines, 0)
}

fn materialize_line_boxes_from(
    ctx: &LineBuildCtx<'_>,
    logical_lines: &[(Vec<LineAtom>, bool, bool)],
    line_idx_base: usize,
) -> Result<Vec<LineBox>, LayoutError> {
    materialize_line_boxes_with_start(ctx, logical_lines, line_idx_base, None)
}

fn materialize_line_boxes_with_start(
    ctx: &LineBuildCtx<'_>,
    logical_lines: &[(Vec<LineAtom>, bool, bool)],
    line_idx_base: usize,
    first_line_start_override: Option<f64>,
) -> Result<Vec<LineBox>, LayoutError> {
    let total = logical_lines.len();
    let mut out = Vec::with_capacity(total);
    for (idx, (atoms, ended_manual, ended_page)) in logical_lines.iter().enumerate() {
        let is_last = idx + 1 == total;
        let line_index = line_idx_base + idx;
        let (mut start_rel, end_rel) = line_visual_horizontal_bounds(
            ctx.para_style,
            ctx.col_width,
            line_index,
            ctx.char_grid_pitch_pt(),
        );
        if line_index == 0
            && let Some(over_x) = first_line_start_override
        {
            start_rel = start_rel.max(over_x);
        }
        let lb = build_single_line_box_in_bounds(
            ctx,
            SingleLineBounds {
                line_index,
                is_last_line: is_last,
                ended_by_manual_break: *ended_manual,
                ended_by_page_break: *ended_page,
                start_rel,
                end_rel,
            },
            atoms,
        )?;
        out.push(lb);
    }
    Ok(out)
}

struct SingleLineBounds {
    line_index: usize,
    is_last_line: bool,
    ended_by_manual_break: bool,
    ended_by_page_break: bool,
    start_rel: f64,
    end_rel: f64,
}

fn build_single_line_box_in_bounds(
    ctx: &LineBuildCtx<'_>,
    bounds: SingleLineBounds,
    atoms: &[LineAtom],
) -> Result<LineBox, LayoutError> {
    let SingleLineBounds {
        line_index,
        is_last_line,
        ended_by_manual_break,
        ended_by_page_break,
        start_rel,
        end_rel,
    } = bounds;
    let mut adjusted_atoms: Vec<LineAtom> = atoms.to_vec();
    if !ctx
        .compat
        .applies(CompatibilityRule::UnderlineTrailingSpaces)
    {
        strip_trailing_space_underline(&mut adjusted_atoms);
    }
    let atoms = adjusted_atoms.as_slice();

    let (utf16_start, utf16_end) = line_utf16_bounds(atoms);

    let segments = split_atoms_on_tabs(atoms);
    let has_tabs = segments.len() > 1;
    let mut all_runs: Vec<PositionedRun> = Vec::new();
    let mut all_spacers: Vec<InlineSpacerBox> = Vec::new();
    let mut tab_leaders: Vec<TabLeaderBox> = Vec::new();
    let mut inline_borders: Vec<BorderBox> = Vec::new();
    let mut shadings: Vec<ShadingBox> = Vec::new();
    let mut word_space_glyphs: BTreeSet<(usize, usize)> = BTreeSet::new();
    let mut line_marks = LineMarkCollector::default();
    let mut max_line_gap_pt = 0.0_f64;

    let mut pen_rel = start_rel;
    let mut list_bullet_image: Option<ListMarkerImage> = None;
    if line_index == 0
        && let Some(marker) = ctx.marker
    {
        let (next_pen, bullet_img) =
            emit_list_marker_on_line(ctx, marker, start_rel, &mut all_runs, &mut max_line_gap_pt)?;
        pen_rel = next_pen;
        list_bullet_image = bullet_img;
    }

    let mut has_anchored_tab = false;
    let forget_last_tab = ctx.compat.applies(CompatibilityRule::ForgetLastTabAlignment)
        && effective_line_alignment(ctx.para_style) != ParagraphAlignment::Left;
    if ctx.para_style.bidi() && has_tabs {
        let pre_rtl_runs_empty = all_runs.is_empty();
        has_anchored_tab = layout_rtl_tabbed_segments(
            ctx,
            &segments,
            (start_rel, end_rel),
            pen_rel,
            &mut TabbedSegmentOut {
                runs: &mut all_runs,
                spacers: &mut all_spacers,
                tab_leaders: &mut tab_leaders,
                shadings: &mut shadings,
                inline_borders: &mut inline_borders,
                word_space_glyphs: &mut word_space_glyphs,
                marks: &mut line_marks,
                max_line_gap_pt: &mut max_line_gap_pt,
            },
        )?;
        if pre_rtl_runs_empty
            && pen_rel > start_rel
            && let Some(ref mut img) = list_bullet_image
        {
            let dx = end_rel - img.rect.x1;
            img.rect.x0 += dx;
            img.rect.x1 += dx;
        }
    } else {
        let seg_count = segments.len();
        for (seg_idx, (tab_opt, seg_atoms)) in segments.iter().enumerate() {
            if let Some(tab) = tab_opt {
                let stop = resolve_tab_stop_for_atom(tab, pen_rel, ctx);
                let ignore_this_anchor = forget_last_tab && seg_idx + 1 == seg_count;
                if !ignore_this_anchor
                    && (tab.positional.is_some()
                        || matches!(
                            stop.alignment,
                            TabStopAlignment::Center
                                | TabStopAlignment::Right
                                | TabStopAlignment::Decimal
                        ))
                {
                    has_anchored_tab = true;
                }
                let stop_pos = if stop.alignment == TabStopAlignment::Right && tab.positional.is_none()
                {
                    stop.position_pt.min(end_rel)
                } else {
                    stop.position_pt
                };
                let mut seg = SegmentBuffers::default();
                let mut seg_decimal_x: Option<f64> = None;
                let seg_w = layout_visual_segment(
                    ctx,
                    seg_atoms,
                    0.0,
                    &mut SegmentOut {
                        runs: &mut seg.runs,
                        spacers: &mut seg.spacers,
                        shadings: &mut seg.shadings,
                        inline_borders: &mut seg.borders,
                        word_space_glyphs: &mut seg.spaces,
                        marks: &mut seg.marks,
                        max_line_gap_pt: &mut max_line_gap_pt,
                        first_decimal_x_pt: &mut seg_decimal_x,
                    },
                )?;
                let seg_start_rel =
                    align_tab_segment(pen_rel, stop_pos, stop.alignment, seg_w, seg_decimal_x);
                let gap_w = (seg_start_rel - pen_rel).max(0.0);
                let mut tabbed_out = TabbedSegmentOut {
                    runs: &mut all_runs,
                    spacers: &mut all_spacers,
                    tab_leaders: &mut tab_leaders,
                    shadings: &mut shadings,
                    inline_borders: &mut inline_borders,
                    word_space_glyphs: &mut word_space_glyphs,
                    marks: &mut line_marks,
                    max_line_gap_pt: &mut max_line_gap_pt,
                };
                push_tab_spacer_and_leader(ctx, tab, &stop, (pen_rel, gap_w), &mut tabbed_out)?;
                merge_shifted_segment(seg, seg_start_rel, &mut tabbed_out);
                pen_rel = seg_start_rel + seg_w;
            } else {
                let run_start = all_runs.len();
                let spacer_start = all_spacers.len();
                let sh_start = shadings.len();
                let bd_start = inline_borders.len();
                let mark_start = line_marks.point_marks.len();
                let mut unused_decimal_x: Option<f64> = None;
                let seg_w = layout_visual_segment(
                    ctx,
                    seg_atoms,
                    pen_rel,
                    &mut SegmentOut {
                        runs: &mut all_runs,
                        spacers: &mut all_spacers,
                        shadings: &mut shadings,
                        inline_borders: &mut inline_borders,
                        word_space_glyphs: &mut word_space_glyphs,
                        marks: &mut line_marks,
                        max_line_gap_pt: &mut max_line_gap_pt,
                        first_decimal_x_pt: &mut unused_decimal_x,
                    },
                )?;
                let has_prefix_item = seg_idx > 0
                    || list_bullet_image.is_some()
                    || spacer_start > 0
                    || run_start > 0;
                let compressed_w = apply_top_line_punct_if_needed(
                    ctx,
                    seg_atoms,
                    has_prefix_item,
                    TopLinePunctTargets {
                        runs: &mut all_runs[run_start..],
                        spacers: &mut all_spacers[spacer_start..],
                        shadings: &mut shadings[sh_start..],
                        inline_borders: &mut inline_borders[bd_start..],
                        point_marks: &mut line_marks.point_marks[mark_start..],
                    },
                );
                pen_rel += (seg_w - compressed_w).max(0.0);
            }
        }
    }

    apply_post_segments_horizontal_alignment(
        ctx,
        atoms,
        (
            has_tabs,
            has_anchored_tab,
            is_last_line,
            ended_by_manual_break,
            ended_by_page_break,
        ),
        (start_rel, end_rel),
        &word_space_glyphs,
        LineAlignTargets {
            runs: &mut all_runs,
            spacers: &mut all_spacers,
            shadings: &mut shadings,
            inline_borders: &mut inline_borders,
            point_marks: &mut line_marks.point_marks,
            tab_leaders: &mut tab_leaders,
            list_bullet_image: list_bullet_image.as_mut(),
        },
    );

    for stop in ctx.para_style.tab_stops.iter() {
        if stop.alignment == TabStopAlignment::Bar {
            let bar_x = if ctx.para_style.bidi() {
                ctx.col_width - stop.position_pt
            } else {
                stop.position_pt
            };
            inline_borders.push(BorderBox {
                edge: BorderEdgeKind::Bar,
                rect: Rect::new(bar_x, 0.0, bar_x + 0.75, ctx.empty_height_pt),
                style_val: Arc::from("single"),
                width_pt: 0.75,
                color: RgbColor::new(0, 0, 0),
                shadow: false,
            });
        }
    }

    let (max_asc, max_desc, line_h, baseline_rel) = compute_line_vertical_metrics(
        &all_runs,
        &all_spacers,
        list_bullet_image.as_ref(),
        max_line_gap_pt,
        ctx,
    );
    if let Some(ref mut img) = list_bullet_image {
        let h = img.rect.height();
        let y0 = (baseline_rel - h).max(0.0);
        img.rect = Rect::new(img.rect.x0, y0, img.rect.x1, y0 + h);
    }
    for r in &mut all_runs {
        let r_base = run_aligned_baseline_y(
            ctx.para_style.text_alignment,
            baseline_rel,
            max_asc,
            max_desc,
            r,
        );
        r.baseline_y_pt = r_base;
        if !r.vertical_orientation.is_upright_vertical() {
            for g in Arc::make_mut(&mut r.glyphs) {
                g.y_pt = r_base as f32;
            }
        }
    }
    for sp in &mut all_spacers {
        match &mut sp.kind {
            InlineSpacerKind::InlineDrawing(Some(db)) => {
                sp.y_pt = (baseline_rel - sp.height_pt).max(0.0);
                shift_drawing_box(Arc::make_mut(db), sp.x_pt, sp.y_pt);
            }
            InlineSpacerKind::AttachmentCard(card) => {
                sp.y_pt = (baseline_rel - sp.height_pt).max(0.0);
                shift_attachment_card(Arc::make_mut(card), sp.x_pt, sp.y_pt);
            }
            InlineSpacerKind::Equation(Some(mb)) => {
                sp.y_pt = baseline_rel - mb.ascent_pt;
                shift_math_layout_box(Arc::make_mut(mb), sp.x_pt, sp.y_pt);
            }
            InlineSpacerKind::Ruby(Some(rb)) => {
                sp.y_pt = baseline_rel - rb.ascent_pt;
                crate::model::shift_ruby_layout_box(Arc::make_mut(rb), sp.x_pt, sp.y_pt);
            }
            _ => {
                sp.y_pt = (baseline_rel - sp.height_pt).max(0.0);
            }
        }
    }
    for tl in &mut tab_leaders {
        tl.rect.y0 = 0.0;
        tl.rect.y1 = line_h;
        tl.baseline_y_pt = baseline_rel;
    }
    for ib in &mut inline_borders {
        if ib.edge == BorderEdgeKind::NoteSeparator {
            let y0 = (baseline_rel - 3.5).max(0.0);
            ib.rect.y0 = y0;
            ib.rect.y1 = y0 + ib.width_pt;
        } else {
            ib.rect.y0 = 0.0;
            ib.rect.y1 = line_h;
        }
    }
    for sh in &mut shadings {
        sh.rect.y0 = 0.0;
        sh.rect.y1 = line_h;
    }

    let (x0, x1) = line_horizontal_bounds(
        &all_runs,
        &all_spacers,
        &inline_borders,
        list_bullet_image.as_ref(),
        start_rel,
    );
    let formatting_marks = line_marks.finalize(
        ctx,
        &all_runs,
        &all_spacers,
        (x0, x1),
        baseline_rel,
        is_last_line,
    );
    all_runs.sort_by(|a, b| a.x_pt.total_cmp(&b.x_pt));
    let (has_change_bar, change_bar_author_color) =
        compute_line_change_bar(ctx, &all_runs, utf16_start, utf16_end, is_last_line);

    let ended_with_hyphen = atoms
        .iter()
        .any(|a| matches!(a, LineAtom::Text(t) if t.kind == PositionedRunKind::SyntheticHyphen));
    let language_spans = collect_line_language_spans(atoms);
    let mut line_box = LineBox {
        line_index,
        rect: Rect::new(x0, 0.0, x1, line_h),
        baseline_y_pt: baseline_rel,
        ascent_pt: max_asc,
        descent_pt: max_desc,
        is_rtl: ctx.para_style.bidi(),
        is_last_line_of_paragraph: is_last_line,
        ended_by_manual_break,
        ended_by_page_break,
        ended_with_hyphen,
        utf16_start,
        utf16_end,
        runs: Arc::from(all_runs),
        spacers: Arc::from(all_spacers),
        list_bullet_image: list_bullet_image.map(Arc::new),
        tab_leaders: Arc::from(tab_leaders),
        shadings: Arc::from(shadings),
        inline_borders: Arc::from(inline_borders),
        formatting_marks,
        proof_squiggles: Arc::from(Vec::new()),
        language_spans,
        has_change_bar,
        change_bar_author_color,
        vertical_mode: ctx.vertical_mode,
    };
    if ctx.vertical_mode.is_vertical_flow() {
        orient_line_box_vertical(&mut line_box, ctx.vertical_mode, ctx.col_width, baseline_rel);
    }
    Ok(line_box)
}

fn map_vertical_inline_rect(r: Rect, line_h: f64, col_len: f64, bottom_to_top: bool) -> Rect {
    let (y0, y1) = if bottom_to_top {
        (col_len - r.x1, col_len - r.x0)
    } else {
        (r.x0, r.x1)
    };
    let (x0, x1) = if bottom_to_top {
        (r.y0, r.y1)
    } else {
        (line_h - r.y1, line_h - r.y0)
    };
    Rect::new(x0.min(x1), y0.min(y1), x0.max(x1), y0.max(y1))
}

fn orient_line_box_vertical(
    line: &mut LineBox,
    mode: VerticalLayoutMode,
    col_len: f64,
    baseline_rel: f64,
) {
    let line_h = line.rect.height().max(1.0);
    let x0 = line.rect.x0;
    let x1 = line.rect.x1;
    let btt = mode.flows_bottom_to_top();
    let (y0, y1) = if btt {
        (col_len - x1, col_len - x0)
    } else {
        (x0, x1)
    };
    line.rect = Rect::new(0.0, y0, line_h, y1.max(y0));
    line.baseline_y_pt = if btt {
        baseline_rel.clamp(0.0, line_h)
    } else if mode.all_glyphs_rotated_cw() {
        (line_h - baseline_rel).clamp(0.0, line_h)
    } else {
        0.5 * line_h
    };
    for r in Arc::make_mut(&mut line.runs) {
        let old_run_x = r.x_pt;
        let old_base_rel = r.baseline_y_pt;
        match r.vertical_orientation {
            VerticalRunOrientation::RotatedCw90 => {
                let bx = line_h - old_base_rel;
                r.x_pt = bx;
                r.baseline_y_pt = old_run_x;
                for g in Arc::make_mut(&mut r.glyphs) {
                    let gy = f64::from(g.x_pt);
                    g.x_pt = bx as f32;
                    g.y_pt = gy as f32;
                }
            }
            VerticalRunOrientation::RotatedCcw90 => {
                let bx = old_base_rel;
                r.x_pt = bx;
                r.baseline_y_pt = col_len - old_run_x;
                for g in Arc::make_mut(&mut r.glyphs) {
                    let gy = col_len - f64::from(g.x_pt);
                    g.x_pt = bx as f32;
                    g.y_pt = gy as f32;
                }
            }
            VerticalRunOrientation::UprightVertical => {
                let cx = 0.5 * line_h;
                r.vertical_orientation = VerticalRunOrientation::UprightVertical;
                r.x_pt = cx;
                r.baseline_y_pt = old_run_x;
                for g in Arc::make_mut(&mut r.glyphs) {
                    let inline_y = f64::from(g.x_pt);
                    let cross_x = f64::from(g.y_pt);
                    g.x_pt = (cx + cross_x) as f32;
                    g.y_pt = inline_y as f32;
                }
            }
            VerticalRunOrientation::Horizontal => {
                if r.kind == PositionedRunKind::Hidden || r.glyphs.is_empty() {
                    let cx = 0.5 * line_h;
                    r.vertical_orientation = VerticalRunOrientation::UprightVertical;
                    r.x_pt = cx;
                    r.baseline_y_pt = old_run_x;
                } else {
                    // Tate-chu-yoko horizontal-in-vertical run: center horizontally in the column
                    // and place vertically inside the 1em slot.
                    let cx = 0.5 * line_h;
                    let new_x = cx - 0.5 * r.width_pt;
                    let slot_h = f64::from(r.font_size_pt).max(r.ascent_pt + r.descent_pt);
                    let slot_top = if btt {
                        col_len - old_run_x - slot_h
                    } else {
                        old_run_x
                    };
                    let new_base_y = slot_top + 0.5 * (slot_h + r.ascent_pt - r.descent_pt);
                    let dx = new_x - old_run_x;
                    r.x_pt = new_x;
                    r.baseline_y_pt = new_base_y;
                    for g in Arc::make_mut(&mut r.glyphs) {
                        g.x_pt = (f64::from(g.x_pt) + dx) as f32;
                        g.y_pt = new_base_y as f32;
                    }
                }
            }
        }
    }
    for sh in Arc::make_mut(&mut line.shadings) {
        sh.rect = map_vertical_inline_rect(sh.rect, line_h, col_len, btt);
    }
    for ib in Arc::make_mut(&mut line.inline_borders) {
        ib.rect = map_vertical_inline_rect(ib.rect, line_h, col_len, btt);
    }
    for tl in Arc::make_mut(&mut line.tab_leaders) {
        tl.rect = map_vertical_inline_rect(tl.rect, line_h, col_len, btt);
        tl.baseline_y_pt = line.baseline_y_pt;
    }
    for sp in Arc::make_mut(&mut line.spacers) {
        let old_x = sp.x_pt;
        let old_y = sp.y_pt;
        sp.x_pt = if btt { old_y } else { line_h - (old_y + sp.height_pt) };
        sp.y_pt = if btt {
            col_len - (old_x + sp.width_pt)
        } else {
            old_x
        };
        let sdx = sp.x_pt - old_x;
        let sdy = sp.y_pt - old_y;
        match &mut sp.kind {
            InlineSpacerKind::InlineDrawing(Some(db)) => {
                shift_drawing_box(Arc::make_mut(db), sdx, sdy);
            }
            InlineSpacerKind::AttachmentCard(card) => {
                crate::drawing::shift_attachment_card(Arc::make_mut(card), sdx, sdy);
            }
            InlineSpacerKind::Equation(Some(mb)) => {
                crate::omml::shift_math_layout_box(Arc::make_mut(mb), sdx, sdy);
            }
            InlineSpacerKind::Ruby(Some(rb)) => {
                orient_ruby_box_vertical(Arc::make_mut(rb), line_h, col_len, old_x, sp.y_pt, btt);
            }
            _ => {}
        }
    }
    for fm in Arc::make_mut(&mut line.formatting_marks) {
        let old_x = fm.x_pt;
        let old_y = fm.baseline_y_pt;
        fm.x_pt = if btt {
            old_y
        } else if mode.all_glyphs_rotated_cw() {
            (line_h - old_y).clamp(0.0, line_h)
        } else {
            0.5 * line_h
        };
        fm.baseline_y_pt = if btt { col_len - old_x } else { old_x };
    }
    if let Some(ref mut img) = line.list_bullet_image {
        let img_mut = Arc::make_mut(img);
        img_mut.rect = map_vertical_inline_rect(img_mut.rect, line_h, col_len, btt);
    }
}

fn collect_line_language_spans(atoms: &[LineAtom]) -> Arc<[PositionedLanguageSpan]> {
    let mut spans: Vec<PositionedLanguageSpan> = Vec::new();
    for atom in atoms {
        let LineAtom::Text(t) = atom else {
            continue;
        };
        if t.kind != PositionedRunKind::Text || t.utf16_len == 0 {
            continue;
        }
        let Some(lang) = t.style.lang.as_ref() else {
            continue;
        };
        if let Some(last) = spans.last_mut()
            && last.lang.as_ref() == lang.as_ref()
            && last.utf16_start.saturating_add(last.utf16_len) == t.utf16_start
        {
            last.utf16_len = last.utf16_len.saturating_add(t.utf16_len);
        } else {
            spans.push(PositionedLanguageSpan {
                utf16_start: t.utf16_start,
                utf16_len: t.utf16_len,
                lang: Arc::clone(lang),
            });
        }
    }
    Arc::from(spans)
}

fn compute_line_change_bar(
    ctx: &LineBuildCtx<'_>,
    runs: &[PositionedRun],
    utf16_start: u32,
    utf16_end: u32,
    is_last_line: bool,
) -> (bool, Option<AuthorColorIndex>) {
    if ctx.ppr_change_author.is_none()
        && ctx.change_markers.is_empty()
        && runs.iter().all(|r| r.revision_decoration.is_none())
    {
        return (false, None);
    }
    if let Some(color) = runs
        .iter()
        .find_map(|r| r.revision_decoration.map(|d| d.author_color))
    {
        return (true, Some(color));
    }
    for m in ctx.change_markers {
        let touches = if m.utf16_start < m.utf16_end {
            m.utf16_start < utf16_end && m.utf16_end > utf16_start
        } else {
            m.utf16_start >= utf16_start
                && (m.utf16_start < utf16_end
                    || (is_last_line && m.utf16_start <= utf16_end)
                    || utf16_start == utf16_end)
        };
        if touches {
            return (true, Some(m.author_color));
        }
    }
    if let Some(color) = ctx.ppr_change_author {
        return (true, Some(color));
    }
    (false, None)
}

fn line_utf16_bounds(atoms: &[LineAtom]) -> (u32, u32) {
    let mut min_u = u32::MAX;
    let mut max_u = 0u32;
    for atom in atoms {
        let (s, l) = match atom {
            LineAtom::Text(t) => (t.utf16_start, t.utf16_len),
            LineAtom::Hidden(h) => (h.utf16_start, h.utf16_len),
            LineAtom::Tab(t) => (t.utf16_start, t.utf16_len),
            LineAtom::SoftHyphen(sh) => (sh.utf16_start, sh.utf16_len),
            LineAtom::Break(b) => (b.utf16_start, b.utf16_len),
            LineAtom::Drawing(d) => (d.utf16_start, d.utf16_len),
            LineAtom::AttachmentCard(c) => (c.utf16_start, c.utf16_len),
            LineAtom::Math(m) => (m.utf16_start, m.utf16_len),
            LineAtom::Ruby(rb) => (rb.utf16_start, rb.utf16_len),
            LineAtom::OrnamentGroup(og) => (og.utf16_start, og.utf16_len),
            LineAtom::NoteRef(n) => (n.utf16_start, n.utf16_len),
            LineAtom::NoteSeparator(ns) => (ns.utf16_start, ns.utf16_len),
            LineAtom::BidiControl(b) => (b.utf16_start, 0),
        };
        min_u = min_u.min(s);
        max_u = max_u.max(s.saturating_add(l));
    }
    if min_u == u32::MAX {
        (0, 0)
    } else {
        (min_u, max_u)
    }
}

fn split_atoms_on_tabs(atoms: &[LineAtom]) -> Vec<(Option<TabAtom>, Vec<LineAtom>)> {
    let mut segments = Vec::new();
    let mut cur_tab: Option<TabAtom> = None;
    let mut cur_atoms = Vec::new();
    let mut tab_count = 0usize;

    for atom in atoms {
        if let LineAtom::Tab(tab) = atom
            && tab_count < MAX_TABS_PER_LINE
        {
            segments.push((cur_tab.take(), std::mem::take(&mut cur_atoms)));
            cur_tab = Some(tab.clone());
            tab_count += 1;
        } else {
            cur_atoms.push(atom.clone());
        }
    }
    segments.push((cur_tab, cur_atoms));
    segments
}

fn resolve_tab_stop_for_atom(
    tab: &TabAtom,
    pen_rel: f64,
    ctx: &LineBuildCtx<'_>,
) -> ResolvedTabStop {
    let Some(ptab) = tab.positional else {
        return find_effective_tab_stop(
            pen_rel,
            ctx.para_style,
            ctx.default_tab_stop_pt,
            ctx.compat,
        );
    };
    let (ref_left, ref_right) = if ptab.relative_to_indent {
        let left = ctx.para_style.indent_left_pt;
        let right = (ctx.col_width - ctx.para_style.indent_right_pt).max(left);
        (left, right)
    } else {
        (0.0, ctx.col_width)
    };
    let position_pt = match ptab.alignment {
        TabStopAlignment::Left => ref_left,
        TabStopAlignment::Center => (ref_left + ref_right) * 0.5,
        TabStopAlignment::Right => ref_right,
        _ => ref_left,
    };
    ResolvedTabStop {
        position_pt,
        alignment: ptab.alignment,
        leader: ptab.leader,
    }
}

fn find_effective_tab_stop(
    pen_rel: f64,
    para_style: &ResolvedParagraphStyle,
    default_tab_stop_pt: f64,
    compat: &CompatibilityProfile,
) -> ResolvedTabStop {
    let hang_stop = (para_style.indent_hanging_pt > 1e-6
        && !compat.applies(CompatibilityRule::NoTabHangInd)
        && para_style.indent_left_pt > pen_rel + 1e-6)
        .then_some(para_style.indent_left_pt);
    let custom_stop = para_style
        .tab_stops
        .iter()
        .find(|stop| {
            !matches!(
                stop.alignment,
                TabStopAlignment::Clear | TabStopAlignment::Bar
            ) && stop.position_pt > pen_rel + 1e-6
        })
        .copied();
    if let Some(hang_x) = hang_stop
        && custom_stop.is_none_or(|c| c.position_pt > hang_x + 1e-6)
    {
        return ResolvedTabStop {
            position_pt: hang_x,
            alignment: TabStopAlignment::Left,
            leader: TabStopLeader::None,
        };
    }
    if let Some(stop) = custom_stop {
        return stop;
    }
    let step = default_tab_stop_pt.max(6.0);
    let next_pos = ((pen_rel / step + 1e-9).floor() + 1.0) * step;
    ResolvedTabStop {
        position_pt: next_pos,
        alignment: TabStopAlignment::Left,
        leader: TabStopLeader::None,
    }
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

fn push_tab_spacer_and_leader(
    ctx: &LineBuildCtx<'_>,
    tab: &TabAtom,
    stop: &ResolvedTabStop,
    gap_span: (f64, f64),
    out: &mut TabbedSegmentOut<'_>,
) -> Result<(), LayoutError> {
    let (gap_x0, gap_w) = gap_span;
    out.spacers.push(InlineSpacerBox {
        part_id: ctx.part_id.clone(),
        paragraph_id: ctx.paragraph_id,
        node_id: tab.node_id,
        utf16_start: tab.utf16_start,
        utf16_len: tab.utf16_len,
        is_rtl: ctx.para_style.bidi(),
        x_pt: gap_x0,
        y_pt: 0.0,
        width_pt: gap_w,
        height_pt: ctx.empty_height_pt,
        kind: InlineSpacerKind::Tab,
    });
    out.marks.spacer_marks.push(SpacerMarkRef {
        spacer_idx: out.spacers.len() - 1,
        kind: FormattingMarkKind::Tab,
        font_size_pt: effective_run_font_size(&tab.style),
    });
    if stop.leader != TabStopLeader::None
        && gap_w > 0.0
        && let Some(tl) = build_tab_leader(
            gap_x0,
            gap_w,
            stop.leader,
            &tab.style,
            ctx.compat,
            ctx.measurer,
        )?
    {
        out.tab_leaders.push(tl);
    }
    Ok(())
}

fn merge_shifted_segment(
    mut seg: SegmentBuffers,
    shift: f64,
    out: &mut TabbedSegmentOut<'_>,
) {
    for r in &mut seg.runs {
        shift_run_x(r, shift);
    }
    for sp in &mut seg.spacers {
        sp.x_pt += shift;
    }
    for sh in &mut seg.shadings {
        sh.rect.x0 += shift;
        sh.rect.x1 += shift;
    }
    for ib in &mut seg.borders {
        ib.rect.x0 += shift;
        ib.rect.x1 += shift;
    }
    let run_base = out.runs.len();
    let spacer_base = out.spacers.len();
    for (r_i, g_i) in seg.spaces {
        out.word_space_glyphs.insert((run_base + r_i, g_i));
    }
    out.marks.merge_segment(seg.marks, run_base, spacer_base, shift);
    out.runs.extend(seg.runs);
    out.spacers.extend(seg.spacers);
    out.shadings.extend(seg.shadings);
    out.inline_borders.extend(seg.borders);
}

fn layout_rtl_tabbed_segments(
    ctx: &LineBuildCtx<'_>,
    segments: &[(Option<TabAtom>, Vec<LineAtom>)],
    bounds: (f64, f64),
    pen_after_marker: f64,
    out: &mut TabbedSegmentOut<'_>,
) -> Result<bool, LayoutError> {
    let (start_rel, end_rel) = bounds;
    let mut logical_pen = (ctx.col_width - end_rel).max(0.0);
    if pen_after_marker > start_rel
        && let Some(marker_max) = out
            .runs
            .iter()
            .map(|r| r.x_pt + r.width_pt)
            .reduce(f64::max)
    {
        let dx = end_rel - marker_max;
        for r in out.runs.iter_mut() {
            shift_run_x(r, dx);
        }
        logical_pen += (pen_after_marker - start_rel).max(0.0);
    }

    let max_logical_end = (ctx.col_width - start_rel).max(0.0);
    let mut has_anchored_tab = false;
    for (tab_opt, seg_atoms) in segments.iter() {
        let mut seg = SegmentBuffers::default();
        let mut seg_decimal_x: Option<f64> = None;
        let seg_w = layout_visual_segment(
            ctx,
            seg_atoms,
            0.0,
            &mut SegmentOut {
                runs: &mut seg.runs,
                spacers: &mut seg.spacers,
                shadings: &mut seg.shadings,
                inline_borders: &mut seg.borders,
                word_space_glyphs: &mut seg.spaces,
                marks: &mut seg.marks,
                max_line_gap_pt: out.max_line_gap_pt,
                first_decimal_x_pt: &mut seg_decimal_x,
            },
        )?;
        if let Some(tab) = tab_opt {
            let stop = resolve_tab_stop_for_atom(tab, logical_pen, ctx);
            if tab.positional.is_some()
                || matches!(
                    stop.alignment,
                    TabStopAlignment::Center
                        | TabStopAlignment::Right
                        | TabStopAlignment::Decimal
                )
            {
                has_anchored_tab = true;
            }
            let stop_pos = if stop.alignment == TabStopAlignment::Right && tab.positional.is_none()
            {
                stop.position_pt.min(max_logical_end)
            } else {
                stop.position_pt
            };
            let seg_logical_start =
                align_tab_segment(logical_pen, stop_pos, stop.alignment, seg_w, seg_decimal_x);
            let gap_w = (seg_logical_start - logical_pen).max(0.0);
            let gap_x0 = ctx.col_width - seg_logical_start;
            push_tab_spacer_and_leader(ctx, tab, &stop, (gap_x0, gap_w), out)?;
            let shift = ctx.col_width - seg_logical_start - seg_w;
            merge_shifted_segment(seg, shift, out);
            logical_pen = seg_logical_start + seg_w;
        } else {
            let shift = ctx.col_width - logical_pen - seg_w;
            merge_shifted_segment(seg, shift, out);
            logical_pen += seg_w;
        }
    }
    Ok(has_anchored_tab)
}

fn align_tab_segment(
    pen_rel: f64,
    stop_pos: f64,
    align: TabStopAlignment,
    seg_w: f64,
    seg_decimal_x: Option<f64>,
) -> f64 {
    match align {
        TabStopAlignment::Left
        | TabStopAlignment::Num
        | TabStopAlignment::Clear
        | TabStopAlignment::Bar => stop_pos.max(pen_rel),
        TabStopAlignment::Center => (stop_pos - seg_w * 0.5).max(pen_rel),
        TabStopAlignment::Right => (stop_pos - seg_w).max(pen_rel),
        TabStopAlignment::Decimal => {
            let dec_offset = seg_decimal_x.unwrap_or(seg_w);
            (stop_pos - dec_offset).max(pen_rel)
        }
    }
}

fn strip_trailing_space_underline(atoms: &mut Vec<LineAtom>) {
    let mut i = atoms.len();
    while i > 0 {
        i -= 1;
        match &mut atoms[i] {
            LineAtom::Hidden(_)
            | LineAtom::Break(_)
            | LineAtom::SoftHyphen(_)
            | LineAtom::BidiControl(_) => continue,
            LineAtom::Tab(_)
            | LineAtom::Drawing(_)
            | LineAtom::AttachmentCard(_)
            | LineAtom::Math(_)
            | LineAtom::Ruby(_)
            | LineAtom::OrnamentGroup(_)
            | LineAtom::NoteRef(_)
            | LineAtom::NoteSeparator(_) => {
                break;
            }
            LineAtom::Text(txt) => {
                if txt.text.is_empty() {
                    continue;
                }
                let trimmed_len = txt.text.trim_end_matches(' ').len();
                if trimmed_len == txt.text.len() {
                    break;
                }
                if trimmed_len == 0 {
                    txt.style.underline = UnderlineStyle::None;
                    continue;
                }
                if txt.style.underline == UnderlineStyle::None {
                    break;
                }
                let head_str = txt.text[..trimmed_len].to_owned();
                let tail_str = txt.text[trimmed_len..].to_owned();
                let head_u16 = head_str.encode_utf16().count() as u32;
                let tail_u16 = tail_str.encode_utf16().count() as u32;
                let (head_len, tail_start, tail_len) = if txt.kind == PositionedRunKind::Text {
                    (
                        head_u16.min(txt.utf16_len),
                        txt.utf16_start.saturating_add(head_u16),
                        tail_u16,
                    )
                } else {
                    let clamped_head = head_u16.min(txt.utf16_len);
                    (
                        clamped_head,
                        txt.utf16_start.saturating_add(clamped_head),
                        txt.utf16_len.saturating_sub(clamped_head),
                    )
                };
                let mut tail_style = txt.style.clone();
                tail_style.underline = UnderlineStyle::None;
                let tail = LineAtom::Text(TextAtom {
                    node_id: txt.node_id,
                    text: tail_str,
                    utf16_start: tail_start,
                    utf16_len: tail_len,
                    style: tail_style,
                    hyperlink: txt.hyperlink.clone(),
                    kind: txt.kind,
                    revision_decoration: txt.revision_decoration,
                });
                txt.text = head_str;
                txt.utf16_len = head_len;
                atoms.insert(i + 1, tail);
                break;
            }
        }
    }
}

fn compute_pic_bullet_size_pt(pb: &ResolvedPicBullet, style: &ResolvedRunStyle) -> (f64, f64) {
    let font_size = f64::from(effective_run_font_size(style)).clamp(4.0, 144.0);
    match (pb.width_pt, pb.height_pt) {
        (Some(aw), Some(ah)) if aw > 0.0 && ah > 0.0 => {
            if ah > font_size * 1.5 || aw > font_size * 1.5 {
                let scale = (font_size / ah.max(aw)).min(1.0);
                ((aw * scale).max(1.0), (ah * scale).max(1.0))
            } else {
                (aw.max(1.0), ah.max(1.0))
            }
        }
        _ => (font_size, font_size),
    }
}

fn compute_marker_pen_next(
    ctx: &LineBuildCtx<'_>,
    marker: &ResolvedListItem,
    start_rel: f64,
    w: f64,
) -> (f64, f64) {
    let style = &marker.marker_run_style;
    let x_pt = match marker.marker_align {
        ListMarkerAlign::Left => start_rel,
        ListMarkerAlign::Center => start_rel - w * 0.5,
        ListMarkerAlign::Right => start_rel - w,
    };
    let after_marker = x_pt + w;
    let logical_start = if ctx.para_style.bidi() {
        line_start_indent(ctx.para_style, 0)
    } else {
        start_rel
    };
    let logical_after = match marker.marker_align {
        ListMarkerAlign::Left => logical_start + w,
        ListMarkerAlign::Center => logical_start + w * 0.5,
        ListMarkerAlign::Right => logical_start,
    };
    let pen_next_logical = match marker.suffix {
        NumberingSuffix::Tab => {
            let explicit_tab = marker
                .explicit_numbering_tab_stop_pt
                .filter(|&pos| pos > logical_after + 1e-6);
            let indent_tab = (marker.uses_indent_tab_stop
                && ctx.para_style.indent_left_pt > logical_after + 1e-6)
                .then_some(ctx.para_style.indent_left_pt);
            match (explicit_tab, indent_tab) {
                (Some(a), Some(b)) => a.min(b),
                (Some(a), None) => a,
                (None, Some(b)) => b,
                (None, None) => {
                    next_tab_stop_rel(logical_after, ctx.para_style, ctx.default_tab_stop_pt)
                }
            }
        }
        NumberingSuffix::Space => {
            let fam = style.font_family.as_deref().unwrap_or(DEFAULT_FONT_FAMILY);
            let sw = measurer_space_pt(ctx.measurer, fam, style);
            logical_after + sw
        }
        NumberingSuffix::Nothing => logical_after,
    };
    let pen_next = if ctx.para_style.bidi() {
        start_rel + (pen_next_logical - logical_start).max(w)
    } else {
        pen_next_logical.max(after_marker)
    };
    (pen_next, x_pt)
}

fn resolve_marker_vertical_orientation(
    ctx: &LineBuildCtx<'_>,
    marker_text: &str,
    marker_style: &ResolvedRunStyle,
    script: Script,
) -> VerticalRunOrientation {
    if ctx.vertical_mode == VerticalLayoutMode::Horizontal {
        return VerticalRunOrientation::Horizontal;
    }
    let ch = marker_text
        .chars()
        .find(|c| !c.is_whitespace())
        .unwrap_or('•');
    let has_vert = if rocx_fonts::uax50_vertical_orientation(ch)
        == rocx_fonts::VerticalOrientation::TransformedRotated
    {
        let size = effective_run_font_size(marker_style);
        let primary = primary_family_for_script(marker_style, script);
        let spec = FontFallbackSpec {
            ascii: marker_style.font_family.as_deref().or(Some(primary)),
            h_ansi: marker_style.font_family.as_deref().or(Some(primary)),
            east_asia: marker_style.font_family_east_asia.as_deref(),
            cs: marker_style.font_family_cs(),
            hint: None,
        };
        let mut opts = ShapingOptions {
            font_size_pt: f64::from(size),
            char_scale_pct: f64::from(marker_style.horizontal_scale_pct),
            tracking_pt: f64::from(marker_style.letter_spacing_pt),
            bold: marker_style.is_bold(),
            italic: marker_style.is_italic(),
            small_caps: marker_style.is_small_caps(),
            all_caps: marker_style.is_caps(),
            opentype: marker_style.opentype(),
            vertical: false,
            ..ShapingOptions::default()
        };
        if let Some(vars) = marker_style.variations() {
            opts.with_variations(vars.as_ref());
        }
        ctx.measurer.supports_vert_subst(ch, &spec, script, &opts)
    } else {
        false
    };
    resolve_char_run_orientation(ch, ctx.vertical_mode, has_vert)
}

fn compute_list_marker_metrics(
    ctx: &LineBuildCtx<'_>,
    marker: &ResolvedListItem,
    start_rel: f64,
) -> Result<(f64, ShapedRun, f64, VerticalRunOrientation), LayoutError> {
    let style = &marker.marker_run_style;
    let is_rtl = ctx.para_style.bidi() && contains_rtl_char(&marker.marker_text);
    let script = split_by_script(&marker.marker_text)
        .first()
        .map_or(Script::Latin, |(_, s)| *s);
    let orient = resolve_marker_vertical_orientation(ctx, &marker.marker_text, style, script);
    let shaped = shape_slice_with_vertical(
        &marker.marker_text,
        style,
        is_rtl,
        script,
        ctx.compat,
        ctx.measurer,
        orient.is_upright_vertical(),
    )?;
    let adv = if shaped.is_vertical {
        shaped.vertical_advance_pt()
    } else {
        shaped.width_pt
    };
    let (pen_next, x_pt) = compute_marker_pen_next(ctx, marker, start_rel, adv);
    Ok((pen_next, shaped, x_pt, orient))
}

fn emit_list_marker_on_line(
    ctx: &LineBuildCtx<'_>,
    marker: &ResolvedListItem,
    start_rel: f64,
    out_runs: &mut Vec<PositionedRun>,
    max_line_gap_pt: &mut f64,
) -> Result<(f64, Option<ListMarkerImage>), LayoutError> {
    if let Some(ref pb) = marker.pic_bullet {
        let (w, h) = compute_pic_bullet_size_pt(pb, &marker.marker_run_style);
        let (pen_next, x_pt) = compute_marker_pen_next(ctx, marker, start_rel, w);
        let img = ListMarkerImage {
            numbering_part_id: pb.numbering_part_id.clone(),
            rel_id: Arc::clone(&pb.rel_id),
            rect: Rect::new(x_pt, 0.0, x_pt + w, h),
        };
        return Ok((pen_next, Some(img)));
    }
    if marker.marker_text.is_empty() {
        return Ok((start_rel, None));
    }
    let style = &marker.marker_run_style;
    let is_rtl = ctx.para_style.bidi() && contains_rtl_char(&marker.marker_text);
    let (pen_next, shaped, x_pt, orient) = compute_list_marker_metrics(ctx, marker, start_rel)?;

    let mut dummy_sh = Vec::new();
    let mut dummy_bd = Vec::new();
    let mut dummy_spaces = BTreeSet::new();
    let mut dummy_marks = LineMarkCollector::default();
    let mut dummy_decimal: Option<f64> = None;
    emit_shaped_subruns(
        SubrunEmitSpec {
            part_id: ctx.part_id,
            paragraph_id: ctx.paragraph_id,
            text: &marker.marker_text,
            utf16_start: 0,
            source_utf16_len: 0,
            is_rtl,
            x_pt,
            style,
            hyperlink: None,
            kind: PositionedRunKind::ListMarker,
            revision_decoration: None,
            para_style: ctx.para_style,
            para_has_cjk: ctx.para_has_cjk,
            compat: ctx.compat,
            hyphenation: HyphenationSettings::default(),
            char_grid: ctx.char_grid,
            default_ea_font_size_pt: ctx.default_ea_font_size_pt,
            vertical_orientation: orient,
        },
        &shaped,
        &mut SegmentOut {
            runs: out_runs,
            spacers: &mut Vec::new(),
            shadings: &mut dummy_sh,
            inline_borders: &mut dummy_bd,
            word_space_glyphs: &mut dummy_spaces,
            marks: &mut dummy_marks,
            max_line_gap_pt,
            first_decimal_x_pt: &mut dummy_decimal,
        },
    );

    Ok((pen_next, None))
}

fn measurer_space_pt(measurer: &dyn TextMeasurer, fam: &str, style: &ResolvedRunStyle) -> f64 {
    measurer.space_width_pt(fam, f64::from(effective_run_font_size(style)))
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

fn push_glyph_formatting_marks(
    refs: &[RunGlyphMarkRef],
    runs: &[PositionedRun],
    out: &mut Vec<FormattingMarkBox>,
) {
    for m in refs {
        if let Some(r) = runs.get(m.run_idx)
            && let Some(g) = r.glyphs.get(m.glyph_idx)
        {
            let advance_pt = if m.kind == FormattingMarkKind::BidiControl {
                0.0
            } else {
                f64::from(g.advance_pt)
            };
            out.push(FormattingMarkBox {
                kind: m.kind,
                x_pt: f64::from(g.x_pt),
                baseline_y_pt: r.baseline_y_pt,
                font_size_pt: f64::from(r.font_size_pt),
                advance_pt,
            });
        }
    }
}

fn push_unmapped_bidi_marks(
    refs: &[UnmappedBidiMarkRef],
    runs: &[PositionedRun],
    baseline_y_pt: f64,
    out: &mut Vec<FormattingMarkBox>,
) {
    for m in refs {
        if let Some(r) = runs.get(m.run_idx) {
            let x_pt = match m.fallback_glyph_idx.and_then(|gi| r.glyphs.get(gi)) {
                Some(g) if m.is_rtl => f64::from(g.x_pt) + f64::from(g.advance_pt),
                Some(g) => f64::from(g.x_pt),
                None if m.is_rtl => r.x_pt,
                None => r.x_pt + r.width_pt,
            };
            out.push(FormattingMarkBox {
                kind: FormattingMarkKind::BidiControl,
                x_pt,
                baseline_y_pt,
                font_size_pt: f64::from(m.font_size_pt),
                advance_pt: 0.0,
            });
        }
    }
}

fn push_spacer_formatting_marks(
    refs: &[SpacerMarkRef],
    spacers: &[InlineSpacerBox],
    baseline_y_pt: f64,
    out: &mut Vec<FormattingMarkBox>,
) {
    for m in refs {
        if let Some(sp) = spacers.get(m.spacer_idx) {
            let advance_pt = if m.kind == FormattingMarkKind::Tab {
                sp.width_pt
            } else {
                0.0
            };
            out.push(FormattingMarkBox {
                kind: m.kind,
                x_pt: sp.x_pt,
                baseline_y_pt,
                font_size_pt: f64::from(m.font_size_pt),
                advance_pt,
            });
        }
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

fn layout_visual_segment(
    ctx: &LineBuildCtx<'_>,
    atoms: &[LineAtom],
    start_x_rel: f64,
    out: &mut SegmentOut<'_>,
) -> Result<f64, LayoutError> {
    let mut seg_text = String::new();
    let mut targets: Vec<SegByteTarget<'_>> = Vec::new();
    let mut hiddens: Vec<&HiddenAtom> = Vec::new();
    let mut non_drawing_breaks: Vec<&BreakAtom> = Vec::new();
    let mut soft_hyphens: Vec<&SoftHyphenAtom> = Vec::new();
    let mut bidi_controls: Vec<&BidiControlAtom> = Vec::new();

    for atom in atoms {
        match atom {
            LineAtom::Text(txt) => {
                let bs = seg_text.len();
                seg_text.push_str(&txt.text);
                let be = seg_text.len();
                targets.push(SegByteTarget {
                    byte_start: bs,
                    byte_end: be,
                    entry: VisualEntry::Span(SpanSlice {
                        byte_start: bs,
                        utf16_start: txt.utf16_start,
                        utf16_len: txt.utf16_len,
                        style: &txt.style,
                        hyperlink: txt.hyperlink.as_ref(),
                        kind: txt.kind,
                        revision_decoration: txt.revision_decoration,
                    }),
                });
            }
            LineAtom::Drawing(d) => {
                let bs = seg_text.len();
                seg_text.push('\u{FFFC}');
                let be = seg_text.len();
                targets.push(SegByteTarget {
                    byte_start: bs,
                    byte_end: be,
                    entry: VisualEntry::Drawing(d),
                });
            }
            LineAtom::AttachmentCard(c) => {
                let bs = seg_text.len();
                seg_text.push('\u{FFFC}');
                let be = seg_text.len();
                targets.push(SegByteTarget {
                    byte_start: bs,
                    byte_end: be,
                    entry: VisualEntry::AttachmentCard(c),
                });
            }
            LineAtom::Math(m) => {
                let bs = seg_text.len();
                seg_text.push('\u{FFFC}');
                let be = seg_text.len();
                targets.push(SegByteTarget {
                    byte_start: bs,
                    byte_end: be,
                    entry: VisualEntry::Math(m),
                });
            }
            LineAtom::Ruby(rb) => {
                let bs = seg_text.len();
                seg_text.push('\u{FFFC}');
                let be = seg_text.len();
                targets.push(SegByteTarget {
                    byte_start: bs,
                    byte_end: be,
                    entry: VisualEntry::Ruby(rb),
                });
            }
            LineAtom::OrnamentGroup(og) => {
                let bs = seg_text.len();
                seg_text.push('\u{FFFC}');
                let be = seg_text.len();
                targets.push(SegByteTarget {
                    byte_start: bs,
                    byte_end: be,
                    entry: VisualEntry::OrnamentGroup(og),
                });
            }
            LineAtom::NoteRef(nr) => {
                let bs = seg_text.len();
                seg_text.push('\u{FFFC}');
                let be = seg_text.len();
                targets.push(SegByteTarget {
                    byte_start: bs,
                    byte_end: be,
                    entry: VisualEntry::NoteRef(nr),
                });
            }
            LineAtom::NoteSeparator(ns) => {
                let bs = seg_text.len();
                seg_text.push('\u{FFFC}');
                let be = seg_text.len();
                targets.push(SegByteTarget {
                    byte_start: bs,
                    byte_end: be,
                    entry: VisualEntry::NoteSeparator(ns),
                });
            }
            LineAtom::Hidden(h) => hiddens.push(h),
            LineAtom::Break(b) => non_drawing_breaks.push(b),
            LineAtom::SoftHyphen(sh) => soft_hyphens.push(sh),
            LineAtom::BidiControl(bc) => bidi_controls.push(bc),
            LineAtom::Tab(_) => {}
        }
    }

    let mut pen_x = start_x_rel;
    let initial_run_idx = out.runs.len();

    if !seg_text.is_empty() {
        let base_level = if ctx.para_style.bidi() {
            Level::rtl()
        } else {
            Level::ltr()
        };
        let bidi = BidiInfo::new(&seg_text, Some(base_level));
        if let Some(para_bidi) = bidi.paragraphs.first() {
            let (levels, visual_runs) = bidi.visual_runs(para_bidi, 0..seg_text.len());
            for vis_range in visual_runs {
                if vis_range.start >= vis_range.end {
                    continue;
                }
                let is_rtl = levels[vis_range.start].is_rtl();
                pen_x = emit_bidi_visual_range(
                    BidiVisualRangeInput {
                        ctx,
                        seg_text: &seg_text,
                        targets: &targets,
                        vis_range,
                        is_rtl,
                        pen_x,
                    },
                    out,
                )?;
            }
        }
    }

    let dummy_font_key = FontKey::from_font_bytes(&[], 0);
    for h in hiddens {
        let hx = resolve_hidden_x(&out.runs[initial_run_idx..], start_x_rel, h.utf16_start);
        out.runs.push(PositionedRun {
            part_id: ctx.part_id.clone(),
            paragraph_id: ctx.paragraph_id,
            utf16_start: h.utf16_start,
            utf16_len: h.utf16_len,
            is_rtl: ctx.para_style.bidi(),
            x_pt: hx,
            baseline_y_pt: 0.0,
            width_pt: 0.0,
            ascent_pt: 0.0,
            descent_pt: 0.0,
            font_key: dummy_font_key,
            font_size_pt: h.style.font_size_pt,
            synthesis: GlyphSynthesis::default(),
            color: h.style.color.unwrap_or(RgbColor::new(0, 0, 0)),
            underline: UnderlineStyle::None,
            underline_color: None,
            strike: false,
            double_strike: false,
            baseline_shift_pt: 0.0,
            vertical_align: VerticalAlign::Baseline,
            kind: PositionedRunKind::Hidden,
            revision_decoration: None,
            hyperlink_target: None,
            glyphs: Arc::from(Vec::new()),
            extras: None,
            vertical_orientation: rocx_fonts::VerticalRunOrientation::Horizontal,
            emphasis_mark: EmphasisMark::None,
            legacy_effects: LegacyTextEffects::default(),
        });
        out.spacers.push(InlineSpacerBox {
            part_id: ctx.part_id.clone(),
            paragraph_id: ctx.paragraph_id,
            node_id: h.node_id,
            utf16_start: h.utf16_start,
            utf16_len: h.utf16_len,
            is_rtl: ctx.para_style.bidi(),
            x_pt: hx,
            y_pt: 0.0,
            width_pt: 0.0,
            height_pt: ctx.empty_height_pt,
            kind: InlineSpacerKind::Hidden,
        });
    }

    for sh in soft_hyphens {
        let sx = resolve_hidden_x(&out.runs[initial_run_idx..], start_x_rel, sh.utf16_start);
        out.spacers.push(InlineSpacerBox {
            part_id: ctx.part_id.clone(),
            paragraph_id: ctx.paragraph_id,
            node_id: sh.node_id,
            utf16_start: sh.utf16_start,
            utf16_len: sh.utf16_len,
            is_rtl: ctx.para_style.bidi(),
            x_pt: sx,
            y_pt: 0.0,
            width_pt: 0.0,
            height_pt: ctx.empty_height_pt,
            kind: InlineSpacerKind::Hidden,
        });
    }

    for b in non_drawing_breaks {
        let sp_kind = match b.kind {
            InlineBreakKind::Line => InlineSpacerKind::LineBreak,
            InlineBreakKind::Page => InlineSpacerKind::PageBreak,
            InlineBreakKind::Column => InlineSpacerKind::ColumnBreak,
        };
        out.spacers.push(InlineSpacerBox {
            part_id: ctx.part_id.clone(),
            paragraph_id: ctx.paragraph_id,
            node_id: b.node_id,
            utf16_start: b.utf16_start,
            utf16_len: b.utf16_len,
            is_rtl: ctx.para_style.bidi(),
            x_pt: pen_x,
            y_pt: 0.0,
            width_pt: 0.0,
            height_pt: ctx.empty_height_pt,
            kind: sp_kind,
        });
        let mark_kind = match b.kind {
            InlineBreakKind::Line => Some(FormattingMarkKind::LineBreak),
            InlineBreakKind::Page => Some(FormattingMarkKind::PageBreak),
            InlineBreakKind::Column => None,
        };
        if let Some(kind) = mark_kind {
            out.marks.spacer_marks.push(SpacerMarkRef {
                spacer_idx: out.spacers.len() - 1,
                kind,
                font_size_pt: b.font_size_pt,
            });
        }
    }

    for bc in bidi_controls {
        let bx = resolve_hidden_x(&out.runs[initial_run_idx..], start_x_rel, bc.utf16_start);
        out.marks.point_marks.push(PointMarkRef {
            kind: FormattingMarkKind::BidiControl,
            x_pt: bx,
            font_size_pt: bc.font_size_pt,
        });
    }

    Ok(pen_x - start_x_rel)
}

fn resolve_hidden_x(segment_runs: &[PositionedRun], start_x: f64, hidden_u16: u32) -> f64 {
    let mut best: Option<&PositionedRun> = None;
    for r in segment_runs {
        if r.kind == PositionedRunKind::Hidden {
            continue;
        }
        let r_end = r.utf16_start.saturating_add(r.utf16_len);
        if r_end <= hidden_u16 {
            let replace = match best {
                None => true,
                Some(prev) => r_end >= prev.utf16_start.saturating_add(prev.utf16_len),
            };
            if replace {
                best = Some(r);
            }
        }
    }
    match best {
        Some(r) if r.is_rtl => r.x_pt,
        Some(r) => r.x_pt + r.width_pt,
        None => start_x,
    }
}

struct BidiVisualRangeInput<'a> {
    ctx: &'a LineBuildCtx<'a>,
    seg_text: &'a str,
    targets: &'a [SegByteTarget<'a>],
    vis_range: std::ops::Range<usize>,
    is_rtl: bool,
    pen_x: f64,
}

fn emit_bidi_visual_range(
    input: BidiVisualRangeInput<'_>,
    out: &mut SegmentOut<'_>,
) -> Result<f64, LayoutError> {
    let BidiVisualRangeInput {
        ctx,
        seg_text,
        targets,
        vis_range,
        is_rtl,
        mut pen_x,
    } = input;
    let mut overlapping: Vec<(usize, usize, &SegByteTarget<'_>)> = Vec::new();
    for t in targets {
        let ov_s = t.byte_start.max(vis_range.start);
        let ov_e = t.byte_end.min(vis_range.end);
        if ov_s < ov_e {
            overlapping.push((ov_s, ov_e, t));
        }
    }
    if is_rtl {
        overlapping.reverse();
    }

    let mut prev_char_and_style: Option<(char, &ResolvedRunStyle)> = None;
    for (ov_s, ov_e, t) in overlapping {
        match &t.entry {
            VisualEntry::Span(span) => {
                let full_slice = &seg_text[ov_s..ov_e];
                let pieces = split_slice_scripts_for_bidi(full_slice, is_rtl);
                let span_src_end = span.utf16_start.saturating_add(span.utf16_len);
                for (sub_rel, sub_text, script) in pieces {
                    let v_segments = if ctx.vertical_mode == VerticalLayoutMode::Horizontal {
                        vec![(
                            0usize,
                            sub_text,
                            VerticalRunOrientation::Horizontal,
                        )]
                    } else {
                        split_vertical_runs_in_slice(
                            sub_text,
                            span.style,
                            script,
                            ctx.vertical_mode,
                            ctx.measurer,
                        )
                    };
                    for (v_rel, v_text, run_orient) in v_segments {
                        if let (Some((prev_ch, prev_style)), Some(first_ch)) =
                            (prev_char_and_style, v_text.chars().next())
                        {
                            pen_x += cjk_boundary_gap(
                                prev_ch,
                                prev_style,
                                first_ch,
                                span.style,
                                ctx.para_style,
                                ctx.compat,
                                ctx.char_grid.grid_type,
                            );
                        }
                        let abs_bs = ov_s + sub_rel + v_rel;
                        let prefix_u16 =
                            seg_text[span.byte_start..abs_bs].encode_utf16().count() as u32;
                        let text_u16 = v_text.encode_utf16().count() as u32;
                        let (sub_u16_start, source_utf16_len) =
                            if span.kind == PositionedRunKind::Text {
                                (span.utf16_start.saturating_add(prefix_u16), text_u16)
                            } else {
                                let start = span
                                    .utf16_start
                                    .saturating_add(prefix_u16)
                                    .min(span_src_end);
                                let rem = span_src_end.saturating_sub(start);
                                (start, text_u16.min(rem))
                            };
                        let shaped = shape_slice_with_vertical(
                            v_text,
                            span.style,
                            is_rtl,
                            script,
                            ctx.compat,
                            ctx.measurer,
                            run_orient.is_upright_vertical(),
                        )?;
                        let run_w = emit_shaped_subruns(
                            SubrunEmitSpec {
                                part_id: ctx.part_id,
                                paragraph_id: ctx.paragraph_id,
                                text: v_text,
                                utf16_start: sub_u16_start,
                                source_utf16_len,
                                is_rtl,
                                x_pt: pen_x,
                                style: span.style,
                                hyperlink: span.hyperlink,
                                kind: span.kind,
                                revision_decoration: span.revision_decoration,
                                para_style: ctx.para_style,
                                para_has_cjk: ctx.para_has_cjk,
                                compat: ctx.compat,
                                hyphenation: ctx.hyphenation,
                                char_grid: ctx.char_grid,
                                default_ea_font_size_pt: ctx.default_ea_font_size_pt,
                                vertical_orientation: run_orient,
                            },
                            &shaped,
                            out,
                        );
                        pen_x += run_w;
                        if let Some(last_ch) = v_text.chars().last() {
                            prev_char_and_style = Some((last_ch, span.style));
                        }
                    }
                }
            }
            VisualEntry::Drawing(d) => {
                prev_char_and_style = None;
                let kind = if let Some(res) = &d.resolved {
                    let mut db = res.drawing.clone();
                    shift_drawing_box(&mut db, res.box_offset_x_pt, res.box_offset_y_pt);
                    InlineSpacerKind::InlineDrawing(Some(Arc::new(db)))
                } else {
                    InlineSpacerKind::InlineDrawing(None)
                };
                out.spacers.push(InlineSpacerBox {
                    part_id: ctx.part_id.clone(),
                    paragraph_id: ctx.paragraph_id,
                    node_id: d.node_id,
                    utf16_start: d.utf16_start,
                    utf16_len: d.utf16_len,
                    is_rtl,
                    x_pt: pen_x,
                    y_pt: 0.0,
                    width_pt: d.width_pt,
                    height_pt: d.height_pt,
                    kind,
                });
                pen_x += d.width_pt;
            }
            VisualEntry::AttachmentCard(c) => {
                prev_char_and_style = None;
                let w = c.card.rect.width();
                let h = c.card.rect.height();
                out.spacers.push(InlineSpacerBox {
                    part_id: ctx.part_id.clone(),
                    paragraph_id: ctx.paragraph_id,
                    node_id: c.node_id,
                    utf16_start: c.utf16_start,
                    utf16_len: c.utf16_len,
                    is_rtl,
                    x_pt: pen_x,
                    y_pt: 0.0,
                    width_pt: w,
                    height_pt: h,
                    kind: InlineSpacerKind::AttachmentCard(Arc::clone(&c.card)),
                });
                pen_x += w;
            }
            VisualEntry::Math(m) => {
                prev_char_and_style = None;
                let w = m.math.rect.width();
                out.spacers.push(InlineSpacerBox {
                    part_id: ctx.part_id.clone(),
                    paragraph_id: ctx.paragraph_id,
                    node_id: m.node_id,
                    utf16_start: m.utf16_start,
                    utf16_len: m.utf16_len,
                    is_rtl,
                    x_pt: pen_x,
                    y_pt: 0.0,
                    width_pt: w,
                    height_pt: m.math.rect.height(),
                    kind: InlineSpacerKind::Equation(Some(Arc::new(m.math.clone()))),
                });
                pen_x += w;
            }
            VisualEntry::Ruby(rb) => {
                prev_char_and_style = None;
                let w = rb.ruby.inline_width_pt;
                out.spacers.push(InlineSpacerBox {
                    part_id: ctx.part_id.clone(),
                    paragraph_id: ctx.paragraph_id,
                    node_id: rb.node_id,
                    utf16_start: rb.utf16_start,
                    utf16_len: rb.utf16_len,
                    is_rtl,
                    x_pt: pen_x,
                    y_pt: 0.0,
                    width_pt: w,
                    height_pt: rb.ruby.ascent_pt + rb.ruby.descent_pt,
                    kind: InlineSpacerKind::Ruby(Some(Arc::new(rb.ruby.clone()))),
                });
                pen_x += w;
            }
            VisualEntry::OrnamentGroup(og) => {
                prev_char_and_style = None;
                for r in og.runs.iter() {
                    let mut r = r.clone();
                    shift_run_x(&mut r, pen_x);
                    out.runs.push(r);
                }
                pen_x += og.width_pt;
            }
            VisualEntry::NoteRef(nr) => {
                prev_char_and_style = None;
                let label = resolve_note_ref_label(nr, ctx.note_marks, ctx.active_note_id);
                let nr_style = note_ref_run_style(nr);
                let w = if label.is_empty() {
                    0.0
                } else {
                    let shaped = shape_slice(
                        &label,
                        &nr_style,
                        is_rtl,
                        Script::Latin,
                        ctx.compat,
                        ctx.measurer,
                    )?;
                    let mut dummy_spaces = BTreeSet::new();
                    let mut dummy_marks = LineMarkCollector::default();
                    let mut dummy_decimal: Option<f64> = None;
                    emit_shaped_subruns(
                        SubrunEmitSpec {
                            part_id: ctx.part_id,
                            paragraph_id: ctx.paragraph_id,
                            text: &label,
                            utf16_start: nr.utf16_start,
                            source_utf16_len: nr.utf16_len,
                            is_rtl,
                            x_pt: pen_x,
                            style: &nr_style,
                            hyperlink: nr.hyperlink.as_ref(),
                            kind: PositionedRunKind::Text,
                            revision_decoration: nr.revision_decoration,
                            para_style: ctx.para_style,
                            para_has_cjk: ctx.para_has_cjk,
                            compat: ctx.compat,
                            hyphenation: ctx.hyphenation,
                            char_grid: ctx.char_grid,
                            default_ea_font_size_pt: ctx.default_ea_font_size_pt,
                            vertical_orientation: if ctx.vertical_mode == VerticalLayoutMode::Horizontal {
                                VerticalRunOrientation::Horizontal
                            } else {
                                resolve_char_run_orientation('1', ctx.vertical_mode, false)
                            },
                        },
                        &shaped,
                        &mut SegmentOut {
                            runs: out.runs,
                            spacers: out.spacers,
                            shadings: out.shadings,
                            inline_borders: out.inline_borders,
                            word_space_glyphs: &mut dummy_spaces,
                            marks: &mut dummy_marks,
                            max_line_gap_pt: out.max_line_gap_pt,
                            first_decimal_x_pt: &mut dummy_decimal,
                        },
                    )
                };
                if !nr.is_note_ref_marker {
                    out.spacers.push(InlineSpacerBox {
                        part_id: ctx.part_id.clone(),
                        paragraph_id: ctx.paragraph_id,
                        node_id: nr.node_id,
                        utf16_start: nr.utf16_start,
                        utf16_len: nr.utf16_len,
                        is_rtl,
                        x_pt: pen_x,
                        y_pt: 0.0,
                        width_pt: w,
                        height_pt: ctx.empty_height_pt,
                        kind: InlineSpacerKind::NoteReference {
                            note_id: nr.note_id,
                            is_footnote: nr.is_footnote,
                        },
                    });
                }
                pen_x += w;
            }
            VisualEntry::NoteSeparator(ns) => {
                prev_char_and_style = None;
                let w = note_separator_rule_width(ctx.col_width, ns.is_continuation);
                out.inline_borders.push(BorderBox {
                    edge: BorderEdgeKind::NoteSeparator,
                    rect: Rect::new(pen_x, 0.0, pen_x + w, 0.5),
                    style_val: Arc::from("single"),
                    width_pt: 0.5,
                    color: ns.style.color.unwrap_or_else(|| RgbColor::new(0, 0, 0)),
                    shadow: false,
                });
                pen_x += w;
            }
        }
    }
    Ok(pen_x)
}

fn split_slice_scripts_for_bidi(slice: &str, is_rtl: bool) -> Vec<(usize, &str, Script)> {
    let mut out: Vec<(usize, &str, Script)> = Vec::new();
    let mut offset = 0usize;
    for (sub_text, script) in split_by_script(slice) {
        let len = sub_text.len();
        if is_rtl {
            let trimmed_start = sub_text.trim_start_matches(' ');
            let lead_ws = len - trimmed_start.len();
            if lead_ws > 0 {
                out.push((offset, &sub_text[..lead_ws], Script::Common));
            }
            let core_trimmed = trimmed_start.trim_end_matches(' ');
            if !core_trimmed.is_empty() {
                out.push((offset + lead_ws, core_trimmed, script));
            }
            let trail_ws = trimmed_start.len() - core_trimmed.len();
            if trail_ws > 0 {
                out.push((
                    offset + lead_ws + core_trimmed.len(),
                    &trimmed_start[core_trimmed.len()..],
                    Script::Common,
                ));
            }
        } else {
            out.push((offset, sub_text, script));
        }
        offset += len;
    }
    if is_rtl {
        out.reverse();
    }
    out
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

fn apply_top_line_punct_if_needed(
    ctx: &LineBuildCtx<'_>,
    seg_atoms: &[LineAtom],
    has_prefix_item: bool,
    targets: TopLinePunctTargets<'_>,
) -> f64 {
    if has_prefix_item
        || !ctx.para_style.top_line_punct()
        || ctx.para_style.bidi()
        || ctx.vertical_mode != VerticalLayoutMode::Horizontal
    {
        return 0.0;
    }
    let Some(first_txt) = next_immediate_text_atom(seg_atoms) else {
        return 0.0;
    };
    let Some(first_ch) = first_txt.text.chars().next() else {
        return 0.0;
    };
    if !is_ea_opening_punct(first_ch) {
        return 0.0;
    }
    let Some(first_run) = targets.runs.first_mut() else {
        return 0.0;
    };
    if first_run.kind != PositionedRunKind::Text || first_run.glyphs.is_empty() {
        return 0.0;
    }
    let compress = (f64::from(first_run.glyphs[0].advance_pt) * 0.5).max(0.0);
    if compress <= 0.0 {
        return 0.0;
    }
    let first_x0 = first_run.x_pt;
    let first_x1 = first_run.x_pt + first_run.width_pt;
    for g in Arc::make_mut(&mut first_run.glyphs) {
        g.x_pt -= compress as f32;
    }
    first_run.width_pt = (first_run.width_pt - compress).max(0.0);
    for r in targets.runs.iter_mut().skip(1) {
        shift_run_x(r, -compress);
    }
    for sp in targets.spacers.iter_mut() {
        sp.x_pt -= compress;
    }
    for pm in targets.point_marks.iter_mut() {
        pm.x_pt -= compress;
    }
    for sh in targets.shadings.iter_mut() {
        if sh.rect.x0 >= first_x1 - 1e-4 {
            sh.rect = Rect::new(sh.rect.x0 - compress, sh.rect.y0, sh.rect.x1 - compress, sh.rect.y1);
        } else if (sh.rect.x0 - first_x0).abs() <= 1e-4 {
            sh.rect = Rect::new(sh.rect.x0, sh.rect.y0, (sh.rect.x1 - compress).max(sh.rect.x0), sh.rect.y1);
        }
    }
    for b in targets.inline_borders.iter_mut() {
        if b.rect.x0 >= first_x1 - 1e-4 {
            b.rect = Rect::new(b.rect.x0 - compress, b.rect.y0, b.rect.x1 - compress, b.rect.y1);
        } else if (b.rect.x0 - first_x0).abs() <= 1e-4 {
            b.rect = Rect::new(b.rect.x0, b.rect.y0, (b.rect.x1 - compress).max(b.rect.x0), b.rect.y1);
        }
    }
    compress
}

fn compute_subrun_glyph_advance_and_pos(
    g: &rocx_fonts::ShapedGlyph,
    shaped_vertical: bool,
    cur_origin: f64,
    fixed_em: Option<f64>,
    (is_ascii_space, is_word_space, balanced_space_target, ws_scale): (
        bool,
        bool,
        Option<f64>,
        Option<f64>,
    ),
) -> (f64, f64, f64) {
    if shaped_vertical {
        let adv = (-g.y_advance_pt).max(0.0);
        return (adv, cur_origin - g.y_offset_pt, g.x_offset_pt);
    }
    let mut adv = fixed_em.unwrap_or(g.x_advance_pt);
    if is_ascii_space
        && let Some(target) = balanced_space_target
    {
        adv = target;
    }
    if is_word_space
        && let Some(scale) = ws_scale
    {
        adv = (adv * scale).max(0.0);
    }
    (adv, cur_origin + g.x_offset_pt, g.y_offset_pt)
}

fn emit_shaped_subruns(
    spec: SubrunEmitSpec<'_>,
    shaped: &ShapedRun,
    out: &mut SegmentOut<'_>,
) -> f64 {
    *out.max_line_gap_pt = out.max_line_gap_pt.max(shaped.line_gap_pt.max(0.0));
    let total_u16 = spec.text.encode_utf16().count() as u32;
    let size = effective_run_font_size(spec.style);
    let color = spec.style.color.unwrap_or(RgbColor::new(0, 0, 0));

    let spans = if shaped.font_spans.is_empty() {
        vec![rocx_fonts::ShapedFontSpan {
            glyph_start: 0,
            glyph_end: shaped.glyphs.len(),
            font_key: shaped.font_key,
            synthesis: shaped.synthesis,
        }]
    } else {
        shaped.font_spans.clone()
    };

    let mut sorted_clusters: Vec<u32> = shaped
        .glyphs
        .iter()
        .map(|g| spec.utf16_start.saturating_add(g.cluster_utf16))
        .collect();
    sorted_clusters.sort_unstable();
    sorted_clusters.dedup();
    let end_u16 = spec.utf16_start.saturating_add(total_u16);

    let ascii_space_u16 = collect_space_utf16_offsets(spec.text, false);
    let word_space_u16 = collect_space_utf16_offsets(spec.text, true);
    let char_grid_slot = if !shaped.is_vertical
        && spec.char_grid.grid_type.uses_char_grid()
        && spec.para_style.snap_to_grid()
        && spec.style.snap_to_grid()
    {
        let offs = collect_cjk_grid_utf16_offsets(spec.text, spec.style, spec.para_has_cjk);
        char_grid_slot_advance(spec.char_grid, spec.default_ea_font_size_pt, spec.style)
            .filter(|_| !offs.is_empty())
            .map(|s| (offs, s))
    } else {
        None
    };
    let hangul_fixed = if char_grid_slot.is_none()
        && spec.compat.applies(CompatibilityRule::DisplayHangulFixedWidth)
    {
        let offs = collect_hangul_utf16_offsets(spec.text);
        (!offs.is_empty()).then_some((offs, hangul_fixed_width_pt(spec.style)))
    } else {
        None
    };
    let mark_offsets = collect_text_mark_offsets(spec.text, spec.kind);
    let mut matched_bidis: BTreeSet<u32> = BTreeSet::new();
    let balanced_space_target =
        balanced_ascii_space_target_pt(spec.style, spec.para_has_cjk, spec.compat);
    let ws_scale = desired_word_spacing_scale(spec.para_style, spec.hyphenation);
    let internal_gaps = collect_internal_cjk_gaps(
        spec.text,
        spec.style,
        spec.para_style,
        spec.compat,
        spec.char_grid.grid_type,
    );
    let mut gap_cursor = 0usize;

    let dot_rel_u16 = memchr::memchr(b'.', spec.text.as_bytes())
        .map(|dot_byte| spec.text[..dot_byte].encode_utf16().count() as u32);
    let clamp_to_source = spec.kind != PositionedRunKind::Text;
    let src_start = spec.utf16_start;
    let src_end = spec.utf16_start.saturating_add(spec.source_utf16_len);

    let base_run_idx = out.runs.len();
    let mut cur_x = spec.x_pt;
    let span_count = spans.len();
    for (span_idx, span) in spans.into_iter().enumerate() {
        let gs = span.glyph_start.min(shaped.glyphs.len());
        let ge = span.glyph_end.min(shaped.glyphs.len());
        let mut span_glyphs = Vec::with_capacity(ge.saturating_sub(gs));
        let mut span_w = 0.0_f64;
        let mut min_u16 = u32::MAX;
        let mut max_u16_end = 0u32;
        let out_run_idx = out.runs.len();

        for g in &shaped.glyphs[gs..ge] {
            let rel_u16 = g.cluster_utf16;
            while gap_cursor < internal_gaps.len() && internal_gaps[gap_cursor].0 <= rel_u16 {
                let gap = internal_gaps[gap_cursor].1;
                if span_glyphs.is_empty() {
                    cur_x += gap;
                } else {
                    span_w += gap;
                }
                gap_cursor += 1;
            }
            let raw_c_u16 = spec.utf16_start.saturating_add(rel_u16);
            let raw_c_len = cluster_utf16_len(&sorted_clusters, raw_c_u16, end_u16);
            let (c_u16, c_len) = if clamp_to_source {
                let clamped_s = raw_c_u16.clamp(src_start, src_end);
                let max_len = src_end.saturating_sub(clamped_s).min(u32::from(u16::MAX)) as u16;
                (clamped_s, raw_c_len.min(max_len))
            } else {
                (raw_c_u16, raw_c_len)
            };
            min_u16 = min_u16.min(c_u16);
            max_u16_end = max_u16_end.max(c_u16.saturating_add(u32::from(c_len)));

            let is_ascii_space = ascii_space_u16.binary_search(&rel_u16).is_ok();
            let is_word_space = word_space_u16.binary_search(&rel_u16).is_ok();
            let fixed_em = char_grid_slot
                .as_ref()
                .and_then(|(offs, slot)| offs.binary_search(&rel_u16).ok().map(|_| *slot))
                .or_else(|| {
                    hangul_fixed
                        .as_ref()
                        .and_then(|(offs, em)| offs.binary_search(&rel_u16).ok().map(|_| *em))
                });
            let (adv, gx, gy) = compute_subrun_glyph_advance_and_pos(
                g,
                shaped.is_vertical,
                cur_x + span_w,
                fixed_em,
                (
                    is_ascii_space,
                    is_word_space,
                    balanced_space_target,
                    ws_scale,
                ),
            );
            if out.first_decimal_x_pt.is_none()
                && let Some(dot_u16) = dot_rel_u16
                && rel_u16 == dot_u16
            {
                *out.first_decimal_x_pt = Some(gx);
            }
            if is_word_space {
                out.word_space_glyphs
                    .insert((out_run_idx, span_glyphs.len()));
            }
            record_glyph_mark_if_any(
                &mark_offsets,
                rel_u16,
                out_run_idx,
                span_glyphs.len(),
                out.marks,
                &mut matched_bidis,
            );
            span_glyphs.push(GlyphPositionSlot {
                glyph_id: g.glyph_id,
                cluster_utf16: c_u16,
                x_pt: gx as f32,
                y_pt: gy as f32,
                advance_pt: adv as f32,
                utf16_len: c_len,
            });
            span_w += adv;
        }

        let (run_u16_s, run_u16_l) = if clamp_to_source {
            if min_u16 == u32::MAX {
                (src_start, spec.source_utf16_len)
            } else {
                let s = min_u16.clamp(src_start, src_end);
                let e = max_u16_end.clamp(s, src_end);
                (s, e.saturating_sub(s))
            }
        } else if min_u16 == u32::MAX {
            (spec.utf16_start, total_u16)
        } else {
            (min_u16, max_u16_end.saturating_sub(min_u16))
        };

        if span_glyphs.is_empty() && shaped.width_pt > 0.0 {
            span_w = shaped.width_pt;
        }
        if span_idx + 1 == span_count {
            while gap_cursor < internal_gaps.len() {
                span_w += internal_gaps[gap_cursor].1;
                gap_cursor += 1;
            }
        }

        if let Some(bg) = spec.style.shading_color {
            out.shadings.push(ShadingBox {
                rect: Rect::new(cur_x, 0.0, cur_x + span_w, 0.0),
                color: bg,
                kind: ShadingKind::Run,
                pattern: spec.style.shading_pattern,
            });
        }
        if let Some(hl) = spec.style.highlight.to_rgb() {
            out.shadings.push(ShadingBox {
                rect: Rect::new(cur_x, 0.0, cur_x + span_w, 0.0),
                color: hl,
                kind: ShadingKind::Highlight,
                pattern: None,
            });
        }
        if let Some(bdr) = spec.style.border() {
            out.inline_borders.push(BorderBox {
                edge: BorderEdgeKind::InlineRun,
                rect: Rect::new(cur_x, 0.0, cur_x + span_w, 0.0),
                style_val: Arc::clone(&bdr.val),
                width_pt: bdr.width_pt,
                color: bdr.color.unwrap_or(RgbColor::new(0, 0, 0)),
                shadow: bdr.shadow,
            });
        }

        let synthetic_text = if matches!(
            spec.kind,
            PositionedRunKind::ListMarker
                | PositionedRunKind::FieldResult
                | PositionedRunKind::SdtControl
        ) && !spec.text.is_empty()
        {
            Some(Arc::new(slice_text_for_glyphs(
                spec.text,
                &shaped.glyphs[gs..ge],
                span_idx,
                span_count,
            )))
        } else {
            None
        };

        out.runs.push(PositionedRun {
            part_id: spec.part_id.clone(),
            paragraph_id: spec.paragraph_id,
            utf16_start: run_u16_s,
            utf16_len: run_u16_l,
            is_rtl: spec.is_rtl,
            x_pt: cur_x,
            baseline_y_pt: 0.0,
            width_pt: span_w,
            ascent_pt: shaped.ascent_pt.max(f64::from(size) * 0.75),
            descent_pt: shaped.descent_pt.max(f64::from(size) * 0.2),
            font_key: span.font_key,
            font_size_pt: size,
            synthesis: span.synthesis,
            color,
            underline: spec.style.underline,
            underline_color: if spec.style.underline == UnderlineStyle::None {
                None
            } else {
                spec.style.underline_color()
            },
            strike: spec.style.is_strike(),
            double_strike: spec.style.is_double_strike(),
            baseline_shift_pt: compute_baseline_shift_pt(spec.style),
            vertical_align: spec.style.vertical_align,
            kind: spec.kind,
            revision_decoration: spec.revision_decoration,
            hyperlink_target: spec.hyperlink.map(|s| Arc::new(s.as_ref().to_owned())),
            glyphs: Arc::from(span_glyphs),
            extras: PositionedRunExtras::pack(
                spec.style.variations().map(|v| Arc::new(v.to_vec())),
                synthetic_text,
                spec.style.text_effects_arc(),
            ),
            vertical_orientation: spec.vertical_orientation,
            emphasis_mark: spec.style.emphasis_mark(),
            legacy_effects: spec.style.legacy_effects(),
        });
        cur_x += span_w;
    }

    record_unmapped_bidi_marks(
        &mark_offsets,
        &matched_bidis,
        out.runs,
        base_run_idx,
        &spec,
        out.marks,
    );

    cur_x - spec.x_pt
}

#[derive(Default)]
struct TextMarkOffsets {
    spaces: Vec<u32>,
    nbsps: Vec<u32>,
    bidis: Vec<u32>,
}

fn slice_text_for_glyphs(
    text: &str,
    glyphs: &[rocx_fonts::ShapedGlyph],
    span_idx: usize,
    span_count: usize,
) -> String {
    if span_count <= 1 || glyphs.is_empty() {
        return text.to_owned();
    }
    let min_u16 = glyphs.iter().map(|g| g.cluster_utf16).min().unwrap_or(0);
    let max_u16 = glyphs.iter().map(|g| g.cluster_utf16).max().unwrap_or(0);
    let mut byte_start = text.len();
    let mut byte_end = 0usize;
    let mut u16_pos = 0u32;
    for (b_idx, ch) in text.char_indices() {
        let ch_end = b_idx + ch.len_utf8();
        if u16_pos >= min_u16 && u16_pos <= max_u16 {
            byte_start = byte_start.min(b_idx);
            byte_end = byte_end.max(ch_end);
        }
        u16_pos += ch.len_utf16() as u32;
    }
    if byte_start < byte_end {
        text[byte_start..byte_end].to_owned()
    } else if span_idx == 0 {
        text.to_owned()
    } else {
        String::new()
    }
}

fn collect_text_mark_offsets(text: &str, kind: PositionedRunKind) -> TextMarkOffsets {
    if matches!(
        kind,
        PositionedRunKind::ListMarker
            | PositionedRunKind::Hidden
            | PositionedRunKind::SyntheticHyphen
    ) {
        return TextMarkOffsets::default();
    }
    let mut out = TextMarkOffsets::default();
    let mut u16 = 0u32;
    for ch in text.chars() {
        if ch == ' ' {
            out.spaces.push(u16);
        } else if ch == '\u{00A0}' {
            out.nbsps.push(u16);
        } else if is_bidi_control_char(ch) {
            out.bidis.push(u16);
        }
        u16 += ch.len_utf16() as u32;
    }
    out
}

fn record_glyph_mark_if_any(
    offsets: &TextMarkOffsets,
    rel_u16: u32,
    run_idx: usize,
    glyph_idx: usize,
    marks: &mut LineMarkCollector,
    matched_bidis: &mut BTreeSet<u32>,
) {
    if offsets.spaces.binary_search(&rel_u16).is_ok() {
        marks.run_glyph_marks.push(RunGlyphMarkRef {
            run_idx,
            glyph_idx,
            kind: FormattingMarkKind::Space,
        });
    } else if offsets.nbsps.binary_search(&rel_u16).is_ok() {
        marks.run_glyph_marks.push(RunGlyphMarkRef {
            run_idx,
            glyph_idx,
            kind: FormattingMarkKind::NonBreakingSpace,
        });
    } else if offsets.bidis.binary_search(&rel_u16).is_ok() {
        matched_bidis.insert(rel_u16);
        marks.run_glyph_marks.push(RunGlyphMarkRef {
            run_idx,
            glyph_idx,
            kind: FormattingMarkKind::BidiControl,
        });
    }
}

fn record_unmapped_bidi_marks(
    offsets: &TextMarkOffsets,
    matched_bidis: &BTreeSet<u32>,
    runs: &[PositionedRun],
    base_run_idx: usize,
    spec: &SubrunEmitSpec<'_>,
    marks: &mut LineMarkCollector,
) {
    let size = effective_run_font_size(spec.style);
    for &b_u16 in &offsets.bidis {
        if matched_bidis.contains(&b_u16) {
            continue;
        }
        let target_u16 = spec.utf16_start.saturating_add(b_u16);
        let mut anchor: Option<(usize, usize, u32)> = None;
        for (offset_idx, run) in runs[base_run_idx..].iter().enumerate() {
            for (g_idx, g) in run.glyphs.iter().enumerate() {
                if g.cluster_utf16 > target_u16
                    && anchor.is_none_or(|(_, _, best_c)| g.cluster_utf16 < best_c)
                {
                    anchor = Some((base_run_idx + offset_idx, g_idx, g.cluster_utf16));
                }
            }
        }
        if let Some((run_idx, glyph_idx, _)) = anchor {
            marks.unmapped_bidi_marks.push(UnmappedBidiMarkRef {
                run_idx,
                fallback_glyph_idx: Some(glyph_idx),
                is_rtl: spec.is_rtl,
                font_size_pt: size,
            });
        } else if runs.len() > base_run_idx {
            marks.unmapped_bidi_marks.push(UnmappedBidiMarkRef {
                run_idx: runs.len() - 1,
                fallback_glyph_idx: None,
                is_rtl: spec.is_rtl,
                font_size_pt: size,
            });
        } else {
            marks.point_marks.push(PointMarkRef {
                kind: FormattingMarkKind::BidiControl,
                x_pt: spec.x_pt,
                font_size_pt: size,
            });
        }
    }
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

fn collect_internal_cjk_gaps(
    text: &str,
    style: &ResolvedRunStyle,
    para_style: &ResolvedParagraphStyle,
    compat: &CompatibilityProfile,
    doc_grid_type: DocGridType,
) -> Vec<(u32, f64)> {
    let mut gaps = Vec::new();
    let mut prev: Option<char> = None;
    let mut u16 = 0u32;
    for ch in text.chars() {
        if let Some(p) = prev {
            let g = cjk_boundary_gap(p, style, ch, style, para_style, compat, doc_grid_type);
            if g > 0.0 {
                gaps.push((u16, g));
            }
        }
        prev = Some(ch);
        u16 += ch.len_utf16() as u32;
    }
    gaps
}

fn compute_baseline_shift_pt(style: &ResolvedRunStyle) -> f32 {
    let mut shift = style.baseline_shift_pt;
    let base = style.font_size_pt.max(1.0);
    match style.vertical_align {
        VerticalAlign::Superscript => shift += base * 0.35,
        VerticalAlign::Subscript => shift -= base * 0.2,
        VerticalAlign::Baseline => {}
    }
    shift
}

fn balanced_ascii_space_target_pt(
    style: &ResolvedRunStyle,
    para_has_cjk: bool,
    compat: &CompatibilityProfile,
) -> Option<f64> {
    if !para_has_cjk || !compat.applies(CompatibilityRule::BalanceSingleByteDoubleByteWidth) {
        return None;
    }
    Some(balanced_space_width_pt(style).max(0.0))
}

fn cjk_extra_width_only(
    text: &str,
    style: &ResolvedRunStyle,
    para_style: &ResolvedParagraphStyle,
    compat: &CompatibilityProfile,
    doc_grid_type: DocGridType,
) -> f64 {
    collect_internal_cjk_gaps(text, style, para_style, compat, doc_grid_type)
        .into_iter()
        .map(|(_, g)| g)
        .sum()
}

fn cluster_utf16_len(sorted_clusters: &[u32], cluster: u32, end_u16: u32) -> u16 {
    let pos = sorted_clusters.partition_point(|&c| c <= cluster);
    let next = sorted_clusters.get(pos).copied().unwrap_or(end_u16);
    next.saturating_sub(cluster).max(1).min(u32::from(u16::MAX)) as u16
}

fn shift_run_x(run: &mut PositionedRun, dx: f64) {
    run.x_pt += dx;
    for g in Arc::make_mut(&mut run.glyphs) {
        g.x_pt += dx as f32;
    }
}

fn build_tab_leader(
    gap_start_pt: f64,
    gap_width_pt: f64,
    leader: TabStopLeader,
    style: &ResolvedRunStyle,
    compat: &CompatibilityProfile,
    measurer: &dyn TextMeasurer,
) -> Result<Option<TabLeaderBox>, LayoutError> {
    let leader_char = match leader {
        TabStopLeader::None => return Ok(None),
        TabStopLeader::Dot => '.',
        TabStopLeader::Hyphen => '-',
        TabStopLeader::Underscore | TabStopLeader::Heavy => '_',
        TabStopLeader::MiddleDot => '\u{00B7}',
    };
    let mut ch_buf = [0u8; 4];
    let ch_str = leader_char.encode_utf8(&mut ch_buf);
    let shaped = shape_slice(ch_str, style, false, Script::Latin, compat, measurer)?;
    let advance_pt = shaped.width_pt.max(1.5);
    let glyph_id = shaped.glyphs.first().map_or(0, |g| g.glyph_id);

    let first_x = ((gap_start_pt / advance_pt - 1e-9).ceil()) * advance_pt;
    let offset_pt = (first_x - gap_start_pt).max(0.0);
    let count = (((gap_width_pt - offset_pt) / advance_pt + 1e-9)
        .floor()
        .max(0.0) as usize)
        .min(LEADER_GLYPH_CAP);

    Ok(Some(TabLeaderBox {
        rect: Rect::new(gap_start_pt, 0.0, gap_start_pt + gap_width_pt, 0.0),
        baseline_y_pt: 0.0,
        leader,
        leader_char,
        offset_pt,
        advance_pt,
        glyph_count: count,
        font_key: shaped.font_key,
        font_size_pt: effective_run_font_size(style),
        synthesis: shaped.synthesis,
        glyph_id,
        color: style.color.unwrap_or(RgbColor::new(0, 0, 0)),
    }))
}

pub(crate) fn effective_line_alignment(para_style: &ResolvedParagraphStyle) -> ParagraphAlignment {
    if para_style.bidi() {
        match para_style.alignment {
            ParagraphAlignment::Left => ParagraphAlignment::Right,
            ParagraphAlignment::Right => ParagraphAlignment::Left,
            other => other,
        }
    } else {
        para_style.alignment
    }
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

fn apply_post_segments_horizontal_alignment(
    ctx: &LineBuildCtx<'_>,
    atoms: &[LineAtom],
    flags: (bool, bool, bool, bool, bool),
    bounds: (f64, f64),
    word_space_glyphs: &BTreeSet<(usize, usize)>,
    targets: LineAlignTargets<'_>,
) {
    let (has_tabs, has_anchored_tab, is_last_line, ended_by_manual_break, ended_by_page_break) =
        flags;
    let (start_rel, end_rel) = bounds;
    let mut effective_align = effective_line_alignment(ctx.para_style);
    if let Some(d_align) = ctx.display_math_align
        && atoms
            .iter()
            .any(|a| matches!(a, LineAtom::Math(m) if m.is_display))
    {
        effective_align = match d_align {
            OmmlParaAlign::Left => ParagraphAlignment::Left,
            OmmlParaAlign::Center => ParagraphAlignment::Center,
            OmmlParaAlign::Right => ParagraphAlignment::Right,
        };
    }
    let align_tabbed_line = !has_anchored_tab
        && if ctx.para_style.bidi() {
            matches!(
                effective_align,
                ParagraphAlignment::Center | ParagraphAlignment::Left
            )
        } else {
            matches!(
                effective_align,
                ParagraphAlignment::Center | ParagraphAlignment::Right
            )
        };
    if !has_tabs || align_tabbed_line {
        apply_line_horizontal_alignment(
            LineAlignSpec {
                align: effective_align,
                is_rtl: ctx.para_style.bidi(),
                start_rel,
                end_rel,
                is_last_line,
                ended_by_manual_break,
                ended_by_page_break,
                unstretched_manual_breaks: ctx
                    .compat
                    .applies(CompatibilityRule::UnstretchedManualBreakLines),
                page_break_lines_stretch: ctx
                    .compat
                    .applies(CompatibilityRule::PageBreakLinesStretch),
                forget_last_tab_alignment: ctx
                    .compat
                    .applies(CompatibilityRule::ForgetLastTabAlignment),
                allow_justified_shrink: ctx.paragraph_composer
                    == ParagraphComposerMode::MultiLine
                    && ctx.compat.applies(CompatibilityRule::JustifiedSpaceShrink),
                word_spacing: ctx.hyphenation.word_spacing,
            },
            word_space_glyphs,
            targets,
        );
    }
}

const fn is_word_justified(align: ParagraphAlignment) -> bool {
    matches!(
        align,
        ParagraphAlignment::Both
            | ParagraphAlignment::LowKashida
            | ParagraphAlignment::MediumKashida
            | ParagraphAlignment::HighKashida
    )
}

fn apply_line_horizontal_alignment(
    spec: LineAlignSpec,
    word_space_glyphs: &BTreeSet<(usize, usize)>,
    mut targets: LineAlignTargets<'_>,
) {
    let Some(content_max) = targets
        .runs
        .iter()
        .filter(|r| r.kind != PositionedRunKind::Hidden)
        .map(|r| r.x_pt + r.width_pt)
        .chain(targets.spacers.iter().map(|s| s.x_pt + s.width_pt))
        .chain(
            targets
                .inline_borders
                .iter()
                .filter(|b| b.edge == BorderEdgeKind::NoteSeparator)
                .map(|b| b.rect.x1),
        )
        .reduce(f64::max)
    else {
        return;
    };
    let content_w = (content_max - spec.start_rel).max(0.0);
    let avail_w = (spec.end_rel - spec.start_rel).max(0.0);
    let (align_min, align_max) = if spec.is_rtl {
        let trimmed_min = trimmed_line_content_min(targets.runs, targets.spacers, word_space_glyphs);
        (trimmed_min.unwrap_or(spec.start_rel), content_max)
    } else {
        let ignore_trailing_tab =
            spec.forget_last_tab_alignment && spec.align != ParagraphAlignment::Left;
        let trimmed_max = if ignore_trailing_tab {
            trimmed_line_content_max_ignoring_trailing_tab(
                targets.runs,
                targets.spacers,
                word_space_glyphs,
            )
        } else {
            trimmed_line_content_max(targets.runs, targets.spacers, word_space_glyphs)
        };
        (spec.start_rel, trimmed_max.unwrap_or(content_max))
    };
    let align_w = (align_max - align_min).max(0.0);
    let min_right_dx = (spec.start_rel - align_min).min(0.0);

    match spec.align {
        ParagraphAlignment::Left => {
            if spec.is_rtl {
                let left_trim = (align_min - spec.start_rel).max(0.0);
                if left_trim > 0.0 {
                    shift_line_horizontal_items(-left_trim, &mut targets);
                }
            }
        }
        ParagraphAlignment::Center => {
            let target_left = spec.start_rel + ((avail_w - align_w) * 0.5).max(0.0);
            let dx = target_left - align_min;
            shift_line_horizontal_items(dx, &mut targets);
        }
        ParagraphAlignment::Right => {
            let dx = (spec.end_rel - align_max).max(min_right_dx);
            shift_line_horizontal_items(dx, &mut targets);
        }
        ParagraphAlignment::Both
        | ParagraphAlignment::Distribute
        | ParagraphAlignment::LowKashida
        | ParagraphAlignment::MediumKashida
        | ParagraphAlignment::HighKashida
        | ParagraphAlignment::ThaiDistribute => {
            let align_unjustified_rtl = |targets: &mut LineAlignTargets<'_>| {
                if spec.is_rtl {
                    let dx = (spec.end_rel - align_max).max(min_right_dx);
                    shift_line_horizontal_items(dx, targets);
                }
            };
            if spec.is_last_line && is_word_justified(spec.align) {
                align_unjustified_rtl(&mut targets);
                return;
            }
            if spec.ended_by_page_break && !spec.page_break_lines_stretch {
                align_unjustified_rtl(&mut targets);
                return;
            }
            if spec.ended_by_manual_break && spec.unstretched_manual_breaks {
                align_unjustified_rtl(&mut targets);
                return;
            }
            if is_word_justified(spec.align) {
                let Some(collected) = collect_eligible_word_spaces(
                    &spec,
                    targets.runs,
                    targets.spacers,
                    word_space_glyphs,
                    content_max,
                ) else {
                    align_unjustified_rtl(&mut targets);
                    return;
                };
                let Some(extra) = compute_justified_space_extra(
                    &spec,
                    &collected.spaces,
                    targets.runs,
                    collected.effective_end,
                ) else {
                    align_unjustified_rtl(&mut targets);
                    return;
                };
                if collected.left_trim > 0.0 {
                    shift_line_horizontal_items(-collected.left_trim, &mut targets);
                }
                let per_space = extra / collected.spaces.len() as f64;
                let mut slots = Vec::with_capacity(collected.spaces.len());
                for (r_idx, g_idx) in collected.spaces {
                    let orig_right = slot_orig_right_x(&targets.runs[r_idx], g_idx);
                    slots.push(JustificationSlot {
                        run_idx: r_idx,
                        glyph_idx: g_idx,
                        orig_right_x: orig_right,
                        delta_x: per_space,
                    });
                }
                apply_justification_slots(&slots, &mut targets);
            } else {
                let extra = (avail_w - content_w).max(0.0);
                if extra <= 0.1 {
                    align_unjustified_rtl(&mut targets);
                    return;
                }
                justify_inter_glyph_runs(extra, &mut targets);
            }
        }
    }
}

fn sum_eligible_space_widths(
    eligible_spaces: &BTreeSet<(usize, usize)>,
    runs: &[PositionedRun],
) -> f64 {
    eligible_spaces
        .iter()
        .filter_map(|&(r_idx, g_idx)| runs.get(r_idx).and_then(|r| r.glyphs.get(g_idx)))
        .map(|g| f64::from(g.advance_pt))
        .sum()
}

fn compute_justified_space_extra(
    spec: &LineAlignSpec,
    eligible_spaces: &BTreeSet<(usize, usize)>,
    runs: &[PositionedRun],
    trimmed_max: f64,
) -> Option<f64> {
    if eligible_spaces.is_empty() {
        return None;
    }
    let extra = spec.end_rel - trimmed_max;
    if !spec.word_spacing.enabled {
        if extra > 0.1 {
            return Some(extra);
        }
        if spec.allow_justified_shrink && extra < -0.01 {
            let total_space_w = sum_eligible_space_widths(eligible_spaces, runs);
            if extra >= -(total_space_w * 0.4 + 0.5) {
                return Some(extra);
            }
        }
        return None;
    }
    let total_space_w = sum_eligible_space_widths(eligible_spaces, runs);
    if total_space_w <= 1e-6 {
        return None;
    }
    let desired_pct = f64::from(spec.word_spacing.desired_pct.max(1));
    let base_space_w = total_space_w * (100.0 / desired_pct);
    let min_extra = base_space_w * (f64::from(spec.word_spacing.min_pct) / 100.0) - total_space_w;
    let max_extra = base_space_w * (f64::from(spec.word_spacing.max_pct) / 100.0) - total_space_w;
    if extra > 0.1 {
        let capped = extra.min(max_extra);
        return (capped > 0.01).then_some(capped);
    }
    if extra < -0.01
        && (spec.allow_justified_shrink
            || spec.word_spacing.min_pct < spec.word_spacing.desired_pct)
        && extra >= min_extra - 0.5
    {
        return Some(extra.max(min_extra));
    }
    None
}

fn shift_line_horizontal_items(dx: f64, targets: &mut LineAlignTargets<'_>) {
    if dx == 0.0 {
        return;
    }
    for r in targets.runs.iter_mut() {
        shift_run_x(r, dx);
    }
    for s in targets.spacers.iter_mut() {
        s.x_pt += dx;
    }
    for sh in targets.shadings.iter_mut() {
        sh.rect.x0 += dx;
        sh.rect.x1 += dx;
    }
    for ib in targets.inline_borders.iter_mut() {
        ib.rect.x0 += dx;
        ib.rect.x1 += dx;
    }
    for pm in targets.point_marks.iter_mut() {
        pm.x_pt += dx;
    }
    for tl in targets.tab_leaders.iter_mut() {
        tl.rect.x0 += dx;
        tl.rect.x1 += dx;
    }
    if let Some(img) = targets.list_bullet_image.as_deref_mut() {
        img.rect.x0 += dx;
        img.rect.x1 += dx;
    }
}

fn trimmed_line_content_max_ignoring_trailing_tab(
    runs: &[PositionedRun],
    spacers: &[InlineSpacerBox],
    word_space_glyphs: &BTreeSet<(usize, usize)>,
) -> Option<f64> {
    let mut non_tab_max = trimmed_line_content_max(runs, &[], word_space_glyphs);
    for sp in spacers {
        if matches!(
            sp.kind,
            InlineSpacerKind::InlineDrawing(_)
                | InlineSpacerKind::AttachmentCard(_)
                | InlineSpacerKind::NoteReference { .. }
        ) {
            let end_x = sp.x_pt + sp.width_pt;
            non_tab_max = Some(non_tab_max.map_or(end_x, |m| m.max(end_x)));
        }
    }
    let last_tab = spacers
        .iter()
        .enumerate()
        .rfind(|(_, s)| s.kind == InlineSpacerKind::Tab)
        .map(|(i, _)| i);
    let mut out = non_tab_max;
    for (idx, sp) in spacers.iter().enumerate() {
        if sp.kind != InlineSpacerKind::Tab {
            continue;
        }
        let is_trailing_empty =
            Some(idx) == last_tab && non_tab_max.is_none_or(|m| m <= sp.x_pt + 1e-6);
        if !is_trailing_empty {
            let end_x = sp.x_pt + sp.width_pt;
            out = Some(out.map_or(end_x, |m| m.max(end_x)));
        }
    }
    out
}

fn trimmed_line_content_max(
    runs: &[PositionedRun],
    spacers: &[InlineSpacerBox],
    word_space_glyphs: &BTreeSet<(usize, usize)>,
) -> Option<f64> {
    let mut non_space_max: Option<f64> = None;
    for (r_idx, r) in runs.iter().enumerate() {
        if r.kind == PositionedRunKind::Hidden {
            continue;
        }
        if r.glyphs.is_empty() && r.width_pt > 0.0 {
            let end_x = r.x_pt + r.width_pt;
            non_space_max = Some(non_space_max.map_or(end_x, |m| m.max(end_x)));
            continue;
        }
        for (g_idx, g) in r.glyphs.iter().enumerate() {
            if !word_space_glyphs.contains(&(r_idx, g_idx)) {
                let end_x = f64::from(g.x_pt) + f64::from(g.advance_pt);
                non_space_max = Some(non_space_max.map_or(end_x, |m| m.max(end_x)));
            }
        }
    }
    for sp in spacers {
        if matches!(
            sp.kind,
            InlineSpacerKind::InlineDrawing(_)
                | InlineSpacerKind::AttachmentCard(_)
                | InlineSpacerKind::NoteReference { .. }
                | InlineSpacerKind::Tab
        ) {
            let end_x = sp.x_pt + sp.width_pt;
            non_space_max = Some(non_space_max.map_or(end_x, |m| m.max(end_x)));
        }
    }
    non_space_max
}

fn trimmed_line_content_min(
    runs: &[PositionedRun],
    spacers: &[InlineSpacerBox],
    word_space_glyphs: &BTreeSet<(usize, usize)>,
) -> Option<f64> {
    let mut non_space_min: Option<f64> = None;
    for (r_idx, r) in runs.iter().enumerate() {
        if r.kind == PositionedRunKind::Hidden {
            continue;
        }
        if r.glyphs.is_empty() && r.width_pt > 0.0 {
            non_space_min = Some(non_space_min.map_or(r.x_pt, |m| m.min(r.x_pt)));
            continue;
        }
        for (g_idx, g) in r.glyphs.iter().enumerate() {
            if !word_space_glyphs.contains(&(r_idx, g_idx)) {
                let start_x = f64::from(g.x_pt);
                non_space_min = Some(non_space_min.map_or(start_x, |m| m.min(start_x)));
            }
        }
    }
    for sp in spacers {
        if matches!(
            sp.kind,
            InlineSpacerKind::InlineDrawing(_)
                | InlineSpacerKind::AttachmentCard(_)
                | InlineSpacerKind::NoteReference { .. }
                | InlineSpacerKind::Tab
        ) {
            non_space_min = Some(non_space_min.map_or(sp.x_pt, |m| m.min(sp.x_pt)));
        }
    }
    non_space_min
}

struct EligibleWordSpaces {
    spaces: BTreeSet<(usize, usize)>,
    effective_end: f64,
    left_trim: f64,
}

fn collect_eligible_word_spaces(
    spec: &LineAlignSpec,
    runs: &[PositionedRun],
    spacers: &[InlineSpacerBox],
    word_space_glyphs: &BTreeSet<(usize, usize)>,
    content_max: f64,
) -> Option<EligibleWordSpaces> {
    let mut eligible = BTreeSet::new();
    if spec.is_rtl {
        let min_x = trimmed_line_content_min(runs, spacers, word_space_glyphs)?;
        for &(r_idx, g_idx) in word_space_glyphs {
            if let Some(g) = runs.get(r_idx).and_then(|r| r.glyphs.get(g_idx))
                && f64::from(g.x_pt) >= min_x - 1e-3
            {
                eligible.insert((r_idx, g_idx));
            }
        }
        let left_trim = (min_x - spec.start_rel).max(0.0);
        let effective_end = content_max - left_trim;
        Some(EligibleWordSpaces {
            spaces: eligible,
            effective_end,
            left_trim,
        })
    } else {
        let cutoff = trimmed_line_content_max(runs, spacers, word_space_glyphs)?;
        for &(r_idx, g_idx) in word_space_glyphs {
            if let Some(g) = runs.get(r_idx).and_then(|r| r.glyphs.get(g_idx))
                && f64::from(g.x_pt) < cutoff - 1e-3
            {
                eligible.insert((r_idx, g_idx));
            }
        }
        Some(EligibleWordSpaces {
            spaces: eligible,
            effective_end: cutoff,
            left_trim: 0.0,
        })
    }
}

#[derive(Debug, Clone, Copy)]
struct JustificationSlot {
    run_idx: usize,
    glyph_idx: usize,
    orig_right_x: f64,
    delta_x: f64,
}

fn slot_orig_right_x(run: &PositionedRun, g_idx: usize) -> f64 {
    if g_idx + 1 == run.glyphs.len() {
        run.x_pt + run.width_pt
    } else {
        let g = &run.glyphs[g_idx];
        f64::from(g.x_pt) + f64::from(g.advance_pt)
    }
}

fn justify_inter_glyph_runs(extra_w: f64, align_targets: &mut LineAlignTargets<'_>) {
    let mut targets: Vec<(usize, usize)> = Vec::new();
    for (r_idx, r) in align_targets.runs.iter().enumerate() {
        if r.kind == PositionedRunKind::Hidden || r.glyphs.len() <= 1 {
            continue;
        }
        for (g_idx, g) in r.glyphs.iter().enumerate() {
            if g.advance_pt > 0.0 {
                targets.push((r_idx, g_idx));
            }
        }
    }
    if targets.len() <= 1 {
        return;
    }
    targets.pop();
    let per_slot = extra_w / targets.len() as f64;
    let mut slots = Vec::with_capacity(targets.len());
    for (r_idx, g_idx) in targets {
        let orig_right = slot_orig_right_x(&align_targets.runs[r_idx], g_idx);
        slots.push(JustificationSlot {
            run_idx: r_idx,
            glyph_idx: g_idx,
            orig_right_x: orig_right,
            delta_x: per_slot,
        });
    }
    apply_justification_slots(&slots, align_targets);
}

fn justification_delta_at(orig_x: f64, slots: &[JustificationSlot]) -> f64 {
    slots
        .iter()
        .filter(|s| s.orig_right_x <= orig_x + 1e-3)
        .map(|s| s.delta_x)
        .sum()
}

fn apply_justification_slots(slots: &[JustificationSlot], targets: &mut LineAlignTargets<'_>) {
    if slots.is_empty() {
        return;
    }

    for (r_idx, r) in targets.runs.iter_mut().enumerate() {
        if r.kind == PositionedRunKind::Hidden {
            r.x_pt += justification_delta_at(r.x_pt, slots);
            continue;
        }
        let left_dx: f64 = slots
            .iter()
            .filter(|s| s.run_idx < r_idx)
            .map(|s| s.delta_x)
            .sum();
        let self_dx: f64 = slots
            .iter()
            .filter(|s| s.run_idx == r_idx)
            .map(|s| s.delta_x)
            .sum();
        r.x_pt += left_dx;
        r.width_pt = (r.width_pt + self_dx).max(0.0);

        for (g_idx, g) in Arc::make_mut(&mut r.glyphs).iter_mut().enumerate() {
            let g_shift: f64 = slots
                .iter()
                .filter(|s| (s.run_idx, s.glyph_idx) < (r_idx, g_idx))
                .map(|s| s.delta_x)
                .sum();
            let g_expand: f64 = slots
                .iter()
                .filter(|s| s.run_idx == r_idx && s.glyph_idx == g_idx)
                .map(|s| s.delta_x)
                .sum();
            g.x_pt = (f64::from(g.x_pt) + g_shift) as f32;
            if g_expand != 0.0 {
                g.advance_pt = (f64::from(g.advance_pt) + g_expand) as f32;
            }
        }
    }

    for sp in targets.spacers.iter_mut() {
        sp.x_pt += justification_delta_at(sp.x_pt, slots);
    }
    for pm in targets.point_marks.iter_mut() {
        pm.x_pt += justification_delta_at(pm.x_pt, slots);
    }
    for sh in targets.shadings.iter_mut() {
        let dl = justification_delta_at(sh.rect.x0, slots);
        let dr = justification_delta_at(sh.rect.x1, slots);
        sh.rect.x0 += dl;
        sh.rect.x1 += dr;
    }
    for ib in targets.inline_borders.iter_mut() {
        if ib.edge == BorderEdgeKind::Bar {
            continue;
        }
        let dl = justification_delta_at(ib.rect.x0, slots);
        let dr = justification_delta_at(ib.rect.x1, slots);
        ib.rect.x0 += dl;
        ib.rect.x1 += dr;
    }
}

fn run_aligned_baseline_y(
    align: ParagraphTextAlignment,
    line_baseline: f64,
    max_asc: f64,
    max_desc: f64,
    run: &PositionedRun,
) -> f64 {
    match align {
        ParagraphTextAlignment::Auto | ParagraphTextAlignment::Baseline => line_baseline,
        ParagraphTextAlignment::Top => (line_baseline - max_asc) + run.ascent_pt,
        ParagraphTextAlignment::Center => {
            line_baseline + ((max_desc - max_asc) - (run.descent_pt - run.ascent_pt)) * 0.5
        }
        ParagraphTextAlignment::Bottom => (line_baseline + max_desc) - run.descent_pt,
    }
}

fn compute_line_vertical_metrics(
    runs: &[PositionedRun],
    spacers: &[InlineSpacerBox],
    list_bullet_image: Option<&ListMarkerImage>,
    max_line_gap_pt: f64,
    ctx: &LineBuildCtx<'_>,
) -> (f64, f64, f64, f64) {
    let space_for_ul = ctx.compat.applies(CompatibilityRule::SpaceForUnderline);
    let mut max_asc = list_bullet_image.map_or(0.0_f64, |img| img.rect.height());
    let mut max_desc = 0.0_f64;
    for r in runs {
        if r.kind == PositionedRunKind::Hidden {
            continue;
        }
        let em_pad = if r.emphasis_mark != EmphasisMark::None {
            f64::from(r.font_size_pt) * 0.24
        } else {
            0.0
        };
        let em_top = match r.emphasis_mark {
            EmphasisMark::Dot | EmphasisMark::Comma | EmphasisMark::Circle => em_pad,
            EmphasisMark::None | EmphasisMark::UnderDot => 0.0,
        };
        let em_bot = match r.emphasis_mark {
            EmphasisMark::UnderDot => em_pad,
            EmphasisMark::None
            | EmphasisMark::Dot
            | EmphasisMark::Comma
            | EmphasisMark::Circle => 0.0,
        };
        let shift_up = f64::from(r.baseline_shift_pt).max(0.0);
        let shift_dn = (-f64::from(r.baseline_shift_pt)).max(0.0);
        max_asc = max_asc.max(r.ascent_pt + shift_up + em_top);
        let ul_extra = if space_for_ul && r.underline != UnderlineStyle::None {
            (f64::from(r.font_size_pt) * 0.1).max(1.5)
        } else {
            0.0
        };
        max_desc = max_desc.max(r.descent_pt + shift_dn + ul_extra + em_bot);
    }
    for sp in spacers {
        match &sp.kind {
            InlineSpacerKind::InlineDrawing(_) | InlineSpacerKind::AttachmentCard(_) => {
                max_asc = max_asc.max(sp.height_pt);
            }
            InlineSpacerKind::Equation(Some(mb)) => {
                max_asc = max_asc.max(mb.ascent_pt);
                max_desc = max_desc.max(mb.descent_pt);
            }
            InlineSpacerKind::Ruby(Some(rb)) => {
                max_asc = max_asc.max(rb.ascent_pt);
                max_desc = max_desc.max(rb.descent_pt);
            }
            _ => {}
        }
    }
    if max_asc <= 0.0 {
        max_asc = ctx.empty_ascent_pt;
        max_desc = (ctx.empty_height_pt - ctx.empty_ascent_pt).max(2.0);
    }
    let eff_gap = if ctx.compat.applies(CompatibilityRule::NoLeading)
        || ctx.compat.applies(CompatibilityRule::SuppressTopSpacingWP)
    {
        0.0
    } else {
        max_line_gap_pt.max(0.0)
    };
    let mut natural = (max_asc + max_desc + eff_gap).max(1.0);
    if ctx
        .compat
        .applies(CompatibilityRule::TruncateFontHeightsLikeWP6)
    {
        max_asc = max_asc.floor().max(1.0);
        max_desc = max_desc.floor().max(0.0);
        natural = natural.floor().max(1.0);
    }
    let preserve_exact_baseline = ctx
        .compat
        .applies(CompatibilityRule::PreserveExactLineBaseline);
    let (h, baseline) = apply_line_spacing_and_grid(
        &ctx.para_style.line_spacing,
        natural,
        max_asc,
        max_desc,
        preserve_exact_baseline,
        ctx.grid_pitch_pt,
    );
    (max_asc, max_desc, h, baseline)
}

pub(crate) fn measure_pieces_min_max_width(
    pieces: &[ResolvedInlinePiece],
    para_style: &ResolvedParagraphStyle,
    marker: Option<&ResolvedListItem>,
    default_tab_stop_pt: f64,
    compat: &CompatibilityProfile,
    measurer: &dyn TextMeasurer,
    note_ctx: NoteMarkContext<'_>,
) -> Result<(f64, f64), LayoutError> {
    let eff_style = effective_para_style_with_marker(para_style, marker);
    let dummy_part = PartId::new("word/document.xml").expect("valid part id");
    let mut atoms = Vec::new();
    let mut dummy_text = String::new();
    let mut dummy_proof = Vec::new();
    let mut dummy_anchors = Vec::new();
    {
        let ea_env = EaLayoutEnv {
            part_id: &dummy_part,
            paragraph_id: NodeId(0),
            compat,
            measurer,
            vertical_mode: VerticalLayoutMode::Horizontal,
            is_rtl: eff_style.bidi(),
        };
        let mut push_ctx = AtomPushCtx {
            part_id: &dummy_part,
            paragraph_id: NodeId(0),
            measurer,
            read_env: None,
            textbox_depth: 0,
            layout_tbx: None,
            floating_anchors: &mut dummy_anchors,
            atoms: &mut atoms,
            visible_text: &mut dummy_text,
            proof_chunks: &mut dummy_proof,
            web_layout: false,
            ea_env: &ea_env,
            anchor_rel_bounds: None,
        };
        for piece in pieces {
            push_piece_as_atom(piece, &mut push_ctx)?;
        }
        group_ea_ornament_atoms(&mut atoms, &ea_env)?;
    }
    let para_has_cjk = atoms.iter().any(|atom| match atom {
        LineAtom::Text(t) => t.text.chars().any(|c| is_east_asian_script(c.script())),
        _ => false,
    });
    let ctx = LineBuildCtx {
        part_id: &dummy_part,
        paragraph_id: NodeId(0),
        para_style: &eff_style,
        marker,
        col_width: 100_000.0,
        default_tab_stop_pt,
        compat,
        measurer,
        empty_ascent_pt: 11.0,
        empty_height_pt: 14.0,
        para_has_cjk,
        grid_pitch_pt: None,
        char_grid: CharGridSpec::default(),
        default_ea_font_size_pt: 10.0,
        kinsoku_settings: EMPTY_KINSOKU_SETTINGS,
        default_ea_lang: None,
        note_marks: note_ctx.note_marks,
        active_note_id: note_ctx.active_note_id,
        display_math_align: None,
        change_markers: &[],
        ppr_change_author: None,
        has_section_break: false,
        no_wrap: false,
        vertical_mode: VerticalLayoutMode::Horizontal,
        paragraph_composer: ParagraphComposerMode::Greedy,
        hyphenation: HyphenationSettings::default(),
        hyphenators: bundled_hyphenator_registry(),
    };
    let indent_extra = (eff_style.indent_left_pt + eff_style.indent_right_pt).max(0.0);
    let mut max_w = 0.0_f64;
    let mut min_w = 0.0_f64;
    let mut cur_line_w = initial_line0_cursor_offset(&ctx)?;
    for atom in &atoms {
        match atom {
            LineAtom::Break(_) => {
                max_w = max_w.max(cur_line_w);
                cur_line_w = 0.0;
            }
            LineAtom::Tab(_) => {
                let next_tab =
                    ((cur_line_w / default_tab_stop_pt).floor() + 1.0) * default_tab_stop_pt;
                cur_line_w = next_tab.max(cur_line_w);
            }
            LineAtom::Drawing(d) => {
                cur_line_w += d.width_pt;
                min_w = min_w.max(d.width_pt);
            }
            LineAtom::AttachmentCard(c) => {
                let w = c.card.rect.width();
                cur_line_w += w;
                min_w = min_w.max(w);
            }
            LineAtom::Math(m) => {
                let w = m.math.rect.width();
                cur_line_w += w;
                min_w = min_w.max(w);
            }
            LineAtom::Ruby(rb) => {
                let w = rb.ruby.inline_width_pt;
                cur_line_w += w;
                min_w = min_w.max(w);
            }
            LineAtom::OrnamentGroup(og) => {
                cur_line_w += og.width_pt;
                min_w = min_w.max(og.width_pt);
            }
            LineAtom::NoteRef(nr) => {
                let label = resolve_note_ref_label(nr, ctx.note_marks, ctx.active_note_id);
                let nr_style = note_ref_run_style(nr);
                let w = if label.is_empty() {
                    0.0
                } else {
                    measure_text_advance(&ctx, &label, &nr_style)?
                };
                cur_line_w += w;
                min_w = min_w.max(w);
            }
            LineAtom::NoteSeparator(ns) => {
                let w = note_separator_rule_width(ctx.col_width, ns.is_continuation);
                cur_line_w += w;
                min_w = min_w.max(w);
            }
            LineAtom::Text(txt) => {
                let w = measure_text_advance(&ctx, &txt.text, &txt.style)?;
                cur_line_w += w;
                min_w = min_w.max(measure_text_atom_min_word_w(&ctx, txt)?);
            }
            LineAtom::Hidden(_) | LineAtom::SoftHyphen(_) | LineAtom::BidiControl(_) => {}
        }
    }
    max_w = max_w.max(cur_line_w) + indent_extra;
    min_w = (min_w + indent_extra).min(max_w);
    Ok((min_w, max_w))
}

fn measure_text_atom_min_word_w(
    ctx: &LineBuildCtx<'_>,
    txt: &TextAtom,
) -> Result<f64, LayoutError> {
    let word_wrap = ctx.para_style.word_wrap();
    let mut min_w = 0.0_f64;
    let mut prev_b = 0usize;
    for (b_idx, _) in linebreaks(&txt.text) {
        if word_wrap && b_idx < txt.text.len() && is_mid_hangul_word_break(&txt.text, b_idx) {
            continue;
        }
        if b_idx > prev_b && b_idx <= txt.text.len() {
            let word = txt.text[prev_b..b_idx].trim();
            if !word.is_empty() {
                min_w = min_w.max(measure_text_advance(ctx, word, &txt.style)?);
            }
        }
        prev_b = b_idx;
    }
    Ok(min_w)
}

fn line_horizontal_bounds(
    runs: &[PositionedRun],
    spacers: &[InlineSpacerBox],
    inline_borders: &[BorderBox],
    list_bullet_image: Option<&ListMarkerImage>,
    default_x: f64,
) -> (f64, f64) {
    let mut min_x = f64::INFINITY;
    let mut max_x = f64::NEG_INFINITY;
    if let Some(img) = list_bullet_image {
        min_x = min_x.min(img.rect.x0);
        max_x = max_x.max(img.rect.x1);
    }
    for r in runs {
        if r.kind == PositionedRunKind::Hidden {
            continue;
        }
        min_x = min_x.min(r.x_pt);
        max_x = max_x.max(r.x_pt + r.width_pt);
    }
    for sp in spacers {
        if sp.width_pt > 0.0 && !matches!(sp.kind, InlineSpacerKind::Tab) {
            min_x = min_x.min(sp.x_pt);
            max_x = max_x.max(sp.x_pt + sp.width_pt);
        }
    }
    for ib in inline_borders {
        if ib.edge == BorderEdgeKind::NoteSeparator {
            min_x = min_x.min(ib.rect.x0);
            max_x = max_x.max(ib.rect.x1);
        }
    }
    if min_x.is_finite() && max_x.is_finite() {
        (min_x, max_x)
    } else {
        (default_x, default_x)
    }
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

fn prewarm_static_hf_cache(pass: &mut LayoutPassContext<'_>) -> Result<(), LayoutError> {
    let dummy_info = ParagraphPageInfo {
        page_index: 0,
        display_page_number: 1,
        formatted_page_number: "1".to_owned(),
        section_index: 0,
        section_page_count: 1,
        page_number_format: NumberFormat::Decimal,
        chapter_prefix: None,
    };
    let mut cached_pairs: BTreeSet<(PartId, u64)> = BTreeSet::new();
    for (sec_idx, spec) in pass.section_specs.iter().enumerate() {
        let (eff_l, eff_r) = crate::section::effective_page_lr_margins(spec, 1);
        let width = (spec.width_pt - eff_l - eff_r).max(36.0);
        let wkey = (width * 1_000.0).round().max(1.0) as u64;
        let Some(slots) = pass.hf_catalog.section_slots.get(sec_idx) else {
            continue;
        };
        for slot_pid in slots.iter().flatten() {
            if let Some(part) = pass.hf_catalog.parts.get(slot_pid)
                && !part.has_dynamic_fields
                && !part.flow_blocks.is_empty()
                && cached_pairs.insert((part.part_id.clone(), wkey))
            {
                let _ = resolve_page_header_footer(
                    ResolvePageHfArgs {
                        catalog: pass.hf_catalog,
                        cache: crate::header_footer::HfCacheAccess::Mutable(pass.hf_cache),
                        section_index: sec_idx,
                        spec,
                        section_page_index: 0,
                        page_info: &dummy_info,
                        settlement: pass.prev_settlement,
                        is_pass_two: pass.is_pass_two,
                        is_blank_filler: false,
                    },
                    pass.read,
                    None,
                )?;
            }
        }
    }
    Ok(())
}

fn init_continuous_first_spec(
    first_spec: &SectionSpec,
    section_specs: &[SectionSpec],
    is_continuous: bool,
) -> SectionSpec {
    let mut spec = first_spec.clone();
    if is_continuous {
        spec.width_pt = section_specs
            .iter()
            .map(|s| s.width_pt)
            .fold(first_spec.width_pt, f64::max);
    }
    spec
}

fn transition_continuous_stream_section(
    pages_in_prog: &mut [ActiveColumnPage],
    sec_spec: &SectionSpec,
    sec_idx: usize,
) {
    let Some(last_ap) = pages_in_prog.last_mut() else {
        return;
    };
    let prev_bottom = band_max_bottom(last_ap);
    last_ap.committed_bands.push(CommittedColumnBand {
        section_index: last_ap.active_band_section_index,
        col_section_indices: std::mem::take(&mut last_ap.col_section_indices),
        spec: last_ap.spec.clone(),
        top_y_pt: last_ap.band_top_pt,
        max_bottom_pt: prev_bottom,
        col_blocks: std::mem::take(&mut last_ap.col_blocks),
    });
    let num_cols = sec_spec.columns.len().max(1);
    last_ap.active_band_section_index = sec_idx;
    last_ap.col_section_indices = vec![sec_idx; num_cols];
    last_ap.spec.columns = sec_spec.columns.clone();
    last_ap.spec.has_column_sep = false;
    last_ap.spec.margin_left_pt = sec_spec.margin_left_pt;
    last_ap.spec.margin_right_pt = sec_spec.margin_right_pt;
    last_ap.spec.text_direction = sec_spec.text_direction;
    last_ap.spec.v_align = PageVerticalAlign::Top;
    last_ap.band_top_pt = prev_bottom;
    last_ap.cursor_y = prev_bottom;
    last_ap.cursor_v_x = initial_vertical_col_x(&last_ap.spec, 0);
    last_ap.v_band_top_pt = prev_bottom;
    last_ap.v_band_bottom_pt = prev_bottom;
    last_ap.last_flow_vertical = false;
    last_ap.last_vert_stacks_rl = last_ap.spec.text_direction.stacks_right_to_left();
    last_ap.cur_col_idx = 0;
    last_ap.col_blocks = vec![Vec::new(); num_cols];
    last_ap.last_para_in_col = None;
    last_ap.continued_border_para = None;
}

fn compute_items_word_and_char_counts(items: &[PendingSectionItem]) -> (u64, u64) {
    let mut words = 0u64;
    let mut chars = 0u64;
    for item in items {
        match item {
            PendingSectionItem::Paragraph { para, .. } => {
                let (w, c) = para.body_words_and_chars();
                words = words.saturating_add(w);
                chars = chars.saturating_add(c);
            }
            PendingSectionItem::Table { table, .. } => {
                let (w, c) = table.count_body_words_and_chars();
                words = words.saturating_add(w);
                chars = chars.saturating_add(c);
            }
            PendingSectionItem::SubDocument { .. } => {}
        }
    }
    (words, chars)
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

fn partition_items_by_section(
    sec_count: usize,
    items: &[PendingSectionItem],
) -> Vec<std::ops::Range<usize>> {
    let mut ranges = vec![0..0; sec_count];
    let mut cursor = 0usize;
    for (sec_idx, range) in ranges.iter_mut().enumerate().take(sec_count) {
        let start = cursor;
        while cursor < items.len() {
            let item_sec = match &items[cursor] {
                PendingSectionItem::Paragraph { section_index, .. }
                | PendingSectionItem::Table { section_index, .. }
                | PendingSectionItem::SubDocument { section_index, .. } => *section_index,
            };
            if item_sec != sec_idx {
                break;
            }
            cursor += 1;
        }
        *range = start..cursor;
    }
    ranges
}

fn band_max_bottom(ap: &ActiveColumnPage) -> f64 {
    ap.col_blocks
        .iter()
        .flat_map(|col| col.iter())
        .map(|b| b.rect().y1)
        .fold(ap.band_top_pt, f64::max)
}

fn can_continue_next_column_on_page(
    last_ap: &ActiveColumnPage,
    sec_spec: &SectionSpec,
) -> bool {
    !last_ap.is_blank_filler
        && (sec_spec.width_pt - last_ap.raw_spec.width_pt).abs() <= 1.0
        && (sec_spec.height_pt - last_ap.raw_spec.height_pt).abs() <= 1.0
        && last_ap.spec.columns.len() == sec_spec.columns.len()
        && last_ap
            .spec
            .columns
            .iter()
            .zip(sec_spec.columns.iter())
            .all(|(a, b)| {
                (a.x_offset_pt - b.x_offset_pt).abs() <= 1.0 && (a.width_pt - b.width_pt).abs() <= 1.0
            })
}

fn transition_section_page(
    pages_in_prog: &mut Vec<ActiveColumnPage>,
    prev_spec: &SectionSpec,
    sec_spec: &SectionSpec,
    sec_idx: usize,
    sec_page_idx: &mut usize,
    page_num_counter: &mut u32,
    oracle: PageMarginOracle<'_>,
) -> Result<(), LayoutError> {
    match sec_spec.break_type {
        SectionBreakType::Continuous => {
            if let Some(last_ap) = pages_in_prog.last_mut() {
                let prev_bottom = band_max_bottom(last_ap);
                let avail_bottom = last_ap.spec.height_pt - last_ap.spec.margin_bottom_pt;
                let same_sz = (sec_spec.width_pt - last_ap.raw_spec.width_pt).abs() <= 1.0
                    && (sec_spec.height_pt - last_ap.raw_spec.height_pt).abs() <= 1.0;
                if !last_ap.is_blank_filler
                    && last_ap.endnotes.is_empty()
                    && last_ap.footnotes.is_empty()
                    && same_sz
                    && prev_bottom + 18.0 <= avail_bottom
                {
                    last_ap.committed_bands.push(CommittedColumnBand {
                        section_index: last_ap.active_band_section_index,
                        col_section_indices: std::mem::take(&mut last_ap.col_section_indices),
                        spec: last_ap.spec.clone(),
                        top_y_pt: last_ap.band_top_pt,
                        max_bottom_pt: prev_bottom,
                        col_blocks: std::mem::take(&mut last_ap.col_blocks),
                    });
                    let (eff_l, eff_r) = crate::section::effective_page_lr_margins(
                        sec_spec,
                        last_ap.display_page_number,
                    );
                    let num_cols = sec_spec.columns.len().max(1);
                    last_ap.active_band_section_index = sec_idx;
                    last_ap.col_section_indices = vec![sec_idx; num_cols];
                    last_ap.spec.columns = sec_spec.columns.clone();
                    last_ap.spec.has_column_sep = sec_spec.has_column_sep;
                    last_ap.spec.margin_left_pt = eff_l;
                    last_ap.spec.margin_right_pt = eff_r;
                    last_ap.spec.text_direction = sec_spec.text_direction;
                    last_ap.spec.v_align = PageVerticalAlign::Top;
                    last_ap.band_top_pt = prev_bottom;
                    last_ap.cursor_y = prev_bottom;
                    last_ap.cursor_v_x = initial_vertical_col_x(&last_ap.spec, 0);
                    last_ap.v_band_top_pt = prev_bottom;
                    last_ap.v_band_bottom_pt = prev_bottom;
                    last_ap.last_flow_vertical = false;
                    last_ap.last_vert_stacks_rl = last_ap.spec.text_direction.stacks_right_to_left();
                    last_ap.cur_col_idx = 0;
                    last_ap.col_blocks = vec![Vec::new(); num_cols];
                    last_ap.col_bottom_limits = vec![avail_bottom; num_cols];
                    last_ap.last_para_in_col = None;
                    last_ap.continued_border_para = None;
                    return Ok(());
                }
            }
            *page_num_counter = sec_spec.pg_num_start.unwrap_or(*page_num_counter + 1);
            *sec_page_idx = 0;
            start_new_page_with_oracle(
                pages_in_prog,
                sec_spec,
                sec_idx,
                *sec_page_idx,
                *page_num_counter,
                false,
                Some(oracle),
            )
        }
        SectionBreakType::EvenPage | SectionBreakType::OddPage => {
            let want_even = sec_spec.break_type == SectionBreakType::EvenPage;
            let next_physical_even = (pages_in_prog.len() + 1).is_multiple_of(2);
            if next_physical_even != want_even {
                *page_num_counter += 1;
                let filler_sec_idx = sec_idx.saturating_sub(1);
                let filler_sec_page = pages_in_prog
                    .iter()
                    .filter(|p| p.section_index == filler_sec_idx)
                    .count();
                start_new_page_with_oracle(
                    pages_in_prog,
                    prev_spec,
                    filler_sec_idx,
                    filler_sec_page,
                    *page_num_counter,
                    true,
                    Some(oracle),
                )?;
            }
            *page_num_counter = sec_spec.pg_num_start.unwrap_or(*page_num_counter + 1);
            *sec_page_idx = 0;
            start_new_page_with_oracle(
                pages_in_prog,
                sec_spec,
                sec_idx,
                *sec_page_idx,
                *page_num_counter,
                false,
                Some(oracle),
            )
        }
        SectionBreakType::NextColumn => {
            if !pages_in_prog
                .last()
                .is_some_and(|ap| can_continue_next_column_on_page(ap, sec_spec))
            {
                *page_num_counter = sec_spec.pg_num_start.unwrap_or(*page_num_counter + 1);
                *sec_page_idx = 0;
                return start_new_page_with_oracle(
                    pages_in_prog,
                    sec_spec,
                    sec_idx,
                    *sec_page_idx,
                    *page_num_counter,
                    false,
                    Some(oracle),
                );
            }
            let prev_pages = pages_in_prog.len();
            advance_column_or_page_with_oracle(
                pages_in_prog,
                sec_spec,
                sec_idx,
                sec_page_idx,
                page_num_counter,
                Some(oracle),
            )?;
            if pages_in_prog.len() > prev_pages {
                *sec_page_idx = 0;
                if let Some(ap) = pages_in_prog.last_mut() {
                    ap.section_page_index = 0;
                    ap.section_index = sec_idx;
                    ap.active_band_section_index = sec_idx;
                    ap.col_section_indices.fill(sec_idx);
                    if let Some(restart) = sec_spec.pg_num_start {
                        *page_num_counter = restart;
                        ap.display_page_number = restart;
                        ap.formatted_page_number = Arc::from(
                            format_page_number_with_chapter(
                                restart,
                                sec_spec,
                                ap.page_index,
                                oracle.prev_settlement,
                                &oracle.read.style_meta.aliases,
                            )
                            .0,
                        );
                    }
                    refresh_active_page_margins(ap, oracle)?;
                }
            } else if let Some(ap) = pages_in_prog.last_mut() {
                ap.active_band_section_index = sec_idx;
                for col_sec in ap.col_section_indices.iter_mut().skip(ap.cur_col_idx) {
                    *col_sec = sec_idx;
                }
            }
            Ok(())
        }
        SectionBreakType::NextPage => {
            *page_num_counter = sec_spec.pg_num_start.unwrap_or(*page_num_counter + 1);
            *sec_page_idx = 0;
            start_new_page_with_oracle(
                pages_in_prog,
                sec_spec,
                sec_idx,
                *sec_page_idx,
                *page_num_counter,
                false,
                Some(oracle),
            )
        }
    }
}

fn refresh_active_page_margins(
    ap: &mut ActiveColumnPage,
    oracle: PageMarginOracle<'_>,
) -> Result<(), LayoutError> {
    let res = oracle.resolve_open_margins(
        &ap.raw_spec,
        ap.section_index,
        ap.page_index,
        ap.section_page_index,
        ap.display_page_number,
        ap.is_blank_filler,
    )?;
    ap.spec.margin_left_pt = res.margin_left_pt;
    ap.spec.margin_right_pt = res.margin_right_pt;
    ap.spec.margin_top_pt = res.effective_top_pt;
    ap.spec.margin_bottom_pt = (ap.spec.height_pt - res.body_bottom_pt).max(0.0);
    ap.col_bottom_limits = res.col_bottom_limits;
    ap.raw_eff_top_pt = res.effective_top_pt;
    ap.raw_eff_bottom_pt = res.effective_bottom_pt;
    if ap.committed_bands.is_empty() {
        ap.band_top_pt = res.effective_top_pt;
        ap.cursor_y = res.effective_top_pt;
        if ap.wrap_obstacles.is_empty() {
            ap.wrap_obstacles = res.wrap_obstacles;
        }
    }
    Ok(())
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

fn is_empty_section_terminator(p: &BuiltParagraphLines) -> bool {
    p.reflow.has_section_break
        && p.lines.is_empty()
        && p.floating_anchors.is_empty()
        && p.marker_text.is_none()
        && p.sdt_controls.is_empty()
        && p.para_style.borders.is_none()
        && p.para_style.shading_color.is_none()
        && p.para_style.frame_pr().is_none()
        && !p.para_style.page_break_before()
}

fn paginate_section_items(
    pages_in_prog: &mut Vec<ActiveColumnPage>,
    env: SectionPaginateEnv<'_>,
    cursor: PaginationCursor<'_>,
    settlement: &mut FieldSettlementState,
    endnotes: &mut EndnoteTracking,
    mut hooks: Option<&mut crate::incremental::IncrementalRunHooks<'_>>,
) -> Result<bool, LayoutError> {
    let mut idx = 0usize;
    while idx < env.sec_items.len() {
        let global_idx = env.base_global_idx + idx;
        if let PendingSectionItem::Paragraph { para: first_p, .. } = &env.sec_items[idx]
            && first_p.para_style.drop_cap.is_none()
            && let Some(fp) = first_p.para_style.frame_pr()
        {
            let mut group_end = idx + 1;
            while group_end < env.sec_items.len() {
                if let PendingSectionItem::Paragraph { para: np, .. } = &env.sec_items[group_end]
                    && np.para_style.drop_cap.is_none()
                    && !np.para_style.page_break_before()
                    && np.para_style.frame_pr() == Some(fp)
                {
                    group_end += 1;
                } else {
                    break;
                }
            }
            paginate_frame_pr_group(
                pages_in_prog,
                PaginationCursor {
                    sec_spec: cursor.sec_spec,
                    sec_idx: cursor.sec_idx,
                    sec_page_idx: cursor.sec_page_idx,
                    page_num_counter: cursor.page_num_counter,
                    fixed_spacing: cursor.fixed_spacing,
                    collect_tc: cursor.collect_tc,
                    oracle: cursor.oracle,
                    virtual_unbounded: cursor.virtual_unbounded,
                },
                &env.sec_items[idx..group_end],
                fp,
                env.compat,
                settlement,
            )?;
            idx = group_end;
            continue;
        }

        let next_para_opt = env.sec_items.get(idx + 1).and_then(|n| match n {
            PendingSectionItem::Paragraph { para, .. } => Some(para.as_ref()),
            PendingSectionItem::Table { .. } | PendingSectionItem::SubDocument { .. } => None,
        });

        let mut pre_ck = None;
        if let Some(h) = hooks.as_deref_mut() {
            if h.should_check_trailing_splice(global_idx, pages_in_prog) {
                let filled_end = pages_in_prog.len().saturating_sub(1);
                if filled_end > env.start_page_for_sec {
                    collect_endnotes_from_pages(
                        &pages_in_prog[env.start_page_for_sec..filled_end],
                        cursor.sec_idx,
                        env.custom_mark_refs,
                        &mut endnotes.seen,
                        &mut endnotes.pending,
                    );
                }
                if h.try_splice_trailing(
                    global_idx,
                    pages_in_prog,
                    cursor.sec_page_idx,
                    cursor.page_num_counter,
                    endnotes,
                    settlement,
                ) {
                    return Ok(true);
                }
            }
            let ck = crate::incremental::capture_pre_item_checkpoint(
                pages_in_prog,
                endnotes,
                settlement,
                &env.sec_items[idx],
            );
            if h.try_reuse_single_block(
                global_idx,
                &env.sec_items[idx],
                next_para_opt,
                pages_in_prog,
                settlement,
            ) {
                h.record_placed_item(
                    global_idx,
                    &env.sec_items[idx],
                    next_para_opt,
                    pages_in_prog,
                    &ck,
                    settlement,
                );
                idx += 1;
                continue;
            }
            pre_ck = Some(ck);
        }

        match &env.sec_items[idx] {
            PendingSectionItem::Paragraph { para: p, .. } => {
                let next_is_empty_sec_term = idx + 2 == env.sec_items.len()
                    && matches!(
                        &env.sec_items[idx + 1],
                        PendingSectionItem::Paragraph { para: np, .. }
                            if is_empty_section_terminator(np)
                    );
                let end_behavior = ParaSecEndBehavior {
                    suppress_trailing_page_break: env.next_section_starts_new_page
                        && ((idx + 1 == env.sec_items.len() && p.reflow.has_section_break)
                            || next_is_empty_sec_term),
                    absorb_empty_sec_term_overflow: env.next_section_starts_new_page
                        && idx + 1 == env.sec_items.len()
                        && is_empty_section_terminator(p),
                };
                paginate_paragraph_item(
                    pages_in_prog,
                    PaginationCursor {
                        sec_spec: cursor.sec_spec,
                        sec_idx: cursor.sec_idx,
                        sec_page_idx: cursor.sec_page_idx,
                        page_num_counter: cursor.page_num_counter,
                        fixed_spacing: cursor.fixed_spacing,
                        collect_tc: cursor.collect_tc,
                        oracle: cursor.oracle,
                        virtual_unbounded: cursor.virtual_unbounded,
                    },
                    p,
                    next_para_opt,
                    env.pg_brk_next,
                    end_behavior,
                    settlement,
                )?;
            }
            PendingSectionItem::Table { table, .. } => {
                if let Some(ap) = pages_in_prog.last_mut() {
                    ap.drop_cap_pair_active = false;
                    if let Some(clear_y) = ap.drop_cap_min_clear_y.take() {
                        ap.cursor_y = ap.cursor_y.max(clear_y);
                    }
                }
                paginate_table_across_pages(
                    pages_in_prog,
                    PaginationCursor {
                        sec_spec: cursor.sec_spec,
                        sec_idx: cursor.sec_idx,
                        sec_page_idx: cursor.sec_page_idx,
                        page_num_counter: cursor.page_num_counter,
                        fixed_spacing: cursor.fixed_spacing,
                        collect_tc: cursor.collect_tc,
                        oracle: cursor.oracle,
                        virtual_unbounded: cursor.virtual_unbounded,
                    },
                    table,
                    env.compat,
                    settlement,
                )?;
            }
            PendingSectionItem::SubDocument { subdoc, .. } => {
                paginate_subdocument_item(
                    pages_in_prog,
                    PaginationCursor {
                        sec_spec: cursor.sec_spec,
                        sec_idx: cursor.sec_idx,
                        sec_page_idx: cursor.sec_page_idx,
                        page_num_counter: cursor.page_num_counter,
                        fixed_spacing: cursor.fixed_spacing,
                        collect_tc: cursor.collect_tc,
                        oracle: cursor.oracle,
                        virtual_unbounded: cursor.virtual_unbounded,
                    },
                    subdoc,
                    env.compat,
                )?;
            }
        }

        if let (Some(h), Some(ck)) = (hooks.as_deref_mut(), pre_ck.as_ref()) {
            h.record_placed_item(
                global_idx,
                &env.sec_items[idx],
                next_para_opt,
                pages_in_prog,
                ck,
                settlement,
            );
        }
        idx += 1;
    }
    Ok(false)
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

fn build_band_slices_from_final_page<'a>(
    ap: &ActiveColumnPage,
    sec_items: &'a [PendingSectionItem],
) -> Option<(Vec<BandSliceItem<'a>>, bool)> {
    let first_blk = ap.col_blocks.iter().find_map(|c| c.first())?;
    let (start_idx, first_line_idx) = match first_blk {
        BlockBox::Paragraph(p0) => {
            let line_off = p0.lines.first().map_or(0, |l| l.line_index);
            let idx = sec_items.iter().position(|it| match it {
                PendingSectionItem::Paragraph { para, .. } => para.paragraph_id == p0.paragraph_id,
                PendingSectionItem::Table { .. } | PendingSectionItem::SubDocument { .. } => false,
            })?;
            (idx, line_off)
        }
        BlockBox::Table(t0) => {
            let idx = sec_items.iter().position(|it| match it {
                PendingSectionItem::Table { table, .. } => table.node_id() == t0.node_id,
                PendingSectionItem::Paragraph { .. } | PendingSectionItem::SubDocument { .. } => {
                    false
                }
            })?;
            (idx, 0)
        }
        BlockBox::SubDocument(s0) => {
            let idx = sec_items.iter().position(|it| match it {
                PendingSectionItem::SubDocument { subdoc, .. } => subdoc.node_id == s0.node_id,
                PendingSectionItem::Paragraph { .. } | PendingSectionItem::Table { .. } => false,
            })?;
            (idx, 0)
        }
    };

    let mut slices = Vec::with_capacity(sec_items.len() - start_idx);
    let mut has_tables = false;
    for (offset, item) in sec_items[start_idx..].iter().enumerate() {
        match item {
            PendingSectionItem::Paragraph { para, .. } => {
                if offset == 0 && first_line_idx > 0 && first_line_idx < para.lines.len() {
                    let mut cloned = para.as_ref().clone();
                    cloned.lines = cloned.lines[first_line_idx..].to_vec();
                    slices.push(BandSliceItem::Paragraph {
                        para: Arc::new(cloned),
                    });
                } else {
                    slices.push(BandSliceItem::Paragraph {
                        para: Arc::clone(para),
                    });
                }
            }
            PendingSectionItem::Table { table, .. } => {
                has_tables = true;
                slices.push(BandSliceItem::Table(table));
            }
            PendingSectionItem::SubDocument { subdoc, .. } => {
                slices.push(BandSliceItem::SubDocument(subdoc));
            }
        }
    }
    Some((slices, has_tables))
}

fn try_pack_band_columns(
    slices: &[BandSliceItem<'_>],
    template_ap: &ActiveColumnPage,
    start_col: usize,
    cap_bottom_pt: f64,
    pack_ctx: BandPackCtx<'_>,
) -> Option<Vec<Vec<BlockBox>>> {
    let mut trial = ActiveColumnPage::new_virtual(template_ap.spec.clone());
    trial.spec.margin_top_pt = template_ap.band_top_pt;
    trial.band_top_pt = template_ap.band_top_pt;
    trial.cursor_y = template_ap.band_top_pt;
    trial.cur_col_idx = start_col;
    trial.spec.margin_bottom_pt = (trial.spec.height_pt - cap_bottom_pt).max(0.0);
    trial.col_bottom_limits.fill(cap_bottom_pt);

    let mut pages = vec![trial];
    let mut dummy_sec_page = template_ap.section_page_index;
    let mut dummy_page_num = template_ap.display_page_number;
    let mut dummy_settlement = FieldSettlementState::default();

    for (idx, slice) in slices.iter().enumerate() {
        match slice {
            BandSliceItem::Paragraph { para: p } => {
                let next_p = slices.get(idx + 1).and_then(|n| match n {
                    BandSliceItem::Paragraph { para } => Some(para.as_ref()),
                    BandSliceItem::Table(_) | BandSliceItem::SubDocument(_) => None,
                });
                let cursor = PaginationCursor {
                    sec_spec: &template_ap.raw_spec,
                    sec_idx: template_ap.active_band_section_index,
                    sec_page_idx: &mut dummy_sec_page,
                    page_num_counter: &mut dummy_page_num,
                    fixed_spacing: pack_ctx.fixed_spacing,
                    collect_tc: pack_ctx.collect_tc,
                    oracle: None,
                    virtual_unbounded: false,
                };
                if place_paragraph_across_pages(
                    &mut pages,
                    cursor,
                    p,
                    next_p,
                    false,
                    &mut dummy_settlement,
                )
                .is_err()
                {
                    return None;
                }
            }
            BandSliceItem::Table(tbl) => {
                let cursor = PaginationCursor {
                    sec_spec: &template_ap.raw_spec,
                    sec_idx: template_ap.active_band_section_index,
                    sec_page_idx: &mut dummy_sec_page,
                    page_num_counter: &mut dummy_page_num,
                    fixed_spacing: pack_ctx.fixed_spacing,
                    collect_tc: pack_ctx.collect_tc,
                    oracle: None,
                    virtual_unbounded: false,
                };
                if paginate_table_across_pages(
                    &mut pages,
                    cursor,
                    tbl,
                    pack_ctx.compat,
                    &mut dummy_settlement,
                )
                .is_err()
                {
                    return None;
                }
            }
            BandSliceItem::SubDocument(subdoc) => {
                let cursor = PaginationCursor {
                    sec_spec: &template_ap.raw_spec,
                    sec_idx: template_ap.active_band_section_index,
                    sec_page_idx: &mut dummy_sec_page,
                    page_num_counter: &mut dummy_page_num,
                    fixed_spacing: pack_ctx.fixed_spacing,
                    collect_tc: pack_ctx.collect_tc,
                    oracle: None,
                    virtual_unbounded: false,
                };
                if paginate_subdocument_item(&mut pages, cursor, subdoc, pack_ctx.compat).is_err() {
                    return None;
                }
            }
        }
        if pages.len() > 1 {
            return None;
        }
    }
    pages.into_iter().next().map(|ap| ap.col_blocks)
}

fn binary_search_band_cap(
    slices: &[BandSliceItem<'_>],
    ap: &ActiveColumnPage,
    start_col: usize,
    low_init: f64,
    high_init: f64,
    pack_ctx: BandPackCtx<'_>,
) -> Option<(f64, Vec<Vec<BlockBox>>)> {
    let mut low = low_init;
    let mut high = high_init;
    let mut best_blocks = try_pack_band_columns(slices, ap, start_col, high, pack_ctx)?;
    let mut best_cap = high;

    for _ in 0..MAX_COLUMN_BALANCE_STEPS {
        if high - low <= 0.25 {
            break;
        }
        let mid = (low + high) * 0.5;
        if let Some(cols) = try_pack_band_columns(slices, ap, start_col, mid, pack_ctx) {
            best_cap = mid;
            best_blocks = cols;
            high = mid;
        } else {
            low = mid;
        }
    }
    Some((best_cap, best_blocks))
}

fn advance_slices_after_col(
    slices: &[BandSliceItem<'_>],
    col_blocks: &[BlockBox],
) -> (usize, usize) {
    let Some(last_blk) = col_blocks.last() else {
        return (0, 0);
    };
    let last_p = match last_blk {
        BlockBox::Paragraph(last_p) => last_p,
        BlockBox::SubDocument(last_s) => {
            if let Some(pos) = slices.iter().position(|s| match s {
                BandSliceItem::SubDocument(sd) => sd.node_id == last_s.node_id,
                BandSliceItem::Paragraph { .. } | BandSliceItem::Table(_) => false,
            }) {
                return (pos + 1, 0);
            }
            return (0, 0);
        }
        BlockBox::Table(_) => return (0, 0),
    };
    let Some(pos) = slices.iter().position(|s| match s {
        BandSliceItem::Paragraph { para } => para.paragraph_id == last_p.paragraph_id,
        BandSliceItem::Table(_) | BandSliceItem::SubDocument(_) => false,
    }) else {
        return (0, 0);
    };
    let BandSliceItem::Paragraph { para: src_p } = &slices[pos] else {
        return (pos + 1, 0);
    };
    if let Some(last_placed_line) = last_p.lines.last()
        && let Some(rel_idx) = src_p
            .lines
            .iter()
            .position(|l| l.line_index == last_placed_line.line_index)
        && rel_idx + 1 < src_p.lines.len()
    {
        return (pos, rel_idx + 1);
    }
    (pos + 1, 0)
}

fn balance_continuous_section_band(
    pages_in_prog: &mut [ActiveColumnPage],
    sec_items: &[PendingSectionItem],
    compat: &CompatibilityProfile,
    fixed_spacing: bool,
    collect_tc: bool,
) -> Result<(), LayoutError> {
    let Some(ap) = pages_in_prog.last_mut() else {
        return Ok(());
    };
    let num_cols = ap.spec.columns.len();
    if num_cols <= 1 {
        return Ok(());
    }
    let nat_bottom = band_max_bottom(ap);
    let max_allowed = (ap.spec.height_pt - ap.spec.margin_bottom_pt).min(nat_bottom);
    if max_allowed <= ap.band_top_pt + 1.0 {
        return Ok(());
    }
    let Some((mut rem_slices, has_tables)) = build_band_slices_from_final_page(ap, sec_items)
    else {
        return Ok(());
    };
    let pack_ctx = BandPackCtx {
        compat,
        fixed_spacing,
        collect_tc,
    };

    if has_tables {
        if let Some((_, best_cols)) =
            binary_search_band_cap(&rem_slices, ap, 0, ap.band_top_pt, max_allowed, pack_ctx)
        {
            ap.col_blocks = best_cols;
        }
        return Ok(());
    }

    let mut balanced_cols = vec![Vec::new(); num_cols];
    for (c_idx, dst_col) in balanced_cols
        .iter_mut()
        .enumerate()
        .take(num_cols.saturating_sub(1))
    {
        if rem_slices.is_empty() {
            break;
        }
        let Some((_, packed)) = binary_search_band_cap(
            &rem_slices,
            ap,
            c_idx,
            ap.band_top_pt,
            max_allowed,
            pack_ctx,
        ) else {
            return Ok(());
        };
        let col_vec = packed.get(c_idx).cloned().unwrap_or_default();
        let (consume, line_off) = advance_slices_after_col(&rem_slices, &col_vec);
        *dst_col = col_vec;
        if consume >= rem_slices.len() {
            rem_slices.clear();
        } else if line_off > 0 {
            rem_slices.drain(0..consume);
            if let Some(BandSliceItem::Paragraph { para }) = rem_slices.first_mut() {
                let mut sliced = para.as_ref().clone();
                sliced.lines = sliced.lines[line_off..].to_vec();
                *para = Arc::new(sliced);
            }
        } else {
            rem_slices.drain(0..consume);
        }
    }
    if !rem_slices.is_empty() {
        let page_bottom = (ap.spec.height_pt - ap.spec.margin_bottom_pt).max(max_allowed);
        let tail_cols = try_pack_band_columns(&rem_slices, ap, num_cols - 1, max_allowed, pack_ctx)
            .or_else(|| {
                try_pack_band_columns(&rem_slices, ap, num_cols - 1, page_bottom, pack_ctx)
            });
        let Some(tail_cols) = tail_cols else {
            return Ok(());
        };
        balanced_cols[num_cols - 1] = tail_cols.into_iter().nth(num_cols - 1).unwrap_or_default();
    }
    ap.col_blocks = balanced_cols;
    Ok(())
}

fn collect_band_endnote_sites(
    col_blocks: &[Vec<BlockBox>],
    col_section_indices: &[usize],
    fallback_sec_idx: usize,
    target_sec_idx: usize,
    page_index: usize,
    custom_mark_refs: &BTreeSet<(bool, i32)>,
    sites: &mut Vec<NoteRefSite>,
) {
    for (col_idx, col) in col_blocks.iter().enumerate() {
        let col_sec = col_section_indices
            .get(col_idx)
            .copied()
            .unwrap_or(fallback_sec_idx);
        if col_sec != target_sec_idx {
            continue;
        }
        let mut top = true;
        for blk in col {
            collect_sites_in_block(
                blk,
                target_sec_idx,
                page_index,
                col_idx,
                &mut top,
                custom_mark_refs,
                sites,
            );
        }
    }
}

fn collect_endnotes_from_pages(
    pages: &[ActiveColumnPage],
    sec_idx: usize,
    custom_mark_refs: &BTreeSet<(bool, i32)>,
    seen_endnotes: &mut BTreeSet<i32>,
    pending_endnotes: &mut Vec<i32>,
) {
    let mut sites = Vec::new();
    for ap in pages {
        if ap.is_blank_filler {
            continue;
        }
        for band in &ap.committed_bands {
            collect_band_endnote_sites(
                &band.col_blocks,
                &band.col_section_indices,
                band.section_index,
                sec_idx,
                ap.page_index,
                custom_mark_refs,
                &mut sites,
            );
        }
        collect_band_endnote_sites(
            &ap.col_blocks,
            &ap.col_section_indices,
            ap.active_band_section_index,
            sec_idx,
            ap.page_index,
            custom_mark_refs,
            &mut sites,
        );
    }
    for s in sites {
        if !s.is_footnote && seen_endnotes.insert(s.note_id) {
            pending_endnotes.push(s.note_id);
        }
    }
}

pub(crate) fn collect_page_all_endnote_sites(
    ap: &ActiveColumnPage,
    custom_mark_refs: &BTreeSet<(bool, i32)>,
) -> Vec<(usize, i32)> {
    if ap.is_blank_filler {
        return Vec::new();
    }
    let mut out = Vec::new();
    for band in &ap.committed_bands {
        collect_band_all_endnotes(
            &band.col_blocks,
            &band.col_section_indices,
            band.section_index,
            ap.page_index,
            custom_mark_refs,
            &mut out,
        );
    }
    collect_band_all_endnotes(
        &ap.col_blocks,
        &ap.col_section_indices,
        ap.active_band_section_index,
        ap.page_index,
        custom_mark_refs,
        &mut out,
    );
    out
}

fn collect_band_all_endnotes(
    col_blocks: &[Vec<BlockBox>],
    col_section_indices: &[usize],
    fallback_sec_idx: usize,
    page_index: usize,
    custom_mark_refs: &BTreeSet<(bool, i32)>,
    out: &mut Vec<(usize, i32)>,
) {
    let mut sites = Vec::new();
    for (col_idx, col) in col_blocks.iter().enumerate() {
        let col_sec = col_section_indices
            .get(col_idx)
            .copied()
            .unwrap_or(fallback_sec_idx);
        let mut top = true;
        for blk in col {
            collect_sites_in_block(
                blk,
                col_sec,
                page_index,
                col_idx,
                &mut top,
                custom_mark_refs,
                &mut sites,
            );
        }
    }
    for s in sites {
        if !s.is_footnote {
            out.push((s.section_index, s.note_id));
        }
    }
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

fn record_note_cited_tags(sink: &mut NoteSettlementSink<'_>, tags: &[String]) {
    append_unique_cited_tags(sink.settlement, tags);
    if let Some(page_tags) = sink.page_cited_tags.as_deref_mut() {
        push_unique_tags(page_tags, tags);
    }
}

fn record_note_table_citations(
    sink: &mut NoteSettlementSink<'_>,
    table: &crate::table::PreparedTable,
) {
    if let Some(page_tags) = sink.page_cited_tags.as_deref_mut() {
        table.collect_citation_tags(page_tags);
    }
}

struct PassFinalizeOutputs {
    proof_chunks: Vec<(NodeId, Vec<ProofChunkSpec>)>,
    comment_spans: BTreeMap<(PartId, NodeId), Vec<ParaCommentSpan>>,
}

fn build_note_queue(
    entries: &[&ParsedNoteEntry],
    is_footnote: bool,
    pass: &LayoutPassContext<'_>,
    col_width: f64,
    page_info: &ParagraphPageInfo,
    outputs: &mut PassSideOutputs<'_>,
) -> Result<VecDeque<PendingNoteFrag>, LayoutError> {
    let mut queue = VecDeque::new();
    let mut env = FlowBuildContext {
        read: pass.read,
        proof_chunks: outputs.proof_chunks,
        comment_spans: outputs.comment_spans.as_deref_mut(),
    };
    for entry in entries {
        let built = build_pending_items_for_blocks(
            &entry.blocks,
            0,
            StoryFragmentOpts {
                part_id: &entry.part_id,
                col_width,
                page_info,
                settlement: pass.prev_settlement,
                is_pass_two: pass.is_pass_two,
                note_ctx: NoteMarkContext {
                    note_marks: Some(pass.note_marks),
                    active_note_id: Some((is_footnote, entry.id)),
                },
                vertical_mode: VerticalLayoutMode::Horizontal,
                font_scale: 1.0,
                ln_spc_reduction: 0.0,
            },
            &mut env,
        )?;
        for item in built {
            queue.push_back(PendingNoteFrag {
                item,
                line_start: 0,
            });
        }
    }
    Ok(queue)
}

fn first_note_unit_height(queue: &VecDeque<PendingNoteFrag>) -> f64 {
    match queue.front() {
        Some(PendingNoteFrag {
            item: PendingSectionItem::Paragraph { para, .. },
            line_start,
        }) => para
            .lines
            .get(*line_start)
            .map_or(para.empty_line_height_pt, |l| l.rect.height()),
        Some(PendingNoteFrag {
            item: PendingSectionItem::Table { table, .. },
            ..
        }) => table.first_row_height_pt(),
        Some(PendingNoteFrag {
            item: PendingSectionItem::SubDocument { .. },
            ..
        })
        | None => 0.0,
    }
}

fn total_note_queue_height(queue: &VecDeque<PendingNoteFrag>, fixed_spacing: bool) -> f64 {
    let mut sum = 0.0_f64;
    let mut prev_p: Option<&BuiltParagraphLines> = None;
    for (idx, frag) in queue.iter().enumerate() {
        match &frag.item {
            PendingSectionItem::Paragraph { para, .. } => {
                let (gap, _, _) =
                    compute_inter_paragraph_gap(prev_p, para, idx == 0, fixed_spacing);
                sum += gap;
                if frag.line_start < para.lines.len() {
                    sum += para.lines[frag.line_start..]
                        .iter()
                        .map(|l| l.rect.height())
                        .sum::<f64>();
                } else if para.lines.is_empty() {
                    sum += para.empty_line_height_pt;
                }
                prev_p = Some(para);
            }
            PendingSectionItem::Table { table, .. } => {
                sum += table.total_height_pt();
                prev_p = None;
            }
            PendingSectionItem::SubDocument { .. } => {
                prev_p = None;
            }
        }
    }
    sum
}

fn pack_note_queue_into_height(
    queue: &mut VecDeque<PendingNoteFrag>,
    avail_h: f64,
    x0: f64,
    col_width: f64,
    compat: &CompatibilityProfile,
    force_one_unit: bool,
    sink: &mut NoteSettlementSink<'_>,
) -> (Vec<BlockBox>, f64) {
    let fixed_spacing = compat.applies(CompatibilityRule::FixedParagraphSpacing);
    let mut out = Vec::new();
    let mut cur_y = 0.0_f64;
    let mut prev_p: Option<Arc<BuiltParagraphLines>> = None;
    let mut placed_any = false;

    while !queue.is_empty() {
        let (next_after_front_is_border_match, next_contextual_collapse) = {
            let Some(front) = queue.front() else {
                break;
            };
            let next_p = queue.get(1).and_then(|n| match &n.item {
                PendingSectionItem::Paragraph { para: np, .. } => Some(np.as_ref()),
                _ => None,
            });
            match &front.item {
                PendingSectionItem::Paragraph { para, .. } => (
                    next_para_continues_border_group(para, next_p),
                    next_p.is_some_and(|np| should_collapse_contextual(para, np)),
                ),
                _ => (false, false),
            }
        };
        let Some(front) = queue.front_mut() else {
            break;
        };
        match &front.item {
            PendingSectionItem::Paragraph { para, .. } => {
                let (gap, sb_col, ctx_a) = if front.line_start == 0 {
                    compute_inter_paragraph_gap(prev_p.as_deref(), para, !placed_any, fixed_spacing)
                } else {
                    (0.0, 0.0, false)
                };
                let is_first = front.line_start == 0;
                let prev_same = is_first
                    && prev_p
                        .as_deref()
                        .is_some_and(|pr| border_group_matches(pr, para));
                let suppress_top = !is_first || prev_same;
                let pad_t = para_top_border_pad_pt(para, suppress_top);
                let final_pad_b =
                    para_bottom_border_pad_pt(para, next_after_front_is_border_match);
                if para.lines.is_empty() {
                    let h = para.empty_line_height_pt;
                    if cur_y + gap + pad_t + h + final_pad_b > avail_h + 0.5
                        && (placed_any || !force_one_unit)
                    {
                        break;
                    }
                    let y0 = cur_y + gap + pad_t;
                    let content_rect = Rect::new(x0, y0, x0 + col_width, y0 + h);
                    let (borders, shadings, outer_rect) =
                        build_paragraph_decorations_with_suppression(
                            prev_p.as_deref(),
                            para,
                            content_rect,
                            out.last_mut(),
                            ParagraphBorderSuppression {
                                suppress_top,
                                suppress_bottom: next_after_front_is_border_match,
                                allow_between: prev_same,
                                ..ParagraphBorderSuppression::default()
                            },
                        );
                    let sdt_controls = resolve_sdt_controls_for_fragment(
                        &para.sdt_controls,
                        &[],
                        content_rect,
                        x0 + para.empty_caret_x_rel,
                        y0 + para.empty_baseline_y_pt,
                        h,
                    );
                    out.push(BlockBox::Paragraph(Arc::new(ParagraphBox {
                        part_id: para.part_id.clone(),
                        paragraph_id: para.paragraph_id,
                        style_id: para.style_id.clone(),
                        rect: outer_rect,
                        content_rect,
                        utf16_len: para.utf16_len,
                        is_rtl: para.is_rtl,
                        empty_line_height_pt: h,
                        empty_baseline_y_pt: y0 + para.empty_baseline_y_pt,
                        empty_caret_x_pt: x0 + para.empty_caret_x_rel,
                        lines: Arc::from(Vec::new()),
                        borders: Arc::from(borders),
                        shadings: Arc::from(shadings),
                        proof_spans: Arc::from(Vec::new()),
                        proof_squiggles: Arc::from(Vec::new()),
                        space_before_collapsed_pt: sb_col,
                        space_after_collapsed_pt: if next_contextual_collapse {
                            0.0
                        } else {
                            para.para_style.space_after_pt
                        },
                        contextual_spacing_applied: ctx_a || next_contextual_collapse,
                        keep_next: para.para_style.keep_next(),
                        keep_lines: para.para_style.keep_lines(),
                        page_break_before: false,
                        vertical_mode: para.vertical_mode,
                        sdt_controls,
                    })));
                    record_note_cited_tags(sink, &para.citation_tags);
                    cur_y = outer_rect.y1;
                    prev_p = Some(Arc::clone(para));
                    placed_any = true;
                    queue.pop_front();
                    continue;
                }
                let rem = para.lines.len() - front.line_start;
                let note_avail = (avail_h - cur_y - gap - pad_t).max(0.0);
                let mut take = count_fitting_lines(&para.lines[front.line_start..], note_avail);
                if take == rem && final_pad_b > 0.0 {
                    let rem_h: f64 = para.lines[front.line_start..]
                        .iter()
                        .map(|l| l.rect.height())
                        .sum();
                    if rem_h + final_pad_b > note_avail + 0.5 && take > 1 {
                        take -= 1;
                    }
                }
                if take == 0 {
                    if !placed_any && force_one_unit {
                        take = 1;
                    } else {
                        break;
                    }
                }
                let take = take.min(rem);
                let y0 = cur_y + gap + pad_t;
                let mut frag_lines = Vec::with_capacity(take);
                let mut y = y0;
                for src in &para.lines[front.line_start..front.line_start + take] {
                    let lh = src.rect.height();
                    let mut shifted = src.clone();
                    translate_line_box(&mut shifted, x0, y);
                    frag_lines.push(shifted);
                    y += lh;
                }
                let content_rect = Rect::new(x0, y0, x0 + col_width, y);
                let is_final = front.line_start + take == para.lines.len();
                let suppress_bottom = !is_final || next_after_front_is_border_match;
                let (borders, shadings, outer_rect) = build_paragraph_decorations_with_suppression(
                    prev_p.as_deref(),
                    para,
                    content_rect,
                    out.last_mut(),
                    ParagraphBorderSuppression {
                        suppress_top,
                        suppress_bottom,
                        allow_between: prev_same,
                        ..ParagraphBorderSuppression::default()
                    },
                );
                let lines_arc: Arc<[LineBox]> = Arc::from(frag_lines);
                let sdt_controls = resolve_sdt_controls_for_fragment(
                    &para.sdt_controls,
                    &lines_arc,
                    content_rect,
                    x0 + para.empty_caret_x_rel,
                    y0 + para.empty_baseline_y_pt,
                    para.empty_line_height_pt,
                );
                out.push(BlockBox::Paragraph(Arc::new(ParagraphBox {
                    part_id: para.part_id.clone(),
                    paragraph_id: para.paragraph_id,
                    style_id: para.style_id.clone(),
                    rect: outer_rect,
                    content_rect,
                    utf16_len: para.utf16_len,
                    is_rtl: para.is_rtl,
                    empty_line_height_pt: para.empty_line_height_pt,
                    empty_baseline_y_pt: y0 + para.empty_baseline_y_pt,
                    empty_caret_x_pt: x0 + para.empty_caret_x_rel,
                    lines: lines_arc,
                    borders: Arc::from(borders),
                    shadings: Arc::from(shadings),
                    proof_spans: Arc::from(Vec::new()),
                    proof_squiggles: Arc::from(Vec::new()),
                    space_before_collapsed_pt: sb_col,
                    space_after_collapsed_pt: if is_final {
                        para.para_style.space_after_pt
                    } else {
                        0.0
                    },
                    contextual_spacing_applied: ctx_a,
                    keep_next: para.para_style.keep_next(),
                    keep_lines: para.para_style.keep_lines(),
                    page_break_before: false,
                    vertical_mode: para.vertical_mode,
                    sdt_controls,
                })));
                record_note_cited_tags(sink, &para.citation_tags);
                cur_y = outer_rect.y1;
                placed_any = true;
                prev_p = Some(Arc::clone(para));
                front.line_start += take;
                if front.line_start >= para.lines.len() {
                    queue.pop_front();
                } else {
                    break;
                }
            }
            PendingSectionItem::Table { table, .. } => {
                let h = table.total_height_pt();
                if cur_y + h > avail_h + 0.5 && (placed_any || !force_one_unit) {
                    break;
                }
                let mut v_spec = SectionSpec::single_col_for_fragment(col_width);
                v_spec.margin_left_pt = x0;
                v_spec.margin_top_pt = cur_y;
                v_spec.height_pt = (cur_y + h.max(avail_h) + 64.0).max(10_000.0);
                let mut v_pages = vec![ActiveColumnPage::new_virtual(v_spec.clone())];
                let mut d1 = 0usize;
                let mut d2 = 1u32;
                let _ = paginate_table_across_pages(
                    &mut v_pages,
                    PaginationCursor {
                        sec_spec: &v_spec,
                        sec_idx: 0,
                        sec_page_idx: &mut d1,
                        page_num_counter: &mut d2,
                        fixed_spacing,
                        collect_tc: false,
                        oracle: None,
                        virtual_unbounded: true,
                    },
                    table,
                    compat,
                    sink.settlement,
                );
                record_note_table_citations(sink, table);
                if let Some(ap0) = v_pages.into_iter().next() {
                    for b in ap0.col_blocks.into_iter().flatten() {
                        cur_y = cur_y.max(b.rect().y1);
                        out.push(b);
                    }
                }
                placed_any = true;
                prev_p = None;
                queue.pop_front();
            }
            PendingSectionItem::SubDocument { .. } => {
                queue.pop_front();
            }
        }
    }
    (out, cur_y)
}

struct EndnoteFlushCursor<'a> {
    sec_idx: usize,
    sec_page_idx: &'a mut usize,
    page_num_counter: &'a mut u32,
    oracle: PageMarginOracle<'a>,
}

fn endnote_page_window(cur_ap: &ActiveColumnPage, note_catalog: &NoteCatalog) -> (f64, f64, bool) {
    let has_body =
        !cur_ap.committed_bands.is_empty() || cur_ap.col_blocks.iter().any(|c| !c.is_empty());
    let body_bottom = band_max_bottom(cur_ap).max(
        cur_ap
            .committed_bands
            .iter()
            .map(|b| b.max_bottom_pt)
            .fold(cur_ap.raw_eff_top_pt, f64::max),
    );
    let endnotes_bottom = cur_ap
        .endnotes
        .iter()
        .map(|b| b.rect().y1)
        .fold(cur_ap.raw_eff_top_pt, f64::max);
    let base_top = body_bottom.max(endnotes_bottom);
    let has_above = has_body || !cur_ap.endnotes.is_empty();
    let negotiated_limit =
        (cur_ap.spec.height_pt - cur_ap.spec.margin_bottom_pt).min(cur_ap.raw_eff_bottom_pt);

    if cur_ap.footnotes.is_empty() {
        let top = if has_above {
            base_top + BENEATH_TEXT_GAP_PT
        } else {
            cur_ap.raw_eff_top_pt
        };
        return (top, negotiated_limit, has_above);
    }

    let fn_min_y0 = cur_ap
        .footnotes
        .iter()
        .map(|b| b.rect().y0)
        .fold(f64::INFINITY, f64::min);
    let fn_sep_y0 = cur_ap
        .note_separators
        .iter()
        .filter(|s| {
            s.rect.y0 >= fn_min_y0 - NOTE_SEP_HEIGHT_PT - 2.0 && s.rect.y0 <= fn_min_y0 + 1.0
        })
        .map(|s| s.rect.y0)
        .fold(fn_min_y0, f64::min);
    let fn_max_y1 = cur_ap
        .footnotes
        .iter()
        .map(|b| b.rect().y1)
        .fold(cur_ap.raw_eff_top_pt, f64::max);

    let fn_pos = note_catalog.resolve_footnote_props(&cur_ap.raw_spec).pos;
    if fn_pos == FootnotePos::BeneathText || fn_sep_y0 <= cur_ap.raw_eff_top_pt + 2.0 {
        return (
            base_top.max(fn_max_y1) + BENEATH_TEXT_GAP_PT,
            cur_ap.raw_eff_bottom_pt,
            true,
        );
    }

    let top = if has_above {
        base_top + BENEATH_TEXT_GAP_PT
    } else {
        cur_ap.raw_eff_top_pt
    };
    let bottom = (fn_sep_y0 - BENEATH_TEXT_GAP_PT).min(negotiated_limit);
    (top, bottom, true)
}

fn blocks_max_bottom<'a>(blocks: impl Iterator<Item = &'a BlockBox>) -> f64 {
    blocks
        .map(|b| b.rect().y1)
        .fold(f64::NEG_INFINITY, f64::max)
}

fn continuous_content_bottom(ap: &ActiveColumnPage) -> (f64, bool) {
    let has_content = !ap.committed_bands.is_empty()
        || ap.col_blocks.iter().any(|col| !col.is_empty())
        || !ap.footnotes.is_empty()
        || !ap.endnotes.is_empty()
        || !ap.note_separators.is_empty();
    let band_meta_max = ap
        .committed_bands
        .iter()
        .map(|b| b.max_bottom_pt)
        .fold(f64::NEG_INFINITY, f64::max);
    let band_blk_max = blocks_max_bottom(
        ap.committed_bands
            .iter()
            .flat_map(|band| band.col_blocks.iter())
            .flat_map(|col| col.iter()),
    );
    let col_blk_max = blocks_max_bottom(ap.col_blocks.iter().flat_map(|col| col.iter()));
    let note_blk_max = blocks_max_bottom(ap.footnotes.iter().chain(ap.endnotes.iter()));
    let sep_max = ap
        .note_separators
        .iter()
        .map(|s| s.rect.y1)
        .fold(f64::NEG_INFINITY, f64::max);
    let max_y = ap
        .raw_eff_top_pt
        .max(band_meta_max)
        .max(band_blk_max)
        .max(col_blk_max)
        .max(note_blk_max)
        .max(sep_max);
    (max_y, has_content || max_y > ap.raw_eff_top_pt)
}

fn flush_continuous_endnotes(
    pass: &LayoutPassContext<'_>,
    ap_mut: &mut ActiveColumnPage,
    queue: &mut VecDeque<PendingNoteFrag>,
    sink: &mut NoteSettlementSink<'_>,
) {
    if queue.is_empty() {
        return;
    }
    let (occupied_bottom, has_prior) = continuous_content_bottom(ap_mut);
    let top_start = if has_prior {
        occupied_bottom + BENEATH_TEXT_GAP_PT
    } else {
        ap_mut.raw_eff_top_pt
    };
    let ap_left = ap_mut.spec.margin_left_pt;
    let ap_w = (ap_mut.spec.width_pt - ap_left - ap_mut.spec.margin_right_pt).max(36.0);
    let (mut placed, _) = pack_note_queue_into_height(
        queue,
        f64::INFINITY,
        ap_left,
        ap_w,
        pass.read.compat,
        true,
        sink,
    );
    if !placed.is_empty() {
        let sep_page_info = ParagraphPageInfo {
            page_index: ap_mut.page_index,
            display_page_number: ap_mut.display_page_number,
            formatted_page_number: ap_mut.formatted_page_number.to_string(),
            section_index: ap_mut.section_index,
            section_page_count: 1,
            page_number_format: ap_mut.raw_spec.pg_num_fmt,
            chapter_prefix: None,
        };
        let sep_h = if let Ok(sep) = resolve_note_separator_layout(
            false,
            false,
            pass,
            ap_left,
            ap_w,
            &sep_page_info,
            &mut PassSideOutputs {
                settlement: sink.settlement,
                proof_chunks: &mut Vec::new(),
                comment_spans: None,
            },
        ) {
            apply_resolved_note_separator(ap_mut, sep, top_start)
        } else {
            ap_mut
                .note_separators
                .push(build_note_separator_rule(ap_left, top_start, ap_w, false));
            NOTE_SEP_HEIGHT_PT
        };
        shift_blocks_xy(&mut placed, 0.0, top_start + sep_h);
        ap_mut.endnotes.extend(placed);
    }
}

fn flush_pending_endnotes(
    pass: &LayoutPassContext<'_>,
    pages_in_prog: &mut Vec<ActiveColumnPage>,
    pending_endnotes: &mut Vec<i32>,
    cursor: EndnoteFlushCursor<'_>,
    outputs: &mut PassSideOutputs<'_>,
) -> Result<Vec<String>, LayoutError> {
    let entries: Vec<&ParsedNoteEntry> = pending_endnotes
        .drain(..)
        .filter_map(|id| pass.note_catalog.endnotes.get(&id))
        .collect();
    if entries.is_empty() {
        return Ok(Vec::new());
    }
    let last_ap = pages_in_prog.last().expect("at least one page");
    let eff_left = last_ap.spec.margin_left_pt;
    let content_w = (last_ap.spec.width_pt - eff_left - last_ap.spec.margin_right_pt).max(36.0);
    let (_, chap_prefix) = format_page_number_with_chapter(
        last_ap.display_page_number,
        &last_ap.raw_spec,
        last_ap.page_index,
        pass.prev_settlement,
        &pass.read.style_meta.aliases,
    );
    let page_info = ParagraphPageInfo {
        page_index: last_ap.page_index,
        display_page_number: last_ap.display_page_number,
        formatted_page_number: last_ap.formatted_page_number.to_string(),
        section_index: cursor.sec_idx,
        section_page_count: 1,
        page_number_format: last_ap.raw_spec.pg_num_fmt,
        chapter_prefix: chap_prefix,
    };
    let mut queue = build_note_queue(&entries, false, pass, content_w, &page_info, outputs)?;
    if queue.is_empty() {
        return Ok(Vec::new());
    }
    let mut placed_cited = Vec::new();
    if is_continuous_stream_mode(pass.read.options.view_mode) {
        if let Some(ap_mut) = pages_in_prog.first_mut() {
            let mut sink = NoteSettlementSink {
                settlement: outputs.settlement,
                page_cited_tags: Some(&mut placed_cited),
            };
            flush_continuous_endnotes(pass, ap_mut, &mut queue, &mut sink);
        }
        return Ok(placed_cited);
    }

    let fixed_spacing = pass
        .read
        .compat
        .applies(CompatibilityRule::FixedParagraphSpacing);
    let mut is_cont = false;
    let mut overflow_pages = 0usize;
    while !queue.is_empty() {
        let (top_start, avail_bottom, has_existing_content, ap_left, ap_w, sep_page_info) = {
            let cur_ap = pages_in_prog.last_mut().expect("active page");
            let (top_start, avail_bottom, has_existing_content) =
                endnote_page_window(cur_ap, pass.note_catalog);
            let ap_left = cur_ap.spec.margin_left_pt;
            let ap_w = (cur_ap.spec.width_pt - ap_left - cur_ap.spec.margin_right_pt).max(36.0);
            let sep_page_info = ParagraphPageInfo {
                page_index: cur_ap.page_index,
                display_page_number: cur_ap.display_page_number,
                formatted_page_number: cur_ap.formatted_page_number.to_string(),
                section_index: cursor.sec_idx,
                section_page_count: 1,
                page_number_format: cur_ap.raw_spec.pg_num_fmt,
                chapter_prefix: None,
            };
            (
                top_start,
                avail_bottom,
                has_existing_content,
                ap_left,
                ap_w,
                sep_page_info,
            )
        };
        let sep = resolve_note_separator_layout(
            false,
            is_cont,
            pass,
            ap_left,
            ap_w,
            &sep_page_info,
            outputs,
        )?;
        let avail = avail_bottom - top_start - sep.height_pt;
        let first_h = first_note_unit_height(&queue);

        if avail < first_h && has_existing_content {
            ensure_overflow_page_budget(overflow_pages)?;
            overflow_pages += 1;
            *cursor.page_num_counter += 1;
            *cursor.sec_page_idx += 1;
            let spec = pass.sections[cursor.sec_idx].spec.clone();
            start_new_page_with_oracle(
                pages_in_prog,
                &spec,
                cursor.sec_idx,
                *cursor.sec_page_idx,
                *cursor.page_num_counter,
                false,
                Some(cursor.oracle),
            )?;
            continue;
        }

        let (mut notice_blocks, notice_h) = build_continuation_notice_layout(
            false,
            pass,
            ap_left,
            ap_w,
            &sep_page_info,
            outputs,
        )?;
        let raw_budget = if has_existing_content {
            avail.max(0.0)
        } else {
            avail.max(first_h)
        };
        let will_overflow_page =
            notice_h > 0.0 && total_note_queue_height(&queue, fixed_spacing) > raw_budget + 0.5;
        let pack_budget = if will_overflow_page && has_existing_content {
            (raw_budget - notice_h).max(0.0)
        } else if will_overflow_page {
            (raw_budget - notice_h).max(first_h)
        } else {
            raw_budget
        };
        let mut sink = NoteSettlementSink {
            settlement: outputs.settlement,
            page_cited_tags: Some(&mut placed_cited),
        };
        let (mut placed, mut used_h) = pack_note_queue_into_height(
            &mut queue,
            pack_budget,
            ap_left,
            ap_w,
            pass.read.compat,
            !has_existing_content,
            &mut sink,
        );
        if !placed.is_empty() {
            if !queue.is_empty() && !notice_blocks.is_empty() {
                shift_blocks_xy(&mut notice_blocks, 0.0, used_h);
                placed.extend(notice_blocks);
                used_h += notice_h;
            }
            let _ = used_h;
            let ap_mut = pages_in_prog.last_mut().expect("active page");
            let sep_h = apply_resolved_note_separator(ap_mut, sep, top_start);
            shift_blocks_xy(&mut placed, 0.0, top_start + sep_h);
            ap_mut.endnotes.extend(placed);
            is_cont = true;
        }
        if !queue.is_empty() {
            ensure_overflow_page_budget(overflow_pages)?;
            overflow_pages += 1;
            *cursor.page_num_counter += 1;
            *cursor.sec_page_idx += 1;
            let spec = pass.sections[cursor.sec_idx].spec.clone();
            start_new_page_with_oracle(
                pages_in_prog,
                &spec,
                cursor.sec_idx,
                *cursor.sec_page_idx,
                *cursor.page_num_counter,
                false,
                Some(cursor.oracle),
            )?;
        }
    }
    Ok(placed_cited)
}

struct FootnotePassOutcome {
    next_note_marks: ResolvedNoteMarks,
    next_fn_negotiation: FootnoteNegotiationState,
    needs_note_reflow: bool,
}

fn collect_band_body_note_sites(
    col_blocks: &[Vec<BlockBox>],
    col_section_indices: &[usize],
    fallback_sec_idx: usize,
    page_index: usize,
    custom_mark_refs: &BTreeSet<(bool, i32)>,
    sites: &mut Vec<NoteRefSite>,
) {
    for (col_idx, col) in col_blocks.iter().enumerate() {
        let col_sec = col_section_indices
            .get(col_idx)
            .copied()
            .unwrap_or(fallback_sec_idx);
        let mut at_top = true;
        for blk in col {
            collect_sites_in_block(
                blk,
                col_sec,
                page_index,
                col_idx,
                &mut at_top,
                custom_mark_refs,
                sites,
            );
        }
    }
}

fn collect_all_body_note_sites(
    pages_in_prog: &[ActiveColumnPage],
    custom_mark_refs: &BTreeSet<(bool, i32)>,
    hooks: Option<&crate::incremental::IncrementalRunHooks<'_>>,
) -> Vec<NoteRefSite> {
    let mut sites = Vec::new();
    for ap in pages_in_prog {
        if ap.is_blank_filler {
            continue;
        }
        if let Some(spliced) = hooks.and_then(|h| h.spliced_page(ap.page_index)) {
            let mut at_top = true;
            for col in spliced.columns.iter() {
                for blk in col.blocks.iter() {
                    collect_sites_in_block(
                        blk,
                        ap.active_band_section_index,
                        ap.page_index,
                        col.column_index,
                        &mut at_top,
                        custom_mark_refs,
                        &mut sites,
                    );
                }
            }
            continue;
        }
        for band in &ap.committed_bands {
            collect_band_body_note_sites(
                &band.col_blocks,
                &band.col_section_indices,
                band.section_index,
                ap.page_index,
                custom_mark_refs,
                &mut sites,
            );
        }
        collect_band_body_note_sites(
            &ap.col_blocks,
            &ap.col_section_indices,
            ap.active_band_section_index,
            ap.page_index,
            custom_mark_refs,
            &mut sites,
        );
    }
    sites
}

fn place_continuous_stream_footnotes(
    pass: &LayoutPassContext<'_>,
    pages_in_prog: &mut [ActiveColumnPage],
    body_sites: &[NoteRefSite],
    next_note_marks: ResolvedNoteMarks,
    outputs: &mut PassSideOutputs<'_>,
) -> Result<FootnotePassOutcome, LayoutError> {
    let mut next_fn_neg = pass.fn_negotiation.clone();
    next_fn_neg.page_reserves_pt.clear();
    next_fn_neg.page_max_body_y_pt.clear();
    next_fn_neg.col_reserves_pt.clear();
    next_fn_neg.col_max_body_y_pt.clear();
    next_fn_neg.warm_inherited_pages.clear();
    let Some(ap_mut) = pages_in_prog.first_mut() else {
        return Ok(FootnotePassOutcome {
            next_note_marks,
            next_fn_negotiation: next_fn_neg,
            needs_note_reflow: false,
        });
    };
    let mut seen_ids = BTreeSet::new();
    let mut entries = Vec::new();
    for s in body_sites {
        if s.is_footnote
            && seen_ids.insert(s.note_id)
            && let Some(entry) = pass.note_catalog.footnotes.get(&s.note_id)
        {
            entries.push(entry);
        }
    }
    if entries.is_empty() {
        return Ok(FootnotePassOutcome {
            next_note_marks,
            next_fn_negotiation: next_fn_neg,
            needs_note_reflow: false,
        });
    }
    let eff_l = ap_mut.spec.margin_left_pt;
    let content_w = (ap_mut.spec.width_pt - eff_l - ap_mut.spec.margin_right_pt).max(36.0);
    let page_info = ParagraphPageInfo {
        page_index: ap_mut.page_index,
        display_page_number: ap_mut.display_page_number,
        formatted_page_number: ap_mut.formatted_page_number.to_string(),
        section_index: ap_mut.active_band_section_index,
        section_page_count: 1,
        page_number_format: ap_mut.raw_spec.pg_num_fmt,
        chapter_prefix: None,
    };
    let mut queue = build_note_queue(&entries, true, pass, content_w, &page_info, outputs)?;
    if !queue.is_empty() {
        let (occupied_bottom, has_prior) = continuous_content_bottom(ap_mut);
        let empty_page = !has_prior || occupied_bottom <= ap_mut.raw_eff_top_pt + 0.5;
        let area_top = if empty_page {
            ap_mut.raw_eff_top_pt
        } else {
            occupied_bottom + BENEATH_TEXT_GAP_PT
        };
        let sep =
            resolve_note_separator_layout(true, false, pass, eff_l, content_w, &page_info, outputs)?;
        let mut sink = NoteSettlementSink {
            settlement: outputs.settlement,
            page_cited_tags: None,
        };
        let (mut placed, _) = pack_note_queue_into_height(
            &mut queue,
            f64::INFINITY,
            eff_l,
            content_w,
            pass.read.compat,
            true,
            &mut sink,
        );
        if !placed.is_empty() {
            let sep_h = apply_resolved_note_separator(ap_mut, sep, area_top);
            shift_blocks_xy(&mut placed, 0.0, area_top + sep_h);
            ap_mut.footnotes.extend(placed);
        }
    }
    Ok(FootnotePassOutcome {
        next_note_marks,
        next_fn_negotiation: next_fn_neg,
        needs_note_reflow: false,
    })
}

struct ResolvedNoteSeparatorLayout {
    rules: Vec<BorderBox>,
    blocks: Vec<BlockBox>,
    height_pt: f64,
}

fn is_canonical_bare_separator_entry(entry: &ParsedNoteEntry) -> Option<bool> {
    if entry.blocks.len() != 1 {
        return None;
    }
    let StoryBlock::Paragraph(sp) = &entry.blocks[0] else {
        return None;
    };
    if let Some(p_pr) = &sp.p_pr {
        let has_visual_ppr = p_pr
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .any(|c| {
                c.namespace == XmlNamespace::Wml
                    && matches!(
                        c.local_name.as_ref(),
                        "pBdr" | "shd" | "numPr" | "jc" | "ind" | "pStyle" | "framePr"
                    )
            });
        if has_visual_ppr {
            return None;
        }
    }
    let mut found_sep: Option<bool> = None;
    for child in &sp.element.children {
        let Some(el) = child.as_element() else {
            continue;
        };
        if el.is_wml("pPr") {
            continue;
        }
        if !el.is_wml("r") {
            return None;
        }
        for rc in &el.children {
            let Some(rce) = rc.as_element() else {
                continue;
            };
            if rce.is_wml("rPr") {
                let has_color_or_vanish = rce
                    .children
                    .iter()
                    .filter_map(OoxmlNode::as_element)
                    .any(|rp| rp.is_wml("color") || rp.is_wml("vanish"));
                if has_color_or_vanish {
                    return None;
                }
                continue;
            }
            if rce.is_wml("separator") && found_sep.is_none() {
                found_sep = Some(false);
            } else if rce.is_wml("continuationSeparator") && found_sep.is_none() {
                found_sep = Some(true);
            } else {
                return None;
            }
        }
    }
    found_sep
}

fn extract_note_separator_borders(blocks: &mut [BlockBox]) -> Vec<BorderBox> {
    let mut rules = Vec::new();
    for blk in blocks {
        if let BlockBox::Paragraph(p_arc) = blk {
            let has_sep = p_arc.lines.iter().any(|l| {
                l.inline_borders
                    .iter()
                    .any(|b| b.edge == BorderEdgeKind::NoteSeparator)
            });
            if !has_sep {
                continue;
            }
            let p = Arc::make_mut(p_arc);
            for line in Arc::make_mut(&mut p.lines) {
                if !line
                    .inline_borders
                    .iter()
                    .any(|b| b.edge == BorderEdgeKind::NoteSeparator)
                {
                    continue;
                }
                let mut kept = Vec::new();
                for b in line.inline_borders.iter() {
                    if b.edge == BorderEdgeKind::NoteSeparator {
                        rules.push(b.clone());
                    } else {
                        kept.push(b.clone());
                    }
                }
                line.inline_borders = Arc::from(kept);
            }
        }
    }
    rules
}

fn resolve_note_separator_layout(
    is_footnote: bool,
    is_continuation: bool,
    pass: &LayoutPassContext<'_>,
    eff_l: f64,
    content_w: f64,
    page_info: &ParagraphPageInfo,
    outputs: &mut PassSideOutputs<'_>,
) -> Result<ResolvedNoteSeparatorLayout, LayoutError> {
    let sep_entry = match (is_footnote, is_continuation) {
        (true, false) => pass.note_catalog.footnote_separator.as_ref(),
        (true, true) => pass.note_catalog.footnote_cont_separator.as_ref(),
        (false, false) => pass.note_catalog.endnote_separator.as_ref(),
        (false, true) => pass.note_catalog.endnote_cont_separator.as_ref(),
    };
    let Some(entry) = sep_entry else {
        return Ok(ResolvedNoteSeparatorLayout {
            rules: vec![build_note_separator_rule(
                eff_l,
                0.0,
                content_w,
                is_continuation,
            )],
            blocks: Vec::new(),
            height_pt: NOTE_SEP_HEIGHT_PT,
        });
    };
    if entry.blocks.is_empty() {
        return Ok(ResolvedNoteSeparatorLayout {
            rules: Vec::new(),
            blocks: Vec::new(),
            height_pt: 0.0,
        });
    }
    if let Some(elem_is_cont) = is_canonical_bare_separator_entry(entry) {
        return Ok(ResolvedNoteSeparatorLayout {
            rules: vec![build_note_separator_rule(
                eff_l,
                0.0,
                content_w,
                elem_is_cont,
            )],
            blocks: Vec::new(),
            height_pt: NOTE_SEP_HEIGHT_PT,
        });
    }
    let mut sep_q = build_note_queue(&[entry], is_footnote, pass, content_w, page_info, outputs)?;
    let mut dummy_sink = NoteSettlementSink {
        settlement: outputs.settlement,
        page_cited_tags: None,
    };
    let (mut blocks, used_h) = pack_note_queue_into_height(
        &mut sep_q,
        f64::INFINITY,
        eff_l,
        content_w,
        pass.read.compat,
        true,
        &mut dummy_sink,
    );
    let rules = extract_note_separator_borders(&mut blocks);
    Ok(ResolvedNoteSeparatorLayout {
        rules,
        blocks,
        height_pt: used_h.max(0.0),
    })
}

fn apply_resolved_note_separator(
    ap: &mut ActiveColumnPage,
    mut sep: ResolvedNoteSeparatorLayout,
    area_top: f64,
) -> f64 {
    for b in &mut sep.rules {
        b.rect = shift_rect(b.rect, 0.0, area_top);
    }
    ap.note_separators.extend(sep.rules);
    if !sep.blocks.is_empty() {
        shift_blocks_xy(&mut sep.blocks, 0.0, area_top);
        ap.note_separator_blocks.extend(sep.blocks);
    }
    sep.height_pt
}

fn build_continuation_notice_layout(
    is_footnote: bool,
    pass: &LayoutPassContext<'_>,
    eff_l: f64,
    content_w: f64,
    page_info: &ParagraphPageInfo,
    outputs: &mut PassSideOutputs<'_>,
) -> Result<(Vec<BlockBox>, f64), LayoutError> {
    let notice = if is_footnote {
        pass.note_catalog.footnote_cont_notice.as_ref()
    } else {
        pass.note_catalog.endnote_cont_notice.as_ref()
    };
    let Some(entry) = notice else {
        return Ok((Vec::new(), 0.0));
    };
    if entry.blocks.is_empty() {
        return Ok((Vec::new(), 0.0));
    }
    let mut q = build_note_queue(&[entry], is_footnote, pass, content_w, page_info, outputs)?;
    let mut dummy_sink = NoteSettlementSink {
        settlement: outputs.settlement,
        page_cited_tags: None,
    };
    let (blocks, used_h) = pack_note_queue_into_height(
        &mut q,
        f64::INFINITY,
        eff_l,
        content_w,
        pass.read.compat,
        true,
        &mut dummy_sink,
    );
    Ok((blocks, used_h.max(0.0)))
}

struct FnPackTarget<'a> {
    p_idx: usize,
    avail_h: f64,
    eff_l: f64,
    content_w: f64,
    force_one: bool,
    compat: &'a CompatibilityProfile,
}

fn pack_page_footnotes_and_record_tags(
    queue: &mut VecDeque<PendingNoteFrag>,
    target: FnPackTarget<'_>,
    settlement: &mut FieldSettlementState,
    hooks: &mut Option<&mut crate::incremental::IncrementalRunHooks<'_>>,
) -> (Vec<BlockBox>, f64) {
    let mut page_fn_tags = Vec::new();
    let (placed, used_h) = if target.force_one {
        let mut sink = NoteSettlementSink {
            settlement,
            page_cited_tags: Some(&mut page_fn_tags),
        };
        pack_note_queue_into_height(
            queue,
            target.avail_h,
            target.eff_l,
            target.content_w,
            target.compat,
            target.force_one,
            &mut sink,
        )
    } else {
        (Vec::new(), 0.0)
    };
    if let Some(h) = hooks.as_deref_mut()
        && !page_fn_tags.is_empty()
    {
        h.record_page_fn_cited_tags(target.p_idx, page_fn_tags);
    }
    (placed, used_h)
}

struct FnOverflowDrainCtx<'a> {
    sec_page_idx: &'a mut usize,
    page_num_counter: &'a mut u32,
    last_fn_sec_idx: usize,
    oracle: PageMarginOracle<'a>,
}

fn drain_overflow_footnote_pages(
    pass: &LayoutPassContext<'_>,
    pages_in_prog: &mut Vec<ActiveColumnPage>,
    overflow_queue: &mut VecDeque<PendingNoteFrag>,
    drain: FnOverflowDrainCtx<'_>,
    outputs: &mut PassSideOutputs<'_>,
    hooks: &mut Option<&mut crate::incremental::IncrementalRunHooks<'_>>,
) -> Result<(), LayoutError> {
    let mut drain_pages = 0usize;
    while !overflow_queue.is_empty() {
        ensure_overflow_page_budget(drain_pages)?;
        drain_pages += 1;
        *drain.page_num_counter += 1;
        *drain.sec_page_idx += 1;
        let drain_spec = pass.sections[drain.last_fn_sec_idx].spec.clone();
        start_new_page_with_oracle(
            pages_in_prog,
            &drain_spec,
            drain.last_fn_sec_idx,
            *drain.sec_page_idx,
            *drain.page_num_counter,
            false,
            Some(drain.oracle),
        )?;
        let drain_p_idx = pages_in_prog.len().saturating_sub(1);
        let (eff_top, raw_bottom, fn_props, page_info, num_cols, per_col_mode, cols) = {
            let ap_mut = pages_in_prog.last_mut().expect("drain page");
            ap_mut.receives_fn_overflow_from_prev = true;
            let num_cols = ap_mut.spec.columns.len().max(1);
            let per_col_mode = num_cols > 1
                && !pass
                    .read
                    .compat
                    .applies(CompatibilityRule::FootnoteLayoutLikeWW8);
            let cols: Vec<(f64, f64)> = if per_col_mode {
                ap_mut
                    .spec
                    .columns
                    .iter()
                    .map(|c| (ap_mut.spec.margin_left_pt + c.x_offset_pt, c.width_pt.max(18.0)))
                    .collect()
            } else {
                let eff_l = ap_mut.spec.margin_left_pt;
                let cw = (ap_mut.spec.width_pt - eff_l - ap_mut.spec.margin_right_pt).max(36.0);
                vec![(eff_l, cw)]
            };
            let page_info = ParagraphPageInfo {
                page_index: ap_mut.page_index,
                display_page_number: ap_mut.display_page_number,
                formatted_page_number: ap_mut.formatted_page_number.to_string(),
                section_index: ap_mut.active_band_section_index,
                section_page_count: 1,
                page_number_format: ap_mut.raw_spec.pg_num_fmt,
                chapter_prefix: None,
            };
            (
                ap_mut.raw_eff_top_pt,
                ap_mut.raw_eff_bottom_pt,
                pass.note_catalog.resolve_footnote_props(&ap_mut.raw_spec),
                page_info,
                num_cols,
                per_col_mode,
                cols,
            )
        };
        let _ = (num_cols, per_col_mode);
        let fixed_spacing = pass
            .read
            .compat
            .applies(CompatibilityRule::FixedParagraphSpacing);
        let mut any_placed = false;
        for (eff_l, content_w) in cols {
            if overflow_queue.is_empty() {
                break;
            }
            let sep = resolve_note_separator_layout(
                true,
                true,
                pass,
                eff_l,
                content_w,
                &page_info,
                outputs,
            )?;
            let (mut notice_blocks, notice_h) = build_continuation_notice_layout(
                true,
                pass,
                eff_l,
                content_w,
                &page_info,
                outputs,
            )?;
            let raw_avail = (raw_bottom - eff_top - sep.height_pt).max(18.0);
            let will_overflow =
                notice_h > 0.0 && total_note_queue_height(overflow_queue, fixed_spacing) > raw_avail + 0.5;
            let avail_h = if will_overflow {
                (raw_avail - notice_h).max(18.0)
            } else {
                raw_avail
            };
            let (mut placed, mut used_h) = pack_page_footnotes_and_record_tags(
                overflow_queue,
                FnPackTarget {
                    p_idx: drain_p_idx,
                    avail_h,
                    eff_l,
                    content_w,
                    force_one: true,
                    compat: pass.read.compat,
                },
                outputs.settlement,
                hooks,
            );
            if placed.is_empty() {
                break;
            }
            any_placed = true;
            if !overflow_queue.is_empty() && !notice_blocks.is_empty() {
                shift_blocks_xy(&mut notice_blocks, 0.0, used_h);
                placed.extend(notice_blocks);
                used_h += notice_h;
            }
            let area_top = match fn_props.pos {
                FootnotePos::BeneathText => eff_top,
                _ => (raw_bottom - sep.height_pt - used_h).max(eff_top),
            };
            let ap_mut = pages_in_prog.last_mut().expect("drain page");
            let sep_h = apply_resolved_note_separator(ap_mut, sep, area_top);
            shift_blocks_xy(&mut placed, 0.0, area_top + sep_h);
            ap_mut.footnotes.extend(placed);
        }
        if !any_placed {
            break;
        }
    }
    Ok(())
}

fn negotiate_and_place_footnotes(
    pass: &LayoutPassContext<'_>,
    pages_in_prog: &mut Vec<ActiveColumnPage>,
    sec_page_idx: &mut usize,
    page_num_counter: &mut u32,
    oracle: PageMarginOracle<'_>,
    outputs: &mut PassSideOutputs<'_>,
    mut hooks: Option<&mut crate::incremental::IncrementalRunHooks<'_>>,
) -> Result<FootnotePassOutcome, LayoutError> {
    let body_sites =
        collect_all_body_note_sites(pages_in_prog, pass.custom_mark_refs, hooks.as_deref());
    let next_note_marks = derive_note_marks(pass.note_catalog, pass.section_specs, &body_sites);
    if is_continuous_stream_mode(pass.read.options.view_mode) {
        return place_continuous_stream_footnotes(
            pass,
            pages_in_prog,
            &body_sites,
            next_note_marks,
            outputs,
        );
    }
    let mut next_fn_neg = pass.fn_negotiation.clone();
    let mut needs_note_reflow = false;

    if pass.note_catalog.footnotes.is_empty() {
        let cleared_any = !next_fn_neg.page_reserves_pt.is_empty()
            || !next_fn_neg.page_max_body_y_pt.is_empty()
            || !next_fn_neg.col_reserves_pt.is_empty()
            || !next_fn_neg.col_max_body_y_pt.is_empty()
            || !next_fn_neg.warm_inherited_pages.is_empty();
        next_fn_neg.page_reserves_pt.clear();
        next_fn_neg.page_max_body_y_pt.clear();
        next_fn_neg.col_reserves_pt.clear();
        next_fn_neg.col_max_body_y_pt.clear();
        next_fn_neg.warm_inherited_pages.clear();
        return Ok(FootnotePassOutcome {
            next_note_marks,
            next_fn_negotiation: next_fn_neg,
            needs_note_reflow: cleared_any,
        });
    }

    let mut overflow_queue: VecDeque<PendingNoteFrag> = VecDeque::new();
    let mut last_fn_sec_idx = 0usize;
    let body_page_count = pages_in_prog.len();

    for (p_idx, ap_mut) in pages_in_prog.iter_mut().enumerate().take(body_page_count) {
        let had_overflow_in = !overflow_queue.is_empty();
        let mut page_sites_ordered: Vec<(usize, &NoteRefSite)> = body_sites
            .iter()
            .enumerate()
            .filter(|(_, s)| s.is_footnote && s.page_index == p_idx)
            .collect();
        page_sites_ordered.sort_by_key(|(seq, s)| (*seq, s.line_y0.to_bits(), s.note_id));
        let page_sites: Vec<&NoteRefSite> =
            page_sites_ordered.into_iter().map(|(_, s)| s).collect();

        if let Some(h) = hooks.as_deref_mut()
            && h.spliced_page(p_idx).is_some()
        {
            if !had_overflow_in && next_note_marks == *pass.note_marks {
                if let Some(last_s) = page_sites.last() {
                    last_fn_sec_idx = last_s.section_index;
                }
                h.restore_spliced_fn_negotiation(p_idx, &mut next_fn_neg, outputs.settlement);
                continue;
            }
            h.mark_spliced_page_invalidated(p_idx);
        }

        let was_warm_inherited = next_fn_neg.warm_inherited_pages.remove(&p_idx);
        ap_mut.receives_fn_overflow_from_prev = had_overflow_in;
        if !had_overflow_in && page_sites.is_empty() {
            if was_warm_inherited && clear_warm_page_fn_state(&mut next_fn_neg, p_idx) {
                needs_note_reflow = true;
            }
            continue;
        }
        last_fn_sec_idx = page_sites
            .last()
            .map_or(ap_mut.active_band_section_index, |s| s.section_index);
        let per_col_mode = ap_mut.spec.columns.len() > 1
            && !pass
                .read
                .compat
                .applies(CompatibilityRule::FootnoteLayoutLikeWW8)
            && ap_mut.committed_bands.is_empty();
        let site_input = PageFnSiteInput {
            p_idx,
            page_sites: &page_sites,
            was_warm_inherited,
        };
        let reflowed = if per_col_mode {
            if was_warm_inherited {
                if clear_page_span_fn_state(&mut next_fn_neg, p_idx) {
                    needs_note_reflow = true;
                }
                let num_cols = ap_mut.spec.columns.len().max(1);
                if clear_col_fn_state_for_page(&mut next_fn_neg, p_idx, num_cols) {
                    needs_note_reflow = true;
                }
            }
            place_multicolumn_page_footnotes(
                site_input,
                ap_mut,
                pass,
                &mut overflow_queue,
                &mut next_fn_neg,
                outputs,
                &mut hooks,
            )?
        } else {
            if was_warm_inherited && clear_col_fn_state_for_page(&mut next_fn_neg, p_idx, 0) {
                needs_note_reflow = true;
            }
            place_single_span_page_footnotes(
                site_input,
                ap_mut,
                pass,
                &mut overflow_queue,
                &mut next_fn_neg,
                outputs,
                &mut hooks,
            )?
        };
        if reflowed {
            needs_note_reflow = true;
        }
    }
    prune_stale_warm_fn_pages(&mut next_fn_neg, body_page_count);
    drain_overflow_footnote_pages(
        pass,
        pages_in_prog,
        &mut overflow_queue,
        FnOverflowDrainCtx {
            sec_page_idx,
            page_num_counter,
            last_fn_sec_idx,
            oracle,
        },
        outputs,
        &mut hooks,
    )?;

    Ok(FootnotePassOutcome {
        next_note_marks,
        next_fn_negotiation: next_fn_neg,
        needs_note_reflow,
    })
}

fn collect_unique_site_entries<'a>(
    sites: &[&NoteRefSite],
    catalog: &'a NoteCatalog,
) -> Vec<&'a ParsedNoteEntry> {
    let mut seen_ids = BTreeSet::new();
    let mut entries = Vec::new();
    for s in sites {
        if seen_ids.insert(s.note_id)
            && let Some(entry) = catalog.footnotes.get(&s.note_id)
        {
            entries.push(entry);
        }
    }
    entries
}

#[derive(Clone, Copy)]
struct PageFnSiteInput<'a> {
    p_idx: usize,
    page_sites: &'a [&'a NoteRefSite],
    was_warm_inherited: bool,
}

fn make_fn_page_info(
    ap_mut: &ActiveColumnPage,
    section_index: usize,
) -> ParagraphPageInfo {
    ParagraphPageInfo {
        page_index: ap_mut.page_index,
        display_page_number: ap_mut.display_page_number,
        formatted_page_number: ap_mut.formatted_page_number.to_string(),
        section_index,
        section_page_count: 1,
        page_number_format: ap_mut.raw_spec.pg_num_fmt,
        chapter_prefix: None,
    }
}

fn compute_footnote_pack_budget(
    avail_with_gap: f64,
    sep_height: f64,
    notice_h: f64,
    empty_area: bool,
    had_overflow_in: bool,
    overflow_queue: &VecDeque<PendingNoteFrag>,
    fixed_spacing: bool,
) -> f64 {
    let avail_fn_h = (avail_with_gap - sep_height).max(0.0);
    let min_overflow_h = if empty_area && had_overflow_in {
        first_note_unit_height(overflow_queue)
    } else {
        0.0
    };
    let raw_budget = avail_fn_h.max(min_overflow_h);
    let will_overflow =
        notice_h > 0.0 && total_note_queue_height(overflow_queue, fixed_spacing) > raw_budget + 0.5;
    if will_overflow {
        (raw_budget - notice_h).max(min_overflow_h)
    } else {
        raw_budget
    }
}

fn compute_footnote_area_top(
    fn_pos: FootnotePos,
    empty_area: bool,
    occupied_bottom: f64,
    eff_top: f64,
    raw_bottom: f64,
    total_fn_h: f64,
) -> f64 {
    if fn_pos == FootnotePos::BeneathText {
        if empty_area {
            eff_top
        } else {
            (occupied_bottom + BENEATH_TEXT_GAP_PT)
                .min(raw_bottom - total_fn_h)
                .max(occupied_bottom)
        }
    } else {
        (raw_bottom - total_fn_h).max(occupied_bottom)
    }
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

fn place_footnote_area_for_target<K: Ord + Copy>(
    target: FnAreaTarget<'_, K>,
    ap_mut: &mut ActiveColumnPage,
    pass: &LayoutPassContext<'_>,
    overflow_queue: &mut VecDeque<PendingNoteFrag>,
    maps: FnKeyMapsMut<'_, K>,
    outputs: &mut PassSideOutputs<'_>,
    hooks: &mut Option<&mut crate::incremental::IncrementalRunHooks<'_>>,
) -> Result<bool, LayoutError> {
    let eff_top = ap_mut.raw_eff_top_pt;
    let raw_bottom = ap_mut.raw_eff_bottom_pt;
    let fixed_spacing = pass
        .read
        .compat
        .applies(CompatibilityRule::FixedParagraphSpacing);
    let sep = resolve_note_separator_layout(
        true,
        target.had_overflow_in,
        pass,
        target.x0,
        target.width,
        target.page_info,
        outputs,
    )?;
    let (mut notice_blocks, notice_h) = build_continuation_notice_layout(
        true,
        pass,
        target.x0,
        target.width,
        target.page_info,
        outputs,
    )?;
    let first_unit_h = sep.height_pt + first_note_unit_height(overflow_queue);
    let total_needed_h = sep.height_pt + total_note_queue_height(overflow_queue, fixed_spacing);

    if !target.had_overflow_in
        && let Some(lowest_site) = target
            .sites
            .iter()
            .copied()
            .max_by_key(|s| (s.line_y1.to_bits(), s.note_id))
        && raw_bottom - lowest_site.line_y1 < first_unit_h - 0.5
        && !lowest_site.at_column_top
    {
        return Ok(apply_warm_or_fresh_key_eviction(
            target.key,
            target.was_warm_inherited,
            FnEvictionBounds {
                eff_top,
                raw_bottom,
                line_y0: lowest_site.line_y0,
            },
            maps,
        ));
    }

    let first_ref_y1 = if target.sites.is_empty() {
        eff_top
    } else {
        target
            .sites
            .iter()
            .map(|s| s.line_y1)
            .fold(f64::INFINITY, f64::min)
    };
    let desired_reserve = total_needed_h.min((raw_bottom - first_ref_y1).max(0.0));
    let empty_area = target.occupied_bottom <= eff_top + 0.5;
    let beneath_gap = if target.fn_pos == FootnotePos::BeneathText && !empty_area {
        BENEATH_TEXT_GAP_PT
    } else {
        0.0
    };
    let space_below_body = (raw_bottom - target.occupied_bottom).max(0.0);
    let avail_with_gap = (space_below_body - beneath_gap).max(0.0);
    let force_one =
        avail_with_gap + 0.5 >= first_unit_h || (target.had_overflow_in && empty_area);
    let pack_budget = compute_footnote_pack_budget(
        avail_with_gap,
        sep.height_pt,
        notice_h,
        empty_area,
        target.had_overflow_in,
        overflow_queue,
        fixed_spacing,
    );
    let (mut placed, mut used_h) = pack_page_footnotes_and_record_tags(
        overflow_queue,
        FnPackTarget {
            p_idx: target.p_idx,
            avail_h: pack_budget,
            eff_l: target.x0,
            content_w: target.width,
            force_one,
            compat: pass.read.compat,
        },
        outputs.settlement,
        hooks,
    );
    let actual_reserve = if placed.is_empty() {
        0.0
    } else {
        if !overflow_queue.is_empty() && !notice_blocks.is_empty() {
            shift_blocks_xy(&mut notice_blocks, 0.0, used_h);
            placed.extend(notice_blocks);
            used_h += notice_h;
        }
        let area_top = compute_footnote_area_top(
            target.fn_pos,
            empty_area,
            target.occupied_bottom,
            eff_top,
            raw_bottom,
            sep.height_pt + used_h,
        );
        let applied_h = apply_resolved_note_separator(ap_mut, sep, area_top);
        shift_blocks_xy(&mut placed, 0.0, area_top + applied_h);
        ap_mut.footnotes.extend(placed);
        applied_h + used_h
    };
    Ok(update_key_fn_reserve(
        target.key,
        &FnReserveUpdate {
            was_warm_inherited: target.was_warm_inherited,
            existing_reserve: target.existing_reserve,
            desired_reserve,
            actual_reserve,
            occupied_bottom: target.occupied_bottom,
            raw_bottom,
        },
        maps,
    ))
}

fn place_single_span_page_footnotes(
    site: PageFnSiteInput<'_>,
    ap_mut: &mut ActiveColumnPage,
    pass: &LayoutPassContext<'_>,
    overflow_queue: &mut VecDeque<PendingNoteFrag>,
    next_fn_neg: &mut FootnoteNegotiationState,
    outputs: &mut PassSideOutputs<'_>,
    hooks: &mut Option<&mut crate::incremental::IncrementalRunHooks<'_>>,
) -> Result<bool, LayoutError> {
    let PageFnSiteInput {
        p_idx,
        page_sites,
        was_warm_inherited,
    } = site;
    let had_overflow_in = !overflow_queue.is_empty();
    let eff_l = ap_mut.spec.margin_left_pt;
    let content_w = (ap_mut.spec.width_pt - eff_l - ap_mut.spec.margin_right_pt).max(36.0);
    let fn_sec_idx = page_sites
        .first()
        .map_or(ap_mut.active_band_section_index, |s| s.section_index);
    let last_fn_sec_idx = page_sites
        .last()
        .map_or(ap_mut.active_band_section_index, |s| s.section_index);
    let fn_spec = pass
        .section_specs
        .get(fn_sec_idx)
        .unwrap_or(&ap_mut.raw_spec);
    let fn_props = pass.note_catalog.resolve_footnote_props(fn_spec);
    let page_info = make_fn_page_info(ap_mut, last_fn_sec_idx);

    let new_entries = collect_unique_site_entries(page_sites, pass.note_catalog);
    let added_queue = build_note_queue(&new_entries, true, pass, content_w, &page_info, outputs)?;
    overflow_queue.extend(added_queue);
    if overflow_queue.is_empty() {
        return Ok(was_warm_inherited && clear_warm_page_fn_state(next_fn_neg, p_idx));
    }

    let eff_top = ap_mut.raw_eff_top_pt;
    let committed_max = ap_mut
        .committed_bands
        .iter()
        .map(|b| b.max_bottom_pt)
        .fold(eff_top, f64::max);
    let body_bottom = band_max_bottom(ap_mut).max(committed_max);
    let endnotes_bottom = ap_mut
        .endnotes
        .iter()
        .map(|b| b.rect().y1)
        .fold(eff_top, f64::max);
    let occupied_bottom = body_bottom.max(endnotes_bottom);
    let existing_reserve = pass
        .fn_negotiation
        .page_reserves_pt
        .get(&p_idx)
        .copied()
        .unwrap_or(0.0);

    place_footnote_area_for_target(
        FnAreaTarget {
            key: p_idx,
            p_idx,
            was_warm_inherited,
            had_overflow_in,
            sites: page_sites,
            x0: eff_l,
            width: content_w,
            occupied_bottom,
            existing_reserve,
            fn_pos: fn_props.pos,
            page_info: &page_info,
        },
        ap_mut,
        pass,
        overflow_queue,
        FnKeyMapsMut {
            reserves: &mut next_fn_neg.page_reserves_pt,
            max_body_y: &mut next_fn_neg.page_max_body_y_pt,
        },
        outputs,
        hooks,
    )
}

fn place_multicolumn_page_footnotes(
    site: PageFnSiteInput<'_>,
    ap_mut: &mut ActiveColumnPage,
    pass: &LayoutPassContext<'_>,
    overflow_queue: &mut VecDeque<PendingNoteFrag>,
    next_fn_neg: &mut FootnoteNegotiationState,
    outputs: &mut PassSideOutputs<'_>,
    hooks: &mut Option<&mut crate::incremental::IncrementalRunHooks<'_>>,
) -> Result<bool, LayoutError> {
    let PageFnSiteInput {
        p_idx,
        page_sites,
        was_warm_inherited,
    } = site;
    let num_cols = ap_mut.spec.columns.len().max(1);
    let eff_top = ap_mut.raw_eff_top_pt;
    let mut needs_reflow = false;

    for col_idx in 0..num_cols {
        let key = (p_idx, col_idx);
        let had_overflow_in = !overflow_queue.is_empty();
        let col_sites: Vec<&NoteRefSite> = page_sites
            .iter()
            .copied()
            .filter(|s| s.col_index == col_idx)
            .collect();
        if !had_overflow_in && col_sites.is_empty() {
            if was_warm_inherited && clear_single_col_fn_state(next_fn_neg, key) {
                needs_reflow = true;
            }
            continue;
        }
        let col_spec = ap_mut.spec.columns[col_idx].clone();
        let col_x0 = ap_mut.spec.margin_left_pt + col_spec.x_offset_pt;
        let col_w = col_spec.width_pt.max(18.0);
        let fn_sec_idx = col_sites
            .first()
            .map_or(ap_mut.active_band_section_index, |s| s.section_index);
        let fn_spec = pass
            .section_specs
            .get(fn_sec_idx)
            .unwrap_or(&ap_mut.raw_spec);
        let fn_props = pass.note_catalog.resolve_footnote_props(fn_spec);
        let page_info = make_fn_page_info(ap_mut, fn_sec_idx);
        let new_entries = collect_unique_site_entries(&col_sites, pass.note_catalog);
        let added_queue = build_note_queue(&new_entries, true, pass, col_w, &page_info, outputs)?;
        overflow_queue.extend(added_queue);
        if overflow_queue.is_empty() {
            if was_warm_inherited && clear_single_col_fn_state(next_fn_neg, key) {
                needs_reflow = true;
            }
            continue;
        }
        let col_body_bottom = ap_mut
            .col_blocks
            .get(col_idx)
            .map_or(eff_top, |blks| {
                blks.iter().map(|b| b.rect().y1).fold(eff_top, f64::max)
            });
        let endnotes_bottom = ap_mut
            .endnotes
            .iter()
            .map(|b| b.rect().y1)
            .fold(eff_top, f64::max);
        let occupied_bottom = col_body_bottom.max(endnotes_bottom);
        let existing_reserve = pass
            .fn_negotiation
            .col_reserves_pt
            .get(&key)
            .copied()
            .unwrap_or(0.0);

        if place_footnote_area_for_target(
            FnAreaTarget {
                key,
                p_idx,
                was_warm_inherited,
                had_overflow_in,
                sites: &col_sites,
                x0: col_x0,
                width: col_w,
                occupied_bottom,
                existing_reserve,
                fn_pos: fn_props.pos,
                page_info: &page_info,
            },
            ap_mut,
            pass,
            overflow_queue,
            FnKeyMapsMut {
                reserves: &mut next_fn_neg.col_reserves_pt,
                max_body_y: &mut next_fn_neg.col_max_body_y_pt,
            },
            outputs,
            hooks,
        )? {
            needs_reflow = true;
        }
    }
    Ok(needs_reflow)
}

#[derive(Clone, Copy)]
struct FnEvictionBounds {
    eff_top: f64,
    raw_bottom: f64,
    line_y0: f64,
}

fn apply_warm_or_fresh_key_eviction<K: Ord + Copy>(
    key: K,
    was_warm_inherited: bool,
    bounds: FnEvictionBounds,
    maps: FnKeyMapsMut<'_, K>,
) -> bool {
    if was_warm_inherited {
        let removed_res = maps.reserves.remove(&key).is_some();
        let prev_cap = maps.max_body_y.get(&key).copied();
        let new_cap = (bounds.line_y0 - 0.5).max(bounds.eff_top);
        maps.max_body_y.insert(key, new_cap);
        return removed_res || prev_cap.is_none_or(|c| (new_cap - c).abs() > 0.5);
    }
    let prev_cap = maps
        .max_body_y
        .get(&key)
        .copied()
        .unwrap_or(bounds.raw_bottom);
    let new_cap = (bounds.line_y0 - 0.5).max(bounds.eff_top).min(prev_cap);
    if new_cap < prev_cap - 0.5 {
        maps.max_body_y.insert(key, new_cap);
        return true;
    }
    false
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

fn update_key_fn_reserve<K: Ord + Copy>(
    key: K,
    u: &FnReserveUpdate,
    maps: FnKeyMapsMut<'_, K>,
) -> bool {
    if !u.was_warm_inherited {
        let mut reflow = false;
        if u.desired_reserve > u.existing_reserve + 0.5
            && u.occupied_bottom > u.raw_bottom - u.desired_reserve + 0.5
        {
            maps.reserves.insert(key, u.desired_reserve);
            reflow = true;
        }
        if u.actual_reserve > 0.0 {
            maps.reserves
                .entry(key)
                .and_modify(|v| *v = (*v).max(u.actual_reserve))
                .or_insert(u.actual_reserve);
        }
        return reflow;
    }
    let removed_cap = maps.max_body_y.remove(&key).is_some();
    let body_needs_desired = u.desired_reserve > u.actual_reserve + 0.5
        && u.occupied_bottom > u.raw_bottom - u.desired_reserve + 0.5;
    let fresh_need = if body_needs_desired {
        u.desired_reserve
    } else {
        u.actual_reserve
    };
    if fresh_need > u.existing_reserve + 0.5 {
        maps.reserves.insert(key, fresh_need);
        return removed_cap || u.occupied_bottom > u.raw_bottom - fresh_need + 0.5;
    }
    let shrank =
        fresh_need + 1e-4 < u.existing_reserve || (fresh_need == 0.0 && u.existing_reserve > 0.0);
    if shrank || removed_cap {
        maps.reserves.remove(&key);
        return true;
    }
    if u.actual_reserve > 0.0 {
        maps.reserves
            .entry(key)
            .and_modify(|v| *v = (*v).max(u.actual_reserve))
            .or_insert(u.actual_reserve);
    }
    false
}

pub(crate) struct FieldShiftCheck<'a> {
    pub(crate) prev: &'a FieldSettlementState,
    pub(crate) curr: &'a FieldSettlementState,
    pub(crate) prev_sec_counts: &'a BTreeMap<usize, usize>,
    pub(crate) curr_sec_counts: &'a BTreeMap<usize, usize>,
    pub(crate) prev_hf_sig: &'a [(u64, u64)],
    pub(crate) curr_hf_sig: &'a [(u64, u64)],
}

pub(crate) fn should_reconcile_fn_after_field_shift(
    pass_idx: usize,
    c: &FieldShiftCheck<'_>,
) -> bool {
    if pass_idx >= 4 {
        return false;
    }
    c.prev.toc_entries != c.curr.toc_entries
        || c.prev.caption_entries != c.curr.caption_entries
        || c.prev.bookmarks != c.curr.bookmarks
        || c.prev.index_entries != c.curr.index_entries
        || c.prev.ta_entries != c.curr.ta_entries
        || c.prev.set_variables != c.curr.set_variables
        || c.prev.cited_tags != c.curr.cited_tags
        || c.prev.style_occurrences != c.curr.style_occurrences
        || c.prev.style_number_occurrences != c.curr.style_number_occurrences
        || c.prev.total_pages != c.curr.total_pages
        || (!c.prev_sec_counts.is_empty() && c.prev_sec_counts != c.curr_sec_counts)
        || (!c.prev_hf_sig.is_empty() && c.prev_hf_sig != c.curr_hf_sig)
}

fn clear_page_span_fn_state(next_fn_neg: &mut FootnoteNegotiationState, p_idx: usize) -> bool {
    let removed_res = next_fn_neg.page_reserves_pt.remove(&p_idx).is_some();
    let removed_cap = next_fn_neg.page_max_body_y_pt.remove(&p_idx).is_some();
    removed_res || removed_cap
}

fn clear_single_col_fn_state(
    next_fn_neg: &mut FootnoteNegotiationState,
    key: (usize, usize),
) -> bool {
    let removed_res = next_fn_neg.col_reserves_pt.remove(&key).is_some();
    let removed_cap = next_fn_neg.col_max_body_y_pt.remove(&key).is_some();
    removed_res || removed_cap
}

fn clear_col_fn_state_for_page(
    next_fn_neg: &mut FootnoteNegotiationState,
    p_idx: usize,
    min_col_idx: usize,
) -> bool {
    let col_res_before = next_fn_neg.col_reserves_pt.len();
    next_fn_neg
        .col_reserves_pt
        .retain(|&(p, col), _| p != p_idx || col < min_col_idx);
    let col_cap_before = next_fn_neg.col_max_body_y_pt.len();
    next_fn_neg
        .col_max_body_y_pt
        .retain(|&(p, col), _| p != p_idx || col < min_col_idx);
    next_fn_neg.col_reserves_pt.len() < col_res_before
        || next_fn_neg.col_max_body_y_pt.len() < col_cap_before
}

fn clear_warm_page_fn_state(next_fn_neg: &mut FootnoteNegotiationState, p_idx: usize) -> bool {
    let span_cleared = clear_page_span_fn_state(next_fn_neg, p_idx);
    let col_cleared = clear_col_fn_state_for_page(next_fn_neg, p_idx, 0);
    span_cleared || col_cleared
}

fn prune_stale_warm_fn_pages(next_fn_neg: &mut FootnoteNegotiationState, body_page_count: usize) {
    next_fn_neg
        .warm_inherited_pages
        .retain(|&p| p < body_page_count);
    next_fn_neg
        .page_reserves_pt
        .retain(|&p, _| p < body_page_count);
    next_fn_neg
        .page_max_body_y_pt
        .retain(|&p, _| p < body_page_count);
    next_fn_neg
        .col_reserves_pt
        .retain(|&(p, _), _| p < body_page_count);
    next_fn_neg
        .col_max_body_y_pt
        .retain(|&(p, _), _| p < body_page_count);
}

fn compute_continuous_sheet_height(ap: &ActiveColumnPage) -> f64 {
    let (content_max_y, _) = continuous_content_bottom(ap);
    let max_y = content_max_y.max(ap.raw_eff_top_pt + 18.0);
    (max_y + ap.raw_spec.margin_bottom_pt).max(MIN_CONTINUOUS_SHEET_HEIGHT_PT)
}

fn settle_chapter_page_numbers(
    settlement: &mut FieldSettlementState,
    page_fmt_map: &BTreeMap<usize, (String, Option<String>)>,
) {
    for info in settlement.paragraph_pages.values_mut() {
        if let Some((fmt, prefix)) = page_fmt_map.get(&info.page_index) {
            info.formatted_page_number = fmt.clone();
            info.chapter_prefix = prefix.clone();
        }
    }
    for bm in settlement.bookmarks.values_mut() {
        if let Some((fmt, _)) = page_fmt_map.get(&bm.page_index) {
            bm.display_page_number = fmt.clone();
        }
        if let Some((fmt, _)) = page_fmt_map.get(&bm.end_page_index) {
            bm.end_display_page_number = fmt.clone();
        }
    }
    for entry in &mut settlement.toc_entries {
        if let Some((fmt, _)) = page_fmt_map.get(&entry.page_index) {
            entry.page_number = fmt.clone();
        }
    }
    for cap in &mut settlement.caption_entries {
        if let Some((fmt, _)) = page_fmt_map.get(&cap.page_index) {
            cap.page_number = fmt.clone();
        }
    }
    for idx_entry in &mut settlement.index_entries {
        if let Some((fmt, _)) = page_fmt_map.get(&idx_entry.page_index) {
            idx_entry.page_number = fmt.clone();
        }
    }
    for ta_entry in &mut settlement.ta_entries {
        if let Some((fmt, _)) = page_fmt_map.get(&ta_entry.page_index) {
            ta_entry.page_number = fmt.clone();
        }
    }
}

fn finalize_pages_hf_and_borders(
    pass: &mut LayoutPassContext<'_>,
    mut pages_in_prog: Vec<ActiveColumnPage>,
    settlement: &mut FieldSettlementState,
    fn_outcome: FootnotePassOutcome,
    mut final_out: PassFinalizeOutputs,
    mut hooks: Option<&mut crate::incremental::IncrementalRunHooks<'_>>,
) -> Result<LayoutPassResult, LayoutError> {
    let is_continuous = is_continuous_stream_mode(pass.read.options.view_mode);
    let proof_chunks = &mut final_out.proof_chunks;
    let mut section_page_counts: BTreeMap<usize, usize> = BTreeMap::new();
    for ap in &pages_in_prog {
        *section_page_counts.entry(ap.section_index).or_insert(0) += 1;
    }
    settlement.total_pages = pages_in_prog.len();
    for info in settlement.paragraph_pages.values_mut() {
        info.section_page_count = section_page_counts
            .get(&info.section_index)
            .copied()
            .unwrap_or(1);
    }

    let mut hf_heights_sig = Vec::with_capacity(pages_in_prog.len());
    let mut pages: Vec<Arc<PageLayout>> = Vec::with_capacity(pages_in_prog.len());
    let mut emitted_static_hf = BTreeSet::new();
    let mut spliced_invalidated = hooks.as_deref().is_some_and(|h| h.spliced_invalidated());
    let any_line_numbering = pass
        .section_specs
        .iter()
        .any(|s| s.line_numbering.is_some());
    let suppressed_para_ids = collect_suppressed_line_para_ids(pass.sections, pass.section_specs);
    let ln_style = if any_line_numbering {
        resolve_line_number_font(pass.read.cascade)
    } else {
        (Arc::from("Calibri"), 9.0)
    };
    let mut ln_state = LineNumberCounterState::default();
    let comments_by_id: BTreeMap<String, rocx_store::CommentSummary> = if pass.read.options.markup_mode
        == MarkupViewMode::AllMarkup
        && pass.read.options.markup_filter.show_comments
        && !pass.read.markup_catalog.comment_authors.is_empty()
    {
        rocx_store::list_comments(pass.read.pkg)
            .into_iter()
            .map(|c| (c.id.clone(), c))
            .collect()
    } else {
        BTreeMap::new()
    };

    let doc_prot = read_document_protection(pass.read.pkg);
    let doc_forms_enforced =
        doc_prot.enforced && doc_prot.edit == DocumentProtectionEdit::Forms;
    let mut page_chapter_prefixes: BTreeMap<usize, Option<String>> = BTreeMap::new();
    if pass
        .section_specs
        .iter()
        .any(|s| s.pg_num_chap_style.is_some())
    {
        let mut page_fmt_map: BTreeMap<usize, (String, Option<String>)> = BTreeMap::new();
        for ap in &mut pages_in_prog {
            let (formatted, prefix) = format_page_number_with_chapter(
                ap.display_page_number,
                &ap.raw_spec,
                ap.page_index,
                settlement,
                &pass.read.style_meta.aliases,
            );
            ap.formatted_page_number = Arc::from(formatted.as_str());
            page_chapter_prefixes.insert(ap.page_index, prefix.clone());
            page_fmt_map.insert(ap.page_index, (formatted, prefix));
        }
        settle_chapter_page_numbers(settlement, &page_fmt_map);
    }

    for (p_idx, mut ap) in pages_in_prog.drain(..).enumerate() {
        let sec_count = section_page_counts
            .get(&ap.section_index)
            .copied()
            .unwrap_or(1);
        let entry_ln_state = if !any_line_numbering {
            LineNumberCounterState::default()
        } else if ap.is_blank_filler {
            ln_state
        } else {
            let (enter_sec_idx, enter_sec_spec) =
                entering_section_for_page(&ap, pass.section_specs);
            effective_counter_entering_page(ln_state, enter_sec_idx, enter_sec_spec)
        };
        if let Some(h) = hooks.as_deref_mut()
            && let Some(reused) = h.try_finalize_spliced_page(
                p_idx,
                &ap,
                &crate::incremental::SplicedPageFinalizeCtx {
                    sec_count,
                    entry_ln_state,
                    settlement,
                    section_page_counts: &section_page_counts,
                    next_note_marks: &fn_outcome.next_note_marks,
                },
            )
        {
            ln_state = reused.exit_line_counter;
            hf_heights_sig.push(reused.hf_sig);
            pages.push(reused.page);
            continue;
        } else if let Some(h) = hooks.as_deref_mut()
            && h.spliced_page(p_idx).is_some()
        {
            h.mark_spliced_page_invalidated(p_idx);
            spliced_invalidated = true;
        }

        let page_info = ParagraphPageInfo {
            page_index: ap.page_index,
            display_page_number: ap.display_page_number,
            formatted_page_number: ap.formatted_page_number.to_string(),
            section_index: ap.section_index,
            section_page_count: sec_count,
            page_number_format: ap.raw_spec.pg_num_fmt,
            chapter_prefix: page_chapter_prefixes.get(&ap.page_index).cloned().flatten(),
        };
        let chunks_before = proof_chunks.len();
        let mut hf_proof = HfProofSink {
            chunks: proof_chunks,
            emitted_static: &mut emitted_static_hf,
        };
        let hf_out = resolve_page_header_footer(
            ResolvePageHfArgs {
                catalog: pass.hf_catalog,
                cache: crate::header_footer::HfCacheAccess::Mutable(pass.hf_cache),
                section_index: ap.section_index,
                spec: &ap.raw_spec,
                section_page_index: ap.section_page_index,
                page_info: &page_info,
                settlement,
                is_pass_two: true,
                is_blank_filler: ap.is_blank_filler,
            },
            pass.read,
            Some(&mut hf_proof),
        )?;
        let top_q = (hf_out.effective_top_pt * 100.0).round() as u64;
        let bot_q = (hf_out.effective_bottom_pt * 100.0).round() as u64;
        hf_heights_sig.push((top_q, bot_q));
        if let Some(h) = hooks.as_deref_mut() {
            h.record_page_hf(p_idx, (top_q, bot_q), &proof_chunks[chunks_before..]);
        }

        let body_bottom_limit = ap
            .footnotes
            .first()
            .map_or(hf_out.effective_bottom_pt, |b| {
                b.rect().y0.min(hf_out.effective_bottom_pt)
            });
        if ap.committed_bands.is_empty() && !ap.is_blank_filler {
            apply_band_vertical_alignment(
                &mut ap.col_blocks,
                ap.raw_spec.v_align,
                hf_out.effective_top_pt,
                body_bottom_limit,
            );
        }

        let sheet_height_pt = if is_continuous {
            compute_continuous_sheet_height(&ap)
        } else {
            ap.spec.height_pt
        };
        let eff_bottom_pt = if is_continuous {
            (sheet_height_pt - ap.raw_spec.margin_bottom_pt).max(hf_out.effective_top_pt + 18.0)
        } else {
            hf_out.effective_bottom_pt
        };
        let content_rect = Rect::new(
            hf_out.margin_left_pt,
            hf_out.effective_top_pt,
            (ap.spec.width_pt - hf_out.margin_right_pt).max(hf_out.margin_left_pt + 18.0),
            eff_bottom_pt.max(hf_out.effective_top_pt + 18.0),
        );

        let mut all_columns = Vec::new();
        let mut all_col_seps = Vec::new();
        let mut col_sections = Vec::new();

        for band in ap.committed_bands {
            let mut band_cols = Vec::with_capacity(band.spec.columns.len());
            for (c_idx, col_spec) in band.spec.columns.iter().enumerate() {
                let cx0 = band.spec.margin_left_pt + col_spec.x_offset_pt;
                let cx1 = cx0 + col_spec.width_pt;
                let blocks = band.col_blocks.get(c_idx).cloned().unwrap_or_default();
                band_cols.push(SectionColumnBox {
                    column_index: c_idx,
                    rect: Rect::new(
                        cx0,
                        band.top_y_pt,
                        cx1,
                        band.max_bottom_pt.max(band.top_y_pt),
                    ),
                    blocks: Arc::from(blocks),
                });
                col_sections.push(
                    band.col_section_indices
                        .get(c_idx)
                        .copied()
                        .unwrap_or(band.section_index),
                );
            }
            all_col_seps.extend(emit_column_separators(
                &band.spec,
                &band_cols,
                band.top_y_pt,
            ));
            all_columns.extend(band_cols);
        }

        let mut tail_cols = Vec::with_capacity(ap.spec.columns.len());
        for (c_idx, col_spec) in ap.spec.columns.iter().enumerate() {
            let cx0 = ap.spec.margin_left_pt + col_spec.x_offset_pt;
            let cx1 = cx0 + col_spec.width_pt;
            let blocks = ap.col_blocks.get(c_idx).cloned().unwrap_or_default();
            tail_cols.push(SectionColumnBox {
                column_index: c_idx,
                rect: Rect::new(
                    cx0,
                    ap.band_top_pt,
                    cx1,
                    content_rect.y1.max(ap.band_top_pt),
                ),
                blocks: Arc::from(blocks),
            });
            col_sections.push(
                ap.col_section_indices
                    .get(c_idx)
                    .copied()
                    .unwrap_or(ap.section_index),
            );
        }
        all_col_seps.extend(emit_column_separators(&ap.spec, &tail_cols, ap.band_top_pt));
        all_columns.extend(tail_cols);

        let line_numbers = if any_line_numbering && !ap.is_blank_filler {
            collect_columns_line_numbers(
                &mut ln_state,
                &all_columns,
                &col_sections,
                &LineNumberPassCfg {
                    section_specs: pass.section_specs,
                    suppressed: &suppressed_para_ids,
                    page_width_pt: ap.spec.width_pt,
                    font_family: &ln_style.0,
                    font_size_pt: ln_style.1,
                    measurer: pass.read.measurer,
                },
            )
        } else {
            Vec::new()
        };
        if let Some(h) = hooks.as_deref_mut() {
            let exit_ln_state = if any_line_numbering {
                ln_state
            } else {
                LineNumberCounterState::default()
            };
            h.record_page_ln_state(p_idx, entry_ln_state, exit_ln_state);
        }

        let page_borders = if ap.is_blank_filler || is_continuous {
            Vec::new()
        } else {
            emit_page_borders(
                &ap.raw_spec,
                content_rect,
                ap.section_page_index,
                ap.display_page_number,
            )
        };
        let page_borders_in_front = ap
            .raw_spec
            .page_borders
            .as_ref()
            .is_none_or(|pb| pb.z_order == PageBordersZOrder::Front);

        let mut combined_anchors = hf_out.watermark_anchors;
        combined_anchors.extend(ap.floating_anchors);

        let paper_tray_id = ap.raw_spec.paper_src.and_then(|ps| {
            if ap.section_page_index == 0 {
                ps.first_page_tray
            } else {
                ps.other_pages_tray
            }
        });
        let forms_protected = doc_forms_enforced && ap.raw_spec.form_prot != Some(false);

        let mut page = PageLayout {
            page_index: ap.page_index,
            display_page_number: ap.display_page_number,
            formatted_page_number: ap.formatted_page_number,
            section_index: ap.section_index,
            section_page_index: ap.section_page_index,
            section_page_count: sec_count,
            width_pt: ap.spec.width_pt,
            height_pt: sheet_height_pt,
            content_rect,
            is_blank_filler: ap.is_blank_filler,
            columns: Arc::from(all_columns),
            column_separators: Arc::from(all_col_seps),
            headers: Arc::from(hf_out.headers),
            footers: Arc::from(hf_out.footers),
            watermarks: Arc::from(hf_out.watermarks),
            footnotes: Arc::from(ap.footnotes),
            endnotes: Arc::from(ap.endnotes),
            note_separators: Arc::from(ap.note_separators),
            note_separator_blocks: Arc::from(ap.note_separator_blocks),
            page_borders: Arc::from(page_borders),
            page_borders_in_front,
            paper_tray_id,
            forms_protected,
            floating_anchors: Arc::from(combined_anchors),
            comment_highlights: Vec::new(),
            comment_anchors: Vec::new(),
            comment_balloons: Vec::new(),
            author_colors: BTreeMap::new(),
            line_numbers: Arc::from(line_numbers),
            text_direction: ap.spec.text_direction,
        };
        populate_page_markup(
            &mut page,
            pass.read.options.markup_mode,
            pass.read.options.markup_filter.show_comments,
            pass.read.markup_catalog,
            &final_out.comment_spans,
            &hf_out.comment_spans,
        );
        populate_page_comment_balloons(
            &mut page,
            pass.read.options.markup_mode,
            pass.read.markup_catalog,
            &comments_by_id,
            pass.read.measurer,
        );
        pages.push(Arc::new(page));
    }

    settle_linked_textboxes_in_pages(pass, &mut pages)?;

    Ok(LayoutPassResult {
        pages,
        settlement: settlement.clone(),
        proof_chunks: final_out.proof_chunks,
        section_page_counts,
        next_note_marks: fn_outcome.next_note_marks,
        next_fn_negotiation: fn_outcome.next_fn_negotiation,
        needs_note_reflow: fn_outcome.needs_note_reflow,
        hf_heights_sig,
        spliced_invalidated,
    })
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

pub(crate) fn collect_suppressed_line_para_ids(
    sections: &[PrewalkedSection],
    specs: &[SectionSpec],
) -> BTreeSet<NodeId> {
    if specs.iter().all(|s| s.line_numbering.is_none()) {
        return BTreeSet::new();
    }
    let mut out = BTreeSet::new();
    for sec in sections {
        for blk in &sec.blocks {
            if let PrewalkedBlock::Paragraph(p) = blk
                && p.para_style.suppress_line_numbers()
            {
                out.insert(p.story.element.id);
            }
        }
    }
    out
}

fn resolve_line_number_font(cascade: &StyleCascade) -> (Arc<str>, f32) {
    if let Some(style) = cascade.resolve_line_number_character_style() {
        return (
            style.font_family.unwrap_or_else(|| Arc::from("Calibri")),
            style.font_size_pt.max(1.0),
        );
    }
    let def = cascade.doc_defaults_run_style();
    (
        def.font_family
            .clone()
            .unwrap_or_else(|| Arc::from("Calibri")),
        9.0,
    )
}

fn entering_section_for_page<'a>(
    ap: &'a ActiveColumnPage,
    section_specs: &'a [SectionSpec],
) -> (usize, &'a SectionSpec) {
    if let Some(first_band) = ap.committed_bands.first() {
        let sec_idx = first_band
            .col_section_indices
            .first()
            .copied()
            .unwrap_or(first_band.section_index);
        return (
            sec_idx,
            section_specs.get(sec_idx).unwrap_or(&first_band.spec),
        );
    }
    let sec_idx = ap
        .col_section_indices
        .first()
        .copied()
        .unwrap_or(ap.section_index);
    (sec_idx, section_specs.get(sec_idx).unwrap_or(&ap.raw_spec))
}

pub(crate) fn effective_counter_entering_page(
    state: LineNumberCounterState,
    page_sec_idx: usize,
    page_sec_spec: &SectionSpec,
) -> LineNumberCounterState {
    let Some(ln) = page_sec_spec.line_numbering else {
        return LineNumberCounterState {
            next_num: 0,
            has_active_run: false,
            last_sec_idx: Some(page_sec_idx),
        };
    };
    let next_num = if state.last_sec_idx != Some(page_sec_idx) {
        match ln.restart {
            LineNumberRestart::NewPage | LineNumberRestart::NewSection => ln.start,
            LineNumberRestart::Continuous => {
                if state.has_active_run {
                    state.next_num
                } else {
                    ln.start
                }
            }
        }
    } else if ln.restart == LineNumberRestart::NewPage {
        ln.start
    } else {
        state.next_num
    };
    LineNumberCounterState {
        next_num,
        has_active_run: true,
        last_sec_idx: Some(page_sec_idx),
    }
}

fn enter_column_section(
    state: &mut LineNumberCounterState,
    page_seen_secs: &mut BTreeSet<usize>,
    sec_idx: usize,
    sec_spec: &SectionSpec,
) {
    let first_on_page = page_seen_secs.insert(sec_idx);
    let Some(ln) = sec_spec.line_numbering else {
        state.has_active_run = false;
        state.last_sec_idx = Some(sec_idx);
        return;
    };
    if state.last_sec_idx != Some(sec_idx) {
        state.next_num = match ln.restart {
            LineNumberRestart::NewPage | LineNumberRestart::NewSection => ln.start,
            LineNumberRestart::Continuous => {
                if state.has_active_run {
                    state.next_num
                } else {
                    ln.start
                }
            }
        };
        state.has_active_run = true;
        state.last_sec_idx = Some(sec_idx);
    } else if first_on_page && ln.restart == LineNumberRestart::NewPage {
        state.next_num = ln.start;
        state.has_active_run = true;
    }
}

fn measure_line_number_width(
    text: &str,
    font_family: &str,
    font_size_pt: f32,
    measurer: &dyn TextMeasurer,
) -> f64 {
    let spec = FontFallbackSpec {
        ascii: Some(font_family),
        h_ansi: Some(font_family),
        east_asia: None,
        cs: None,
        hint: None,
    };
    let opts = ShapingOptions {
        font_size_pt: f64::from(font_size_pt),
        ..ShapingOptions::default()
    };
    if let Ok(shaped) = measurer.shape_text(text, &spec, false, Script::Latin, &opts) {
        shaped.width_pt.max(0.0)
    } else {
        text.len() as f64 * f64::from(font_size_pt) * 0.55
    }
}

fn compute_line_number_x_pt(
    col_rect: Rect,
    page_width_pt: f64,
    is_rtl_sec: bool,
    distance_twips: Option<i32>,
    label_w: f64,
) -> f64 {
    let distance_pt = distance_twips
        .map_or(18.0, |tw| f64::from(tw) / 20.0)
        .max(0.0);
    if is_rtl_sec {
        let max_left = (page_width_pt - 4.0 - label_w).max(4.0);
        (col_rect.x1 + distance_pt).clamp(4.0, max_left)
    } else {
        let anchor_x = (col_rect.x0 - distance_pt).max(4.0);
        (anchor_x - label_w).max(4.0)
    }
}

fn emit_single_line_number(
    num: u32,
    baseline_y_pt: f64,
    col_rect: Rect,
    sec_spec: &SectionSpec,
    ln: LineNumberingSpec,
    cfg: &LineNumberPassCfg<'_>,
    out: &mut Vec<PositionedLineNumber>,
) {
    if ln.count_by > 1 && !num.is_multiple_of(u32::from(ln.count_by)) {
        return;
    }
    let text: Arc<str> = Arc::from(num.to_string());
    let label_w = measure_line_number_width(&text, cfg.font_family, cfg.font_size_pt, cfg.measurer);
    let x_pt = compute_line_number_x_pt(
        col_rect,
        cfg.page_width_pt,
        sec_spec.bidi,
        ln.distance_twips,
        label_w,
    );
    out.push(PositionedLineNumber {
        number: num,
        text,
        x_pt,
        baseline_y_pt,
        font_family: Arc::clone(cfg.font_family),
        font_size_pt: cfg.font_size_pt,
    });
}

fn process_col_blocks_line_numbers(
    state: &mut LineNumberCounterState,
    blocks: &[BlockBox],
    col_rect: Rect,
    sec_spec: &SectionSpec,
    cfg: Option<&LineNumberPassCfg<'_>>,
    suppressed: &BTreeSet<NodeId>,
    out: &mut Vec<PositionedLineNumber>,
) {
    let Some(ln) = sec_spec.line_numbering else {
        return;
    };
    for block in blocks {
        let BlockBox::Paragraph(para) = block else {
            continue;
        };
        if suppressed.contains(&para.paragraph_id) {
            continue;
        }
        if !para.lines.is_empty() {
            for line in para.lines.iter() {
                let num = state.next_num;
                state.next_num = state.next_num.saturating_add(1);
                if let Some(c) = cfg {
                    emit_single_line_number(
                        num,
                        line.baseline_y_pt,
                        col_rect,
                        sec_spec,
                        ln,
                        c,
                        out,
                    );
                }
            }
        } else if para.utf16_len == 0 && para.empty_line_height_pt > 0.0 {
            let num = state.next_num;
            state.next_num = state.next_num.saturating_add(1);
            if let Some(c) = cfg {
                emit_single_line_number(
                    num,
                    para.empty_baseline_y_pt,
                    col_rect,
                    sec_spec,
                    ln,
                    c,
                    out,
                );
            }
        }
    }
}

fn collect_columns_line_numbers(
    state: &mut LineNumberCounterState,
    columns: &[SectionColumnBox],
    col_sections: &[usize],
    cfg: &LineNumberPassCfg<'_>,
) -> Vec<PositionedLineNumber> {
    let mut page_seen_secs = BTreeSet::new();
    let mut out = Vec::new();
    for (col, &sec_idx) in columns.iter().zip(col_sections.iter()) {
        let Some(sec_spec) = cfg.section_specs.get(sec_idx) else {
            continue;
        };
        enter_column_section(state, &mut page_seen_secs, sec_idx, sec_spec);
        process_col_blocks_line_numbers(
            state,
            &col.blocks,
            col.rect,
            sec_spec,
            Some(cfg),
            cfg.suppressed,
            &mut out,
        );
    }
    out
}

pub(crate) fn advance_active_page_line_counter(
    state: &mut LineNumberCounterState,
    ap: &ActiveColumnPage,
    section_specs: &[SectionSpec],
    suppressed: &BTreeSet<NodeId>,
) {
    if ap.is_blank_filler {
        return;
    }
    let mut page_seen_secs = BTreeSet::new();
    let mut scratch = Vec::new();
    for band in &ap.committed_bands {
        for (c_idx, blocks) in band.col_blocks.iter().enumerate() {
            let sec_idx = band
                .col_section_indices
                .get(c_idx)
                .copied()
                .unwrap_or(band.section_index);
            if let Some(sec_spec) = section_specs.get(sec_idx) {
                enter_column_section(state, &mut page_seen_secs, sec_idx, sec_spec);
                process_col_blocks_line_numbers(
                    state,
                    blocks,
                    Rect::ZERO,
                    sec_spec,
                    None,
                    suppressed,
                    &mut scratch,
                );
            }
        }
    }
    for (c_idx, blocks) in ap.col_blocks.iter().enumerate() {
        let sec_idx = ap
            .col_section_indices
            .get(c_idx)
            .copied()
            .unwrap_or(ap.section_index);
        if let Some(sec_spec) = section_specs.get(sec_idx) {
            enter_column_section(state, &mut page_seen_secs, sec_idx, sec_spec);
            process_col_blocks_line_numbers(
                state,
                blocks,
                Rect::ZERO,
                sec_spec,
                None,
                suppressed,
                &mut scratch,
            );
        }
    }
}

struct CommentCollectOut {
    highlights: Vec<PositionedCommentHighlight>,
    anchors: Vec<PageCommentAnchor>,
    seen_anchors: BTreeSet<String>,
}

fn populate_page_markup(
    page: &mut PageLayout,
    mode: MarkupViewMode,
    show_comments: bool,
    catalog: &MarkupCatalog,
    body_spans: &BTreeMap<(PartId, NodeId), Vec<ParaCommentSpan>>,
    hf_spans: &[((PartId, NodeId), Vec<ParaCommentSpan>)],
) {
    if !matches!(
        mode,
        MarkupViewMode::AllMarkup | MarkupViewMode::SimpleMarkup
    ) {
        return;
    }
    page.author_colors = catalog.author_colors.clone();
    if !show_comments || catalog.comment_authors.is_empty() {
        return;
    }
    let mut out = CommentCollectOut {
        highlights: Vec::new(),
        anchors: Vec::new(),
        seen_anchors: BTreeSet::new(),
    };
    for col in page.columns.iter() {
        collect_blocks_comments(&col.blocks, body_spans, hf_spans, 0, &mut out);
    }
    collect_blocks_comments(&page.footnotes, body_spans, hf_spans, 0, &mut out);
    collect_blocks_comments(&page.endnotes, body_spans, hf_spans, 0, &mut out);
    for hdr in page.headers.iter() {
        collect_blocks_comments(&hdr.blocks, body_spans, hf_spans, 0, &mut out);
    }
    for ftr in page.footers.iter() {
        collect_blocks_comments(&ftr.blocks, body_spans, hf_spans, 0, &mut out);
    }
    for anchor in page.floating_anchors.iter() {
        if let Some(ref db) = anchor.drawing {
            collect_blocks_comments(&db.textbox_blocks, body_spans, hf_spans, 0, &mut out);
        }
    }
    page.comment_highlights = out.highlights;
    page.comment_anchors = out.anchors;
}

const BALLOON_FONT_SIZE_PT: f32 = 7.5;
const BALLOON_LINE_STEP_PT: f64 = 9.5;
const BALLOON_PARA_GAP_PT: f64 = 3.0;
const BALLOON_TEXT_WRAP_PT: f64 = 112.0;
const BALLOON_MAX_PARAGRAPHS: usize = 24;
const BALLOON_MAX_LINES: usize = 32;

fn populate_page_comment_balloons(
    page: &mut PageLayout,
    mode: MarkupViewMode,
    catalog: &MarkupCatalog,
    comments_by_id: &BTreeMap<String, rocx_store::CommentSummary>,
    measurer: &dyn TextMeasurer,
) {
    if mode != MarkupViewMode::AllMarkup
        || page.comment_anchors.is_empty()
        || comments_by_id.is_empty()
    {
        return;
    }
    let mut balloons = Vec::with_capacity(page.comment_anchors.len());
    for anchor in &page.comment_anchors {
        let Some(summary) = comments_by_id.get(&anchor.comment_id) else {
            continue;
        };
        let author = if summary.author.trim().is_empty() {
            catalog
                .comment_authors
                .get(&anchor.comment_id)
                .cloned()
                .unwrap_or_else(|| "Reviewer".to_owned())
        } else {
            summary.author.clone()
        };
        let author_color = catalog
            .author_colors
            .get(&author)
            .copied()
            .unwrap_or(rocx_contracts::AuthorColorIndex(0));
        let anchor_x_pt = page
            .comment_highlights
            .iter()
            .filter(|hl| hl.comment_id == anchor.comment_id)
            .map(|hl| hl.x_pt + hl.width_pt)
            .max_by(|a, b| a.total_cmp(b))
            .unwrap_or(page.content_rect.x1);
        let tag = summary
            .initials
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or(author.as_str());
        let header_line = format!("Commented [{tag}]:");
        let (runs, content_height_pt) = shape_comment_balloon_runs(
            measurer,
            &anchor.part_id,
            &header_line,
            summary,
            BALLOON_TEXT_WRAP_PT,
        );
        balloons.push(crate::model::CommentBalloonBox {
            comment_id: anchor.comment_id.clone(),
            author,
            author_color,
            anchor_x_pt,
            anchor_y_pt: anchor.anchor_y_pt,
            content_height_pt,
            runs,
        });
    }
    page.comment_balloons = balloons;
}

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

fn shape_balloon_text(
    measurer: &dyn TextMeasurer,
    text: &str,
    font_size_pt: f64,
    style: &rocx_store::CommentRunStyle,
) -> Option<rocx_fonts::ShapedRun> {
    let family = style.font_family.as_deref().unwrap_or("Calibri");
    let spec = FontFallbackSpec {
        ascii: Some(family),
        h_ansi: Some(family),
        east_asia: None,
        cs: Some(family),
        hint: None,
    };
    let opts = ShapingOptions {
        font_size_pt,
        char_scale_pct: 100.0,
        tracking_pt: 0.0,
        optional_ligatures: false,
        kerning_min_pt: None,
        bold: style.bold,
        italic: style.italic,
        small_caps: false,
        ..ShapingOptions::default()
    };
    measurer
        .shape_text(text, &spec, false, Script::Common, &opts)
        .ok()
}

fn parse_balloon_rgb(hex: Option<&str>, fallback: RgbColor) -> RgbColor {
    let Some(raw) = hex.map(|s| s.trim().trim_start_matches('#')) else {
        return fallback;
    };
    if raw.len() != 6 {
        return fallback;
    }
    let (Ok(r), Ok(g), Ok(b)) = (
        u8::from_str_radix(&raw[0..2], 16),
        u8::from_str_radix(&raw[2..4], 16),
        u8::from_str_radix(&raw[4..6], 16),
    ) else {
        return fallback;
    };
    RgbColor::new(r, g, b)
}

fn tokenize_balloon_text(text: &str) -> Vec<(&str, bool)> {
    let mut out = Vec::new();
    let mut start = None;
    let mut cur_ws = false;
    for (idx, ch) in text.char_indices() {
        let is_ws = ch.is_whitespace();
        match start {
            None => {
                start = Some(idx);
                cur_ws = is_ws;
            }
            Some(s) if is_ws != cur_ws => {
                out.push((&text[s..idx], cur_ws));
                start = Some(idx);
                cur_ws = is_ws;
            }
            Some(_) => {}
        }
    }
    if let Some(s) = start {
        out.push((&text[s..], cur_ws));
    }
    out
}

fn append_balloon_piece(cur_line: &mut Vec<BalloonPiece>, piece: BalloonPiece) {
    if let Some(prev) = cur_line.last_mut()
        && prev.style == piece.style
        && prev.hyperlink_target == piece.hyperlink_target
        && prev.is_link == piece.is_link
    {
        prev.text.push_str(&piece.text);
        return;
    }
    cur_line.push(piece);
}

fn measure_balloon_token(
    measurer: &dyn TextMeasurer,
    text: &str,
    style: &rocx_store::CommentRunStyle,
) -> f64 {
    shape_balloon_text(measurer, text, f64::from(BALLOON_FONT_SIZE_PT), style)
        .map_or(0.0, |s| s.width_pt)
}

fn wrap_rich_comment_paragraph(
    measurer: &dyn TextMeasurer,
    para: &rocx_store::CommentRichParagraph,
    max_width_pt: f64,
    para_break_before: bool,
    out_lines: &mut Vec<BalloonWrappedLine>,
) {
    let indent_pt = para
        .list
        .as_ref()
        .map_or(0.0, |m| 10.0 + f64::from(m.ilvl.min(4)) * 8.0);
    let avail_width = (max_width_pt - indent_pt).max(36.0);
    let mut marker = para.list.as_ref().map(|m| m.marker_text.clone());
    let mut cur_pieces: Vec<BalloonPiece> = Vec::new();
    let mut cur_x = 0.0_f64;
    let mut first_line = true;

    let flush = |pieces: &mut Vec<BalloonPiece>,
                 marker: &mut Option<String>,
                 first_line: &mut bool,
                 out: &mut Vec<BalloonWrappedLine>| {
        out.push(BalloonWrappedLine {
            indent_pt,
            marker: marker.take(),
            pieces: std::mem::take(pieces),
            para_break_before: *first_line && para_break_before,
        });
        *first_line = false;
    };

    for span in &para.spans {
        if out_lines.len() >= BALLOON_MAX_LINES {
            break;
        }
        let is_link = span.hyperlink_url.is_some() || span.hyperlink_anchor.is_some();
        let hyperlink_target = span
            .hyperlink_url
            .as_ref()
            .map(|u| Arc::new(u.clone()))
            .or_else(|| {
                span.hyperlink_anchor
                    .as_ref()
                    .map(|a| Arc::new(format!("#{a}")))
            });
        for (seg_idx, seg_text) in span.text.split('\n').enumerate() {
            if out_lines.len() >= BALLOON_MAX_LINES {
                break;
            }
            if seg_idx > 0 {
                flush(&mut cur_pieces, &mut marker, &mut first_line, out_lines);
                cur_x = 0.0;
                if out_lines.len() >= BALLOON_MAX_LINES {
                    break;
                }
            }
            for (tok, is_ws) in tokenize_balloon_text(seg_text) {
                if out_lines.len() >= BALLOON_MAX_LINES {
                    break;
                }
                if is_ws && cur_pieces.is_empty() {
                    continue;
                }
                let tok_w = measure_balloon_token(measurer, tok, &span.style);
                if !is_ws && !cur_pieces.is_empty() && cur_x + tok_w > avail_width {
                    if let Some(last) = cur_pieces.last_mut()
                        && last.text.chars().all(char::is_whitespace)
                    {
                        cur_pieces.pop();
                    }
                    if !cur_pieces.is_empty() {
                        flush(&mut cur_pieces, &mut marker, &mut first_line, out_lines);
                        cur_x = 0.0;
                    }
                } else if is_ws && cur_x + tok_w > avail_width && !cur_pieces.is_empty() {
                    flush(&mut cur_pieces, &mut marker, &mut first_line, out_lines);
                    cur_x = 0.0;
                    continue;
                }
                append_balloon_piece(
                    &mut cur_pieces,
                    BalloonPiece {
                        text: tok.to_owned(),
                        style: span.style.clone(),
                        hyperlink_target: hyperlink_target.clone(),
                        is_link,
                    },
                );
                cur_x += tok_w;
            }
        }
    }

    if out_lines.len() < BALLOON_MAX_LINES && (!cur_pieces.is_empty() || first_line) {
        flush(&mut cur_pieces, &mut marker, &mut first_line, out_lines);
    }
}

fn build_balloon_positioned_run(
    measurer: &dyn TextMeasurer,
    emit: BalloonRunEmit<'_>,
) -> Option<(PositionedRun, f64)> {
    let shaped =
        shape_balloon_text(measurer, emit.text, f64::from(BALLOON_FONT_SIZE_PT), emit.style)?;
    let mut glyphs = Vec::with_capacity(shaped.glyphs.len());
    let mut pen_x = 0.0_f64;
    let baseline_y = emit.y_pt + f64::from(BALLOON_FONT_SIZE_PT) * 0.85;
    for g in &shaped.glyphs {
        glyphs.push(GlyphPositionSlot {
            glyph_id: g.glyph_id,
            cluster_utf16: 0,
            x_pt: (emit.x_pt + pen_x + g.x_offset_pt) as f32,
            y_pt: (baseline_y + g.y_offset_pt) as f32,
            advance_pt: g.x_advance_pt as f32,
            utf16_len: 0,
        });
        pen_x += g.x_advance_pt;
    }
    let width = pen_x.max(shaped.width_pt);
    let default_color = if emit.is_link {
        RgbColor::new(5, 99, 193)
    } else {
        emit.fallback_color
    };
    let color = parse_balloon_rgb(emit.style.color.as_deref(), default_color);
    let underline = if emit.style.underline || emit.is_link {
        UnderlineStyle::Single
    } else {
        UnderlineStyle::None
    };
    let run = PositionedRun {
        part_id: emit.part_id.clone(),
        paragraph_id: NodeId(0),
        utf16_start: 0,
        utf16_len: 0,
        is_rtl: false,
        x_pt: emit.x_pt,
        baseline_y_pt: baseline_y,
        width_pt: width,
        ascent_pt: shaped.ascent_pt,
        descent_pt: shaped.descent_pt,
        font_key: shaped.font_key,
        font_size_pt: BALLOON_FONT_SIZE_PT,
        synthesis: shaped.synthesis,
        color,
        underline,
        underline_color: None,
        strike: false,
        double_strike: false,
        baseline_shift_pt: 0.0,
        vertical_align: VerticalAlign::Baseline,
        kind: PositionedRunKind::Text,
        revision_decoration: None,
        hyperlink_target: emit.hyperlink_target,
        glyphs: Arc::from(glyphs),
        extras: PositionedRunExtras::pack(
            None,
            (!emit.text.is_empty()).then(|| Arc::new(emit.text.to_owned())),
            None,
        ),
        vertical_orientation: rocx_fonts::VerticalRunOrientation::Horizontal,
        emphasis_mark: EmphasisMark::None,
        legacy_effects: LegacyTextEffects::default(),
    };
    Some((run, width))
}

fn fallback_rich_paragraphs(summary: &rocx_store::CommentSummary) -> Vec<rocx_store::CommentRichParagraph> {
    if !summary.rich_paragraphs.is_empty() {
        return summary.rich_paragraphs.clone();
    }
    summary
        .text
        .split('\n')
        .map(|line| rocx_store::CommentRichParagraph {
            para_id: None,
            list: None,
            spans: if line.is_empty() {
                Vec::new()
            } else {
                vec![rocx_store::CommentRichSpan {
                    text: line.to_owned(),
                    style: rocx_store::CommentRunStyle::default(),
                    hyperlink_url: None,
                    hyperlink_anchor: None,
                }]
            },
        })
        .collect()
}

fn format_balloon_metadata_line(summary: &rocx_store::CommentSummary) -> Option<String> {
    let mut parts = Vec::new();
    if let Some(task) = &summary.task
        && task.is_task
    {
        let box_mark = if task.done { "[x]" } else { "[ ]" };
        let mut label = format!("{box_mark} Task");
        if let Some(assignee) = task.assignee.as_deref().filter(|s| !s.trim().is_empty()) {
            label.push_str(&format!(" ({assignee})"));
        }
        parts.push(label);
    }
    if !summary.reactions.is_empty() {
        let mut counts: BTreeMap<&str, usize> = BTreeMap::new();
        for reaction in &summary.reactions {
            *counts.entry(reaction.reaction_type.as_str()).or_insert(0) += 1;
        }
        let joined: Vec<String> = counts
            .into_iter()
            .map(|(kind, count)| {
                if count > 1 {
                    format!("{kind}x{count}")
                } else {
                    kind.to_owned()
                }
            })
            .collect();
        parts.push(joined.join(" "));
    }
    (!parts.is_empty()).then(|| parts.join(" | "))
}

fn shape_comment_balloon_runs(
    measurer: &dyn TextMeasurer,
    part_id: &PartId,
    header_line: &str,
    summary: &rocx_store::CommentSummary,
    max_width_pt: f64,
) -> (Arc<[PositionedRun]>, f64) {
    let mut runs = Vec::new();
    let mut y_offset = 0.0_f64;

    let header_style = rocx_store::CommentRunStyle {
        bold: true,
        ..rocx_store::CommentRunStyle::default()
    };
    if let Some((run, _)) = build_balloon_positioned_run(
        measurer,
        BalloonRunEmit {
            part_id,
            text: header_line,
            style: &header_style,
            x_pt: 0.0,
            y_pt: y_offset,
            fallback_color: RgbColor::new(40, 40, 40),
            hyperlink_target: None,
            is_link: false,
        },
    ) {
        runs.push(run);
    }
    y_offset += BALLOON_LINE_STEP_PT;

    let paragraphs = fallback_rich_paragraphs(summary);
    let mut wrapped_lines = Vec::new();
    for (idx, para) in paragraphs.iter().take(BALLOON_MAX_PARAGRAPHS).enumerate() {
        if wrapped_lines.len() >= BALLOON_MAX_LINES {
            break;
        }
        wrap_rich_comment_paragraph(measurer, para, max_width_pt, idx > 0, &mut wrapped_lines);
    }

    let plain_style = rocx_store::CommentRunStyle::default();
    for line in wrapped_lines {
        if line.para_break_before {
            y_offset += BALLOON_PARA_GAP_PT;
        }
        if let Some(marker) = line.marker.as_deref() {
            let marker_x = (line.indent_pt - 9.0).max(0.0);
            if let Some((run, _)) = build_balloon_positioned_run(
                measurer,
                BalloonRunEmit {
                    part_id,
                    text: marker,
                    style: &plain_style,
                    x_pt: marker_x,
                    y_pt: y_offset,
                    fallback_color: RgbColor::new(48, 48, 48),
                    hyperlink_target: None,
                    is_link: false,
                },
            ) {
                runs.push(run);
            }
        }
        let mut cur_x = line.indent_pt;
        for piece in line.pieces {
            if let Some((run, width)) = build_balloon_positioned_run(
                measurer,
                BalloonRunEmit {
                    part_id,
                    text: &piece.text,
                    style: &piece.style,
                    x_pt: cur_x,
                    y_pt: y_offset,
                    fallback_color: RgbColor::new(24, 24, 24),
                    hyperlink_target: piece.hyperlink_target,
                    is_link: piece.is_link,
                },
            ) {
                cur_x += width;
                runs.push(run);
            }
        }
        y_offset += BALLOON_LINE_STEP_PT;
    }

    if let Some(meta_line) = format_balloon_metadata_line(summary) {
        let meta_style = rocx_store::CommentRunStyle {
            italic: true,
            ..rocx_store::CommentRunStyle::default()
        };
        if let Some((run, _)) = build_balloon_positioned_run(
            measurer,
            BalloonRunEmit {
                part_id,
                text: &meta_line,
                style: &meta_style,
                x_pt: 0.0,
                y_pt: y_offset + 1.0,
                fallback_color: RgbColor::new(72, 88, 108),
                hyperlink_target: None,
                is_link: false,
            },
        ) {
            runs.push(run);
            y_offset += BALLOON_LINE_STEP_PT + 1.0;
        }
    }

    (Arc::from(runs), y_offset.max(BALLOON_LINE_STEP_PT))
}

fn collect_blocks_comments(
    blocks: &[BlockBox],
    body_spans: &BTreeMap<(PartId, NodeId), Vec<ParaCommentSpan>>,
    hf_spans: &[((PartId, NodeId), Vec<ParaCommentSpan>)],
    depth: usize,
    out: &mut CommentCollectOut,
) {
    if depth > MAX_TABLE_DEPTH {
        return;
    }
    for blk in blocks {
        match blk {
            BlockBox::Paragraph(p) => {
                collect_para_comments(p, body_spans, hf_spans, depth, out);
            }
            BlockBox::Table(t) => collect_table_comments(t, body_spans, hf_spans, depth, out),
            BlockBox::SubDocument(_) => {}
        }
    }
}

fn collect_table_comments(
    t: &TableBox,
    body_spans: &BTreeMap<(PartId, NodeId), Vec<ParaCommentSpan>>,
    hf_spans: &[((PartId, NodeId), Vec<ParaCommentSpan>)],
    depth: usize,
    out: &mut CommentCollectOut,
) {
    for row in t.rows.iter() {
        for cell in row.cells.iter() {
            collect_blocks_comments(&cell.blocks, body_spans, hf_spans, depth + 1, out);
        }
    }
}

fn lookup_para_comment_spans<'a>(
    part_id: &PartId,
    paragraph_id: NodeId,
    body_spans: &'a BTreeMap<(PartId, NodeId), Vec<ParaCommentSpan>>,
    hf_spans: &'a [((PartId, NodeId), Vec<ParaCommentSpan>)],
) -> Option<&'a [ParaCommentSpan]> {
    if let Some(v) = body_spans.get(&(part_id.clone(), paragraph_id)) {
        return Some(v);
    }
    hf_spans
        .iter()
        .find(|((pid, nid), _)| pid == part_id && *nid == paragraph_id)
        .map(|(_, v)| v.as_slice())
}

fn collect_para_comments(
    p: &ParagraphBox,
    body_spans: &BTreeMap<(PartId, NodeId), Vec<ParaCommentSpan>>,
    hf_spans: &[((PartId, NodeId), Vec<ParaCommentSpan>)],
    depth: usize,
    out: &mut CommentCollectOut,
) {
    if let Some(spans) = lookup_para_comment_spans(&p.part_id, p.paragraph_id, body_spans, hf_spans)
    {
        for sp in spans {
            append_para_comment_span(p, sp, out);
        }
    }
    for line in p.lines.iter() {
        for spacer in line.spacers.iter() {
            if let InlineSpacerKind::InlineDrawing(Some(db)) = &spacer.kind {
                collect_blocks_comments(&db.textbox_blocks, body_spans, hf_spans, depth + 1, out);
            }
        }
    }
}

const POINT_COMMENT_HIGHLIGHT_WIDTH_PT: f64 = 6.0;

fn append_point_comment_highlight(
    p: &ParagraphBox,
    sp: &ParaCommentSpan,
    out: &mut CommentCollectOut,
) {
    if let Some(line) = p
        .lines
        .iter()
        .find(|l| sp.utf16_start >= l.utf16_start && sp.utf16_start <= l.utf16_end)
    {
        let (caret_x, _) = crate::query::caret_x_and_dir_on_line(p, line, sp.utf16_start);
        let x0 = (caret_x - POINT_COMMENT_HIGHLIGHT_WIDTH_PT * 0.5).max(p.content_rect.x0);
        let height_pt = if line.rect.height() > 0.1 {
            line.rect.height()
        } else {
            p.empty_line_height_pt.max(10.0)
        };
        out.highlights.push(PositionedCommentHighlight {
            comment_id: sp.comment_id.clone(),
            x_pt: x0,
            y_pt: line.rect.y0,
            width_pt: POINT_COMMENT_HIGHLIGHT_WIDTH_PT,
            height_pt,
            author_color: sp.author_color,
        });
    } else if p.lines.is_empty() && sp.is_start_paragraph {
        let x0 = (p.empty_caret_x_pt - POINT_COMMENT_HIGHLIGHT_WIDTH_PT * 0.5)
            .max(p.content_rect.x0);
        out.highlights.push(PositionedCommentHighlight {
            comment_id: sp.comment_id.clone(),
            x_pt: x0,
            y_pt: p.content_rect.y0,
            width_pt: POINT_COMMENT_HIGHLIGHT_WIDTH_PT,
            height_pt: p.empty_line_height_pt.max(10.0),
            author_color: sp.author_color,
        });
    }
}

fn append_para_comment_span(p: &ParagraphBox, sp: &ParaCommentSpan, out: &mut CommentCollectOut) {
    let before_len = out.highlights.len();
    if sp.utf16_start < sp.utf16_end {
        for line in p.lines.iter() {
            for (x0, x1) in
                crate::query::line_x_intervals_for_utf16_range(line, sp.utf16_start, sp.utf16_end)
            {
                out.highlights.push(PositionedCommentHighlight {
                    comment_id: sp.comment_id.clone(),
                    x_pt: x0,
                    y_pt: line.rect.y0,
                    width_pt: x1 - x0,
                    height_pt: line.rect.height(),
                    author_color: sp.author_color,
                });
            }
        }
    }
    if out.highlights.len() == before_len && sp.is_start_paragraph {
        append_point_comment_highlight(p, sp, out);
    }
    if sp.is_start_paragraph
        && !out.seen_anchors.contains(&sp.comment_id)
        && let Some(anchor_y_pt) = find_anchor_y_in_para(p, sp.utf16_start, sp.utf16_end)
    {
        out.seen_anchors.insert(sp.comment_id.clone());
        out.anchors.push(PageCommentAnchor {
            comment_id: sp.comment_id.clone(),
            part_id: p.part_id.clone(),
            paragraph_id: p.paragraph_id,
            anchor_y_pt,
        });
    }
}

fn find_anchor_y_in_para(p: &ParagraphBox, utf16_start: u32, utf16_end: u32) -> Option<f64> {
    if p.lines.is_empty() {
        return Some(p.content_rect.y0);
    }
    if utf16_start < utf16_end
        && let Some(line) = p
            .lines
            .iter()
            .find(|l| utf16_start >= l.utf16_start && utf16_start < l.utf16_end)
    {
        return Some(line.rect.y0);
    }
    p.lines
        .iter()
        .find(|l| utf16_start >= l.utf16_start && utf16_start <= l.utf16_end)
        .map(|l| l.rect.y0)
}

fn at_column_or_drop_cap_pair_top(ap: Option<&ActiveColumnPage>) -> bool {
    at_column_top(ap) || ap.is_some_and(|p| p.drop_cap_pair_active)
}

fn tight_drop_cap_line_bounds(line: &LineBox) -> (f64, f64) {
    let mut x0 = f64::INFINITY;
    let mut x1 = f64::NEG_INFINITY;
    for r in line.runs.iter() {
        if r.kind == PositionedRunKind::Hidden {
            continue;
        }
        x0 = x0.min(r.x_pt);
        x1 = x1.max(r.x_pt + r.width_pt);
    }
    if !x0.is_finite() || !x1.is_finite() {
        (0.0, 0.0)
    } else {
        (x0, x1)
    }
}

fn shift_drop_cap_lines(
    src_lines: &[LineBox],
    drop_x0: f64,
    drop_y0: f64,
    empty_line_height_pt: f64,
) -> (Vec<LineBox>, f64, f64) {
    let mut drop_w = 0.0_f64;
    for line in src_lines {
        let (lx0, lx1) = tight_drop_cap_line_bounds(line);
        drop_w = drop_w.max((lx1 - lx0).max(0.0));
    }
    let mut out = Vec::with_capacity(src_lines.len());
    let mut cur_y = drop_y0;
    for line in src_lines {
        let (lx0, _) = tight_drop_cap_line_bounds(line);
        let mut shifted = line.clone();
        let line_h = shifted.rect.height().max(0.0);
        let dx = drop_x0 - lx0;
        let dy = cur_y - shifted.rect.y0;
        translate_line_box(&mut shifted, dx, dy);
        shifted.rect = Rect::new(drop_x0, cur_y, drop_x0 + drop_w, cur_y + line_h);
        out.push(shifted);
        cur_y += line_h;
    }
    let total_h = if out.is_empty() {
        empty_line_height_pt
    } else {
        (cur_y - drop_y0).max(0.0)
    };
    (out, drop_w, total_h)
}

fn drop_cap_initial_gap(
    ap: Option<&ActiveColumnPage>,
    p: &BuiltParagraphLines,
    next_para_opt: Option<&BuiltParagraphLines>,
    fixed_spacing: bool,
) -> f64 {
    let Some(page) = ap else {
        return 0.0;
    };
    let is_top = at_column_top(Some(page));
    let ref_para = next_para_opt
        .filter(|np| np.para_style.drop_cap.is_none() && !np.para_style.page_break_before())
        .unwrap_or(p);
    compute_inter_paragraph_gap(
        page.last_para_in_col.as_deref(),
        ref_para,
        is_top,
        fixed_spacing,
    )
    .0
}

fn push_drop_cap_wrap_obstacle(
    ap: &mut ActiveColumnPage,
    drop_rtl: bool,
    drop_rect: Rect,
    col_bounds: (f64, f64),
    dc: &DropCapLayoutSpec,
    next_para_opt: Option<&BuiltParagraphLines>,
) {
    let (col_x0, col_x1) = col_bounds;
    let max_span_h = next_para_opt
        .and_then(|np| np.lines.first())
        .map(|l| f64::from(dc.lines) * l.rect.height())
        .unwrap_or_else(|| drop_rect.height());
    let obs_h = (drop_rect.height().min(max_span_h) - 0.75).max(1.0);
    let (obs_x0, obs_x1) = if drop_rtl {
        ((drop_rect.x0 - dc.distance_pt).max(col_x0), col_x1)
    } else {
        (col_x0, (drop_rect.x1 + dc.distance_pt).min(col_x1))
    };
    let outer_rect = Rect::new(obs_x0, drop_rect.y0, obs_x1, drop_rect.y0 + obs_h);
    ap.wrap_obstacles.push(WrapObstacle {
        outer_rect,
        wrap_kind: DrawingWrapKind::Square,
        wrap_text: DrawingWrapText::BothSides,
        dist: DrawingWrapPaddingPt::default(),
        polygon_pt: Arc::from(Vec::new()),
    });
}

fn paginate_drop_cap_paragraph(
    pages_in_prog: &mut Vec<ActiveColumnPage>,
    mut cursor: PaginationCursor<'_>,
    p: &Arc<BuiltParagraphLines>,
    next_para_opt: Option<&BuiltParagraphLines>,
    settlement: &mut FieldSettlementState,
    dc: &DropCapLayoutSpec,
) -> Result<(), LayoutError> {
    if let Some(ap) = pages_in_prog.last_mut() {
        ap.drop_cap_pair_active = false;
        if let Some(prev_clear_y) = ap.drop_cap_min_clear_y.take() {
            ap.cursor_y = ap.cursor_y.max(prev_clear_y);
        }
    }
    if !cursor.virtual_unbounded
        && p.para_style.page_break_before()
        && !at_column_top(pages_in_prog.last())
    {
        *cursor.page_num_counter += 1;
        *cursor.sec_page_idx += 1;
        start_new_page_with_oracle(
            pages_in_prog,
            cursor.sec_spec,
            cursor.sec_idx,
            *cursor.sec_page_idx,
            *cursor.page_num_counter,
            false,
            cursor.oracle,
        )?;
    }

    let (_, raw_w, raw_h) = shift_drop_cap_lines(&p.lines, 0.0, 0.0, p.empty_line_height_pt);
    let mut gap =
        drop_cap_initial_gap(pages_in_prog.last(), p, next_para_opt, cursor.fixed_spacing);
    if !cursor.virtual_unbounded
        && let Some(ap) = pages_in_prog.last()
    {
        let col_bottom = ap.col_bottom_pt();
        if !at_column_top(Some(ap)) && ap.cursor_y + gap + raw_h > col_bottom + 0.5 {
            advance_column_or_page_cursor(pages_in_prog, &mut cursor)?;
            gap = 0.0;
        }
    }

    let Some(ap) = pages_in_prog.last_mut() else {
        return Err(LayoutError::InvalidDefinition(
            "missing active page for drop cap".to_owned(),
        ));
    };
    let col_idx = ap.cur_col_idx;
    let col_x0 = ap.spec.margin_left_pt + ap.spec.columns[col_idx].x_offset_pt;
    let col_x1 = col_x0 + ap.spec.columns[col_idx].width_pt;
    let drop_y0 = ap.cursor_y + gap;
    let drop_rtl = p.is_rtl || next_para_opt.is_some_and(|np| np.is_rtl);
    let drop_x0 = match (dc.mode, drop_rtl) {
        (DropCapMode::Dropped, false) => col_x0,
        (DropCapMode::Dropped, true) => col_x1 - raw_w,
        (DropCapMode::InMargin, false) => col_x0 - raw_w - dc.distance_pt,
        (DropCapMode::InMargin, true) => col_x1 + dc.distance_pt,
        (DropCapMode::None, _) => col_x0,
    };

    let (placed_lines, drop_w, drop_h) =
        shift_drop_cap_lines(&p.lines, drop_x0, drop_y0, p.empty_line_height_pt);
    let drop_y1 = drop_y0 + drop_h;
    let drop_rect = Rect::new(drop_x0, drop_y0, drop_x0 + drop_w, drop_y1);
    let lines_arc: Arc<[LineBox]> = Arc::from(placed_lines);
    let sdt_controls = resolve_sdt_controls_for_fragment(
        &p.sdt_controls,
        &lines_arc,
        drop_rect,
        drop_x0,
        drop_y0 + p.empty_baseline_y_pt,
        p.empty_line_height_pt,
    );
    ap.col_blocks[col_idx].push(BlockBox::Paragraph(Arc::new(ParagraphBox {
        part_id: p.part_id.clone(),
        paragraph_id: p.paragraph_id,
        style_id: p.style_id.clone(),
        rect: drop_rect,
        content_rect: drop_rect,
        utf16_len: p.utf16_len,
        is_rtl: p.is_rtl,
        empty_line_height_pt: p.empty_line_height_pt,
        empty_baseline_y_pt: drop_y0 + p.empty_baseline_y_pt,
        empty_caret_x_pt: drop_x0,
        lines: lines_arc,
        borders: Arc::from(Vec::new()),
        shadings: Arc::from(Vec::new()),
        proof_spans: Arc::from(Vec::new()),
        proof_squiggles: Arc::from(Vec::new()),
        space_before_collapsed_pt: gap,
        space_after_collapsed_pt: 0.0,
        contextual_spacing_applied: false,
        keep_next: p.para_style.keep_next(),
        keep_lines: p.para_style.keep_lines(),
        page_break_before: p.para_style.page_break_before(),
        vertical_mode: p.vertical_mode,
        sdt_controls,
    })));

    let has_col_brk = p.lines.last().is_some_and(line_has_column_break);
    let has_pg_brk = p.lines.last().is_some_and(|l| l.ended_by_page_break);
    let paired = !p.reflow.has_section_break
        && !has_col_brk
        && !has_pg_brk
        && next_para_opt.is_some_and(|np| {
            np.para_style.drop_cap.is_none()
                && (cursor.virtual_unbounded || !np.para_style.page_break_before())
        });
    if paired {
        if dc.mode == DropCapMode::Dropped {
            push_drop_cap_wrap_obstacle(
                ap,
                drop_rtl,
                drop_rect,
                (col_x0, col_x1),
                dc,
                next_para_opt,
            );
        }
        ap.cursor_y = drop_y0;
        ap.drop_cap_min_clear_y = Some(drop_y1);
        ap.drop_cap_pair_active = true;
    } else {
        ap.cursor_y = drop_y1;
        ap.last_para_in_col = Some(Arc::clone(p));
        ap.drop_cap_min_clear_y = None;
        ap.drop_cap_pair_active = false;
    }
    record_settled_para_metadata(pages_in_prog.last(), p, cursor.collect_tc, settlement);
    if !cursor.virtual_unbounded {
        if has_pg_brk {
            *cursor.page_num_counter += 1;
            *cursor.sec_page_idx += 1;
            start_new_page_with_oracle(
                pages_in_prog,
                cursor.sec_spec,
                cursor.sec_idx,
                *cursor.sec_page_idx,
                *cursor.page_num_counter,
                false,
                cursor.oracle,
            )?;
        } else if has_col_brk {
            advance_column_or_page_cursor(pages_in_prog, &mut cursor)?;
        }
    }
    Ok(())
}

const SUBDOC_CARD_HEIGHT_PT: f64 = 34.0;
const SUBDOC_CARD_GAP_PT: f64 = 6.0;

fn paginate_subdocument_item(
    pages: &mut Vec<ActiveColumnPage>,
    mut cursor: PaginationCursor<'_>,
    subdoc: &PrewalkedSubDocument,
    compat: &CompatibilityProfile,
) -> Result<(), LayoutError> {
    if let Some(ap) = pages.last_mut() {
        ap.sync_for_horizontal_flow();
        ap.drop_cap_pair_active = false;
        if let Some(clear_y) = ap.drop_cap_min_clear_y.take() {
            ap.cursor_y = ap.cursor_y.max(clear_y);
        }
        if !at_column_top(Some(ap))
            && let Some(prev_p) = ap.last_para_in_col.as_deref()
        {
            ap.cursor_y += prev_p.para_style.space_after_pt;
        }
        ap.last_para_in_col = None;
        ap.continued_border_para = None;
    }

    for _ in 0..MAX_LAYOUT_PAGES {
        let Some(ap_ro) = pages.last() else {
            return Ok(());
        };
        let is_top = at_column_top(Some(ap_ro));
        let col_idx = ap_ro.cur_col_idx;
        let col_x0 = ap_ro.spec.margin_left_pt + ap_ro.spec.columns[col_idx].x_offset_pt;
        let col_w = ap_ro.spec.columns[col_idx].width_pt;
        let col_bottom = ap_ro.col_bottom_pt();
        let gap = if is_top { 0.0 } else { SUBDOC_CARD_GAP_PT };
        let y0 = if cursor.virtual_unbounded {
            ap_ro.cursor_y + gap
        } else {
            advance_y_past_full_width_obstacles(
                col_x0,
                col_w,
                ap_ro.cursor_y + gap,
                SUBDOC_CARD_HEIGHT_PT,
                &ap_ro.wrap_obstacles,
                compat,
            )
        };
        if !cursor.virtual_unbounded && !is_top && y0 + SUBDOC_CARD_HEIGHT_PT > col_bottom + 0.5 {
            advance_column_or_page_cursor(pages, &mut cursor)?;
            continue;
        }
        if let Some(ap) = pages.last_mut() {
            let rect = Rect::new(col_x0, y0, col_x0 + col_w, y0 + SUBDOC_CARD_HEIGHT_PT);
            ap.col_blocks[col_idx].push(BlockBox::SubDocument(Arc::new(SubDocumentBox {
                part_id: subdoc.part_id.clone(),
                node_id: subdoc.node_id,
                rel_id: subdoc.rel_id.clone(),
                target_path: subdoc.target_path.clone(),
                rect,
                locked: subdoc.locked,
            })));
            ap.cursor_y = rect.y1;
            ap.last_para_in_col = None;
            ap.continued_border_para = None;
        }
        return Ok(());
    }
    Ok(())
}

#[derive(Clone, Copy, Default)]
struct ParaSecEndBehavior {
    suppress_trailing_page_break: bool,
    absorb_empty_sec_term_overflow: bool,
}

fn frame_group_natural_width_pt(p: &BuiltParagraphLines) -> f64 {
    let mut max_w = 0.0_f64;
    for line in &p.lines {
        let mut line_max_x = 0.0_f64;
        for r in line.runs.iter() {
            line_max_x = line_max_x.max(r.x_pt + r.width_pt);
        }
        for sp in line.spacers.iter() {
            line_max_x = line_max_x.max(sp.x_pt + sp.width_pt);
        }
        max_w = max_w.max(line_max_x);
    }
    max_w + p.para_style.indent_left_pt + p.para_style.indent_right_pt
}

fn paginate_frame_pr_group(
    pages_in_prog: &mut Vec<ActiveColumnPage>,
    mut cursor: PaginationCursor<'_>,
    group: &[PendingSectionItem],
    fp: &ResolvedFramePr,
    compat: &CompatibilityProfile,
    settlement: &mut FieldSettlementState,
) -> Result<(), LayoutError> {
    if let Some(ap) = pages_in_prog.last_mut() {
        ap.drop_cap_pair_active = false;
        if let Some(clear_y) = ap.drop_cap_min_clear_y.take() {
            ap.cursor_y = ap.cursor_y.max(clear_y);
        }
    }
    if !cursor.virtual_unbounded
        && let Some(first_p) = group.first().and_then(|item| match item {
            PendingSectionItem::Paragraph { para, .. } => Some(para),
            _ => None,
        })
        && first_p.para_style.page_break_before()
        && !at_column_top(pages_in_prog.last())
    {
        *cursor.page_num_counter += 1;
        *cursor.sec_page_idx += 1;
        start_new_page_with_oracle(
            pages_in_prog,
            cursor.sec_spec,
            cursor.sec_idx,
            *cursor.sec_page_idx,
            *cursor.page_num_counter,
            false,
            cursor.oracle,
        )?;
    }

    let Some(ap0) = pages_in_prog.last() else {
        return Ok(());
    };
    let col_idx = ap0.cur_col_idx;
    let col_w = ap0.spec.columns[col_idx].width_pt;
    let frame_w = fp.width_pt.unwrap_or_else(|| {
        let nat = group
            .iter()
            .filter_map(|item| match item {
                PendingSectionItem::Paragraph { para, .. } => Some(frame_group_natural_width_pt(para)),
                _ => None,
            })
            .fold(0.0_f64, f64::max);
        if nat > 1.0 {
            nat.clamp(18.0, col_w)
        } else {
            col_w
        }
    });

    let mut local_blocks: Vec<BlockBox> = Vec::with_capacity(group.len());
    let mut local_y = 0.0_f64;
    let mut prev_p: Option<&BuiltParagraphLines> = None;
    for (g_idx, item) in group.iter().enumerate() {
        let PendingSectionItem::Paragraph { para: p, .. } = item else {
            continue;
        };
        let (gap, sb_col, ctx_applied) =
            compute_inter_paragraph_gap(prev_p, p, g_idx == 0, cursor.fixed_spacing);
        let prev_same = prev_p.is_some_and(|pr| border_group_matches(pr, p));
        let pad_t = para_top_border_pad_pt(p, prev_same);
        let y0 = local_y + gap + pad_t;
        let next_p = group.get(g_idx + 1).and_then(|n| match n {
            PendingSectionItem::Paragraph { para, .. } => Some(para.as_ref()),
            _ => None,
        });
        let suppress_bottom = next_para_continues_border_group(p, next_p);
        let (lines_vec, content_rect, _) = if p.lines.is_empty() {
            let h = p.empty_line_height_pt;
            (Vec::new(), Rect::new(0.0, y0, frame_w, y0 + h), y0 + h)
        } else {
            let mut shifted = Vec::with_capacity(p.lines.len());
            let mut cy = y0;
            for src in &p.lines {
                let lh = src.rect.height();
                let mut lb = src.clone();
                translate_line_box(&mut lb, 0.0, cy);
                shifted.push(lb);
                cy += lh;
            }
            (shifted, Rect::new(0.0, y0, frame_w, cy), cy)
        };
        let (borders, shadings, outer_rect) = build_paragraph_decorations_with_suppression(
            prev_p,
            p,
            content_rect,
            local_blocks.last_mut(),
            ParagraphBorderSuppression {
                suppress_top: prev_same,
                suppress_bottom,
                allow_between: prev_same,
                ..ParagraphBorderSuppression::default()
            },
        );
        let ctx_after = next_p.is_some_and(|np| should_collapse_contextual(p, np));
        let sa_col = if ctx_after {
            0.0
        } else {
            p.para_style.space_after_pt
        };
        let lines_arc: Arc<[LineBox]> = Arc::from(lines_vec);
        let sdt_controls = resolve_sdt_controls_for_fragment(
            &p.sdt_controls,
            &lines_arc,
            content_rect,
            p.empty_caret_x_rel,
            y0 + p.empty_baseline_y_pt,
            p.empty_line_height_pt,
        );
        local_blocks.push(BlockBox::Paragraph(Arc::new(ParagraphBox {
            part_id: p.part_id.clone(),
            paragraph_id: p.paragraph_id,
            style_id: p.style_id.clone(),
            rect: outer_rect,
            content_rect,
            utf16_len: p.utf16_len,
            is_rtl: p.is_rtl,
            empty_line_height_pt: p.empty_line_height_pt,
            empty_baseline_y_pt: y0 + p.empty_baseline_y_pt,
            empty_caret_x_pt: p.empty_caret_x_rel,
            lines: lines_arc,
            borders: Arc::from(borders),
            shadings: Arc::from(shadings),
            proof_spans: Arc::from(Vec::new()),
            proof_squiggles: Arc::from(Vec::new()),
            space_before_collapsed_pt: sb_col,
            space_after_collapsed_pt: sa_col,
            contextual_spacing_applied: ctx_applied,
            keep_next: p.para_style.keep_next(),
            keep_lines: p.para_style.keep_lines(),
            page_break_before: p.para_style.page_break_before(),
            vertical_mode: p.vertical_mode,
            sdt_controls,
        })));
        local_y = outer_rect.y1;
        prev_p = Some(p.as_ref());
    }
    let content_h = local_y.max(12.0);
    let frame_h = match fp.h_rule {
        FrameHeightRule::Exact => fp.height_pt.unwrap_or(content_h),
        FrameHeightRule::AtLeast => content_h.max(fp.height_pt.unwrap_or(0.0)),
        FrameHeightRule::Auto => content_h,
    };

    if !cursor.virtual_unbounded
        && fp.v_anchor == FrameVAnchor::Text
        && let Some(ap_ro) = pages_in_prog.last()
    {
        let usable_h = ap_ro.col_bottom_pt() - ap_ro.raw_eff_top_pt;
        let col_bottom = ap_ro.col_bottom_pt();
        let y_rel = fp.y_pt.unwrap_or(0.0);
        if !at_column_top(Some(ap_ro))
            && ap_ro.cursor_y + y_rel + frame_h > col_bottom + 0.5
            && frame_h <= usable_h + 0.5
        {
            advance_column_or_page_cursor(pages_in_prog, &mut cursor)?;
        }
    }

    let Some(ap) = pages_in_prog.last_mut() else {
        return Ok(());
    };
    let col_idx = ap.cur_col_idx;
    let col_x0 = ap.spec.margin_left_pt + ap.spec.columns[col_idx].x_offset_pt;
    let col_x1 = col_x0 + ap.spec.columns[col_idx].width_pt;
    let col_bottom = ap.col_bottom_pt();
    let is_even = ap.display_page_number.is_multiple_of(2);

    let (hx0, hx1) = match fp.h_anchor {
        FrameHAnchor::Page => (0.0, ap.spec.width_pt),
        FrameHAnchor::Margin => (ap.spec.margin_left_pt, ap.spec.width_pt - ap.spec.margin_right_pt),
        FrameHAnchor::Text => (col_x0, col_x1),
    };
    let frame_x = match fp.x_align {
        Some(FrameAlign::Left) => hx0,
        Some(FrameAlign::Center) => hx0 + ((hx1 - hx0) - frame_w) * 0.5,
        Some(FrameAlign::Right) => hx1 - frame_w,
        Some(FrameAlign::Inside) => {
            if is_even {
                hx1 - frame_w
            } else {
                hx0
            }
        }
        Some(FrameAlign::Outside) => {
            if is_even {
                hx0
            } else {
                hx1 - frame_w
            }
        }
        _ => hx0 + fp.x_pt.unwrap_or(0.0),
    };

    let (vy0, vy1) = match fp.v_anchor {
        FrameVAnchor::Page => (0.0, ap.spec.height_pt),
        FrameVAnchor::Margin => (ap.raw_eff_top_pt, ap.raw_eff_bottom_pt),
        FrameVAnchor::Text => {
            let base_y = if cursor.virtual_unbounded {
                ap.cursor_y
            } else {
                advance_y_past_full_width_obstacles(
                    col_x0,
                    col_x1 - col_x0,
                    ap.cursor_y,
                    frame_h,
                    &ap.wrap_obstacles,
                    compat,
                )
            };
            (base_y, col_bottom)
        }
    };
    let frame_y = match fp.y_align {
        Some(FrameAlign::Top) => vy0,
        Some(FrameAlign::Center) => vy0 + ((vy1 - vy0) - frame_h) * 0.5,
        Some(FrameAlign::Bottom) => vy1 - frame_h,
        _ => vy0 + fp.y_pt.unwrap_or(0.0),
    };

    shift_blocks_xy(&mut local_blocks, frame_x, frame_y);
    let frame_rect = Rect::new(frame_x, frame_y, frame_x + frame_w, frame_y + frame_h);
    let Some(PendingSectionItem::Paragraph { para: first_p, .. }) = group.first() else {
        return Ok(());
    };
    let drawing = Arc::new(DrawingBox {
        node_id: first_p.paragraph_id,
        part_id: first_p.part_id.clone(),
        embed_rel_id: None,
        rect: frame_rect,
        rotation_deg: 0.0,
        flip_h: false,
        flip_v: false,
        opacity: 1.0,
        crop: CropRectFraction::default(),
        vector_path: None,
        fill_color: None,
        stroke_color: None,
        stroke_width_pt: 0.0,
        textbox_blocks: Arc::from(local_blocks),
        image_effects: None,
        stroke_dash: ShapeStrokeDash::default(),
        linked_txbx_id: None,
        linked_txbx_seq: None,
        has_overflow: false,
        diagram_shapes: Arc::from([]),
        attachment_card: None,
        shape_fill: None,
        text_warp: None,
        style_extras: None,
    });
    ap.floating_anchors.push(AnchorPlacement {
        node_id: first_p.paragraph_id,
        rect: frame_rect,
        behind_doc: false,
        allow_overlap: fp.wrap == FrameWrap::None,
        wrap_polygon_pt: Arc::from([]),
        drawing: Some(drawing),
    });

    match fp.wrap {
        FrameWrap::None => {}
        FrameWrap::NotBeside => {
            ap.wrap_obstacles.push(WrapObstacle {
                outer_rect: Rect::new(
                    col_x0,
                    frame_rect.y0 - fp.v_space_pt,
                    col_x1,
                    frame_rect.y1 + fp.v_space_pt,
                ),
                wrap_kind: DrawingWrapKind::TopAndBottom,
                wrap_text: DrawingWrapText::BothSides,
                dist: DrawingWrapPaddingPt {
                    left: 0.0,
                    top: fp.v_space_pt,
                    right: 0.0,
                    bottom: fp.v_space_pt,
                },
                polygon_pt: Arc::from([]),
            });
            if fp.v_anchor == FrameVAnchor::Text {
                ap.cursor_y = ap.cursor_y.max(frame_rect.y1 + fp.v_space_pt);
                ap.last_para_in_col = None;
                ap.continued_border_para = None;
            }
        }
        FrameWrap::Auto | FrameWrap::Around | FrameWrap::Tight | FrameWrap::Through => {
            ap.wrap_obstacles.push(WrapObstacle {
                outer_rect: Rect::new(
                    frame_rect.x0 - fp.h_space_pt,
                    frame_rect.y0 - fp.v_space_pt,
                    frame_rect.x1 + fp.h_space_pt,
                    frame_rect.y1 + fp.v_space_pt,
                ),
                wrap_kind: DrawingWrapKind::Square,
                wrap_text: DrawingWrapText::BothSides,
                dist: DrawingWrapPaddingPt {
                    left: fp.h_space_pt,
                    top: fp.v_space_pt,
                    right: fp.h_space_pt,
                    bottom: fp.v_space_pt,
                },
                polygon_pt: Arc::from([]),
            });
        }
    }

    for item in group {
        if let PendingSectionItem::Paragraph { para: p, .. } = item {
            record_settled_para_metadata(pages_in_prog.last(), p, cursor.collect_tc, settlement);
        }
    }
    Ok(())
}

pub(crate) fn initial_vertical_x_for_mode(
    spec: &SectionSpec,
    col_idx: usize,
    stacks_rl: bool,
) -> f64 {
    let col = spec.columns.get(col_idx);
    let col_x0 = spec.margin_left_pt + col.map_or(0.0, |c| c.x_offset_pt);
    let col_w = col.map_or(spec.width_pt, |c| c.width_pt);
    if stacks_rl { col_x0 + col_w } else { col_x0 }
}

pub(crate) fn initial_vertical_col_x(spec: &SectionSpec, col_idx: usize) -> f64 {
    initial_vertical_x_for_mode(spec, col_idx, spec.text_direction.stacks_right_to_left())
}

fn vertical_col_avail_width(ap: &ActiveColumnPage, col_x0: f64, col_w: f64, stacks_rl: bool) -> f64 {
    if stacks_rl {
        (ap.cursor_v_x - col_x0).max(0.0)
    } else {
        (col_x0 + col_w - ap.cursor_v_x).max(0.0)
    }
}

fn fit_vertical_line_count(slice: &[LineBox], avail_w: f64, allow_overflow_one: bool) -> usize {
    let mut used = 0.0_f64;
    let mut count = 0usize;
    for line in slice {
        let lw = line.rect.width().max(1.0);
        if count > 0 && used + lw > avail_w + 0.5 {
            break;
        }
        if count == 0 && lw > avail_w + 0.5 && !allow_overflow_one {
            return 0;
        }
        used += lw;
        count += 1;
        if line.ended_by_page_break {
            break;
        }
    }
    count
}

fn stack_vertical_frag_lines(
    slice: &[LineBox],
    start_x: f64,
    line_y_shift: f64,
    stacks_rl: bool,
) -> (Vec<LineBox>, Rect, f64) {
    let mut cur_x = start_x;
    let mut frag_lines = Vec::with_capacity(slice.len());
    let mut min_y = f64::INFINITY;
    let mut max_y = f64::NEG_INFINITY;
    for src in slice {
        let lw = src.rect.width().max(1.0);
        let line_x0 = if stacks_rl { cur_x - lw } else { cur_x };
        let mut shifted = src.clone();
        shift_line_contents_xy(&mut shifted, line_x0, line_y_shift, false);
        min_y = min_y.min(shifted.rect.y0);
        max_y = max_y.max(shifted.rect.y1);
        frag_lines.push(shifted);
        cur_x = if stacks_rl { cur_x - lw } else { cur_x + lw };
    }
    let y0 = if min_y.is_finite() {
        min_y
    } else {
        line_y_shift
    };
    let y1 = if max_y.is_finite() {
        max_y.max(y0)
    } else {
        line_y_shift
    };
    let rect = Rect::new(start_x.min(cur_x), y0, start_x.max(cur_x), y1);
    (frag_lines, rect, cur_x)
}

fn vertical_line_band_span(line: &LineBox, btt: bool, lines_col_len: f64) -> f64 {
    if btt {
        (lines_col_len - line.rect.y0).max(0.0)
    } else {
        line.rect.y1.max(0.0)
    }
}

fn rebreak_vertical_lines_to_height(
    p: &BuiltParagraphLines,
    target_h: f64,
    orcl: PageMarginOracle<'_>,
) -> Result<Vec<LineBox>, LayoutError> {
    let paragraph_composer = orcl
        .read
        .options
        .paragraph_composer
        .unwrap_or_else(|| orcl.read.compat.paragraph_composer());
    let line_ctx = LineBuildCtx {
        part_id: &p.part_id,
        paragraph_id: p.paragraph_id,
        para_style: &p.para_style,
        marker: p.reflow.marker_resolved.as_ref(),
        col_width: target_h,
        default_tab_stop_pt: p.reflow.default_tab_stop_pt,
        compat: orcl.read.compat,
        measurer: orcl.read.measurer,
        empty_ascent_pt: p.empty_baseline_y_pt,
        empty_height_pt: p.empty_line_height_pt,
        para_has_cjk: p.reflow.para_has_cjk,
        grid_pitch_pt: p.reflow.effective_grid_pitch,
        char_grid: p.reflow.char_grid,
        default_ea_font_size_pt: p.reflow.default_ea_font_size_pt,
        kinsoku_settings: orcl.read.cascade.kinsoku_settings(),
        default_ea_lang: orcl.read.cascade.default_east_asia_lang(),
        note_marks: Some(orcl.note_marks),
        active_note_id: None,
        display_math_align: p.reflow.display_math_align,
        change_markers: &p.reflow.change_markers,
        ppr_change_author: p.reflow.ppr_change_author,
        has_section_break: p.reflow.has_section_break,
        no_wrap: false,
        vertical_mode: p.vertical_mode,
        paragraph_composer,
        hyphenation: orcl.read.hyphenation,
        hyphenators: orcl.read.hyphenators,
    };
    break_atoms_into_lines(&line_ctx, &p.reflow.atoms)
}

fn place_vertical_empty_paragraph(
    pages: &mut Vec<ActiveColumnPage>,
    cursor: &mut PaginationCursor<'_>,
    p: &Arc<BuiltParagraphLines>,
    settlement: &mut FieldSettlementState,
) -> Result<(), LayoutError> {
    let default_compat = CompatibilityProfile::default();
    let compat = cursor.oracle.map_or(&default_compat, |o| o.read.compat);
    let stacks_rl = p.vertical_mode.stacks_right_to_left();
    let empty_w = p.empty_line_height_pt.max(1.0);
    if !cursor.virtual_unbounded {
        let needs_advance = {
            let ap = active_page(pages)?;
            let at_top = at_column_top(Some(ap));
            let col_idx = ap.cur_col_idx;
            let col_x0 = ap.spec.margin_left_pt + ap.spec.columns[col_idx].x_offset_pt;
            let col_w = ap.spec.columns[col_idx].width_pt;
            if !at_top && (!ap.last_flow_vertical || ap.last_vert_stacks_rl != stacks_rl) {
                let top_y = if ap.last_flow_vertical {
                    ap.v_band_bottom_pt
                } else {
                    ap.cursor_y
                };
                let rem_h = (ap.col_bottom_pt() - top_y).max(0.0);
                rem_h < empty_w.max(18.0)
            } else {
                let avail = vertical_col_avail_width(ap, col_x0, col_w, stacks_rl);
                !at_top && avail < empty_w
            }
        };
        if needs_advance {
            advance_column_or_page_with_oracle(
                pages,
                cursor.sec_spec,
                cursor.sec_idx,
                cursor.sec_page_idx,
                cursor.page_num_counter,
                cursor.oracle,
            )?;
        }
    }
    let ap = active_page_mut(pages)?;
    let starts_new_v_band =
        at_column_top(Some(ap)) || !ap.last_flow_vertical || ap.last_vert_stacks_rl != stacks_rl;
    if !at_column_top(Some(ap)) && !ap.last_flow_vertical {
        let extra_after = ap
            .last_para_in_col
            .as_deref()
            .map_or(0.0, |prev_p| prev_p.para_style.space_after_pt);
        ap.cursor_y = (ap.cursor_y + extra_after).min(ap.col_bottom_pt());
    }
    ap.sync_for_vertical_flow(stacks_rl);
    let treat_as_top = starts_new_v_band;
    let (gap, sb_col, ctx_applied) = compute_inter_paragraph_gap_for_page(
        ap,
        p,
        treat_as_top,
        cursor.fixed_spacing,
        compat,
    );
    let col_idx = ap.cur_col_idx;
    let y0 = ap.v_band_top_pt;
    let y1 = if cursor.virtual_unbounded {
        y0 + p.inline_budget_pt
    } else {
        ap.col_bottom_pt().max(y0 + 12.0)
    };
    let (x0, x1, next_v_x) = if stacks_rl {
        let xr = ap.cursor_v_x - gap;
        (xr - empty_w, xr, xr - empty_w)
    } else {
        let xl = ap.cursor_v_x + gap;
        (xl, xl + empty_w, xl + empty_w)
    };
    let rect = Rect::new(x0, y0, x1, y1);
    let caret_y = if p.vertical_mode.flows_bottom_to_top() {
        y1 - p.empty_caret_x_rel
    } else {
        y0 + p.empty_caret_x_rel
    };
    ap.col_blocks[col_idx].push(BlockBox::Paragraph(Arc::new(ParagraphBox {
        part_id: p.part_id.clone(),
        paragraph_id: p.paragraph_id,
        style_id: p.style_id.clone(),
        rect,
        content_rect: rect,
        utf16_len: p.utf16_len,
        is_rtl: p.is_rtl,
        empty_line_height_pt: empty_w,
        empty_baseline_y_pt: caret_y,
        empty_caret_x_pt: x0 + 0.5 * empty_w,
        lines: Arc::from(Vec::new()),
        borders: Arc::from(Vec::new()),
        shadings: Arc::from(Vec::new()),
        proof_spans: Arc::from(Vec::new()),
        proof_squiggles: Arc::from(Vec::new()),
        space_before_collapsed_pt: sb_col,
        space_after_collapsed_pt: p.para_style.space_after_pt,
        contextual_spacing_applied: ctx_applied,
        keep_next: p.para_style.keep_next(),
        keep_lines: p.para_style.keep_lines(),
        page_break_before: p.para_style.page_break_before(),
        vertical_mode: p.vertical_mode,
        sdt_controls: Arc::from(Vec::new()),
    })));
    ap.cursor_v_x = next_v_x;
    ap.v_band_bottom_pt = ap.v_band_bottom_pt.max(y1);
    ap.cursor_y = ap.cursor_y.max(ap.v_band_bottom_pt);
    ap.last_para_in_col = Some(Arc::clone(p));
    ap.continued_border_para = None;
    ap.after_explicit_page_break = false;
    record_settled_para_metadata(pages.last(), p, cursor.collect_tc, settlement);
    Ok(())
}

fn place_vertical_paragraph_across_pages(
    pages: &mut Vec<ActiveColumnPage>,
    mut cursor: PaginationCursor<'_>,
    p: &Arc<BuiltParagraphLines>,
    next_para: Option<&BuiltParagraphLines>,
    settlement: &mut FieldSettlementState,
) -> Result<(), LayoutError> {
    if !cursor.virtual_unbounded
        && p.para_style.page_break_before()
        && !at_column_top(pages.last())
    {
        *cursor.page_num_counter += 1;
        *cursor.sec_page_idx += 1;
        start_new_page_with_oracle(
            pages,
            cursor.sec_spec,
            cursor.sec_idx,
            *cursor.sec_page_idx,
            *cursor.page_num_counter,
            false,
            cursor.oracle,
        )?;
    }
    if p.lines.is_empty() {
        return place_vertical_empty_paragraph(pages, &mut cursor, p, settlement);
    }

    let default_compat = CompatibilityProfile::default();
    let compat = cursor.oracle.map_or(&default_compat, |o| o.read.compat);
    let stacks_rl = p.vertical_mode.stacks_right_to_left();
    let btt = p.vertical_mode.flows_bottom_to_top();
    let mut active_lines = Cow::Borrowed(p.lines.as_slice());
    let mut lines_col_len = p.inline_budget_pt;
    let mut rebroken_here = false;
    let mut line_start = 0usize;
    let mut recorded_start = false;

    while line_start < active_lines.len() {
        let is_first_frag = line_start == 0;
        let (gap, sb_col, ctx_applied, avail_w, is_top, start_x, col_y0, band_avail_h) = {
            let ap = active_page_mut(pages)?;
            let at_top = at_column_top(Some(ap));
            let starts_new_v_band =
                at_top || !ap.last_flow_vertical || ap.last_vert_stacks_rl != stacks_rl;
            if !at_top && !ap.last_flow_vertical {
                let extra_after = ap
                    .last_para_in_col
                    .as_deref()
                    .map_or(0.0, |prev_p| prev_p.para_style.space_after_pt);
                ap.cursor_y = (ap.cursor_y + extra_after).min(ap.col_bottom_pt());
            }
            ap.sync_for_vertical_flow(stacks_rl);
            let col_idx = ap.cur_col_idx;
            let col_x0 = ap.spec.margin_left_pt + ap.spec.columns[col_idx].x_offset_pt;
            let col_w = ap.spec.columns[col_idx].width_pt;
            let treat_as_top = starts_new_v_band;
            let (g, sb, ca) = if is_first_frag {
                compute_inter_paragraph_gap_for_page(
                    ap,
                    p,
                    treat_as_top,
                    cursor.fixed_spacing,
                    compat,
                )
            } else {
                (0.0, 0.0, false)
            };
            let raw_avail = vertical_col_avail_width(ap, col_x0, col_w, stacks_rl);
            let eff_avail = (raw_avail - g).max(0.0);
            let sx = if stacks_rl {
                ap.cursor_v_x - g
            } else {
                ap.cursor_v_x + g
            };
            let rem_h = (ap.col_bottom_pt() - ap.v_band_top_pt).max(0.0);
            (g, sb, ca, eff_avail, treat_as_top, sx, ap.v_band_top_pt, rem_h)
        };
        let _ = gap;
        let needs_band_rebreak = p.para_style.alignment != crate::cascade::ParagraphAlignment::Left
            || active_lines
                .iter()
                .any(|l| vertical_line_band_span(l, btt, lines_col_len) > band_avail_h + 0.5);
        if !cursor.virtual_unbounded
            && line_start == 0
            && !rebroken_here
            && band_avail_h < lines_col_len - 0.5
            && !p.reflow.atoms.is_empty()
            && band_avail_h >= p.empty_line_height_pt.max(12.0)
            && needs_band_rebreak
            && let Some(orcl) = cursor.oracle
        {
            let rebroken = rebreak_vertical_lines_to_height(p, band_avail_h, orcl)?;
            if !rebroken.is_empty() {
                active_lines = Cow::Owned(rebroken);
                lines_col_len = band_avail_h;
                rebroken_here = true;
            }
        }
        let rem_slice = &active_lines[line_start..];
        let allow_one = is_top || cursor.virtual_unbounded;
        let take = fit_vertical_line_count(rem_slice, avail_w, allow_one);
        if take == 0 {
            advance_fragment_page_break(pages, &mut cursor, false)?;
            rebroken_here = false;
            continue;
        }
        let slice = &rem_slice[..take];
        let slice_h = slice
            .iter()
            .map(|l| vertical_line_band_span(l, btt, lines_col_len))
            .fold(0.0_f64, f64::max);
        if !cursor.virtual_unbounded
            && let Some(ap) = pages.last()
            && ap.v_band_top_pt > ap.col_top_pt() + 0.5
            && slice_h > band_avail_h + 0.5
        {
            advance_fragment_page_break(pages, &mut cursor, false)?;
            if line_start == 0 && rebroken_here {
                active_lines = Cow::Borrowed(p.lines.as_slice());
                lines_col_len = p.inline_budget_pt;
            }
            rebroken_here = false;
            continue;
        }
        let line_y_shift = if p.vertical_mode.flows_bottom_to_top() && !cursor.virtual_unbounded {
            (col_y0 + band_avail_h) - lines_col_len
        } else {
            col_y0
        };
        let (frag_lines, content_rect, next_v_x) =
            stack_vertical_frag_lines(slice, start_x, line_y_shift, stacks_rl);
        let ended_explicit_page = slice.last().is_some_and(|l| l.ended_by_page_break);
        let total_lines = active_lines.len();
        let is_final_frag = line_start + take == total_lines;
        let space_after_col = if is_final_frag
            && !next_para.is_some_and(|np| should_collapse_contextual(p, np))
        {
            p.para_style.space_after_pt
        } else {
            0.0
        };
        let ap = active_page_mut(pages)?;
        let col_idx = ap.cur_col_idx;
        ap.col_blocks[col_idx].push(BlockBox::Paragraph(Arc::new(ParagraphBox {
            part_id: p.part_id.clone(),
            paragraph_id: p.paragraph_id,
            style_id: p.style_id.clone(),
            rect: content_rect,
            content_rect,
            utf16_len: p.utf16_len,
            is_rtl: p.is_rtl,
            empty_line_height_pt: p.empty_line_height_pt,
            empty_baseline_y_pt: if p.vertical_mode.flows_bottom_to_top() {
                content_rect.y1 - p.empty_caret_x_rel
            } else {
                col_y0 + p.empty_caret_x_rel
            },
            empty_caret_x_pt: content_rect.x0 + 0.5 * p.empty_line_height_pt,
            lines: Arc::from(frag_lines),
            borders: Arc::from(Vec::new()),
            shadings: Arc::from(Vec::new()),
            proof_spans: Arc::from(Vec::new()),
            proof_squiggles: Arc::from(Vec::new()),
            space_before_collapsed_pt: if is_first_frag { sb_col } else { 0.0 },
            space_after_collapsed_pt: space_after_col,
            contextual_spacing_applied: ctx_applied,
            keep_next: p.para_style.keep_next(),
            keep_lines: p.para_style.keep_lines(),
            page_break_before: p.para_style.page_break_before(),
            vertical_mode: p.vertical_mode,
            sdt_controls: Arc::from(Vec::new()),
        })));
        ap.cursor_v_x = next_v_x;
        ap.v_band_bottom_pt = ap.v_band_bottom_pt.max(content_rect.y1);
        ap.cursor_y = ap.cursor_y.max(ap.v_band_bottom_pt);
        ap.last_para_in_col = Some(Arc::clone(p));
        ap.continued_border_para = None;
        ap.after_explicit_page_break = false;
        if !recorded_start {
            recorded_start = true;
            record_settled_para_metadata(pages.last(), p, cursor.collect_tc, settlement);
        }
        line_start += take;
        if (line_start < total_lines || ended_explicit_page) && !cursor.virtual_unbounded {
            advance_fragment_page_break(pages, &mut cursor, ended_explicit_page)?;
        }
    }
    Ok(())
}

fn paginate_paragraph_item(
    pages_in_prog: &mut Vec<ActiveColumnPage>,
    mut cursor: PaginationCursor<'_>,
    p: &Arc<BuiltParagraphLines>,
    next_para_opt: Option<&BuiltParagraphLines>,
    pg_brk_next: bool,
    end_behavior: ParaSecEndBehavior,
    settlement: &mut FieldSettlementState,
) -> Result<(), LayoutError> {
    if let Some(dc) = p.para_style.drop_cap.as_deref() {
        return paginate_drop_cap_paragraph(
            pages_in_prog,
            cursor,
            p,
            next_para_opt,
            settlement,
            dc,
        );
    }
    let pair_start_loc = pages_in_prog
        .last()
        .map(|ap| (ap.page_index, ap.cur_col_idx));
    let pending_clear_y = if pages_in_prog
        .last()
        .is_some_and(|ap| ap.drop_cap_pair_active)
    {
        pages_in_prog.last().and_then(|ap| ap.drop_cap_min_clear_y)
    } else {
        if let Some(ap) = pages_in_prog.last_mut()
            && let Some(clear_y) = ap.drop_cap_min_clear_y.take()
        {
            ap.cursor_y = ap.cursor_y.max(clear_y);
        }
        None
    };

    let sec_spec = cursor.sec_spec;
    let cur_sec_idx = cursor.sec_idx;
    if !cursor.virtual_unbounded
        && p.para_style.page_break_before()
        && !at_column_top(pages_in_prog.last())
    {
        *cursor.page_num_counter += 1;
        *cursor.sec_page_idx += 1;
        start_new_page_with_oracle(
            pages_in_prog,
            sec_spec,
            cur_sec_idx,
            *cursor.sec_page_idx,
            *cursor.page_num_counter,
            false,
            cursor.oracle,
        )?;
    }

    if !cursor.virtual_unbounded && p.only_page_break {
        let default_compat = CompatibilityProfile::default();
        let compat = cursor.oracle.map_or(&default_compat, |o| o.read.compat);
        if end_behavior.suppress_trailing_page_break {
            emit_empty_or_single_para_on_current_col(
                pages_in_prog.last_mut(),
                p,
                cursor.fixed_spacing,
                compat,
            );
            record_settled_para_metadata(pages_in_prog.last(), p, cursor.collect_tc, settlement);
            return Ok(());
        }
        if !pg_brk_next {
            emit_empty_or_single_para_on_current_col(
                pages_in_prog.last_mut(),
                p,
                cursor.fixed_spacing,
                compat,
            );
        }
        *cursor.page_num_counter += 1;
        *cursor.sec_page_idx += 1;
        start_new_page_with_oracle(
            pages_in_prog,
            sec_spec,
            cur_sec_idx,
            *cursor.sec_page_idx,
            *cursor.page_num_counter,
            false,
            cursor.oracle,
        )?;
        if let Some(ap) = pages_in_prog.last_mut() {
            ap.after_explicit_page_break = true;
        }
        if pg_brk_next {
            emit_empty_or_single_para_on_current_col(
                pages_in_prog.last_mut(),
                p,
                cursor.fixed_spacing,
                compat,
            );
        }
        record_settled_para_metadata(pages_in_prog.last(), p, cursor.collect_tc, settlement);
        return Ok(());
    }

    place_paragraph_across_pages(
        pages_in_prog,
        PaginationCursor {
            sec_spec,
            sec_idx: cur_sec_idx,
            sec_page_idx: cursor.sec_page_idx,
            page_num_counter: cursor.page_num_counter,
            fixed_spacing: cursor.fixed_spacing,
            collect_tc: cursor.collect_tc,
            oracle: cursor.oracle,
            virtual_unbounded: cursor.virtual_unbounded,
        },
        p,
        next_para_opt,
        end_behavior.absorb_empty_sec_term_overflow,
        settlement,
    )?;

    if let Some(ap) = pages_in_prog.last_mut() {
        ap.drop_cap_pair_active = false;
        if let Some(clear_y) = pending_clear_y
            && Some((ap.page_index, ap.cur_col_idx)) == pair_start_loc
        {
            ap.cursor_y = ap.cursor_y.max(clear_y);
            ap.drop_cap_min_clear_y = None;
        }
    }

    if !cursor.virtual_unbounded {
        if !end_behavior.suppress_trailing_page_break
            && p.lines.last().is_some_and(|l| l.ended_by_page_break)
        {
            *cursor.page_num_counter += 1;
            *cursor.sec_page_idx += 1;
            start_new_page_with_oracle(
                pages_in_prog,
                sec_spec,
                cur_sec_idx,
                *cursor.sec_page_idx,
                *cursor.page_num_counter,
                false,
                cursor.oracle,
            )?;
            if let Some(ap) = pages_in_prog.last_mut() {
                ap.after_explicit_page_break = true;
            }
        } else if p.lines.last().is_some_and(line_has_column_break) {
            advance_column_or_page_cursor(pages_in_prog, &mut cursor)?;
        }
    }
    Ok(())
}

pub(crate) fn start_new_page_with_oracle(
    pages: &mut Vec<ActiveColumnPage>,
    spec: &SectionSpec,
    section_index: usize,
    section_page_index: usize,
    display_page_number: u32,
    is_blank_filler: bool,
    oracle: Option<PageMarginOracle<'_>>,
) -> Result<(), LayoutError> {
    if pages.len() >= MAX_LAYOUT_PAGES {
        return Err(LayoutError::ResourceLimitExceeded(format!(
            "document exceeded {MAX_LAYOUT_PAGES} pages"
        )));
    }
    let page_index = pages.len();
    let (formatted, _) = if let Some(orcl) = oracle {
        format_page_number_with_chapter(
            display_page_number,
            spec,
            page_index,
            orcl.prev_settlement,
            &orcl.read.style_meta.aliases,
        )
    } else {
        (
            format_number_or_picture(display_page_number, spec.pg_num_fmt, None),
            None,
        )
    };
    let formatted = Arc::from(formatted);
    let mut eff_spec = spec.clone();
    let num_cols = spec.columns.len().max(1);
    let res = if let Some(orcl) = oracle {
        orcl.resolve_open_margins(
            spec,
            section_index,
            page_index,
            section_page_index,
            display_page_number,
            is_blank_filler,
        )?
    } else {
        let t = spec.margin_top_pt;
        let b = (spec.height_pt - spec.margin_bottom_pt).max(t + 18.0);
        OpenMarginResolution {
            margin_left_pt: spec.margin_left_pt,
            margin_right_pt: spec.margin_right_pt,
            effective_top_pt: t,
            effective_bottom_pt: b,
            body_bottom_pt: b,
            col_bottom_limits: vec![b; num_cols],
            wrap_obstacles: Vec::new(),
        }
    };
    eff_spec.margin_left_pt = res.margin_left_pt;
    eff_spec.margin_right_pt = res.margin_right_pt;
    eff_spec.margin_top_pt = res.effective_top_pt;
    eff_spec.margin_bottom_pt = (eff_spec.height_pt - res.body_bottom_pt).max(0.0);

    let col_blocks = vec![Vec::new(); num_cols];
    let cursor_v_x = initial_vertical_col_x(&eff_spec, 0);
    let last_vert_stacks_rl = eff_spec.text_direction.stacks_right_to_left();
    pages.push(ActiveColumnPage {
        page_index,
        display_page_number,
        formatted_page_number: formatted,
        section_index,
        active_band_section_index: section_index,
        col_section_indices: vec![section_index; num_cols],
        section_page_index,
        spec: eff_spec,
        raw_spec: spec.clone(),
        band_top_pt: res.effective_top_pt,
        raw_eff_top_pt: res.effective_top_pt,
        raw_eff_bottom_pt: res.effective_bottom_pt,
        col_bottom_limits: res.col_bottom_limits,
        is_blank_filler,
        cur_col_idx: 0,
        cursor_y: res.effective_top_pt,
        cursor_v_x,
        v_band_top_pt: res.effective_top_pt,
        v_band_bottom_pt: res.effective_top_pt,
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
        wrap_obstacles: res.wrap_obstacles,
        receives_fn_overflow_from_prev: false,
        drop_cap_min_clear_y: None,
        drop_cap_pair_active: false,
        after_explicit_page_break: false,
    });
    Ok(())
}

pub(crate) fn advance_column_or_page_with_oracle(
    pages: &mut Vec<ActiveColumnPage>,
    spec: &SectionSpec,
    section_index: usize,
    section_page_idx: &mut usize,
    page_num_counter: &mut u32,
    oracle: Option<PageMarginOracle<'_>>,
) -> Result<(), LayoutError> {
    let carried_border_para = pages.last().and_then(|ap| {
        ap.last_para_in_col.clone().or_else(|| {
            ap.col_blocks
                .get(ap.cur_col_idx)
                .is_some_and(Vec::is_empty)
                .then(|| ap.continued_border_para.clone())
                .flatten()
        })
    });
    if let Some(cur) = pages.last_mut()
        && cur.cur_col_idx + 1 < cur.spec.columns.len()
    {
        cur.cur_col_idx += 1;
        cur.cursor_y = cur.band_top_pt;
        cur.cursor_v_x = initial_vertical_col_x(&cur.spec, cur.cur_col_idx);
        cur.v_band_top_pt = cur.band_top_pt;
        cur.v_band_bottom_pt = cur.band_top_pt;
        cur.last_flow_vertical = false;
        cur.last_vert_stacks_rl = cur.spec.text_direction.stacks_right_to_left();
        cur.last_para_in_col = None;
        cur.continued_border_para = carried_border_para;
        cur.drop_cap_min_clear_y = None;
        cur.drop_cap_pair_active = false;
        cur.after_explicit_page_break = false;
        cur.active_band_section_index = section_index;
        for col_sec in cur.col_section_indices.iter_mut().skip(cur.cur_col_idx) {
            *col_sec = section_index;
        }
        return Ok(());
    }
    *page_num_counter += 1;
    *section_page_idx += 1;
    start_new_page_with_oracle(
        pages,
        spec,
        section_index,
        *section_page_idx,
        *page_num_counter,
        false,
        oracle,
    )?;
    if let Some(new_ap) = pages.last_mut() {
        new_ap.continued_border_para = carried_border_para;
    }
    Ok(())
}

pub(crate) fn advance_column_or_page_cursor(
    pages: &mut Vec<ActiveColumnPage>,
    cursor: &mut PaginationCursor<'_>,
) -> Result<(), LayoutError> {
    advance_column_or_page_with_oracle(
        pages,
        cursor.sec_spec,
        cursor.sec_idx,
        cursor.sec_page_idx,
        cursor.page_num_counter,
        cursor.oracle,
    )
}

pub(crate) fn at_column_top(page: Option<&ActiveColumnPage>) -> bool {
    let Some(p) = page else {
        return true;
    };
    p.col_blocks.get(p.cur_col_idx).is_none_or(Vec::is_empty)
}

fn emit_empty_or_single_para_on_current_col(
    page: Option<&mut ActiveColumnPage>,
    p: &Arc<BuiltParagraphLines>,
    fixed_spacing: bool,
    compat: &CompatibilityProfile,
) {
    let Some(ap) = page else {
        return;
    };
    let col_idx = ap.cur_col_idx;
    let col_x0 = ap.spec.margin_left_pt + ap.spec.columns[col_idx].x_offset_pt;
    let col_w = ap.spec.columns[col_idx].width_pt;
    let is_even = ap.display_page_number.is_multiple_of(2);
    let eff_style = effective_para_style_for_page(&p.para_style, is_even);
    let eff_caret_x_rel = if p.para_style.mirror_indents() && is_even {
        let grid_pitch = ap.spec.char_grid_spec().char_pitch_pt(p.reflow.default_ea_font_size_pt);
        compute_empty_caret_x_rel(&eff_style, col_w, grid_pitch)
    } else {
        p.empty_caret_x_rel
    };
    let (gap, _, _) = compute_inter_paragraph_gap_for_page(
        ap,
        p,
        at_column_or_drop_cap_pair_top(Some(ap)),
        fixed_spacing,
        compat,
    );
    if !p.floating_anchors.is_empty() {
        resolve_paragraph_floating_anchors(ap, p, gap, compat);
    }
    let y0 = ap.cursor_y + gap;
    let h = p.empty_line_height_pt;
    let rect = Rect::new(col_x0, y0, col_x0 + col_w, y0 + h);
    let sdt_controls = resolve_sdt_controls_for_fragment(
        &p.sdt_controls,
        &[],
        rect,
        col_x0 + eff_caret_x_rel,
        y0 + p.empty_baseline_y_pt,
        p.empty_line_height_pt,
    );
    ap.col_blocks[col_idx].push(BlockBox::Paragraph(Arc::new(ParagraphBox {
        part_id: p.part_id.clone(),
        paragraph_id: p.paragraph_id,
        style_id: p.style_id.clone(),
        rect,
        content_rect: rect,
        utf16_len: p.utf16_len,
        is_rtl: p.is_rtl,
        empty_line_height_pt: p.empty_line_height_pt,
        empty_baseline_y_pt: y0 + p.empty_baseline_y_pt,
        empty_caret_x_pt: col_x0 + eff_caret_x_rel,
        lines: Arc::from(Vec::new()),
        borders: Arc::from(Vec::new()),
        shadings: Arc::from(Vec::new()),
        proof_spans: Arc::from(Vec::new()),
        proof_squiggles: Arc::from(Vec::new()),
        space_before_collapsed_pt: gap,
        space_after_collapsed_pt: p.para_style.space_after_pt,
        contextual_spacing_applied: false,
        keep_next: p.para_style.keep_next(),
        keep_lines: p.para_style.keep_lines(),
        page_break_before: p.para_style.page_break_before(),
        vertical_mode: p.vertical_mode,
        sdt_controls,
    })));
    ap.cursor_y = y0 + h;
    ap.last_para_in_col = Some(Arc::clone(p));
    ap.continued_border_para = None;
    ap.after_explicit_page_break = false;
}

fn union_opt_rect(acc: Option<Rect>, next: Rect) -> Option<Rect> {
    Some(match acc {
        Some(prev) => Rect::new(
            prev.x0.min(next.x0),
            prev.y0.min(next.y0),
            prev.x1.max(next.x1),
            prev.y1.max(next.y1),
        ),
        None => next,
    })
}

fn accumulate_run_sdt_rect(
    run: &PositionedRun,
    line_y0: f64,
    line_y1: f64,
    start_u16: u32,
    end_u16: u32,
    mut bounds: Option<Rect>,
) -> Option<Rect> {
    let run_end = run.utf16_start.saturating_add(run.utf16_len);
    if run.utf16_len == 0 || run_end <= start_u16 || run.utf16_start >= end_u16 {
        return bounds;
    }
    let mut matched_glyph = false;
    for g in run.glyphs.iter() {
        let g_end = g.cluster_utf16.saturating_add(u32::from(g.utf16_len));
        let overlaps = if g.utf16_len > 0 {
            g.cluster_utf16 < end_u16 && g_end > start_u16
        } else {
            g.cluster_utf16 >= start_u16 && g.cluster_utf16 < end_u16
        };
        if overlaps {
            matched_glyph = true;
            bounds = union_opt_rect(
                bounds,
                Rect::new(
                    f64::from(g.x_pt),
                    line_y0,
                    f64::from(g.x_pt + g.advance_pt),
                    line_y1,
                ),
            );
        }
    }
    if !matched_glyph {
        bounds = union_opt_rect(
            bounds,
            Rect::new(run.x_pt, line_y0, run.x_pt + run.width_pt, line_y1),
        );
    }
    bounds
}

fn resolve_non_empty_inline_sdt_rect(
    lines: &[LineBox],
    start_u16: u32,
    end_u16: u32,
) -> Option<Rect> {
    let mut bounds: Option<Rect> = None;
    for line in lines {
        for run in line.runs.iter() {
            bounds = accumulate_run_sdt_rect(
                run,
                line.rect.y0,
                line.rect.y1,
                start_u16,
                end_u16,
                bounds,
            );
        }
        for spacer in line.spacers.iter() {
            let sp_end = spacer.utf16_start.saturating_add(spacer.utf16_len);
            if spacer.utf16_len > 0 && spacer.utf16_start < end_u16 && sp_end > start_u16 {
                bounds = union_opt_rect(
                    bounds,
                    Rect::new(
                        spacer.x_pt,
                        spacer.y_pt,
                        spacer.x_pt + spacer.width_pt,
                        spacer.y_pt + spacer.height_pt,
                    ),
                );
            }
        }
    }
    bounds.map(|r| Rect::new(r.x0, r.y0, r.x1.max(r.x0 + 8.0), r.y1.max(r.y0 + 10.0)))
}

fn resolve_empty_inline_sdt_rect(
    lines: &[LineBox],
    start_u16: u32,
    content_rect: Rect,
    empty_caret_x_pt: f64,
    empty_baseline_y_pt: f64,
    empty_line_height_pt: f64,
) -> Option<Rect> {
    if lines.is_empty() {
        let h = empty_line_height_pt.max(12.0);
        let x0 = empty_caret_x_pt;
        let x1 = if content_rect.x1 > x0 + 18.0 {
            (x0 + 72.0).min(content_rect.x1)
        } else {
            x0 + 24.0
        };
        return Some(Rect::new(
            x0,
            empty_baseline_y_pt - h,
            x1,
            empty_baseline_y_pt,
        ));
    }
    let line = lines
        .iter()
        .find(|l| l.utf16_start <= start_u16 && start_u16 <= l.utf16_end)?;
    let mut caret_x = line.rect.x0.max(content_rect.x0);
    'outer: for run in line.runs.iter() {
        for g in run.glyphs.iter() {
            if g.cluster_utf16 == start_u16 {
                caret_x = f64::from(g.x_pt);
                break 'outer;
            }
            if g.cluster_utf16.saturating_add(u32::from(g.utf16_len)) == start_u16 {
                caret_x = f64::from(g.x_pt + g.advance_pt);
            }
        }
    }
    let x1 = if content_rect.x1 > caret_x + 18.0 {
        (caret_x + 72.0).min(content_rect.x1)
    } else {
        caret_x + 24.0
    };
    Some(Rect::new(
        caret_x,
        line.rect.y0,
        x1,
        line.rect.y1.max(line.rect.y0 + 12.0),
    ))
}

pub(crate) fn resolve_sdt_controls_for_fragment(
    controls: &[SdtControlBox],
    lines: &[LineBox],
    content_rect: Rect,
    empty_caret_x_pt: f64,
    empty_baseline_y_pt: f64,
    empty_line_height_pt: f64,
) -> Arc<[SdtControlBox]> {
    if controls.is_empty() {
        return Arc::from([]);
    }
    let mut resolved = Vec::with_capacity(controls.len());
    for ctl in controls {
        let rect = match ctl.utf16_range {
            None => {
                if content_rect.width() > 4.0 && content_rect.height() > 4.0 {
                    Some(content_rect)
                } else {
                    let h = empty_line_height_pt.max(12.0);
                    Some(Rect::new(
                        empty_caret_x_pt,
                        empty_baseline_y_pt - h,
                        content_rect.x1.max(empty_caret_x_pt + 24.0),
                        empty_baseline_y_pt,
                    ))
                }
            }
            Some((s, e)) if s < e => resolve_non_empty_inline_sdt_rect(lines, s, e),
            Some((s, _)) => resolve_empty_inline_sdt_rect(
                lines,
                s,
                content_rect,
                empty_caret_x_pt,
                empty_baseline_y_pt,
                empty_line_height_pt,
            ),
        };
        if let Some(r) = rect {
            let mut copy = ctl.clone();
            copy.rect = r;
            resolved.push(copy);
        }
    }
    Arc::from(resolved)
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

fn active_page(pages: &[ActiveColumnPage]) -> Result<&ActiveColumnPage, LayoutError> {
    pages.last().ok_or_else(|| {
        LayoutError::InvalidDefinition("layout pagination missing active page".to_owned())
    })
}

fn active_page_mut(pages: &mut [ActiveColumnPage]) -> Result<&mut ActiveColumnPage, LayoutError> {
    pages.last_mut().ok_or_else(|| {
        LayoutError::InvalidDefinition("layout pagination missing active page".to_owned())
    })
}

pub(crate) fn effective_para_style_for_page<'a>(
    para_style: &'a ResolvedParagraphStyle,
    is_even_page: bool,
) -> Cow<'a, ResolvedParagraphStyle> {
    if is_even_page
        && para_style.mirror_indents()
        && (para_style.indent_left_pt - para_style.indent_right_pt).abs() > 1e-6
    {
        let mut mirrored = para_style.clone();
        std::mem::swap(&mut mirrored.indent_left_pt, &mut mirrored.indent_right_pt);
        Cow::Owned(mirrored)
    } else {
        Cow::Borrowed(para_style)
    }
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

fn shift_tail_lines_for_mirror(
    lines: &mut [LineBox],
    para_style: &ResolvedParagraphStyle,
    to_mirrored: bool,
) {
    let raw_dx = if para_style.bidi() {
        para_style.indent_left_pt - para_style.indent_right_pt
    } else {
        para_style.indent_right_pt - para_style.indent_left_pt
    };
    let dx = if to_mirrored { raw_dx } else { -raw_dx };
    if dx.abs() <= 1e-6 {
        return;
    }
    for line in lines {
        shift_line_contents_xy(line, dx, 0.0, true);
    }
}

fn maybe_sync_mirror_indents_for_page(
    ap: &ActiveColumnPage,
    p: &BuiltParagraphLines,
    oracle: Option<PageMarginOracle<'_>>,
    st: &mut AcrossPageLoopState<'_>,
) -> Result<(), LayoutError> {
    if !p.para_style.mirror_indents()
        || (p.para_style.indent_left_pt - p.para_style.indent_right_pt).abs() <= 1e-6
    {
        return Ok(());
    }
    let need_mirror = ap.display_page_number.is_multiple_of(2);
    if need_mirror == st.cur_lines_mirrored {
        return Ok(());
    }
    let col_w = ap.spec.columns[ap.cur_col_idx].width_pt;
    if !p.reflow.atoms.is_empty()
        && let Some(orcl) = oracle
    {
        let eff_style = effective_para_style_for_page(&p.para_style, need_mirror);
        let paragraph_composer = orcl
            .read
            .options
            .paragraph_composer
            .unwrap_or_else(|| orcl.read.compat.paragraph_composer());
        let line_ctx = LineBuildCtx {
            part_id: &p.part_id,
            paragraph_id: p.paragraph_id,
            para_style: eff_style.as_ref(),
            marker: p.reflow.marker_resolved.as_ref(),
            col_width: col_w,
            default_tab_stop_pt: p.reflow.default_tab_stop_pt,
            compat: orcl.read.compat,
            measurer: orcl.read.measurer,
            empty_ascent_pt: p.empty_baseline_y_pt,
            empty_height_pt: p.empty_line_height_pt,
            para_has_cjk: p.reflow.para_has_cjk,
            grid_pitch_pt: p.reflow.effective_grid_pitch,
            char_grid: p.reflow.char_grid,
            default_ea_font_size_pt: p.reflow.default_ea_font_size_pt,
            kinsoku_settings: orcl.read.cascade.kinsoku_settings(),
            default_ea_lang: orcl.read.cascade.default_east_asia_lang(),
            note_marks: Some(orcl.note_marks),
            active_note_id: None,
            display_math_align: p.reflow.display_math_align,
            change_markers: &p.reflow.change_markers,
            ppr_change_author: p.reflow.ppr_change_author,
            has_section_break: p.reflow.has_section_break,
            no_wrap: false,
            vertical_mode: p.vertical_mode,
            paragraph_composer,
            hyphenation: orcl.read.hyphenation,
            hyphenators: orcl.read.hyphenators,
        };
        let rebuilt = if st.line_start == 0 {
            if st.suppressed_boundary_lines.is_empty() {
                Some(break_atoms_into_lines(&line_ctx, &p.reflow.atoms)?)
            } else {
                let (lines, _) = break_atoms_greedy_from(
                    &line_ctx,
                    &p.reflow.atoms,
                    0,
                    &st.suppressed_boundary_lines,
                )?;
                Some(lines)
            }
        } else {
            let boundary_u16 = st.cur_lines[st.line_start].utf16_start;
            slice_atoms_for_line_tail(&p.reflow.atoms, &st.cur_lines[..st.line_start], boundary_u16)
                .map(|tail_atoms| {
                    let (tail_lines, _) = break_atoms_greedy_from(
                        &line_ctx,
                        &tail_atoms,
                        st.line_start,
                        &st.suppressed_boundary_lines,
                    )?;
                    let mut combined = Vec::with_capacity(st.line_start + tail_lines.len());
                    combined.extend_from_slice(&st.cur_lines[..st.line_start]);
                    combined.extend(tail_lines);
                    Ok::<Vec<LineBox>, LayoutError>(combined)
                })
                .transpose()?
        };
        if let Some(updated) = rebuilt {
            st.total_lines = updated.len();
            st.cur_lines = Cow::Owned(updated);
            st.cur_lines_mirrored = need_mirror;
            return Ok(());
        }
    }
    let mut owned = st.cur_lines.as_ref().to_vec();
    shift_tail_lines_for_mirror(&mut owned[st.line_start..], &p.para_style, need_mirror);
    st.cur_lines = Cow::Owned(owned);
    st.cur_lines_mirrored = need_mirror;
    Ok(())
}

fn run_across_page_step(
    pages: &mut Vec<ActiveColumnPage>,
    cursor: &mut PaginationCursor<'_>,
    p: &Arc<BuiltParagraphLines>,
    next_para: Option<&BuiltParagraphLines>,
    settlement: &mut FieldSettlementState,
    st: &mut AcrossPageLoopState<'_>,
) -> Result<bool, LayoutError> {
    let is_first_frag = st.line_start == 0;
    if is_first_frag && !cursor.virtual_unbounded {
        match prepare_first_frag_and_maybe_reflow(
            pages,
            cursor,
            p,
            next_para,
            settlement,
            st.compat,
            &mut st.first_anchors_ck,
        )? {
            Some(WrapReflowStep::Done) => return Ok(true),
            Some(WrapReflowStep::RetryAfterMoveFirstFrag) => return Ok(false),
            None => {}
        }
    }

    maybe_sync_mirror_indents_for_page(active_page(pages)?, p, cursor.oracle, st)?;

    let plan = compute_across_page_frag_plan(
        active_page(pages)?,
        p,
        next_para,
        &st.cur_lines[st.line_start..],
        is_first_frag,
        cursor,
    );
    if plan.move_whole_to_next {
        if is_first_frag && let Some(ck) = st.first_anchors_ck.take() {
            rollback_page_anchors(active_page_mut(pages)?, ck);
        }
        advance_fragment_page_break(pages, cursor, false)?;
        return Ok(false);
    }
    st.first_anchors_ck = None;

    let mut take = plan.take;
    if !cursor.virtual_unbounded
        && plan.frag_break_kind.is_none()
        && st.line_start + take < st.total_lines
        && st.cur_lines[st.line_start + take - 1].ended_with_hyphen
        && let Some(orcl) = cursor.oracle
    {
        match apply_across_page_hyphen_rule(
            st.across_page_rule,
            p,
            &mut st.cur_lines,
            &mut st.suppressed_boundary_lines,
            AcrossPageBoundary {
                boundary_idx: st.line_start + take - 1,
                take,
                is_top: plan.is_top,
                col_w: plan.col_w,
            },
            orcl,
        )? {
            AcrossPageOutcome::Keep => {}
            AcrossPageOutcome::UpdatedLines { new_total } => st.total_lines = new_total,
            AcrossPageOutcome::DecrementTake => take -= 1,
            AcrossPageOutcome::AdvanceToNext => {
                advance_fragment_page_break(pages, cursor, false)?;
                return Ok(false);
            }
        }
    }

    let (frag_lines, content_rect, _) = build_shifted_frag_lines(
        active_page(pages)?,
        &st.cur_lines[st.line_start..st.line_start + take],
        plan.frag_y0,
        plan.col_w,
        plan.is_top,
        &p.para_style,
        st.compat,
    );
    let is_final_frag = st.line_start + take == st.total_lines;
    let swap_borders_facing_pages = st
        .compat
        .applies(CompatibilityRule::SwapBordersFacingPages);
    emit_paragraph_fragment_box(
        pages,
        ParagraphFragEmitParams {
            p,
            next_para,
            content_rect,
            is_first_frag,
            is_final_frag,
            space_before_col: plan.space_before_col,
            ctx_applied: plan.ctx_applied,
            collect_tc: cursor.collect_tc,
            swap_borders_facing_pages,
            frag_lines,
        },
        &mut st.recorded_start,
        settlement,
    )?;

    st.line_start += take;
    if st.line_start < st.total_lines && !cursor.virtual_unbounded {
        advance_fragment_page_break(pages, cursor, matches!(plan.frag_break_kind, Some(true)))?;
    }
    Ok(false)
}

fn place_paragraph_across_pages(
    pages: &mut Vec<ActiveColumnPage>,
    mut cursor: PaginationCursor<'_>,
    p: &Arc<BuiltParagraphLines>,
    next_para: Option<&BuiltParagraphLines>,
    absorb_empty_sec_term_overflow: bool,
    settlement: &mut FieldSettlementState,
) -> Result<(), LayoutError> {
    if p.vertical_mode.is_vertical_flow() {
        return place_vertical_paragraph_across_pages(pages, cursor, p, next_para, settlement);
    }
    if let Some(ap) = pages.last_mut() {
        ap.sync_for_horizontal_flow();
    }
    let default_compat = CompatibilityProfile::default();
    let compat = cursor.oracle.map_or(&default_compat, |o| o.read.compat);

    if p.lines.is_empty() {
        return place_empty_paragraph_across_pages(
            pages,
            cursor,
            p,
            next_para,
            absorb_empty_sec_term_overflow,
            settlement,
            compat,
        );
    }

    let across_page_rule = cursor.oracle.map_or(HyphenationAcrossPageRule::Allow, |o| {
        o.read.hyphenation.across_page_rule
    });
    let mut st = AcrossPageLoopState {
        cur_lines: Cow::Borrowed(&p.lines),
        cur_lines_mirrored: false,
        suppressed_boundary_lines: BTreeSet::new(),
        across_page_rule,
        compat,
        line_start: 0,
        total_lines: p.lines.len(),
        recorded_start: false,
        first_anchors_ck: None,
    };

    while st.line_start < st.total_lines {
        if run_across_page_step(pages, &mut cursor, p, next_para, settlement, &mut st)? {
            return Ok(());
        }
    }

    Ok(())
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

fn prepare_first_frag_and_maybe_reflow(
    pages: &mut Vec<ActiveColumnPage>,
    cursor: &mut PaginationCursor<'_>,
    p: &Arc<BuiltParagraphLines>,
    next_para: Option<&BuiltParagraphLines>,
    settlement: &mut FieldSettlementState,
    compat: &CompatibilityProfile,
    first_anchors_ck: &mut Option<AnchorCheckpoint>,
) -> Result<Option<WrapReflowStep>, LayoutError> {
    if !p.floating_anchors.is_empty() && first_anchors_ck.is_none() {
        let fixed_spacing = cursor.fixed_spacing;
        let ap = active_page_mut(pages)?;
        let is_top = at_column_or_drop_cap_pair_top(Some(ap));
        let gap =
            compute_inter_paragraph_gap(ap.last_para_in_col.as_deref(), p, is_top, fixed_spacing).0;
        *first_anchors_ck = Some(resolve_p_anchors_with_checkpoint(ap, p, gap, compat));
    }
    if p.reflow.atoms.is_empty() {
        return Ok(None);
    }
    let Some(orcl) = cursor.oracle else {
        return Ok(None);
    };
    let should_reflow = {
        let ap = active_page(pages)?;
        let col_idx = ap.cur_col_idx;
        let col_x0 = ap.spec.margin_left_pt + ap.spec.columns[col_idx].x_offset_pt;
        let col_w = ap.spec.columns[col_idx].width_pt;
        let is_top = at_column_or_drop_cap_pair_top(Some(ap));
        let gap = compute_inter_paragraph_gap(
            ap.last_para_in_col.as_deref(),
            p,
            is_top,
            cursor.fixed_spacing,
        )
        .0;
        has_active_wrap_overlap(col_x0, col_w, ap.cursor_y + gap, &ap.wrap_obstacles)
    };
    if !should_reflow {
        return Ok(None);
    }
    let step = place_paragraph_with_wrap_reflow(
        pages,
        PaginationCursor {
            sec_spec: cursor.sec_spec,
            sec_idx: cursor.sec_idx,
            sec_page_idx: &mut *cursor.sec_page_idx,
            page_num_counter: &mut *cursor.page_num_counter,
            fixed_spacing: cursor.fixed_spacing,
            collect_tc: cursor.collect_tc,
            oracle: Some(orcl),
            virtual_unbounded: cursor.virtual_unbounded,
        },
        p,
        next_para,
        settlement,
        orcl,
        first_anchors_ck.take(),
    )?;
    Ok(Some(step))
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

fn should_move_whole_frag(chk: WholeFragCheck<'_>) -> bool {
    if chk.is_top {
        return false;
    }
    let remaining = chk.rem_lines.len();
    let widow_blocks_split = chk.p.para_style.widow_control()
        && chk.explicit_break_before_end.is_none()
        && ((remaining >= 2 && chk.fitting < 2) || (remaining == 3 && chk.fitting == 2));
    if chk.fitting == 0
        || (chk.p.para_style.keep_lines() && chk.fitting < remaining)
        || widow_blocks_split
    {
        return true;
    }
    if !(chk.p.para_style.keep_next() && chk.fitting == remaining) {
        return false;
    }
    let Some(np) = chk.next_para else {
        return false;
    };
    let full_rem_h: f64 = chk.rem_lines.iter().map(|l| l.rect.height()).sum();
    let next_first_h = next_para_min_keep_height(np);
    let next_gap = compute_inter_paragraph_gap(Some(chk.p), np, false, chk.fixed_spacing).0;
    full_rem_h + next_gap + next_first_h > chk.avail_h + 0.5
}

fn compute_frag_take_count(
    p: &BuiltParagraphLines,
    fitting: usize,
    remaining: usize,
    explicit_break_before_end: Option<(usize, bool)>,
) -> (usize, Option<bool>) {
    let (mut take, frag_break_kind) = match explicit_break_before_end {
        Some((brk_len, is_page_brk)) if brk_len < remaining => (brk_len, Some(is_page_brk)),
        _ => (fitting.max(1).min(remaining), None),
    };
    if frag_break_kind.is_none()
        && p.para_style.widow_control()
        && take < remaining
        && remaining - take == 1
        && take >= 2
    {
        take -= 1;
    }
    (take, frag_break_kind)
}

fn compute_across_page_frag_plan(
    ap: &ActiveColumnPage,
    p: &BuiltParagraphLines,
    next_para: Option<&BuiltParagraphLines>,
    rem_lines: &[LineBox],
    is_first_frag: bool,
    cursor: &PaginationCursor<'_>,
) -> AcrossPageFragPlan {
    let col_w = ap.spec.columns[ap.cur_col_idx].width_pt;
    let is_top = at_column_or_drop_cap_pair_top(Some(ap));
    let default_compat = CompatibilityProfile::default();
    let compat = cursor.oracle.map_or(&default_compat, |o| o.read.compat);
    let (gap, space_before_col, ctx_applied) = if is_first_frag {
        compute_inter_paragraph_gap_for_page(ap, p, is_top, cursor.fixed_spacing, compat)
    } else {
        (0.0, 0.0, false)
    };
    let (suppress_top, _) = frag_suppress_top(ap, p, is_first_frag);
    let pad_t = para_top_border_pad_pt(p, suppress_top);
    let mut frag_y0 = ap.cursor_y + gap + pad_t;
    if is_first_frag
        && p.run_in_from_prev_x.is_some()
        && let Some(prev_p) = ap.last_para_in_col.as_deref()
        && let (Some(prev_last), Some(curr_first)) = (prev_p.lines.last(), rem_lines.first())
        && curr_first.rect.x0 >= prev_last.rect.x1 - 0.5
    {
        frag_y0 = (ap.cursor_y - prev_last.rect.height()
            + (prev_last.ascent_pt - curr_first.ascent_pt))
            .max(ap.band_top_pt);
    }
    let avail_h = (ap.col_bottom_pt() - frag_y0).max(0.0);
    let remaining = rem_lines.len();
    let suppress_bottom_at_end = next_para_continues_border_group(p, next_para);
    let final_pad_b = para_bottom_border_pad_pt(p, suppress_bottom_at_end);
    let (fitting, explicit_break_before_end) = if cursor.virtual_unbounded {
        (remaining, None)
    } else {
        let top_collapse_delta = if is_top && !rem_lines.is_empty() {
            top_line_collapse_delta(&rem_lines[0], &p.para_style, compat)
        } else {
            0.0
        };
        let mut fit = count_fitting_lines_with_compat(
            rem_lines,
            avail_h + top_collapse_delta,
            compat.applies(CompatibilityRule::SuppressBottomSpacing),
            p.para_style.line_spacing.rule,
        );
        if fit == remaining && final_pad_b > 0.0 {
            let total_rem_h: f64 = rem_lines.iter().map(|l| l.rect.height()).sum();
            if total_rem_h - top_collapse_delta + final_pad_b > avail_h + 0.5 {
                fit = fit.saturating_sub(1);
            }
        }
        let brk = find_explicit_break_split(&rem_lines[..fit.max(1).min(remaining)]);
        (fit, brk)
    };
    let move_whole_to_next = !cursor.virtual_unbounded
        && should_move_whole_frag(WholeFragCheck {
            p,
            next_para,
            rem_lines,
            avail_h,
            fitting,
            is_top,
            fixed_spacing: cursor.fixed_spacing,
            explicit_break_before_end,
        });
    let (take, frag_break_kind) =
        compute_frag_take_count(p, fitting, remaining, explicit_break_before_end);
    AcrossPageFragPlan {
        col_w,
        is_top,
        frag_y0,
        space_before_col,
        ctx_applied,
        move_whole_to_next,
        take,
        frag_break_kind,
    }
}

fn top_line_collapse_delta(
    line: &LineBox,
    para_style: &ResolvedParagraphStyle,
    compat: &CompatibilityProfile,
) -> f64 {
    let suppress_top = compat.applies(CompatibilityRule::SuppressTopSpacing);
    let suppress_wp = compat.applies(CompatibilityRule::SuppressTopSpacingWP);
    if !suppress_top && !suppress_wp {
        return 0.0;
    }
    if para_style.line_spacing.rule == LineSpacingRule::Auto && !suppress_wp {
        return 0.0;
    }
    let lh = line.rect.height();
    let natural_h = (line.ascent_pt + line.descent_pt).max(1.0);
    (lh - natural_h).max(0.0)
}

fn build_shifted_frag_lines(
    ap: &ActiveColumnPage,
    slice: &[LineBox],
    frag_y0: f64,
    col_w: f64,
    is_top: bool,
    para_style: &ResolvedParagraphStyle,
    compat: &CompatibilityProfile,
) -> (Vec<LineBox>, Rect, f64) {
    let col_x0 = ap.spec.margin_left_pt + ap.spec.columns[ap.cur_col_idx].x_offset_pt;
    let mut frag_lines = Vec::with_capacity(slice.len());
    let mut cur_y = frag_y0;
    for (idx, src_line) in slice.iter().enumerate() {
        let mut lh = src_line.rect.height();
        let mut shifted = src_line.clone();
        translate_line_box(&mut shifted, col_x0, cur_y);
        if is_top && idx == 0 {
            let delta = top_line_collapse_delta(src_line, para_style, compat);
            if delta > 0.01 {
                lh -= delta;
                let old_base_rel = shifted.baseline_y_pt - shifted.rect.y0;
                let new_base_rel = shifted.ascent_pt.min(lh);
                let dy_contents = new_base_rel - old_base_rel;
                if dy_contents.abs() > 1e-6 {
                    shift_line_contents_xy(&mut shifted, 0.0, dy_contents, false);
                }
                shifted.baseline_y_pt += dy_contents;
                shifted.rect.y1 = shifted.rect.y0 + lh;
            }
        }
        frag_lines.push(shifted);
        cur_y += lh;
    }
    (
        frag_lines,
        Rect::new(col_x0, frag_y0, col_x0 + col_w, cur_y),
        cur_y,
    )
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

fn emit_paragraph_fragment_box(
    pages: &mut [ActiveColumnPage],
    params: ParagraphFragEmitParams<'_>,
    recorded_start: &mut bool,
    settlement: &mut FieldSettlementState,
) -> Result<(), LayoutError> {
    let ap = active_page_mut(pages)?;
    let col_idx = ap.cur_col_idx;
    let col_x0 = ap.spec.margin_left_pt + ap.spec.columns[col_idx].x_offset_pt;
    let col_w = ap.spec.columns[col_idx].width_pt;
    let is_even_page = ap.display_page_number.is_multiple_of(2);
    let eff_style = effective_para_style_for_page(&params.p.para_style, is_even_page);
    let eff_caret_x_rel = if params.p.para_style.mirror_indents() && is_even_page {
        let grid_pitch = ap
            .spec
            .char_grid_spec()
            .char_pitch_pt(params.p.reflow.default_ea_font_size_pt);
        compute_empty_caret_x_rel(&eff_style, col_w, grid_pitch)
    } else {
        params.p.empty_caret_x_rel
    };
    let (suppress_top, allow_between) = frag_suppress_top(ap, params.p, params.is_first_frag);
    let suppress_bottom =
        !params.is_final_frag || next_para_continues_border_group(params.p, params.next_para);
    let (borders, shadings, outer_rect) = build_paragraph_decorations_with_suppression(
        if params.is_first_frag {
            ap.last_para_in_col.as_deref()
        } else {
            None
        },
        params.p,
        params.content_rect,
        if params.is_first_frag {
            ap.col_blocks[col_idx].last_mut()
        } else {
            None
        },
        ParagraphBorderSuppression {
            suppress_top,
            suppress_bottom,
            allow_between,
            is_even_page,
            swap_borders_facing_pages: params.swap_borders_facing_pages,
            suppress_contextual_collapse: false,
        },
    );
    let contextual_applied_after = params
        .next_para
        .is_some_and(|np| should_collapse_contextual(params.p, np));
    let space_after_col = if contextual_applied_after {
        0.0
    } else {
        params.p.para_style.space_after_pt
    };
    let lines_arc: Arc<[LineBox]> = Arc::from(params.frag_lines);
    let sdt_controls = resolve_sdt_controls_for_fragment(
        &params.p.sdt_controls,
        &lines_arc,
        params.content_rect,
        col_x0 + eff_caret_x_rel,
        params.content_rect.y0 + params.p.empty_baseline_y_pt,
        params.p.empty_line_height_pt,
    );
    ap.col_blocks[col_idx].push(BlockBox::Paragraph(Arc::new(ParagraphBox {
        part_id: params.p.part_id.clone(),
        paragraph_id: params.p.paragraph_id,
        style_id: params.p.style_id.clone(),
        rect: outer_rect,
        content_rect: params.content_rect,
        utf16_len: params.p.utf16_len,
        is_rtl: params.p.is_rtl,
        empty_line_height_pt: params.p.empty_line_height_pt,
        empty_baseline_y_pt: params.content_rect.y0 + params.p.empty_baseline_y_pt,
        empty_caret_x_pt: col_x0 + eff_caret_x_rel,
        lines: lines_arc,
        borders: Arc::from(borders),
        shadings: Arc::from(shadings),
        proof_spans: Arc::from(Vec::new()),
        proof_squiggles: Arc::from(Vec::new()),
        space_before_collapsed_pt: if params.is_first_frag {
            params.space_before_col
        } else {
            0.0
        },
        space_after_collapsed_pt: if params.is_final_frag {
            space_after_col
        } else {
            0.0
        },
        contextual_spacing_applied: params.ctx_applied
            || (params.is_final_frag && contextual_applied_after),
        keep_next: params.p.para_style.keep_next(),
        keep_lines: params.p.para_style.keep_lines(),
        page_break_before: params.p.para_style.page_break_before(),
        vertical_mode: params.p.vertical_mode,
        sdt_controls,
    })));
    ap.cursor_y = ap.cursor_y.max(outer_rect.y1);
    ap.last_para_in_col = Some(Arc::clone(params.p));
    ap.continued_border_para = None;
    ap.after_explicit_page_break = false;

    if !*recorded_start {
        *recorded_start = true;
        record_settled_para_metadata(pages.last(), params.p, params.collect_tc, settlement);
    }
    Ok(())
}

fn advance_fragment_page_break(
    pages: &mut Vec<ActiveColumnPage>,
    cursor: &mut PaginationCursor<'_>,
    is_explicit_page_break: bool,
) -> Result<(), LayoutError> {
    if is_explicit_page_break {
        *cursor.page_num_counter += 1;
        *cursor.sec_page_idx += 1;
        start_new_page_with_oracle(
            pages,
            cursor.sec_spec,
            cursor.sec_idx,
            *cursor.sec_page_idx,
            *cursor.page_num_counter,
            false,
            cursor.oracle,
        )?;
        if let Some(ap) = pages.last_mut() {
            ap.after_explicit_page_break = true;
        }
        Ok(())
    } else {
        advance_column_or_page_with_oracle(
            pages,
            cursor.sec_spec,
            cursor.sec_idx,
            cursor.sec_page_idx,
            cursor.page_num_counter,
            cursor.oracle,
        )
    }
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

fn apply_across_page_hyphen_rule(
    rule: HyphenationAcrossPageRule,
    p: &BuiltParagraphLines,
    cur_lines: &mut Cow<'_, [LineBox]>,
    suppressed_lines: &mut BTreeSet<usize>,
    boundary: AcrossPageBoundary,
    orcl: PageMarginOracle<'_>,
) -> Result<AcrossPageOutcome, LayoutError> {
    match rule {
        HyphenationAcrossPageRule::Allow => Ok(AcrossPageOutcome::Keep),
        HyphenationAcrossPageRule::MoveLine => {
            if boundary.take >= 2 {
                Ok(AcrossPageOutcome::DecrementTake)
            } else if !boundary.is_top {
                Ok(AcrossPageOutcome::AdvanceToNext)
            } else {
                Ok(AcrossPageOutcome::Keep)
            }
        }
        HyphenationAcrossPageRule::MoveWord => {
            if let Some(updated) = try_move_word_rebreak_lines(
                p,
                cur_lines,
                suppressed_lines,
                boundary.boundary_idx,
                boundary.col_w,
                orcl,
            )? {
                let new_total = updated.len();
                *cur_lines = Cow::Owned(updated);
                return Ok(AcrossPageOutcome::UpdatedLines { new_total });
            }
            if boundary.take >= 2 {
                Ok(AcrossPageOutcome::DecrementTake)
            } else if !boundary.is_top {
                Ok(AcrossPageOutcome::AdvanceToNext)
            } else {
                Ok(AcrossPageOutcome::Keep)
            }
        }
    }
}

fn try_move_word_rebreak_lines(
    p: &BuiltParagraphLines,
    cur_lines: &[LineBox],
    suppressed_lines: &mut BTreeSet<usize>,
    boundary_idx: usize,
    col_w: f64,
    orcl: PageMarginOracle<'_>,
) -> Result<Option<Vec<LineBox>>, LayoutError> {
    if p.reflow.atoms.is_empty() || boundary_idx >= cur_lines.len() {
        return Ok(None);
    }
    let boundary_line = &cur_lines[boundary_idx];
    let paragraph_composer = orcl
        .read
        .options
        .paragraph_composer
        .unwrap_or_else(|| orcl.read.compat.paragraph_composer());
    let line_ctx = LineBuildCtx {
        part_id: &p.part_id,
        paragraph_id: p.paragraph_id,
        para_style: &p.para_style,
        marker: p.reflow.marker_resolved.as_ref(),
        col_width: col_w,
        default_tab_stop_pt: p.reflow.default_tab_stop_pt,
        compat: orcl.read.compat,
        measurer: orcl.read.measurer,
        empty_ascent_pt: p.empty_baseline_y_pt,
        empty_height_pt: p.empty_line_height_pt,
        para_has_cjk: p.reflow.para_has_cjk,
        grid_pitch_pt: p.reflow.effective_grid_pitch,
        char_grid: p.reflow.char_grid,
        default_ea_font_size_pt: p.reflow.default_ea_font_size_pt,
        kinsoku_settings: orcl.read.cascade.kinsoku_settings(),
        default_ea_lang: orcl.read.cascade.default_east_asia_lang(),
        note_marks: Some(orcl.note_marks),
        active_note_id: None,
        display_math_align: p.reflow.display_math_align,
        change_markers: &p.reflow.change_markers,
        ppr_change_author: p.reflow.ppr_change_author,
        has_section_break: p.reflow.has_section_break,
        no_wrap: false,
        vertical_mode: p.vertical_mode,
        paragraph_composer,
        hyphenation: orcl.read.hyphenation,
        hyphenators: orcl.read.hyphenators,
    };

    let mut next_suppressed = suppressed_lines.clone();
    next_suppressed.insert(boundary_idx);

    let updated = if paragraph_composer == ParagraphComposerMode::Greedy {
        let (lines, emergency) =
            break_atoms_greedy_from(&line_ctx, &p.reflow.atoms, 0, &next_suppressed)?;
        if lines.len() <= boundary_idx + 1
            || emergency.get(boundary_idx).copied().unwrap_or(true)
            || lines[boundary_idx].ended_with_hyphen
            || lines[boundary_idx].utf16_end >= boundary_line.utf16_end
            || !line_has_visible_non_ws(&lines[boundary_idx])
        {
            return Ok(None);
        }
        lines
    } else {
        let Some(tail_atoms) = slice_atoms_for_line_tail(
            &p.reflow.atoms,
            &cur_lines[..boundary_idx],
            boundary_line.utf16_start,
        ) else {
            return Ok(None);
        };
        let mut tail_suppressed = BTreeSet::new();
        tail_suppressed.insert(boundary_idx);
        let (tail_lines, tail_emergency) =
            break_atoms_greedy_from(&line_ctx, &tail_atoms, boundary_idx, &tail_suppressed)?;
        if tail_lines.len() < 2
            || tail_emergency.first().copied().unwrap_or(true)
            || tail_lines[0].ended_with_hyphen
            || tail_lines[0].utf16_end >= boundary_line.utf16_end
            || !line_has_visible_non_ws(&tail_lines[0])
        {
            return Ok(None);
        }
        let mut combined = Vec::with_capacity(boundary_idx + tail_lines.len());
        combined.extend_from_slice(&cur_lines[..boundary_idx]);
        combined.extend(tail_lines);
        combined
    };

    *suppressed_lines = next_suppressed;
    Ok(Some(updated))
}

fn line_has_visible_non_ws(line: &LineBox) -> bool {
    let has_text_or_mark = line.runs.iter().any(|r| {
        !matches!(
            r.kind,
            PositionedRunKind::Hidden | PositionedRunKind::SyntheticHyphen
        ) && r.width_pt > 1e-6
    });
    let has_spacer = line
        .spacers
        .iter()
        .any(|s| !matches!(s.kind, InlineSpacerKind::Hidden) && s.width_pt > 1e-6);
    if !has_text_or_mark && !has_spacer {
        return false;
    }
    if has_spacer || line.utf16_end > line.utf16_start {
        return true;
    }
    false
}

fn slice_atoms_for_line_tail(
    atoms: &[LineAtom],
    prev_lines: &[LineBox],
    cut_u16: u32,
) -> Option<Vec<LineAtom>> {
    if prev_lines.is_empty() {
        return Some(atoms.to_vec());
    }
    let mut skip_zero_hidden: usize = prev_lines
        .iter()
        .flat_map(|l| l.spacers.iter())
        .filter(|s| {
            matches!(s.kind, InlineSpacerKind::Hidden)
                && s.utf16_start == cut_u16
                && s.utf16_len == 0
        })
        .count();

    let mut out = Vec::new();
    for atom in atoms {
        match atom {
            LineAtom::Text(t) => {
                let t_end = t.utf16_start.saturating_add(t.utf16_len);
                if t.utf16_len == 0 {
                    if t.utf16_start > cut_u16 {
                        out.push(LineAtom::Text(t.clone()));
                    }
                } else if t_end <= cut_u16 {
                    continue;
                } else if t.utf16_start >= cut_u16 {
                    out.push(LineAtom::Text(t.clone()));
                } else {
                    if t.kind != PositionedRunKind::Text {
                        return None;
                    }
                    let rel_u16 = cut_u16 - t.utf16_start;
                    let byte_off = utf16_offset_to_byte_idx(&t.text, rel_u16);
                    if byte_off < t.text.len() {
                        let tail_str = &t.text[byte_off..];
                        out.push(LineAtom::Text(TextAtom {
                            node_id: t.node_id,
                            text: tail_str.to_owned(),
                            utf16_start: cut_u16,
                            utf16_len: t_end - cut_u16,
                            style: t.style.clone(),
                            hyperlink: t.hyperlink.clone(),
                            kind: t.kind,
                            revision_decoration: t.revision_decoration,
                        }));
                    }
                }
            }
            LineAtom::Hidden(h) => {
                let end = h.utf16_start.saturating_add(h.utf16_len);
                if h.utf16_len == 0 && h.utf16_start == cut_u16 {
                    if skip_zero_hidden > 0 {
                        skip_zero_hidden -= 1;
                    } else {
                        out.push(LineAtom::Hidden(h.clone()));
                    }
                } else if end > cut_u16 {
                    out.push(LineAtom::Hidden(h.clone()));
                }
            }
            LineAtom::SoftHyphen(sh) => {
                let end = sh.utf16_start.saturating_add(sh.utf16_len);
                if sh.utf16_len == 0 && sh.utf16_start == cut_u16 {
                    if skip_zero_hidden > 0 {
                        skip_zero_hidden -= 1;
                    } else {
                        out.push(LineAtom::SoftHyphen(sh.clone()));
                    }
                } else if end > cut_u16 {
                    out.push(LineAtom::SoftHyphen(sh.clone()));
                }
            }
            LineAtom::Tab(tb) if tb.utf16_start.saturating_add(tb.utf16_len) > cut_u16 => {
                out.push(LineAtom::Tab(tb.clone()));
            }
            LineAtom::Break(b) if b.utf16_start.saturating_add(b.utf16_len) > cut_u16 => {
                out.push(LineAtom::Break(b.clone()));
            }
            LineAtom::Drawing(d) if d.utf16_start.saturating_add(d.utf16_len) > cut_u16 => {
                out.push(LineAtom::Drawing(d.clone()));
            }
            LineAtom::AttachmentCard(c) if c.utf16_start.saturating_add(c.utf16_len) > cut_u16 => {
                out.push(LineAtom::AttachmentCard(c.clone()));
            }
            LineAtom::Math(m) if m.utf16_start.saturating_add(m.utf16_len) > cut_u16 => {
                out.push(LineAtom::Math(m.clone()));
            }
            LineAtom::Ruby(rb) if rb.utf16_start.saturating_add(rb.utf16_len) > cut_u16 => {
                out.push(LineAtom::Ruby(rb.clone()));
            }
            LineAtom::OrnamentGroup(og) if og.utf16_start.saturating_add(og.utf16_len) > cut_u16 => {
                out.push(LineAtom::OrnamentGroup(og.clone()));
            }
            LineAtom::NoteRef(n) if n.utf16_start.saturating_add(n.utf16_len) > cut_u16 => {
                out.push(LineAtom::NoteRef(n.clone()));
            }
            LineAtom::NoteSeparator(ns) if ns.utf16_start.saturating_add(ns.utf16_len) > cut_u16 => {
                out.push(LineAtom::NoteSeparator(ns.clone()));
            }
            LineAtom::BidiControl(bc) if bc.utf16_start >= cut_u16 => {
                out.push(LineAtom::BidiControl(bc.clone()));
            }
            _ => {}
        }
    }
    Some(out)
}

fn utf16_offset_to_byte_idx(s: &str, target_u16: u32) -> usize {
    let mut cur_u16 = 0u32;
    for (byte_idx, ch) in s.char_indices() {
        if cur_u16 >= target_u16 {
            return byte_idx;
        }
        cur_u16 += ch.len_utf16() as u32;
    }
    s.len()
}

fn place_empty_paragraph_across_pages(
    pages: &mut Vec<ActiveColumnPage>,
    cursor: PaginationCursor<'_>,
    p: &Arc<BuiltParagraphLines>,
    next_para: Option<&BuiltParagraphLines>,
    absorb_empty_sec_term_overflow: bool,
    settlement: &mut FieldSettlementState,
    compat: &CompatibilityProfile,
) -> Result<(), LayoutError> {
    if let Some(ap) = pages.last_mut() {
        ap.sync_for_horizontal_flow();
    }
    for _ in 0..MAX_LAYOUT_PAGES {
        let (is_top, suppress_top, allow_between, suppress_bottom, pad_b, col_idx, col_x0, col_w, col_bottom, sb_col, ctx_applied, mut y0, ck) = {
            let ap = pages.last_mut().expect("active page");
            let is_top = at_column_or_drop_cap_pair_top(Some(ap));
            let (gap, sb_col, ctx_applied) = compute_inter_paragraph_gap_for_page(
                ap,
                p,
                is_top,
                cursor.fixed_spacing,
                compat,
            );
            let (suppress_top, allow_between) = frag_suppress_top(ap, p, true);
            let suppress_bottom = next_para_continues_border_group(p, next_para);
            let pad_t = para_top_border_pad_pt(p, suppress_top);
            let pad_b = para_bottom_border_pad_pt(p, suppress_bottom);
            let ck = if !cursor.virtual_unbounded && !p.floating_anchors.is_empty() {
                Some(resolve_p_anchors_with_checkpoint(ap, p, gap + pad_t, compat))
            } else {
                None
            };
            let col_idx = ap.cur_col_idx;
            let col_x0 = ap.spec.margin_left_pt + ap.spec.columns[col_idx].x_offset_pt;
            let col_w = ap.spec.columns[col_idx].width_pt;
            let col_bottom = ap.col_bottom_pt();
            let raw_y0 = ap.cursor_y + gap + pad_t;
            let y0 = if cursor.virtual_unbounded {
                raw_y0
            } else {
                advance_y_past_full_width_obstacles(
                    col_x0,
                    col_w,
                    raw_y0,
                    p.empty_line_height_pt,
                    &ap.wrap_obstacles,
                    compat,
                )
            };
            (
                is_top,
                suppress_top,
                allow_between,
                suppress_bottom,
                pad_b,
                col_idx,
                col_x0,
                col_w,
                col_bottom,
                sb_col,
                ctx_applied,
                y0,
                ck,
            )
        };
        let h = p.empty_line_height_pt;
        let keep_next_overflow = !cursor.virtual_unbounded
            && p.para_style.keep_next()
            && next_para.is_some_and(|np| {
                let np_h = next_para_min_keep_height(np);
                let ng =
                    compute_inter_paragraph_gap(Some(p.as_ref()), np, false, cursor.fixed_spacing)
                        .0;
                let obstacles = &pages.last().expect("active page").wrap_obstacles;
                let ny = advance_y_past_full_width_obstacles(
                    col_x0,
                    col_w,
                    y0 + h + pad_b + ng,
                    np_h,
                    obstacles,
                    compat,
                );
                ny + np_h > col_bottom + 0.5
            });
        if !cursor.virtual_unbounded
            && !is_top
            && (y0 + h + pad_b > col_bottom + 0.5 || keep_next_overflow)
        {
            if absorb_empty_sec_term_overflow && !keep_next_overflow {
                let band_top = pages.last().map_or(0.0, |ap| ap.band_top_pt);
                y0 = y0.min((col_bottom - h - pad_b).max(band_top));
            } else {
                if let Some(ck) = ck {
                    rollback_page_anchors(pages.last_mut().expect("active page"), ck);
                }
                advance_column_or_page_with_oracle(
                    pages,
                    cursor.sec_spec,
                    cursor.sec_idx,
                    cursor.sec_page_idx,
                    cursor.page_num_counter,
                    cursor.oracle,
                )?;
                continue;
            }
        }
        let ap = pages.last_mut().expect("active page");
        let is_even_page = ap.display_page_number.is_multiple_of(2);
        let eff_style = effective_para_style_for_page(&p.para_style, is_even_page);
        let eff_caret_x_rel = if p.para_style.mirror_indents() && is_even_page {
            let grid_pitch = ap
                .spec
                .char_grid_spec()
                .char_pitch_pt(p.reflow.default_ea_font_size_pt);
            compute_empty_caret_x_rel(&eff_style, col_w, grid_pitch)
        } else {
            p.empty_caret_x_rel
        };
        let content_rect = Rect::new(col_x0, y0, col_x0 + col_w, y0 + h);
        let (borders, shadings, outer_rect) = build_paragraph_decorations_with_suppression(
            ap.last_para_in_col.as_deref(),
            p,
            content_rect,
            ap.col_blocks[col_idx].last_mut(),
            ParagraphBorderSuppression {
                suppress_top,
                suppress_bottom,
                allow_between,
                is_even_page,
                swap_borders_facing_pages: compat.applies(CompatibilityRule::SwapBordersFacingPages),
                suppress_contextual_collapse: false,
            },
        );
        let sdt_controls = resolve_sdt_controls_for_fragment(
            &p.sdt_controls,
            &[],
            content_rect,
            col_x0 + eff_caret_x_rel,
            y0 + p.empty_baseline_y_pt,
            h,
        );
        ap.col_blocks[col_idx].push(BlockBox::Paragraph(Arc::new(ParagraphBox {
            part_id: p.part_id.clone(),
            paragraph_id: p.paragraph_id,
            style_id: p.style_id.clone(),
            rect: outer_rect,
            content_rect,
            utf16_len: p.utf16_len,
            is_rtl: p.is_rtl,
            empty_line_height_pt: h,
            empty_baseline_y_pt: y0 + p.empty_baseline_y_pt,
            empty_caret_x_pt: col_x0 + eff_caret_x_rel,
            lines: Arc::from(Vec::new()),
            borders: Arc::from(borders),
            shadings: Arc::from(shadings),
            proof_spans: Arc::from(Vec::new()),
            proof_squiggles: Arc::from(Vec::new()),
            space_before_collapsed_pt: sb_col,
            space_after_collapsed_pt: p.para_style.space_after_pt,
            contextual_spacing_applied: ctx_applied,
            keep_next: p.para_style.keep_next(),
            keep_lines: p.para_style.keep_lines(),
            page_break_before: p.para_style.page_break_before(),
            vertical_mode: p.vertical_mode,
            sdt_controls,
        })));
        ap.cursor_y = outer_rect.y1;
        ap.last_para_in_col = Some(Arc::clone(p));
        ap.continued_border_para = None;
        ap.after_explicit_page_break = false;
        record_settled_para_metadata(pages.last(), p, cursor.collect_tc, settlement);
        return Ok(());
    }
    Ok(())
}

#[derive(Clone, Copy)]
struct AnchorCheckpoint {
    anchors_len: usize,
    obstacles_len: usize,
}

fn resolve_p_anchors_with_checkpoint(
    ap: &mut ActiveColumnPage,
    p: &BuiltParagraphLines,
    gap: f64,
    compat: &CompatibilityProfile,
) -> AnchorCheckpoint {
    let ck = AnchorCheckpoint {
        anchors_len: ap.floating_anchors.len(),
        obstacles_len: ap.wrap_obstacles.len(),
    };
    if !p.floating_anchors.is_empty() {
        resolve_paragraph_floating_anchors(ap, p, gap, compat);
    }
    ck
}

fn rollback_page_anchors(ap: &mut ActiveColumnPage, ck: AnchorCheckpoint) {
    ap.floating_anchors.truncate(ck.anchors_len);
    ap.wrap_obstacles.truncate(ck.obstacles_len);
}

fn advance_y_past_full_width_obstacles(
    col_x0: f64,
    col_w: f64,
    mut y: f64,
    h: f64,
    obstacles: &[WrapObstacle],
    compat: &CompatibilityProfile,
) -> f64 {
    if obstacles.is_empty() {
        return y;
    }
    for _ in 0..MAX_PARAGRAPH_LINES {
        let segs = available_segments_for_band(col_x0, col_x0 + col_w, y, y + h, obstacles, compat);
        if !segs.is_empty() {
            break;
        }
        let Some(next_y) = next_obstacle_clear_y(y, y + h, obstacles) else {
            break;
        };
        if next_y <= y + 1e-4 {
            break;
        }
        y = next_y;
    }
    y
}

fn resolve_paragraph_floating_anchors(
    ap: &mut ActiveColumnPage,
    p: &BuiltParagraphLines,
    gap: f64,
    compat: &CompatibilityProfile,
) {
    let col_idx = ap.cur_col_idx;
    let col_x0 = ap.spec.margin_left_pt + ap.spec.columns[col_idx].x_offset_pt;
    let col_w = ap.spec.columns[col_idx].width_pt;
    let col_bottom = ap.col_bottom_pt();
    let anchor_y = ap.cursor_y + gap;
    let eff_style =
        effective_para_style_for_page(&p.para_style, ap.display_page_number.is_multiple_of(2));
    let ctx = AnchorResolveCtx {
        page_rect: Rect::new(0.0, 0.0, ap.spec.width_pt, ap.spec.height_pt),
        margin_rect: Rect::new(
            ap.spec.margin_left_pt,
            ap.raw_eff_top_pt,
            ap.spec.width_pt - ap.spec.margin_right_pt,
            ap.raw_eff_bottom_pt,
        ),
        col_rect: Rect::new(col_x0, ap.col_top_pt(), col_x0 + col_w, col_bottom),
        anchor_para_y_pt: anchor_y,
        anchor_line_y_pt: anchor_y,
        anchor_char_x_pt: col_x0 + eff_style.indent_left_pt,
        page_index: ap.page_index,
        mirror_margins: ap.spec.mirror_margins,
        in_header_footer: false,
    };
    for parsed in &p.floating_anchors {
        let (placement, obs_opt) = resolve_anchor_placement(parsed, ctx, compat);
        ap.floating_anchors.push(placement);
        if let Some(obs) = obs_opt {
            ap.wrap_obstacles.push(obs);
        }
    }
}

fn has_active_wrap_overlap(
    col_x0: f64,
    col_w: f64,
    y_start: f64,
    obstacles: &[WrapObstacle],
) -> bool {
    obstacles.iter().any(|o| {
        o.wrap_kind != crate::drawing::DrawingWrapKind::None
            && o.outer_rect.y1 > y_start + 0.1
            && o.outer_rect.x1 > col_x0 + 0.5
            && o.outer_rect.x0 < col_x0 + col_w - 0.5
    })
}

fn next_atom_min_width(ctx: &LineBuildCtx<'_>, atom: &LineAtom) -> Result<f64, LayoutError> {
    match atom {
        LineAtom::Drawing(d) => Ok(d.width_pt),
        LineAtom::AttachmentCard(c) => Ok(c.card.rect.width()),
        LineAtom::Math(m) => Ok(m.math.rect.width()),
        LineAtom::Ruby(rb) => Ok(rb.ruby.inline_width_pt),
        LineAtom::OrnamentGroup(og) => Ok(og.width_pt),
        LineAtom::NoteRef(nr) => {
            let label = resolve_note_ref_label(nr, ctx.note_marks, ctx.active_note_id);
            if label.is_empty() {
                Ok(0.0)
            } else {
                measure_text_advance(ctx, &label, &note_ref_run_style(nr))
            }
        }
        LineAtom::NoteSeparator(ns) => Ok(note_separator_rule_width(ctx.col_width, ns.is_continuation)),
        LineAtom::Text(txt) => {
            let word_wrap = ctx.para_style.word_wrap()
                && !ctx.compat.applies(CompatibilityRule::UseWord97LineBreakRules);
            for (b_idx, _) in linebreaks(&txt.text) {
                if word_wrap && b_idx < txt.text.len() && is_mid_hangul_word_break(&txt.text, b_idx)
                {
                    continue;
                }
                if b_idx > 0 && b_idx <= txt.text.len() {
                    let word = txt.text[..b_idx].trim();
                    if !word.is_empty() {
                        return measure_text_advance(ctx, word, &txt.style);
                    }
                }
            }
            measure_text_advance(ctx, txt.text.trim(), &txt.style)
        }
        LineAtom::Tab(_)
        | LineAtom::Break(_)
        | LineAtom::Hidden(_)
        | LineAtom::SoftHyphen(_)
        | LineAtom::BidiControl(_) => Ok(0.0),
    }
}

fn next_band_height_hint(atoms: &[LineAtom], cursor: usize, empty_h: f64) -> f64 {
    let mut h = empty_h.max(8.0);
    for atom in &atoms[cursor..] {
        match atom {
            LineAtom::Drawing(d) => h = h.max(d.height_pt),
            LineAtom::AttachmentCard(c) => h = h.max(c.card.rect.height()),
            LineAtom::Math(m) => h = h.max(m.math.rect.height()),
            LineAtom::Ruby(rb) => h = h.max(rb.ruby.ascent_pt + rb.ruby.descent_pt),
            LineAtom::OrnamentGroup(og) => h = h.max(og.ascent_pt + og.descent_pt),
            LineAtom::Break(_) => break,
            LineAtom::Text(_) => break,
            _ => {}
        }
    }
    h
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

fn reflow_segment_rel_bounds(
    band: &ReflowBandCtx<'_>,
    sx0: f64,
    sx1: f64,
    logical_line_idx: usize,
) -> (f64, f64, f64) {
    let left_margin_side = sx0 <= band.col_x0 + 0.5;
    let right_margin_side = sx1 >= band.col_x0 + band.col_w - 0.5;
    let (left_ind, right_ind) = if band.line_ctx.para_style.bidi() {
        let li = if left_margin_side {
            band.line_ctx.para_style.indent_right_pt
        } else {
            0.0
        };
        let ri = if right_margin_side {
            line_start_indent(band.line_ctx.para_style, logical_line_idx)
        } else {
            0.0
        };
        (li, ri)
    } else {
        let li = if logical_line_idx == 0 {
            line_start_indent(band.line_ctx.para_style, 0)
        } else if left_margin_side {
            band.line_ctx.para_style.indent_left_pt
        } else {
            0.0
        };
        let ri = if right_margin_side {
            band.line_ctx.para_style.indent_right_pt
        } else {
            0.0
        };
        (li, ri)
    };
    let seg_start_rel = (sx0 - band.col_x0) + left_ind;
    let seg_end_rel = (sx1 - band.col_x0) - right_ind;
    let avail_w = (seg_end_rel - seg_start_rel).max(1.0);
    (seg_start_rel, seg_end_rel, avail_w)
}

fn place_reflow_segment_line(
    band: &ReflowBandCtx<'_>,
    seg_start_rel: f64,
    seg_end_rel: f64,
    avail_w: f64,
    cur_y: f64,
    seg_idx: usize,
    state: &mut ReflowCursorState<'_>,
) -> Result<(LineBox, ReflowLineStep, bool), LayoutError> {
    let atom_cursor_before = state.atom_cursor;
    let line_idx_before = state.logical_line_idx;
    let consecutive_hyphens_before = state.consecutive_hyphens;
    let limit = band.line_ctx.hyphenation.consecutive_hyphen_limit;
    let allow_auto_hyphen = band.line_ctx.hyphenation.auto_hyphenation
        && !band.line_ctx.para_style.suppress_auto_hyphens()
        && !state.suppress_hyphen_once
        && (limit == 0 || state.consecutive_hyphens < limit);
    state.suppress_hyphen_once = false;
    let step = consume_next_line_atoms(
        &band.line_ctx,
        state.work_atoms,
        &mut state.atom_cursor,
        ConsumeLineOpts {
            line_idx: state.logical_line_idx,
            avail: avail_w,
            line_start_override: Some(seg_start_rel),
            allow_auto_hyphen,
        },
    )?;
    if step.ended_with_hyphen {
        state.consecutive_hyphens = state.consecutive_hyphens.saturating_add(1);
    } else {
        state.consecutive_hyphens = 0;
    }
    let ck = ReflowLineStep {
        atom_cursor_before,
        replaced_atom: step.replaced_atom,
        line_idx_before,
        consecutive_hyphens_before,
        band_y: cur_y,
        seg_idx,
    };
    let is_last = state.atom_cursor >= state.work_atoms.len();
    let mut lb = build_single_line_box_in_bounds(
        &band.line_ctx,
        SingleLineBounds {
            line_index: state.logical_line_idx,
            is_last_line: is_last,
            ended_by_manual_break: step.ended_manual,
            ended_by_page_break: step.ended_page,
            start_rel: seg_start_rel,
            end_rel: seg_end_rel,
        },
        &step.atoms,
    )?;
    translate_line_box(&mut lb, band.col_x0, cur_y);
    state.logical_line_idx += 1;
    Ok((lb, ck, step.had_emergency_break))
}

fn place_single_band_with_wrap(
    band: &ReflowBandCtx<'_>,
    cur_y: f64,
    state: &mut ReflowCursorState<'_>,
    obstacles: &[WrapObstacle],
    frag_lines: &mut Vec<LineBox>,
    checkpoints: &mut Vec<ReflowLineStep>,
) -> Result<BandAdvance, LayoutError> {
    let segs = available_segments_for_band(
        band.col_x0,
        band.col_x0 + band.col_w,
        cur_y,
        cur_y + band.est_h,
        obstacles,
        band.line_ctx.compat,
    );
    if segs.is_empty() {
        let next_y = next_obstacle_clear_y(cur_y, cur_y + band.est_h, obstacles)
            .unwrap_or(cur_y + band.est_h);
        return Ok(BandAdvance::SkippedTo(next_y));
    }

    let mut band_max_h = 0.0_f64;
    let has_clear_below = next_obstacle_clear_y(cur_y, cur_y + band.est_h, obstacles).is_some();
    for (seg_i, &(sx0, sx1)) in segs.iter().enumerate() {
        if state.atom_cursor >= state.work_atoms.len() {
            break;
        }
        let (seg_start_rel, seg_end_rel, avail_w) =
            reflow_segment_rel_bounds(band, sx0, sx1, state.logical_line_idx);
        let min_word_w = next_atom_min_width(&band.line_ctx, &state.work_atoms[state.atom_cursor])?;
        if min_word_w > avail_w + 0.5
            && avail_w < band.col_w * 0.75
            && (seg_i + 1 < segs.len() || has_clear_below)
        {
            continue;
        }
        let (lb, ck, _) = place_reflow_segment_line(
            band,
            seg_start_rel,
            seg_end_rel,
            avail_w,
            cur_y,
            seg_i,
            state,
        )?;
        band_max_h = band_max_h.max(lb.rect.height());
        frag_lines.push(lb);
        checkpoints.push(ck);
    }

    if band_max_h <= 0.0 {
        let next_y = next_obstacle_clear_y(cur_y, cur_y + band.est_h, obstacles)
            .unwrap_or(cur_y + band.est_h);
        Ok(BandAdvance::SkippedTo(next_y))
    } else {
        Ok(BandAdvance::Emitted(cur_y + band_max_h))
    }
}

fn remaining_atoms_fit_single_line(
    band: &ReflowBandCtx<'_>,
    remaining: &[LineAtom],
    logical_line_idx: usize,
) -> Result<bool, LayoutError> {
    if remaining.is_empty() {
        return Ok(false);
    }
    if remaining.len() > 1
        && remaining[..remaining.len() - 1]
            .iter()
            .any(|a| matches!(a, LineAtom::Break(_)))
    {
        return Ok(false);
    }
    let (start_rel, end_rel) = line_visual_horizontal_bounds(
        band.line_ctx.para_style,
        band.col_w,
        logical_line_idx,
        band.line_ctx.char_grid_pitch_pt(),
    );
    let avail_w = (end_rel - start_rel).max(12.0);
    let mut probe_work = remaining.to_vec();
    let mut probe_cursor = 0usize;
    let _ = consume_next_line_atoms(
        &band.line_ctx,
        &mut probe_work,
        &mut probe_cursor,
        ConsumeLineOpts {
            line_idx: logical_line_idx,
            avail: avail_w,
            line_start_override: Some(start_rel),
            allow_auto_hyphen: false,
        },
    )?;
    Ok(probe_cursor >= probe_work.len())
}

struct ReflowColumnFill<'a> {
    band: ReflowBandCtx<'a>,
    col_bottom: f64,
    is_top: bool,
    start_y: f64,
}

fn fill_reflow_column_bands(
    fill: &ReflowColumnFill<'_>,
    state: &mut ReflowCursorState<'_>,
    obstacles: &[WrapObstacle],
) -> Result<(Vec<LineBox>, Vec<ReflowLineStep>, f64, bool), LayoutError> {
    let mut frag_lines = Vec::new();
    let mut checkpoints = Vec::new();
    let mut cur_y = fill.start_y;
    let mut need_page_break = false;
    let mut guard = 0usize;

    while state.atom_cursor < state.work_atoms.len() {
        guard += 1;
        if guard > MAX_PARAGRAPH_LINES {
            break;
        }
        let est_h = next_band_height_hint(
            state.work_atoms,
            state.atom_cursor,
            fill.band.line_ctx.empty_height_pt,
        );
        if cur_y + est_h > fill.col_bottom + 0.5 && (!fill.is_top || !frag_lines.is_empty()) {
            break;
        }
        let band = ReflowBandCtx {
            line_ctx: LineBuildCtx {
                part_id: fill.band.line_ctx.part_id,
                paragraph_id: fill.band.line_ctx.paragraph_id,
                para_style: fill.band.line_ctx.para_style,
                marker: fill.band.line_ctx.marker,
                col_width: fill.band.col_width_val(),
                default_tab_stop_pt: fill.band.line_ctx.default_tab_stop_pt,
                compat: fill.band.line_ctx.compat,
                measurer: fill.band.line_ctx.measurer,
                empty_ascent_pt: fill.band.line_ctx.empty_ascent_pt,
                empty_height_pt: fill.band.line_ctx.empty_height_pt,
                para_has_cjk: fill.band.line_ctx.para_has_cjk,
                grid_pitch_pt: fill.band.line_ctx.grid_pitch_pt,
                char_grid: fill.band.line_ctx.char_grid,
                default_ea_font_size_pt: fill.band.line_ctx.default_ea_font_size_pt,
                kinsoku_settings: fill.band.line_ctx.kinsoku_settings,
                default_ea_lang: fill.band.line_ctx.default_ea_lang,
                note_marks: fill.band.line_ctx.note_marks,
                active_note_id: fill.band.line_ctx.active_note_id,
                display_math_align: fill.band.line_ctx.display_math_align,
                change_markers: fill.band.line_ctx.change_markers,
                ppr_change_author: fill.band.line_ctx.ppr_change_author,
                has_section_break: fill.band.line_ctx.has_section_break,
                no_wrap: fill.band.line_ctx.no_wrap,
                vertical_mode: fill.band.line_ctx.vertical_mode,
                paragraph_composer: fill.band.line_ctx.paragraph_composer,
                hyphenation: fill.band.line_ctx.hyphenation,
                hyphenators: fill.band.line_ctx.hyphenators,
            },
            col_x0: fill.band.col_x0,
            col_w: fill.band.col_w,
            est_h,
        };
        match place_single_band_with_wrap(
            &band,
            cur_y,
            state,
            obstacles,
            &mut frag_lines,
            &mut checkpoints,
        )? {
            BandAdvance::SkippedTo(next_y) => {
                cur_y = next_y;
                if cur_y + est_h > fill.col_bottom + 0.5 {
                    break;
                }
            }
            BandAdvance::Emitted(next_y) => {
                cur_y = next_y;
                if frag_lines.last().is_some_and(|l| l.ended_by_page_break) {
                    need_page_break = true;
                    break;
                }
            }
        }
    }

    Ok((frag_lines, checkpoints, cur_y, need_page_break))
}

impl ReflowBandCtx<'_> {
    fn col_width_val(&self) -> f64 {
        self.col_w
    }
}

fn next_para_min_keep_height(np: &BuiltParagraphLines) -> f64 {
    if np.lines.is_empty() {
        return np.empty_line_height_pt;
    }
    let effective = if np.para_style.keep_lines() {
        np.lines.len()
    } else if np.para_style.widow_control() && np.lines.len() >= 2 {
        let count = if np.lines.len() <= 3 {
            np.lines.len()
        } else {
            2
        };
        find_explicit_break_split(&np.lines[..count]).map_or(count, |(brk_len, _)| brk_len.max(1))
    } else {
        1
    };
    np.lines[..effective].iter().map(|l| l.rect.height()).sum()
}

fn next_para_overflows_after_reflow(
    p: &BuiltParagraphLines,
    next_para: Option<&BuiltParagraphLines>,
    col_bounds: (f64, f64, f64),
    cur_y: f64,
    obstacles: &[WrapObstacle],
    compat: &CompatibilityProfile,
    fixed_spacing: bool,
) -> bool {
    let (col_x0, col_w, col_bottom) = col_bounds;
    let Some(np) = next_para else {
        return false;
    };
    let next_first_h = next_para_min_keep_height(np);
    let next_gap = compute_inter_paragraph_gap(Some(p), np, false, fixed_spacing).0;
    let ny = advance_y_past_full_width_obstacles(
        col_x0,
        col_w,
        cur_y + next_gap,
        next_first_h,
        obstacles,
        compat,
    );
    ny + next_first_h > col_bottom + 0.5
}

struct WrapReflowCtx<'a> {
    p: &'a Arc<BuiltParagraphLines>,
    next_para: Option<&'a BuiltParagraphLines>,
    orcl: PageMarginOracle<'a>,
}

fn run_wrap_reflow_step(
    pages: &mut Vec<ActiveColumnPage>,
    cursor: &mut PaginationCursor<'_>,
    rctx: WrapReflowCtx<'_>,
    settlement: &mut FieldSettlementState,
    work_atoms: &mut [LineAtom],
    state: &mut WrapReflowLoopState,
    first_anchors_ck: &mut Option<AnchorCheckpoint>,
) -> Result<Option<WrapReflowStep>, LayoutError> {
    let frag_start = state.cursor_tuple();
    let is_first_frag = !state.first_frag_emitted;
    let is_even_page = active_page(pages)?.display_page_number.is_multiple_of(2);
    let eff_para_style = effective_para_style_for_page(&rctx.p.para_style, is_even_page);
    let col_geom = read_wrap_reflow_col_geom(
        active_page(pages)?,
        rctx.p,
        is_first_frag,
        cursor.fixed_spacing,
        rctx.orcl.read.compat,
    );
    let fill = build_wrap_reflow_column_fill(rctx.p, eff_para_style.as_ref(), rctx.orcl, &col_geom);
    let (frag_lines, checkpoints, cur_y, need_page_break) = run_wrap_band_fill(
        &fill,
        work_atoms,
        state,
        &active_page(pages)?.wrap_obstacles,
    )?;
    let mut bufs = WrapReflowBuffers {
        work_atoms,
        state,
        frag_lines,
        checkpoints,
        cur_y,
    };
    let all_consumed = bufs.state.atom_cursor >= bufs.work_atoms.len();
    let single_line_rem = !all_consumed
        && rctx.p.para_style.widow_control()
        && !need_page_break
        && remaining_atoms_fit_single_line(
            &fill.band,
            &bufs.work_atoms[bufs.state.atom_cursor..],
            bufs.state.logical_line_idx,
        )?;
    if should_move_wrap_reflow_frag(MoveWrapReflowCheck {
        p: rctx.p,
        next_para: rctx.next_para,
        geom: &col_geom,
        frag_lines: &bufs.frag_lines,
        cur_y: bufs.cur_y,
        obstacles: &active_page(pages)?.wrap_obstacles,
        compat: rctx.orcl.read.compat,
        cursor,
        is_first_frag,
        all_consumed,
        single_line_rem,
        need_page_break,
    }) {
        if is_first_frag {
            return rollback_first_frag_and_retry(pages, cursor, first_anchors_ck.take()).map(Some);
        }
        rollback_frag_and_advance_page(pages, cursor, bufs, frag_start)?;
        return Ok(None);
    }

    if adjust_wrap_reflow_widow_and_hyphen(
        &fill.band,
        &active_page(pages)?.wrap_obstacles,
        &mut bufs,
        WrapReflowAdjustCtx {
            start_y: col_geom.start_y,
            widow_control: rctx.p.para_style.widow_control(),
            single_line_rem,
            need_page_break,
            virtual_unbounded: cursor.virtual_unbounded,
            across_page_rule: rctx.orcl.read.hyphenation.across_page_rule,
            is_top: col_geom.is_top,
        },
    )? {
        rollback_frag_and_advance_page(pages, cursor, bufs, frag_start)?;
        return Ok(None);
    }

    if bufs.frag_lines.is_empty() {
        match resolve_empty_reflow_frag(
            pages,
            cursor,
            &fill,
            &mut bufs,
            col_geom.is_top,
            is_first_frag,
            first_anchors_ck,
        )? {
            EmptyReflowOutcome::KeepGoing => {}
            EmptyReflowOutcome::ContinueLoop => return Ok(None),
            EmptyReflowOutcome::ReturnStep(step) => return Ok(Some(step)),
        }
    }

    *first_anchors_ck = None;
    let is_final_frag = emit_wrap_reflow_frag_box(
        pages,
        rctx.p,
        rctx.next_para,
        &col_geom,
        bufs,
        WrapFragEmitMeta {
            is_first_frag,
            collect_tc: cursor.collect_tc,
            swap_borders_facing_pages: rctx
                .orcl
                .read
                .compat
                .applies(CompatibilityRule::SwapBordersFacingPages),
        },
        settlement,
    )?;
    if !is_final_frag {
        advance_fragment_page_break(pages, cursor, need_page_break)?;
    }
    Ok(None)
}

fn place_paragraph_with_wrap_reflow(
    pages: &mut Vec<ActiveColumnPage>,
    mut cursor: PaginationCursor<'_>,
    p: &Arc<BuiltParagraphLines>,
    next_para: Option<&BuiltParagraphLines>,
    settlement: &mut FieldSettlementState,
    orcl: PageMarginOracle<'_>,
    mut first_anchors_ck: Option<AnchorCheckpoint>,
) -> Result<WrapReflowStep, LayoutError> {
    let mut work_atoms = p.reflow.atoms.clone();
    let mut state = WrapReflowLoopState::default();
    let mut guard = 0usize;

    while state.atom_cursor < work_atoms.len() {
        guard += 1;
        if guard > MAX_PARAGRAPH_LINES {
            break;
        }
        if let Some(step) = run_wrap_reflow_step(
            pages,
            &mut cursor,
            WrapReflowCtx { p, next_para, orcl },
            settlement,
            &mut work_atoms,
            &mut state,
            &mut first_anchors_ck,
        )? {
            return Ok(step);
        }
    }
    Ok(WrapReflowStep::Done)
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

fn run_wrap_band_fill(
    fill: &ReflowColumnFill<'_>,
    work_atoms: &mut [LineAtom],
    state: &mut WrapReflowLoopState,
    obstacles: &[WrapObstacle],
) -> Result<(Vec<LineBox>, Vec<ReflowLineStep>, f64, bool), LayoutError> {
    let mut cursor_state = ReflowCursorState {
        work_atoms,
        atom_cursor: state.atom_cursor,
        logical_line_idx: state.logical_line_idx,
        consecutive_hyphens: state.consecutive_hyphens,
        suppress_hyphen_once: false,
    };
    let res = fill_reflow_column_bands(fill, &mut cursor_state, obstacles)?;
    state.sync_from(&cursor_state);
    Ok(res)
}

fn rollback_frag_and_advance_page(
    pages: &mut Vec<ActiveColumnPage>,
    cursor: &mut PaginationCursor<'_>,
    bufs: WrapReflowBuffers<'_>,
    frag_start: (usize, usize, u16),
) -> Result<(), LayoutError> {
    rollback_all_reflow_checkpoints(bufs.work_atoms, bufs.checkpoints);
    bufs.state.restore_tuple(frag_start);
    advance_fragment_page_break(pages, cursor, false)
}

enum EmptyReflowOutcome {
    KeepGoing,
    ContinueLoop,
    ReturnStep(WrapReflowStep),
}

fn resolve_empty_reflow_frag(
    pages: &mut Vec<ActiveColumnPage>,
    cursor: &mut PaginationCursor<'_>,
    fill: &ReflowColumnFill<'_>,
    bufs: &mut WrapReflowBuffers<'_>,
    is_top: bool,
    is_first_frag: bool,
    first_anchors_ck: &mut Option<AnchorCheckpoint>,
) -> Result<EmptyReflowOutcome, LayoutError> {
    if is_top {
        let mut forced_state = ReflowCursorState {
            work_atoms: bufs.work_atoms,
            atom_cursor: bufs.state.atom_cursor,
            logical_line_idx: bufs.state.logical_line_idx,
            consecutive_hyphens: bufs.state.consecutive_hyphens,
            suppress_hyphen_once: false,
        };
        let (forced_lines, _, forced_y, _) =
            fill_reflow_column_bands(fill, &mut forced_state, &[])?;
        bufs.state.sync_from(&forced_state);
        bufs.frag_lines = forced_lines;
        bufs.cur_y = forced_y;
    }
    if !bufs.frag_lines.is_empty() {
        return Ok(EmptyReflowOutcome::KeepGoing);
    }
    if is_first_frag && let Some(ck) = first_anchors_ck.take() {
        let step = rollback_first_frag_and_retry(pages, cursor, Some(ck))?;
        return Ok(EmptyReflowOutcome::ReturnStep(step));
    }
    advance_fragment_page_break(pages, cursor, false)?;
    Ok(EmptyReflowOutcome::ContinueLoop)
}

struct WrapFragEmitMeta {
    is_first_frag: bool,
    collect_tc: bool,
    swap_borders_facing_pages: bool,
}

fn emit_wrap_reflow_frag_box(
    pages: &mut [ActiveColumnPage],
    p: &Arc<BuiltParagraphLines>,
    next_para: Option<&BuiltParagraphLines>,
    col_geom: &WrapReflowColGeom,
    bufs: WrapReflowBuffers<'_>,
    meta: WrapFragEmitMeta,
    settlement: &mut FieldSettlementState,
) -> Result<bool, LayoutError> {
    let frag_y0 = bufs
        .frag_lines
        .first()
        .map_or(col_geom.start_y, |l| l.rect.y0);
    let content_rect = Rect::new(
        col_geom.col_x0,
        frag_y0,
        col_geom.col_x0 + col_geom.col_w,
        bufs.cur_y,
    );
    let is_final_frag = bufs.state.atom_cursor >= p.reflow.atoms.len();
    bufs.state.first_frag_emitted = true;
    emit_paragraph_fragment_box(
        pages,
        ParagraphFragEmitParams {
            p,
            next_para,
            content_rect,
            is_first_frag: meta.is_first_frag,
            is_final_frag,
            space_before_col: if meta.is_first_frag {
                col_geom.sb_col
            } else {
                0.0
            },
            ctx_applied: meta.is_first_frag && col_geom.ctx_a,
            collect_tc: meta.collect_tc,
            swap_borders_facing_pages: meta.swap_borders_facing_pages,
            frag_lines: bufs.frag_lines,
        },
        &mut bufs.state.recorded_start,
        settlement,
    )?;
    Ok(is_final_frag)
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

fn read_wrap_reflow_col_geom(
    ap: &ActiveColumnPage,
    p: &BuiltParagraphLines,
    is_first_frag: bool,
    fixed_spacing: bool,
    compat: &CompatibilityProfile,
) -> WrapReflowColGeom {
    let col_idx = ap.cur_col_idx;
    let col_x0 = ap.spec.margin_left_pt + ap.spec.columns[col_idx].x_offset_pt;
    let col_w = ap.spec.columns[col_idx].width_pt;
    let col_bottom = ap.col_bottom_pt();
    let is_top = at_column_or_drop_cap_pair_top(Some(ap));
    let (gap, sb_col, ctx_a) = if is_first_frag {
        compute_inter_paragraph_gap_for_page(ap, p, is_top, fixed_spacing, compat)
    } else {
        (0.0, 0.0, false)
    };
    let pad_t = para_top_border_pad_pt(p, frag_suppress_top(ap, p, is_first_frag).0);
    WrapReflowColGeom {
        col_x0,
        col_w,
        col_bottom,
        is_top,
        sb_col,
        ctx_a,
        start_y: ap.cursor_y + gap + pad_t,
    }
}

fn build_wrap_reflow_column_fill<'a>(
    p: &'a BuiltParagraphLines,
    para_style: &'a ResolvedParagraphStyle,
    orcl: PageMarginOracle<'a>,
    geom: &WrapReflowColGeom,
) -> ReflowColumnFill<'a> {
    ReflowColumnFill {
        band: ReflowBandCtx {
            line_ctx: LineBuildCtx {
                part_id: &p.part_id,
                paragraph_id: p.paragraph_id,
                para_style,
                marker: p.reflow.marker_resolved.as_ref(),
                col_width: geom.col_w,
                default_tab_stop_pt: p.reflow.default_tab_stop_pt,
                compat: orcl.read.compat,
                measurer: orcl.read.measurer,
                empty_ascent_pt: p.empty_baseline_y_pt,
                empty_height_pt: p.empty_line_height_pt,
                para_has_cjk: p.reflow.para_has_cjk,
                grid_pitch_pt: p.reflow.effective_grid_pitch,
                char_grid: p.reflow.char_grid,
                default_ea_font_size_pt: p.reflow.default_ea_font_size_pt,
                kinsoku_settings: orcl.read.cascade.kinsoku_settings(),
                default_ea_lang: orcl.read.cascade.default_east_asia_lang(),
                note_marks: Some(orcl.note_marks),
                active_note_id: None,
                display_math_align: p.reflow.display_math_align,
                change_markers: &p.reflow.change_markers,
                ppr_change_author: p.reflow.ppr_change_author,
                has_section_break: p.reflow.has_section_break,
                no_wrap: false,
                vertical_mode: p.vertical_mode,
                paragraph_composer: ParagraphComposerMode::Greedy,
                hyphenation: orcl.read.hyphenation,
                hyphenators: orcl.read.hyphenators,
            },
            col_x0: geom.col_x0,
            col_w: geom.col_w,
            est_h: p.empty_line_height_pt,
        },
        col_bottom: geom.col_bottom,
        is_top: geom.is_top,
        start_y: geom.start_y,
    }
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

fn should_move_wrap_reflow_frag(chk: MoveWrapReflowCheck<'_>) -> bool {
    if chk.cursor.virtual_unbounded || chk.geom.is_top {
        return false;
    }
    let widow_blocks_split = !chk.all_consumed
        && chk.p.para_style.widow_control()
        && !chk.need_page_break
        && (chk.frag_lines.len() < 2 || (chk.frag_lines.len() == 2 && chk.single_line_rem));
    let keep_next_overflows = chk.all_consumed
        && chk.p.para_style.keep_next()
        && next_para_overflows_after_reflow(
            chk.p,
            chk.next_para,
            (chk.geom.col_x0, chk.geom.col_w, chk.geom.col_bottom),
            chk.cur_y,
            chk.obstacles,
            chk.compat,
            chk.cursor.fixed_spacing,
        );
    chk.frag_lines.is_empty()
        || (chk.is_first_frag && chk.p.para_style.keep_lines() && !chk.all_consumed)
        || (chk.is_first_frag && widow_blocks_split)
        || keep_next_overflows
}

fn rollback_first_frag_and_retry(
    pages: &mut Vec<ActiveColumnPage>,
    cursor: &mut PaginationCursor<'_>,
    ck: Option<AnchorCheckpoint>,
) -> Result<WrapReflowStep, LayoutError> {
    if let Some(ck) = ck {
        rollback_page_anchors(active_page_mut(pages)?, ck);
    }
    advance_fragment_page_break(pages, cursor, false)?;
    Ok(WrapReflowStep::RetryAfterMoveFirstFrag)
}

fn rollback_all_reflow_checkpoints(work_atoms: &mut [LineAtom], checkpoints: Vec<ReflowLineStep>) {
    for ck in checkpoints.into_iter().rev() {
        if let Some((idx, orig)) = ck.replaced_atom {
            work_atoms[idx] = orig;
        }
    }
}

struct PoppedReflowLine {
    line: LineBox,
    ck: ReflowLineStep,
    modified_atom: Option<(usize, LineAtom)>,
}

fn pop_last_reflow_line(
    bufs: &mut WrapReflowBuffers<'_>,
    start_y: f64,
) -> Option<PoppedReflowLine> {
    let ck = bufs.checkpoints.pop()?;
    let line = bufs.frag_lines.pop()?;
    let modified_atom = if let Some((idx, orig)) = &ck.replaced_atom {
        let prev_mod = bufs.work_atoms[*idx].clone();
        bufs.work_atoms[*idx] = orig.clone();
        Some((*idx, prev_mod))
    } else {
        None
    };
    bufs.state.atom_cursor = ck.atom_cursor_before;
    bufs.state.logical_line_idx = ck.line_idx_before;
    bufs.state.consecutive_hyphens = ck.consecutive_hyphens_before;
    bufs.cur_y = bufs
        .frag_lines
        .iter()
        .map(|l| l.rect.y1)
        .fold(start_y, f64::max);
    Some(PoppedReflowLine {
        line,
        ck,
        modified_atom,
    })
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

fn try_rebreak_reflow_move_word(
    band: &ReflowBandCtx<'_>,
    obstacles: &[WrapObstacle],
    bufs: &mut WrapReflowBuffers<'_>,
    ctx: &WrapReflowAdjustCtx,
) -> Result<bool, LayoutError> {
    let Some(PoppedReflowLine {
        line: orig_line,
        ck: orig_ck,
        modified_atom: orig_mod,
    }) = pop_last_reflow_line(bufs, ctx.start_y)
    else {
        return Ok(false);
    };
    let saved_tuple = bufs.state.cursor_tuple();
    let segs = available_segments_for_band(
        band.col_x0,
        band.col_x0 + band.col_w,
        orig_ck.band_y,
        orig_ck.band_y + band.est_h,
        obstacles,
        band.line_ctx.compat,
    );
    if let Some(&(sx0, sx1)) = segs.get(orig_ck.seg_idx) {
        let (seg_start_rel, seg_end_rel, avail_w) =
            reflow_segment_rel_bounds(band, sx0, sx1, bufs.state.logical_line_idx);
        let mut temp_state = ReflowCursorState {
            work_atoms: bufs.work_atoms,
            atom_cursor: bufs.state.atom_cursor,
            logical_line_idx: bufs.state.logical_line_idx,
            consecutive_hyphens: bufs.state.consecutive_hyphens,
            suppress_hyphen_once: true,
        };
        let (new_lb, new_ck, had_emergency) = place_reflow_segment_line(
            band,
            seg_start_rel,
            seg_end_rel,
            avail_w,
            orig_ck.band_y,
            orig_ck.seg_idx,
            &mut temp_state,
        )?;
        let valid_move_word = !had_emergency
            && !new_lb.ended_with_hyphen
            && new_lb.utf16_end < orig_line.utf16_end
            && line_has_visible_non_ws(&new_lb);
        if valid_move_word {
            bufs.state.sync_from(&temp_state);
            bufs.frag_lines.push(new_lb);
            bufs.checkpoints.push(new_ck);
            bufs.cur_y = bufs
                .frag_lines
                .iter()
                .map(|l| l.rect.y1)
                .fold(ctx.start_y, f64::max);
            return Ok(false);
        }
        if let Some((idx, orig)) = new_ck.replaced_atom {
            bufs.work_atoms[idx] = orig;
        }
        bufs.state.restore_tuple(saved_tuple);
    }
    // Fall back to MoveLine when MoveWord cannot break cleanly before the hyphenated word.
    if !bufs.frag_lines.is_empty() {
        return Ok(false);
    }
    if !ctx.is_top {
        return Ok(true);
    }
    // Single-line page top guard: restore original line so page makes forward progress.
    if let Some((idx, mod_atom)) = orig_mod {
        bufs.work_atoms[idx] = mod_atom;
    }
    bufs.state.atom_cursor = orig_ck.atom_cursor_before;
    bufs.state.logical_line_idx = orig_ck.line_idx_before;
    bufs.state.consecutive_hyphens = orig_ck.consecutive_hyphens_before;
    bufs.frag_lines.push(orig_line);
    bufs.checkpoints.push(orig_ck);
    bufs.cur_y = bufs
        .frag_lines
        .iter()
        .map(|l| l.rect.y1)
        .fold(ctx.start_y, f64::max);
    Ok(false)
}

fn adjust_wrap_reflow_widow_and_hyphen(
    band: &ReflowBandCtx<'_>,
    obstacles: &[WrapObstacle],
    bufs: &mut WrapReflowBuffers<'_>,
    ctx: WrapReflowAdjustCtx,
) -> Result<bool, LayoutError> {
    let all_consumed = bufs.state.atom_cursor >= bufs.work_atoms.len();
    if !all_consumed
        && ctx.widow_control
        && ctx.single_line_rem
        && !ctx.need_page_break
        && bufs.frag_lines.len() >= 3
    {
        let _ = pop_last_reflow_line(bufs, ctx.start_y);
    }
    let at_hyphen_boundary = bufs.state.atom_cursor < bufs.work_atoms.len()
        && !ctx.need_page_break
        && !ctx.virtual_unbounded
        && bufs.frag_lines.last().is_some_and(|l| l.ended_with_hyphen);
    if !at_hyphen_boundary {
        return Ok(false);
    }
    match ctx.across_page_rule {
        HyphenationAcrossPageRule::Allow => Ok(false),
        HyphenationAcrossPageRule::MoveLine => {
            if bufs.frag_lines.len() >= 2 {
                let _ = pop_last_reflow_line(bufs, ctx.start_y);
                Ok(false)
            } else {
                Ok(!ctx.is_top)
            }
        }
        HyphenationAcrossPageRule::MoveWord => {
            try_rebreak_reflow_move_word(band, obstacles, bufs, &ctx)
        }
    }
}

pub(crate) fn count_fitting_lines(lines: &[LineBox], avail_h: f64) -> usize {
    count_fitting_lines_with_compat(lines, avail_h, false, LineSpacingRule::Auto)
}

fn count_fitting_lines_with_compat(
    lines: &[LineBox],
    avail_h: f64,
    suppress_bottom_spacing: bool,
    line_spacing_rule: LineSpacingRule,
) -> usize {
    let mut sum = 0.0_f64;
    let mut count = 0usize;
    for l in lines {
        let lh = l.rect.height();
        if sum + lh <= avail_h + 0.5 {
            sum += lh;
            count += 1;
            continue;
        }
        if suppress_bottom_spacing && line_spacing_rule == LineSpacingRule::Exact {
            let content_h = ((l.baseline_y_pt - l.rect.y0) + l.descent_pt)
                .clamp(1.0, lh);
            if sum + content_h <= avail_h + 0.5 {
                count += 1;
            }
        }
        break;
    }
    count
}

pub(crate) fn translate_line_box(line: &mut LineBox, dx: f64, dy: f64) {
    shift_line_contents_xy(line, dx, dy, true);
}

pub(crate) fn should_collapse_contextual(a: &BuiltParagraphLines, b: &BuiltParagraphLines) -> bool {
    if !a.para_style.contextual_spacing() || !b.para_style.contextual_spacing() {
        return false;
    }
    match (&a.style_id, &b.style_id) {
        (Some(sa), Some(sb)) => sa.eq_ignore_ascii_case(sb),
        _ => false,
    }
}

fn compute_inter_paragraph_gap_for_page(
    ap: &ActiveColumnPage,
    curr: &BuiltParagraphLines,
    at_col_top: bool,
    fixed_spacing: bool,
    compat: &CompatibilityProfile,
) -> (f64, f64, bool) {
    if at_col_top
        && ap.after_explicit_page_break
        && matches!(compat.mode_class(), CompatibilityModeClass::Legacy)
        && !compat.applies(CompatibilityRule::SuppressSpaceBeforeAfterPageBreak)
    {
        let curr_before = curr
            .para_style
            .space_before_pt
            .clamp(0.0, MAX_PARAGRAPH_SPACING_PT);
        return (curr_before, curr_before, false);
    }
    compute_inter_paragraph_gap(ap.last_para_in_col.as_deref(), curr, at_col_top, fixed_spacing)
}

pub(crate) fn compute_inter_paragraph_gap(
    prev: Option<&BuiltParagraphLines>,
    curr: &BuiltParagraphLines,
    at_col_top: bool,
    fixed_spacing: bool,
) -> (f64, f64, bool) {
    if at_col_top || prev.is_none() {
        return (0.0, 0.0, false);
    }
    let prev_p = prev.expect("prev present");
    if prev_p.para_style.has_spec_vanish_mark() || curr.run_in_from_prev_x.is_some() {
        return (0.0, 0.0, false);
    }
    if should_collapse_contextual(prev_p, curr) {
        return (0.0, 0.0, true);
    }
    let prev_after = prev_p
        .para_style
        .space_after_pt
        .clamp(0.0, MAX_PARAGRAPH_SPACING_PT);
    let curr_before = curr
        .para_style
        .space_before_pt
        .clamp(0.0, MAX_PARAGRAPH_SPACING_PT);
    let gap = if fixed_spacing {
        prev_after + curr_before
    } else {
        prev_after.max(curr_before)
    };
    (gap, curr_before, false)
}

fn line_has_column_break(line: &LineBox) -> bool {
    line.spacers
        .iter()
        .any(|s| s.kind == InlineSpacerKind::ColumnBreak)
}

fn find_explicit_break_split(slice: &[LineBox]) -> Option<(usize, bool)> {
    for (idx, line) in slice.iter().enumerate() {
        if line.ended_by_page_break {
            return Some((idx + 1, true));
        }
        if line_has_column_break(line) {
            return Some((idx + 1, false));
        }
    }
    None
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

pub(crate) fn para_ends_with_explicit_break(p: &BuiltParagraphLines) -> bool {
    p.only_page_break
        || p.lines
            .last()
            .is_some_and(|l| l.ended_by_page_break || line_has_column_break(l))
}

pub(crate) fn next_para_continues_border_group(
    curr: &BuiltParagraphLines,
    next: Option<&BuiltParagraphLines>,
) -> bool {
    !para_ends_with_explicit_break(curr)
        && next.is_some_and(|np| !np.para_style.page_break_before() && border_group_matches(curr, np))
}

pub(crate) fn para_top_border_pad_pt(p: &BuiltParagraphLines, suppress_top: bool) -> f64 {
    if suppress_top {
        return 0.0;
    }
    p.para_style
        .borders
        .as_deref()
        .and_then(|b| b.top.as_ref())
        .map_or(0.0, |e| e.space_pt + e.width_pt)
}

pub(crate) fn para_bottom_border_pad_pt(p: &BuiltParagraphLines, suppress_bottom: bool) -> f64 {
    if suppress_bottom {
        return 0.0;
    }
    p.para_style
        .borders
        .as_deref()
        .and_then(|b| b.bottom.as_ref())
        .map_or(0.0, |e| e.space_pt + e.width_pt)
}

fn frag_suppress_top(
    ap: &ActiveColumnPage,
    p: &BuiltParagraphLines,
    is_first_frag: bool,
) -> (bool, bool) {
    if !is_first_frag {
        return (true, false);
    }
    if let Some(pr) = ap.last_para_in_col.as_deref() {
        let same = border_group_matches(pr, p);
        (same, same)
    } else if let Some(pr) = ap.continued_border_para.as_deref() {
        (border_group_matches(pr, p), false)
    } else {
        (false, false)
    }
}

pub(crate) fn build_paragraph_decorations(
    prev: Option<&BuiltParagraphLines>,
    curr: &BuiltParagraphLines,
    content_rect: Rect,
    prev_block_opt: Option<&mut BlockBox>,
) -> (Vec<BorderBox>, Vec<ShadingBox>, Rect) {
    let prev_same_group = prev.is_some_and(|pr| border_group_matches(pr, curr));
    build_paragraph_decorations_with_suppression(
        prev,
        curr,
        content_rect,
        prev_block_opt,
        ParagraphBorderSuppression {
            suppress_top: prev_same_group,
            suppress_bottom: false,
            allow_between: prev_same_group,
            ..ParagraphBorderSuppression::default()
        },
    )
}

fn effective_lr_para_borders(
    b: &crate::cascade::ResolvedParagraphBorders,
    suppression: ParagraphBorderSuppression,
) -> (&Option<ResolvedBorderEdge>, &Option<ResolvedBorderEdge>) {
    if suppression.swap_borders_facing_pages && !suppression.is_even_page {
        (&b.right, &b.left)
    } else {
        (&b.left, &b.right)
    }
}

pub(crate) fn build_paragraph_decorations_with_suppression(
    prev: Option<&BuiltParagraphLines>,
    curr: &BuiltParagraphLines,
    content_rect: Rect,
    prev_block_opt: Option<&mut BlockBox>,
    suppression: ParagraphBorderSuppression,
) -> (Vec<BorderBox>, Vec<ShadingBox>, Rect) {
    let mut borders = Vec::new();
    let mut shadings = Vec::new();

    let prev_same_group = prev.is_some_and(|pr| border_group_matches(pr, curr));
    let collapse_ctx = !suppression.suppress_contextual_collapse
        && prev.is_some_and(|pr| should_collapse_contextual(pr, curr));

    if let (Some(_), Some(BlockBox::Paragraph(prev_arc))) = (prev, prev_block_opt)
        && (collapse_ctx || prev_same_group)
    {
        let prev_mut = Arc::make_mut(prev_arc);
        if collapse_ctx {
            prev_mut.space_after_collapsed_pt = 0.0;
            prev_mut.contextual_spacing_applied = true;
        }
        if prev_same_group {
            let prev_bottom = prev_mut.content_rect.y1;
            let mut borders_vec: Vec<BorderBox> = prev_mut
                .borders
                .iter()
                .filter(|edge| edge.edge != BorderEdgeKind::Bottom)
                .cloned()
                .collect();
            for edge in &mut borders_vec {
                if matches!(
                    edge.edge,
                    BorderEdgeKind::Left | BorderEdgeKind::Right | BorderEdgeKind::Bar
                ) {
                    edge.rect.y1 = prev_bottom;
                }
            }
            prev_mut.borders = Arc::from(borders_vec);
            prev_mut.rect.y1 = prev_bottom;
            let mut shd_vec: Vec<ShadingBox> = prev_mut.shadings.to_vec();
            let mut shd_changed = false;
            for sh in &mut shd_vec {
                if sh.kind == ShadingKind::Paragraph && (sh.rect.y1 - prev_bottom).abs() > 1e-6 {
                    sh.rect.y1 = prev_bottom;
                    shd_changed = true;
                }
            }
            if shd_changed {
                prev_mut.shadings = Arc::from(shd_vec);
            }
        }
    }

    let eff_style = effective_para_style_for_page(&curr.para_style, suppression.is_even_page);
    let (left_ind, right_ind) = if eff_style.bidi() {
        (eff_style.indent_right_pt, eff_style.indent_left_pt)
    } else {
        (eff_style.indent_left_pt, eff_style.indent_right_pt)
    };
    let x0 = content_rect.x0 + left_ind;
    let x1 = (content_rect.x1 - right_ind).max(x0 + 4.0);
    let y0 = content_rect.y0;
    let y1 = content_rect.y1;
    let mut outer = content_rect;
    let mut shd_rect = Rect::new(x0, y0, x1, y1);

    if let Some(b) = curr.para_style.borders.as_deref() {
        let (eff_left_b, eff_right_b) = effective_lr_para_borders(b, suppression);
        let draw_top = !suppression.suppress_top && b.top.as_ref().is_some_and(is_visible_border);
        let draw_bottom =
            !suppression.suppress_bottom && b.bottom.as_ref().is_some_and(is_visible_border);
        let pad_l = eff_left_b.as_ref().map_or(0.0, |e| e.space_pt + e.width_pt);
        let pad_r = eff_right_b.as_ref().map_or(0.0, |e| e.space_pt + e.width_pt);
        let pad_t = if !suppression.suppress_top {
            b.top.as_ref().map_or(0.0, |e| e.space_pt + e.width_pt)
        } else {
            0.0
        };
        let pad_b = if !suppression.suppress_bottom {
            b.bottom.as_ref().map_or(0.0, |e| e.space_pt + e.width_pt)
        } else {
            0.0
        };
        outer = Rect::new(
            (content_rect.x0 - pad_l).min(x0 - pad_l),
            content_rect.y0 - pad_t,
            (content_rect.x1 + pad_r).max(x1 + pad_r),
            content_rect.y1 + pad_b,
        );

        let bx0 = x0
            - eff_left_b
                .as_ref()
                .filter(|e| is_visible_border(e))
                .map_or(0.0, |e| e.space_pt);
        let bx1 = x1
            + eff_right_b
                .as_ref()
                .filter(|e| is_visible_border(e))
                .map_or(0.0, |e| e.space_pt);
        let sy0 = if draw_top {
            b.top.as_ref().map_or(y0, |e| y0 - e.space_pt)
        } else {
            y0
        };
        let sy1 = if draw_bottom {
            b.bottom.as_ref().map_or(y1, |e| y1 + e.space_pt)
        } else {
            y1
        };
        shd_rect = Rect::new(bx0, sy0, bx1, sy1);

        if draw_top && let Some(ref top) = b.top {
            let by = y0 - top.space_pt;
            borders.push(make_border_box(
                BorderEdgeKind::Top,
                top,
                Rect::new(bx0, by - top.width_pt, bx1, by),
            ));
        }
        if suppression.allow_between
            && let Some(ref btw) = b.between
            && is_visible_border(btw)
        {
            borders.push(make_border_box(
                BorderEdgeKind::Between,
                btw,
                Rect::new(bx0, y0 - btw.width_pt * 0.5, bx1, y0 + btw.width_pt * 0.5),
            ));
        }
        if draw_bottom && let Some(ref bot) = b.bottom {
            let by = y1 + bot.space_pt;
            borders.push(make_border_box(
                BorderEdgeKind::Bottom,
                bot,
                Rect::new(bx0, by, bx1, by + bot.width_pt),
            ));
        }
        if let Some(ref left) = *eff_left_b
            && is_visible_border(left)
        {
            borders.push(make_border_box(
                BorderEdgeKind::Left,
                left,
                Rect::new(bx0 - left.width_pt, sy0, bx0, sy1),
            ));
        }
        if let Some(ref right) = *eff_right_b
            && is_visible_border(right)
        {
            borders.push(make_border_box(
                BorderEdgeKind::Right,
                right,
                Rect::new(bx1, sy0, bx1 + right.width_pt, sy1),
            ));
        }
        if let Some(ref bar) = b.bar
            && is_visible_border(bar)
        {
            borders.push(make_border_box(
                BorderEdgeKind::Bar,
                bar,
                Rect::new(bx0, sy0, bx0 + bar.width_pt, sy1),
            ));
        }
    }

    if let Some(shd_color) = curr.para_style.shading_color {
        shadings.push(ShadingBox {
            rect: shd_rect,
            color: shd_color,
            kind: ShadingKind::Paragraph,
            pattern: curr.para_style.shading_pattern,
        });
    }

    (borders, shadings, outer)
}

pub(crate) fn border_group_matches(a: &BuiltParagraphLines, b: &BuiltParagraphLines) -> bool {
    let Some(ba) = a.para_style.borders.as_deref() else {
        return false;
    };
    let Some(bb) = b.para_style.borders.as_deref() else {
        return false;
    };
    ba == bb
        && (ba.top.as_ref().is_some_and(is_visible_border)
            || ba.bottom.as_ref().is_some_and(is_visible_border)
            || ba.left.as_ref().is_some_and(is_visible_border)
            || ba.right.as_ref().is_some_and(is_visible_border)
            || ba.between.as_ref().is_some_and(is_visible_border))
        && (a.para_style.indent_left_pt - b.para_style.indent_left_pt).abs() < 0.01
        && (a.para_style.indent_right_pt - b.para_style.indent_right_pt).abs() < 0.01
}

fn is_visible_border(edge: &crate::cascade::ResolvedBorderEdge) -> bool {
    edge.width_pt > 0.0 && !matches!(edge.val.as_ref(), "nil" | "none")
}

fn make_border_box(edge: BorderEdgeKind, edge_spec: &ResolvedBorderEdge, rect: Rect) -> BorderBox {
    BorderBox {
        edge,
        rect,
        style_val: Arc::clone(&edge_spec.val),
        width_pt: edge_spec.width_pt,
        color: edge_spec.color.unwrap_or(RgbColor::new(0, 0, 0)),
        shadow: edge_spec.shadow,
    }
}

pub(crate) fn record_settled_para_metadata(
    page_opt: Option<&ActiveColumnPage>,
    p: &BuiltParagraphLines,
    collect_tc: bool,
    settlement: &mut FieldSettlementState,
) {
    let Some(ap) = page_opt else {
        return;
    };
    if p.is_toc_synthesized {
        return;
    }

    let first_visit = !settlement.paragraph_pages.contains_key(&p.paragraph_id);
    settlement.paragraph_pages.insert(
        p.paragraph_id,
        ParagraphPageInfo {
            page_index: ap.page_index,
            display_page_number: ap.display_page_number,
            formatted_page_number: ap.formatted_page_number.to_string(),
            section_index: ap.section_index,
            section_page_count: 1,
            page_number_format: ap.spec.pg_num_fmt,
            chapter_prefix: None,
        },
    );

    let ord = settlement.paragraph_order.len();
    settlement
        .paragraph_order
        .entry(p.paragraph_id)
        .or_insert(ord);

    if let Some(ref sid) = p.style_id {
        let low = sid.to_ascii_lowercase();
        let text = p.visible_text.trim().to_owned();
        if !text.is_empty() {
            settlement
                .style_occurrences
                .entry(low.clone())
                .or_default()
                .push((ap.page_index, text));
        }
        if let Some(ref num_txt) = p.marker_text {
            settlement
                .style_number_occurrences
                .entry(low)
                .or_default()
                .push((ap.page_index, num_txt.clone()));
            if let Some(lvl) = p.heading_level
                && (1..=9).contains(&lvl)
            {
                settlement
                    .heading_number_occurrences
                    .entry(lvl)
                    .or_default()
                    .push((ap.page_index, num_txt.clone()));
            }
        }
    } else if let Some(lvl) = p.heading_level
        && (1..=9).contains(&lvl)
        && let Some(ref num_txt) = p.marker_text
    {
        settlement
            .heading_number_occurrences
            .entry(lvl)
            .or_default()
            .push((ap.page_index, num_txt.clone()));
    }

    let fallback = truncate_utf8_bytes(p.visible_text.trim(), MAX_BOOKMARK_TEXT_BYTES).to_owned();
    for (bm_id, bm_name) in &p.bookmark_starts {
        settlement
            .bookmark_id_to_name
            .insert(bm_id.clone(), bm_name.clone());
        settlement
            .bookmarks
            .entry(bm_name.clone())
            .or_insert_with(|| BookmarkPageLocation {
                name: bm_name.clone(),
                part_id: p.part_id.clone(),
                paragraph_id: p.paragraph_id,
                page_index: ap.page_index,
                display_page_number: ap.formatted_page_number.to_string(),
                end_page_index: ap.page_index,
                end_display_page_number: ap.formatted_page_number.to_string(),
                outline_level: p.heading_level,
                text: fallback.clone(),
            });
    }

    if !p.bookmarks.is_empty() {
        for (bm_name, _s, _e) in &p.bookmarks {
            let bm_text = p
                .bookmark_texts
                .get(bm_name)
                .map(|s| truncate_utf8_bytes(s.trim(), MAX_BOOKMARK_TEXT_BYTES).to_owned())
                .unwrap_or_else(|| fallback.clone());
            settlement.bookmarks.insert(
                bm_name.clone(),
                BookmarkPageLocation {
                    name: bm_name.clone(),
                    part_id: p.part_id.clone(),
                    paragraph_id: p.paragraph_id,
                    page_index: ap.page_index,
                    display_page_number: ap.formatted_page_number.to_string(),
                    end_page_index: ap.page_index,
                    end_display_page_number: ap.formatted_page_number.to_string(),
                    outline_level: p.heading_level,
                    text: bm_text,
                },
            );
        }
    }

    for end_id in &p.bookmark_ends {
        if let Some(bm_name) = settlement.bookmark_id_to_name.get(end_id).cloned()
            && let Some(loc) = settlement.bookmarks.get_mut(&bm_name)
        {
            loc.end_page_index = ap.page_index;
            loc.end_display_page_number = ap.formatted_page_number.to_string();
        }
    }

    if let Some(lvl) = p.heading_level {
        let title = p.visible_text.trim().to_owned();
        if !title.is_empty() {
            let bm = p.bookmarks.first().map(|(n, _, _)| n.clone());
            settlement.toc_entries.push(CollectedTocEntry {
                level: lvl,
                number_prefix: p.toc_marker_text.clone(),
                title,
                bookmark: bm,
                page_index: ap.page_index,
                page_number: ap.formatted_page_number.to_string(),
                target_paragraph_id: p.paragraph_id,
                tc_identifier: None,
            });
        }
    }

    for (cap_label, seq_val) in &p.seq_entries {
        let cap_text = p.visible_text.trim().to_owned();
        let bm = p.bookmarks.first().map(|(n, _, _)| n.clone());
        settlement.caption_entries.push(CollectedCaptionEntry {
            label: cap_label.clone(),
            seq_value: *seq_val,
            text: cap_text,
            bookmark: bm,
            page_index: ap.page_index,
            page_number: ap.formatted_page_number.to_string(),
            paragraph_id: p.paragraph_id,
        });
    }

    if collect_tc {
        for (text, level, ident) in &p.tc_entries {
            settlement.toc_entries.push(CollectedTocEntry {
                level: *level,
                number_prefix: None,
                title: text.clone(),
                bookmark: None,
                page_index: ap.page_index,
                page_number: ap.formatted_page_number.to_string(),
                target_paragraph_id: p.paragraph_id,
                tc_identifier: Some(ident.clone().unwrap_or_default()),
            });
        }
    }

    for xe in &p.xe_entries {
        settlement.index_entries.push(CollectedIndexEntry {
            text: xe.text.clone(),
            main_entry: xe.main_entry.clone(),
            sub_entry: xe.sub_entry.clone(),
            sub_sub_entry: xe.sub_sub_entry.clone(),
            cross_ref_text: xe.cross_ref_text.clone(),
            range_bookmark: xe.range_bookmark.clone(),
            bold_page: xe.bold_page,
            italic_page: xe.italic_page,
            entry_type: xe.entry_type.clone(),
            page_index: ap.page_index,
            page_number: ap.formatted_page_number.to_string(),
            paragraph_id: p.paragraph_id,
        });
    }

    if first_visit {
        for ta in &p.ta_entries {
            settlement.ta_entries.push(CollectedTaEntry {
                long_citation: ta.long_citation.clone(),
                short_citation: ta.short_citation.clone(),
                category: ta.category,
                bold_page: ta.bold_page,
                italic_page: ta.italic_page,
                range_bookmark: ta.range_bookmark.clone(),
                page_index: ap.page_index,
                page_number: ap.formatted_page_number.to_string(),
                paragraph_id: p.paragraph_id,
            });
        }
    }

    append_unique_cited_tags(settlement, &p.citation_tags);
}

pub(crate) fn push_unique_tags(dst: &mut Vec<String>, src: &[String]) {
    for tag in src {
        if !dst.iter().any(|existing| existing == tag) {
            dst.push(tag.clone());
        }
    }
}

pub(crate) fn append_unique_cited_tags(settlement: &mut FieldSettlementState, tags: &[String]) {
    push_unique_tags(&mut settlement.cited_tags, tags);
}

fn truncate_utf8_bytes(s: &str, max_bytes: usize) -> &str {
    if s.len() <= max_bytes {
        return s;
    }
    let mut end = max_bytes;
    while end > 0 && !s.is_char_boundary(end) {
        end -= 1;
    }
    &s[..end]
}

pub(crate) fn settlement_converged(
    prev: &FieldSettlementState,
    curr: &FieldSettlementState,
) -> bool {
    prev.total_pages == curr.total_pages
        && prev.bookmarks == curr.bookmarks
        && prev.blocked_ref_bookmarks == curr.blocked_ref_bookmarks
        && prev.toc_entries == curr.toc_entries
        && prev.caption_entries == curr.caption_entries
        && prev.index_entries == curr.index_entries
        && prev.ta_entries == curr.ta_entries
        && prev.set_variables == curr.set_variables
        && prev.total_words == curr.total_words
        && prev.total_chars == curr.total_chars
        && prev.paragraph_pages == curr.paragraph_pages
        && prev.paragraph_order == curr.paragraph_order
        && prev.cited_tags == curr.cited_tags
}

pub(crate) fn attach_proofing_results(
    engine: &mut ProofEngine,
    proof_inputs: &[(NodeId, Vec<ProofChunkSpec>)],
    pages: &mut [Arc<PageLayout>],
) -> Result<(), LayoutError> {
    let mut by_para: BTreeMap<NodeId, Arc<[ProofSpan]>> = BTreeMap::new();
    for (para_id, chunks) in proof_inputs {
        if chunks.is_empty() {
            continue;
        }
        let inputs: Vec<ProofRunInput<'_>> = chunks
            .iter()
            .map(|c| ProofRunInput {
                text: &c.text,
                lang: c.lang.as_deref(),
                no_proof: c.no_proof,
            })
            .collect();
        let raw_spans = engine
            .check_paragraph_squiggles(*para_id, &inputs)
            .map_err(|e| LayoutError::InvalidDefinition(e.to_string()))?;
        if raw_spans.is_empty() {
            continue;
        }

        let mapped: Vec<ProofSpan> = raw_spans
            .iter()
            .map(|sp| map_proof_span_to_logical(sp, chunks))
            .collect();
        by_para.insert(*para_id, Arc::from(mapped));
    }

    for page_arc in pages.iter_mut() {
        if !page_needs_proof_update(page_arc, &by_para) {
            continue;
        }
        let page = Arc::make_mut(page_arc);
        for col in Arc::make_mut(&mut page.columns).iter_mut() {
            if blocks_need_proof_update(&col.blocks, &by_para) {
                attach_proofing_to_blocks(Arc::make_mut(&mut col.blocks), &by_para);
            }
        }
        for hf in Arc::make_mut(&mut page.headers).iter_mut() {
            if blocks_need_proof_update(&hf.blocks, &by_para) {
                attach_proofing_to_blocks(Arc::make_mut(&mut hf.blocks), &by_para);
            }
        }
        for hf in Arc::make_mut(&mut page.footers).iter_mut() {
            if blocks_need_proof_update(&hf.blocks, &by_para) {
                attach_proofing_to_blocks(Arc::make_mut(&mut hf.blocks), &by_para);
            }
        }
        if blocks_need_proof_update(&page.footnotes, &by_para) {
            attach_proofing_to_blocks(Arc::make_mut(&mut page.footnotes), &by_para);
        }
        if blocks_need_proof_update(&page.endnotes, &by_para) {
            attach_proofing_to_blocks(Arc::make_mut(&mut page.endnotes), &by_para);
        }
        if page.floating_anchors.iter().any(|a| {
            a.drawing
                .as_ref()
                .is_some_and(|d| blocks_need_proof_update(&d.textbox_blocks, &by_para))
        }) {
            for anchor in Arc::make_mut(&mut page.floating_anchors).iter_mut() {
                if let Some(db_arc) = &mut anchor.drawing
                    && blocks_need_proof_update(&db_arc.textbox_blocks, &by_para)
                {
                    let db_mut = Arc::make_mut(db_arc);
                    let mut tbx = db_mut.textbox_blocks.to_vec();
                    attach_proofing_to_blocks(&mut tbx, &by_para);
                    db_mut.textbox_blocks = Arc::from(tbx);
                }
            }
        }
    }
    Ok(())
}

fn page_needs_proof_update(
    page: &PageLayout,
    by_para: &BTreeMap<NodeId, Arc<[ProofSpan]>>,
) -> bool {
    page.columns
        .iter()
        .any(|c| blocks_need_proof_update(&c.blocks, by_para))
        || page
            .headers
            .iter()
            .any(|h| blocks_need_proof_update(&h.blocks, by_para))
        || page
            .footers
            .iter()
            .any(|f| blocks_need_proof_update(&f.blocks, by_para))
        || blocks_need_proof_update(&page.footnotes, by_para)
        || blocks_need_proof_update(&page.endnotes, by_para)
        || page.floating_anchors.iter().any(|a| {
            a.drawing
                .as_ref()
                .is_some_and(|d| blocks_need_proof_update(&d.textbox_blocks, by_para))
        })
}

fn paragraph_drawings_need_proof_update(
    p: &ParagraphBox,
    by_para: &BTreeMap<NodeId, Arc<[ProofSpan]>>,
) -> bool {
    p.lines.iter().any(|line| {
        line.spacers.iter().any(|sp| {
            matches!(
                &sp.kind,
                InlineSpacerKind::InlineDrawing(Some(db))
                    if blocks_need_proof_update(&db.textbox_blocks, by_para)
            )
        })
    })
}

fn blocks_need_proof_update(
    blocks: &[BlockBox],
    by_para: &BTreeMap<NodeId, Arc<[ProofSpan]>>,
) -> bool {
    for blk in blocks {
        match blk {
            BlockBox::Paragraph(p) => {
                let expected = by_para.get(&p.paragraph_id).map_or(&[][..], Arc::as_ref);
                if p.proof_spans.as_ref() != expected
                    || paragraph_drawings_need_proof_update(p, by_para)
                {
                    return true;
                }
            }
            BlockBox::Table(t) => {
                if t.rows.iter().any(|row| {
                    row.cells
                        .iter()
                        .any(|cell| blocks_need_proof_update(&cell.blocks, by_para))
                }) {
                    return true;
                }
            }
            BlockBox::SubDocument(_) => {}
        }
    }
    false
}

fn attach_proofing_to_blocks(
    blocks: &mut [BlockBox],
    by_para: &BTreeMap<NodeId, Arc<[ProofSpan]>>,
) {
    for blk in blocks.iter_mut() {
        match blk {
            BlockBox::Paragraph(p_arc) => {
                let expected = by_para
                    .get(&p_arc.paragraph_id)
                    .map_or(&[][..], Arc::as_ref);
                let para_needs = p_arc.proof_spans.as_ref() != expected;
                let drawings_need = paragraph_drawings_need_proof_update(p_arc, by_para);
                if para_needs || drawings_need {
                    let p_mut = Arc::make_mut(p_arc);
                    let lines_mut = Arc::make_mut(&mut p_mut.lines);
                    if para_needs {
                        p_mut.proof_spans = Arc::from(expected);
                        let mut all_sq = Vec::new();
                        for line in lines_mut.iter_mut() {
                            let line_sq = map_proof_spans_on_line(line, expected);
                            all_sq.extend(line_sq.iter().cloned());
                            line.proof_squiggles = Arc::from(line_sq);
                        }
                        p_mut.proof_squiggles = Arc::from(all_sq);
                    }
                    if drawings_need {
                        for line in lines_mut.iter_mut() {
                            if line.spacers.iter().any(|sp| {
                                matches!(
                                    &sp.kind,
                                    InlineSpacerKind::InlineDrawing(Some(db))
                                        if blocks_need_proof_update(&db.textbox_blocks, by_para)
                                )
                            }) {
                                for sp in Arc::make_mut(&mut line.spacers).iter_mut() {
                                    if let InlineSpacerKind::InlineDrawing(Some(db_arc)) =
                                        &mut sp.kind
                                        && blocks_need_proof_update(&db_arc.textbox_blocks, by_para)
                                    {
                                        let db_mut = Arc::make_mut(db_arc);
                                        let mut tbx = db_mut.textbox_blocks.to_vec();
                                        attach_proofing_to_blocks(&mut tbx, by_para);
                                        db_mut.textbox_blocks = Arc::from(tbx);
                                    }
                                }
                            }
                        }
                    }
                }
            }
            BlockBox::Table(t_arc) => {
                if t_arc.rows.iter().any(|row| {
                    row.cells
                        .iter()
                        .any(|cell| blocks_need_proof_update(&cell.blocks, by_para))
                }) {
                    let t_mut = Arc::make_mut(t_arc);
                    for row in Arc::make_mut(&mut t_mut.rows).iter_mut() {
                        for cell in Arc::make_mut(&mut row.cells).iter_mut() {
                            if blocks_need_proof_update(&cell.blocks, by_para) {
                                let mut cell_blocks = cell.blocks.to_vec();
                                attach_proofing_to_blocks(&mut cell_blocks, by_para);
                                cell.blocks = Arc::from(cell_blocks);
                            }
                        }
                    }
                }
            }
            BlockBox::SubDocument(_) => {}
        }
    }
}

fn map_proof_span_to_logical(sp: &ProofSpan, chunks: &[ProofChunkSpec]) -> ProofSpan {
    let mut proof_acc = 0u32;
    let mut log_s = sp.utf16_start;
    let mut log_e = sp.utf16_end;
    let mut mapped_s = false;
    let mut mapped_e = false;

    for c in chunks {
        let c_proof_len = c.text.encode_utf16().count() as u32;
        let next_acc = proof_acc.saturating_add(c_proof_len);
        if !mapped_s && sp.utf16_start >= proof_acc && sp.utf16_start < next_acc {
            let delta = sp.utf16_start - proof_acc;
            log_s = c
                .logical_utf16_start
                .saturating_add(delta.min(c.logical_utf16_len));
            mapped_s = true;
        }
        if !mapped_e && sp.utf16_end > proof_acc && sp.utf16_end <= next_acc {
            let delta = sp.utf16_end - proof_acc;
            log_e = c
                .logical_utf16_start
                .saturating_add(delta.min(c.logical_utf16_len));
            mapped_e = true;
        }
        proof_acc = next_acc;
    }

    let mut out = sp.clone();
    out.utf16_start = log_s;
    out.utf16_end = log_e.max(log_s);
    out
}

fn map_proof_spans_on_line(line: &LineBox, spans: &[ProofSpan]) -> Vec<PositionedProofSpan> {
    let mut out = Vec::new();
    for sp in spans {
        if sp.utf16_end <= line.utf16_start || sp.utf16_start >= line.utf16_end {
            continue;
        }
        let ov_s = sp.utf16_start.max(line.utf16_start);
        let ov_e = sp.utf16_end.min(line.utf16_end);
        let mut min_x = f64::INFINITY;
        let mut max_x = f64::NEG_INFINITY;

        for r in line.runs.iter() {
            if r.kind != PositionedRunKind::Text {
                continue;
            }
            for g in r.glyphs.iter() {
                let g_s = g.cluster_utf16;
                let g_e = g_s.saturating_add(u32::from(g.utf16_len));
                if g_e > ov_s && g_s < ov_e {
                    min_x = min_x.min(f64::from(g.x_pt));
                    max_x = max_x.max(f64::from(g.x_pt) + f64::from(g.advance_pt));
                }
            }
        }
        if min_x.is_finite() && max_x > min_x {
            out.push(PositionedProofSpan {
                span: sp.clone(),
                line_index: line.line_index,
                x_pt: min_x,
                width_pt: max_x - min_x,
                baseline_y_pt: line.baseline_y_pt,
            });
        }
    }
    out
}

pub(crate) fn attr_twips_f64(elem: &OoxmlElement, local: &str) -> Option<f64> {
    let raw = wml_attr(elem, local)?;
    let clamped = crate::cascade::parse_twips_measure(raw)?;
    Some(Twips(clamped).to_points().value())
}

pub(crate) fn wml_attr<'a>(elem: &'a OoxmlElement, local: &str) -> Option<&'a str> {
    elem.attributes
        .iter()
        .find(|a| {
            a.local_name.as_ref() == local
                && matches!(a.namespace, XmlNamespace::Wml | XmlNamespace::None)
        })
        .map(|a| &*a.value)
}

pub(crate) fn find_wml_child<'a>(elem: &'a OoxmlElement, local: &str) -> Option<&'a OoxmlElement> {
    elem.children
        .iter()
        .find_map(|c| match c {
            OoxmlNode::Element(el)
                if el.namespace == XmlNamespace::Wml && el.local_name.as_ref() == local =>
            {
                Some(el)
            }
            _ => None,
        })
        .map(Arc::as_ref)
}

fn piece_utf16_span(piece: &ResolvedInlinePiece) -> (u32, u32) {
    match piece {
        ResolvedInlinePiece::Text {
            utf16_start,
            utf16_len,
            ..
        }
        | ResolvedInlinePiece::Hidden {
            utf16_start,
            utf16_len,
            ..
        }
        | ResolvedInlinePiece::Tab {
            utf16_start,
            utf16_len,
            ..
        }
        | ResolvedInlinePiece::Break {
            utf16_start,
            utf16_len,
            ..
        }
        | ResolvedInlinePiece::SoftHyphen {
            utf16_start,
            utf16_len,
            ..
        }
        | ResolvedInlinePiece::Drawing {
            utf16_start,
            utf16_len,
            ..
        }
        | ResolvedInlinePiece::AttachmentCard {
            utf16_start,
            utf16_len,
            ..
        }
        | ResolvedInlinePiece::Math {
            utf16_start,
            utf16_len,
            ..
        }
        | ResolvedInlinePiece::Ruby {
            utf16_start,
            utf16_len,
            ..
        }
        | ResolvedInlinePiece::NoteReference {
            utf16_start,
            utf16_len,
            ..
        }
        | ResolvedInlinePiece::NoteSeparator {
            utf16_start,
            utf16_len,
            ..
        }
        | ResolvedInlinePiece::BidiControl {
            utf16_start,
            utf16_len,
            ..
        }
        | ResolvedInlinePiece::Barcode {
            utf16_start,
            utf16_len,
            ..
        } => (*utf16_start, *utf16_len),
    }
}

fn slice_text_from_utf16(
    text: &str,
    piece_start: u32,
    cut_utf16: u32,
) -> Option<(String, u32, u32)> {
    let rel_cut = cut_utf16.saturating_sub(piece_start);
    let mut acc = 0u32;
    let mut byte_idx = None;
    for (idx, ch) in text.char_indices() {
        if acc >= rel_cut {
            byte_idx = Some(idx);
            break;
        }
        acc = acc.saturating_add(ch.len_utf16() as u32);
    }
    let start_b = byte_idx?;
    let sub = &text[start_b..];
    if sub.is_empty() {
        return None;
    }
    let new_len: u32 = sub.chars().map(|c| c.len_utf16() as u32).sum();
    Some((sub.to_owned(), piece_start.saturating_add(acc), new_len))
}

fn slice_resolved_pieces_from(
    pieces: &[ResolvedInlinePiece],
    start_utf16: u32,
) -> Vec<ResolvedInlinePiece> {
    let mut out = Vec::with_capacity(pieces.len());
    for piece in pieces {
        let (p_start, p_len) = piece_utf16_span(piece);
        let p_end = p_start.saturating_add(p_len);
        if p_end <= start_utf16 || (p_len == 0 && p_start < start_utf16) {
            continue;
        }
        if p_start >= start_utf16 {
            out.push(piece.clone());
            continue;
        }
        if let ResolvedInlinePiece::Text {
            node_id,
            text,
            utf16_start,
            style,
            hyperlink,
            kind,
            no_proof,
            revision_decoration,
            ..
        } = piece
            && let Some((sub, new_start, new_len)) =
                slice_text_from_utf16(text, *utf16_start, start_utf16)
        {
            out.push(ResolvedInlinePiece::Text {
                node_id: *node_id,
                text: sub,
                utf16_start: new_start,
                utf16_len: new_len,
                style: style.clone(),
                hyperlink: hyperlink.clone(),
                kind: *kind,
                no_proof: *no_proof,
                revision_decoration: *revision_decoration,
            });
        }
    }
    out
}

fn drawing_box_has_linked(db: &DrawingBox) -> bool {
    db.linked_txbx_id.is_some() || blocks_have_linked_textbox(&db.textbox_blocks)
}

fn blocks_have_linked_textbox(blocks: &[BlockBox]) -> bool {
    for blk in blocks {
        match blk {
            BlockBox::Paragraph(p) => {
                if p.lines.iter().any(|l| {
                    l.spacers.iter().any(|sp| match &sp.kind {
                        InlineSpacerKind::InlineDrawing(Some(db)) => drawing_box_has_linked(db),
                        _ => false,
                    })
                }) {
                    return true;
                }
            }
            BlockBox::Table(t) => {
                if t.rows.iter().any(|r| {
                    r.cells
                        .iter()
                        .any(|c| blocks_have_linked_textbox(&c.blocks))
                }) {
                    return true;
                }
            }
            BlockBox::SubDocument(_) => {}
        }
    }
    false
}

fn page_has_linked_textbox(page: &PageLayout) -> bool {
    page.floating_anchors
        .iter()
        .any(|a| a.drawing.as_deref().is_some_and(drawing_box_has_linked))
        || page
            .columns
            .iter()
            .any(|c| blocks_have_linked_textbox(&c.blocks))
}

fn find_descendant_local_el<'a>(root: &'a OoxmlElement, local: &str) -> Option<&'a OoxmlElement> {
    let mut stack = Vec::new();
    for ch in &root.children {
        if let OoxmlNode::Element(el) = ch {
            stack.push(el.as_ref());
        }
    }
    while let Some(el) = stack.pop() {
        if el.local_name.as_ref() == local {
            return Some(el);
        }
        for ch in el.children.iter().rev() {
            if let OoxmlNode::Element(cel) = ch {
                stack.push(cel.as_ref());
            }
        }
    }
    None
}

fn find_direct_local_el<'a>(parent: &'a OoxmlElement, local: &str) -> Option<&'a OoxmlElement> {
    parent.children.iter().find_map(|n| match n {
        OoxmlNode::Element(el) if el.local_name.as_ref() == local => Some(el.as_ref()),
        _ => None,
    })
}

fn parse_attr_u32_local(el: &OoxmlElement, local: &str) -> Option<u32> {
    el.attributes
        .iter()
        .find(|a| a.local_name.as_ref() == local)
        .and_then(|a| a.value.trim().parse::<u32>().ok())
}

struct PartTxbxIndex<'a> {
    drawings: BTreeMap<NodeId, &'a OoxmlElement>,
    head_chain_by_drawing: BTreeMap<NodeId, u32>,
    follower_by_drawing: BTreeMap<NodeId, (u32, u32)>,
}

fn build_part_txbx_index(root: &OoxmlElement) -> PartTxbxIndex<'_> {
    let mut drawings = BTreeMap::new();
    let mut follower_by_drawing = BTreeMap::new();
    let mut candidate_heads = Vec::new();
    let mut active_chains = BTreeSet::new();

    let mut stack = vec![root];
    while let Some(el) = stack.pop() {
        if el.local_name.as_ref() == "drawing" {
            drawings.insert(el.id, el);
            if let Some(wsp) = find_descendant_local_el(el, "wsp") {
                if let Some(linked) = find_direct_local_el(wsp, "linkedTxbx")
                    && let Some(cid) = parse_attr_u32_local(linked, "id")
                {
                    let seq = parse_attr_u32_local(linked, "seq").unwrap_or(1);
                    active_chains.insert(cid);
                    follower_by_drawing.insert(el.id, (cid, seq));
                } else if let Some(txbx) = find_direct_local_el(wsp, "txbx")
                    && let Some(cid) = parse_attr_u32_local(txbx, "id")
                {
                    candidate_heads.push((el.id, cid));
                }
            }
        }
        for ch in &el.children {
            if let OoxmlNode::Element(cel) = ch {
                stack.push(cel.as_ref());
            }
        }
    }

    let mut head_chain_by_drawing = BTreeMap::new();
    for (did, cid) in candidate_heads {
        if active_chains.contains(&cid) {
            head_chain_by_drawing.insert(did, cid);
        }
    }
    PartTxbxIndex {
        drawings,
        head_chain_by_drawing,
        follower_by_drawing,
    }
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

fn visit_drawing_for_linked_collect(
    db: &DrawingBox,
    page_idx: usize,
    part_indices: &BTreeMap<PartId, PartTxbxIndex<'_>>,
    out: &mut CollectedLinkedState,
) {
    let idx_opt = part_indices.get(&db.part_id);
    let auth = idx_opt.and_then(|idx| {
        if let Some(&(cid, seq)) = idx.follower_by_drawing.get(&db.node_id) {
            Some((cid, seq))
        } else {
            idx.head_chain_by_drawing
                .get(&db.node_id)
                .map(|&cid| (cid, 0))
        }
    });
    if let Some((cid, seq)) = auth {
        if out.seen.insert((page_idx, db.node_id)) {
            out.chains
                .entry((db.part_id.clone(), cid))
                .or_default()
                .push(LinkedChainSlot {
                    page_idx,
                    node_id: db.node_id,
                    seq,
                    rect: db.rect,
                });
        }
    } else if db.linked_txbx_id.is_some() && out.seen.insert((page_idx, db.node_id)) {
        out.stale_unlinked
            .push((page_idx, db.part_id.clone(), db.node_id, db.rect));
    }
    visit_blocks_for_linked_collect(&db.textbox_blocks, page_idx, part_indices, out);
}

fn visit_blocks_for_linked_collect(
    blocks: &[BlockBox],
    page_idx: usize,
    part_indices: &BTreeMap<PartId, PartTxbxIndex<'_>>,
    out: &mut CollectedLinkedState,
) {
    for blk in blocks {
        match blk {
            BlockBox::Paragraph(p) => {
                for l in p.lines.iter() {
                    for sp in l.spacers.iter() {
                        if let InlineSpacerKind::InlineDrawing(Some(db)) = &sp.kind {
                            visit_drawing_for_linked_collect(db, page_idx, part_indices, out);
                        }
                    }
                }
            }
            BlockBox::Table(t) => {
                for r in t.rows.iter() {
                    for c in r.cells.iter() {
                        visit_blocks_for_linked_collect(&c.blocks, page_idx, part_indices, out);
                    }
                }
            }
            BlockBox::SubDocument(_) => {}
        }
    }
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

fn evaluate_linked_source_blocks(
    pass: &LayoutPassContext<'_>,
    part_id: &PartId,
    txbx_content: &OoxmlElement,
    page_info: &ParagraphPageInfo,
) -> Vec<LinkedSourceBlock> {
    let (story_blocks, _) = walk_story_blocks_for_mode(
        part_id,
        txbx_content,
        pass.read.options.markup_mode,
        &pass.read.options.markup_filter,
    );
    if story_blocks.is_empty() {
        return Vec::new();
    }
    let mut open_comments = Vec::new();
    let prewalked = prewalk_story_slice_blocks(
        pass.read.pkg,
        part_id,
        pass.read.cascade,
        &story_blocks,
        (
            pass.read.options,
            pass.read.markup_catalog,
            &mut open_comments,
        ),
    );
    let mut numbering =
        NumberingResolver::from_package(pass.read.pkg, pass.read.compat, pass.read.cascade);
    let mut seq_counters: BTreeMap<String, u32> = BTreeMap::new();
    let mut field_runtime = FieldEvalRuntime {
        set_variables: pass.prev_settlement.set_variables.clone(),
        ..Default::default()
    };
    let mut out = Vec::with_capacity(prewalked.len());

    for (blk, raw) in prewalked.into_iter().zip(story_blocks) {
        match blk {
            PrewalkedBlock::Paragraph(pre) => {
                let marker = advance_paragraph_marker(&pre.para_style, &mut numbering);
                let mut extra_tc = Vec::new();
                let mut extra_xe = Vec::new();
                let mut extra_seq = Vec::new();
                let mut extra_citations = Vec::new();
                let mut eval_ctx = FieldEvalCtx {
                    metadata: pass.read.metadata,
                    settlement: pass.prev_settlement,
                    page_info,
                    current_paragraph_id: Some(pre.story.element.id),
                    document_filename: pass.read.options.document_filename,
                    reference_datetime: pass.read.options.reference_datetime,
                    field_overrides: &pass.read.options.field_overrides,
                    style_aliases: &pass.read.style_meta.aliases,
                    is_pass_two: pass.is_pass_two,
                    seq_counters: &mut seq_counters,
                    extra_tc_entries: &mut extra_tc,
                    extra_xe_entries: &mut extra_xe,
                    extra_seq_entries: &mut extra_seq,
                    table_formula_results: None,
                    bibliography: Some(pass.read.bibliography),
                    extra_citation_tags: &mut extra_citations,
                    user_identity: pass.read.options.user_identity,
                    user_address: pass.read.options.user_address,
                    package_byte_size: pass.read.package_byte_size,
                    current_outline_level: pre.outline_level,
                    mail_merge_preview: pass.read.options.mail_merge_preview,
                    runtime: &mut field_runtime,
                };
                let (pieces, citation_positions) =
                    resolve_paragraph_tokens_with_citation_positions(&pre.walked, &mut eval_ctx);
                let extra_ta = std::mem::take(&mut field_runtime.extra_ta_entries);
                let self_stat_words = std::mem::take(&mut field_runtime.self_stat_words);
                let self_stat_chars = std::mem::take(&mut field_runtime.self_stat_chars);
                out.push(LinkedSourceBlock::Paragraph(Box::new(LinkedSourcePara {
                    pre,
                    pieces,
                    marker,
                    tc_entries: extra_tc,
                    xe_entries: extra_xe,
                    seq_entries: extra_seq,
                    ta_entries: extra_ta,
                    self_stat_words,
                    self_stat_chars,
                    citation_positions,
                    drop_cap_body_line_h_pt: None,
                })));
            }
            _ => out.push(LinkedSourceBlock::Other(raw)),
        }
    }
    out
}

fn build_linked_para_for_width(
    pass: &LayoutPassContext<'_>,
    src: &LinkedSourcePara,
    cont_utf16_start: Option<u32>,
    inline_budget: f64,
    vert_mode: VerticalLayoutMode,
    page_info: &ParagraphPageInfo,
) -> Result<BuiltParagraphLines, LayoutError> {
    if let Some(cut) = cont_utf16_start {
        let mut cont_pre = (*src.pre).clone();
        cont_pre.para_style.space_before_pt = 0.0;
        cont_pre.para_style.indent_first_line_pt = 0.0;
        cont_pre.para_style.drop_cap = None;
        let cont_pieces = slice_resolved_pieces_from(&src.pieces, cut);
        build_paragraph_lines(BuildParagraphInput {
            pre: &cont_pre,
            pieces: &cont_pieces,
            marker: None,
            tc_entries: Vec::new(),
            xe_entries: Vec::new(),
            seq_entries: Vec::new(),
            ta_entries: Vec::new(),
            self_stat_words: 0,
            self_stat_chars: 0,
            citation_positions: Vec::new(),
            col_width: inline_budget,
            cascade: pass.read.cascade,
            compat: pass.read.compat,
            measurer: pass.read.measurer,
            style_meta: pass.read.style_meta,
            in_table_cell: false,
            grid_pitch_pt: None,
            char_grid: CharGridSpec::default(),
            note_marks: Some(pass.note_marks),
            active_note_id: None,
            read_env: Some(pass.read),
            textbox_depth: 1,
            drop_cap_body_line_h_pt: None,
            page_info: Some(page_info),
            settlement: pass.prev_settlement,
            is_pass_two: pass.is_pass_two,
            no_wrap: false,
            vertical_mode: vert_mode,
            first_line_start_override: None,
            anchor_rel_bounds: None,
        })
    } else {
        build_paragraph_lines(BuildParagraphInput {
            pre: &src.pre,
            pieces: &src.pieces,
            marker: src.marker.as_ref(),
            tc_entries: src.tc_entries.clone(),
            xe_entries: src.xe_entries.clone(),
            seq_entries: src.seq_entries.clone(),
            ta_entries: src.ta_entries.clone(),
            self_stat_words: src.self_stat_words,
            self_stat_chars: src.self_stat_chars,
            citation_positions: src.citation_positions.clone(),
            col_width: inline_budget,
            cascade: pass.read.cascade,
            compat: pass.read.compat,
            measurer: pass.read.measurer,
            style_meta: pass.read.style_meta,
            in_table_cell: false,
            grid_pitch_pt: None,
            char_grid: CharGridSpec::default(),
            note_marks: Some(pass.note_marks),
            active_note_id: None,
            read_env: Some(pass.read),
            textbox_depth: 1,
            drop_cap_body_line_h_pt: src.drop_cap_body_line_h_pt,
            page_info: Some(page_info),
            settlement: pass.prev_settlement,
            is_pass_two: pass.is_pass_two,
            no_wrap: false,
            vertical_mode: vert_mode,
            first_line_start_override: None,
            anchor_rel_bounds: None,
        })
    }
}

struct LinkedFillCursor {
    blk_idx: usize,
    para_utf16_start: Option<u32>,
}

fn push_empty_linked_para(
    para: &Arc<BuiltParagraphLines>,
    avail_h: f64,
    cur_y: &mut f64,
    gap_ctx: (f64, f64, bool),
    inner_w: f64,
    out: &mut Vec<BlockBox>,
) -> bool {
    let (gap, sb_col, ctx_a) = gap_ctx;
    let h = para.empty_line_height_pt;
    if *cur_y + gap + h > avail_h + 0.5 {
        return false;
    }
    let y0 = *cur_y + gap;
    let rect = Rect::new(0.0, y0, inner_w, y0 + h);
    let sdt_controls = resolve_sdt_controls_for_fragment(
        &para.sdt_controls,
        &[],
        rect,
        para.empty_caret_x_rel,
        y0 + para.empty_baseline_y_pt,
        h,
    );
    out.push(BlockBox::Paragraph(Arc::new(ParagraphBox {
        part_id: para.part_id.clone(),
        paragraph_id: para.paragraph_id,
        style_id: para.style_id.clone(),
        rect,
        content_rect: rect,
        utf16_len: para.utf16_len,
        is_rtl: para.is_rtl,
        empty_line_height_pt: h,
        empty_baseline_y_pt: y0 + para.empty_baseline_y_pt,
        empty_caret_x_pt: para.empty_caret_x_rel,
        lines: Arc::from(Vec::new()),
        borders: Arc::from(Vec::new()),
        shadings: Arc::from(Vec::new()),
        proof_spans: Arc::from(Vec::new()),
        proof_squiggles: Arc::from(Vec::new()),
        space_before_collapsed_pt: sb_col,
        space_after_collapsed_pt: para.para_style.space_after_pt,
        contextual_spacing_applied: ctx_a,
        keep_next: para.para_style.keep_next(),
        keep_lines: para.para_style.keep_lines(),
        page_break_before: false,
        vertical_mode: para.vertical_mode,
        sdt_controls,
    })));
    *cur_y = y0 + h;
    true
}

fn emit_fitting_para_lines(
    para: &BuiltParagraphLines,
    prev_p: Option<&BuiltParagraphLines>,
    take: usize,
    y0: f64,
    inner_w: f64,
    spacing: (f64, bool),
    out: &mut Vec<BlockBox>,
) -> f64 {
    let (sb_col, ctx_a) = spacing;
    let mut frag_lines = Vec::with_capacity(take);
    let mut y = y0;
    for src in &para.lines[..take] {
        let lh = src.rect.height();
        let mut shifted = src.clone();
        translate_line_box(&mut shifted, 0.0, y);
        frag_lines.push(shifted);
        y += lh;
    }
    let content_rect = Rect::new(0.0, y0, inner_w, y);
    let (borders, shadings, outer_rect) =
        build_paragraph_decorations(prev_p, para, content_rect, out.last_mut());
    let is_final = take == para.lines.len();
    let lines_arc: Arc<[LineBox]> = Arc::from(frag_lines);
    let sdt_controls = resolve_sdt_controls_for_fragment(
        &para.sdt_controls,
        &lines_arc,
        content_rect,
        para.empty_caret_x_rel,
        y0 + para.empty_baseline_y_pt,
        para.empty_line_height_pt,
    );
    out.push(BlockBox::Paragraph(Arc::new(ParagraphBox {
        part_id: para.part_id.clone(),
        paragraph_id: para.paragraph_id,
        style_id: para.style_id.clone(),
        rect: outer_rect,
        content_rect,
        utf16_len: para.utf16_len,
        is_rtl: para.is_rtl,
        empty_line_height_pt: para.empty_line_height_pt,
        empty_baseline_y_pt: y0 + para.empty_baseline_y_pt,
        empty_caret_x_pt: para.empty_caret_x_rel,
        lines: lines_arc,
        borders: Arc::from(borders),
        shadings: Arc::from(shadings),
        proof_spans: Arc::from(Vec::new()),
        proof_squiggles: Arc::from(Vec::new()),
        space_before_collapsed_pt: sb_col,
        space_after_collapsed_pt: if is_final {
            para.para_style.space_after_pt
        } else {
            0.0
        },
        contextual_spacing_applied: ctx_a,
        keep_next: para.para_style.keep_next(),
        keep_lines: para.para_style.keep_lines(),
        page_break_before: false,
        vertical_mode: para.vertical_mode,
        sdt_controls,
    })));
    y
}

fn fill_single_vertical_linked_box(
    pass: &LayoutPassContext<'_>,
    part_id: &PartId,
    slot: &LinkedChainSlot,
    (props, vert_mode, source): (crate::drawing::TextboxBodyProps, VerticalLayoutMode, &[LinkedSourceBlock]),
    page_info: &ParagraphPageInfo,
    cursor: &mut LinkedFillCursor,
) -> Result<(Arc<[BlockBox]>, bool), LayoutError> {
    let inner_w = (slot.rect.width() - props.l_ins - props.r_ins).max(1.0);
    let inner_h = (slot.rect.height() - props.t_ins - props.b_ins).max(1.0);
    let fixed_spacing = pass
        .read
        .compat
        .applies(CompatibilityRule::FixedParagraphSpacing);
    let stacks_rl = vert_mode.stacks_right_to_left();

    let mut placed: Vec<BlockBox> = Vec::new();
    let mut cur_x = if stacks_rl { inner_w } else { 0.0 };
    let mut used_w = 0.0_f64;
    let mut prev_p: Option<Arc<BuiltParagraphLines>> = None;

    while cursor.blk_idx < source.len() {
        match &source[cursor.blk_idx] {
            LinkedSourceBlock::Paragraph(src) => {
                let built = Arc::new(build_linked_para_for_width(
                    pass,
                    src,
                    cursor.para_utf16_start,
                    inner_h,
                    vert_mode,
                    page_info,
                )?);
                let (gap, sb_col, ctx_a) = if cursor.para_utf16_start.is_some() {
                    (0.0, 0.0, false)
                } else {
                    compute_inter_paragraph_gap(
                        prev_p.as_deref(),
                        &built,
                        placed.is_empty(),
                        fixed_spacing,
                    )
                };
                if built.lines.is_empty() {
                    let empty_w = built.empty_line_height_pt.max(1.0);
                    if !placed.is_empty() && used_w + gap + empty_w > inner_w + 0.5 {
                        break;
                    }
                    let start_x = if stacks_rl { cur_x - gap } else { cur_x + gap };
                    let (x0, x1, next_x) = if stacks_rl {
                        (start_x - empty_w, start_x, start_x - empty_w)
                    } else {
                        (start_x, start_x + empty_w, start_x + empty_w)
                    };
                    let rect = Rect::new(x0, 0.0, x1, inner_h);
                    let caret_y = if vert_mode.flows_bottom_to_top() {
                        inner_h - built.empty_caret_x_rel
                    } else {
                        built.empty_caret_x_rel
                    };
                    placed.push(BlockBox::Paragraph(Arc::new(ParagraphBox {
                        part_id: built.part_id.clone(),
                        paragraph_id: built.paragraph_id,
                        style_id: built.style_id.clone(),
                        rect,
                        content_rect: rect,
                        utf16_len: built.utf16_len,
                        is_rtl: built.is_rtl,
                        empty_line_height_pt: empty_w,
                        empty_baseline_y_pt: caret_y,
                        empty_caret_x_pt: x0 + 0.5 * empty_w,
                        lines: Arc::from(Vec::new()),
                        borders: Arc::from(Vec::new()),
                        shadings: Arc::from(Vec::new()),
                        proof_spans: Arc::from(Vec::new()),
                        proof_squiggles: Arc::from(Vec::new()),
                        space_before_collapsed_pt: sb_col,
                        space_after_collapsed_pt: built.para_style.space_after_pt,
                        contextual_spacing_applied: ctx_a,
                        keep_next: built.para_style.keep_next(),
                        keep_lines: built.para_style.keep_lines(),
                        page_break_before: false,
                        vertical_mode: vert_mode,
                        sdt_controls: Arc::from(Vec::new()),
                    })));
                    cur_x = next_x;
                    used_w += gap + empty_w;
                    prev_p = Some(built);
                    cursor.blk_idx += 1;
                    cursor.para_utf16_start = None;
                    continue;
                }
                let avail_w = (inner_w - used_w - gap).max(0.0);
                let take = fit_vertical_line_count(&built.lines, avail_w, placed.is_empty());
                if take == 0 {
                    break;
                }
                let slice = &built.lines[..take];
                let start_x = if stacks_rl { cur_x - gap } else { cur_x + gap };
                let (frag_lines, content_rect, next_x) =
                    stack_vertical_frag_lines(slice, start_x, 0.0, stacks_rl);
                let is_complete = take == built.lines.len();
                placed.push(BlockBox::Paragraph(Arc::new(ParagraphBox {
                    part_id: built.part_id.clone(),
                    paragraph_id: built.paragraph_id,
                    style_id: built.style_id.clone(),
                    rect: content_rect,
                    content_rect,
                    utf16_len: built.utf16_len,
                    is_rtl: built.is_rtl,
                    empty_line_height_pt: built.empty_line_height_pt,
                    empty_baseline_y_pt: built.empty_caret_x_rel,
                    empty_caret_x_pt: content_rect.x0 + 0.5 * built.empty_line_height_pt,
                    lines: Arc::from(frag_lines),
                    borders: Arc::from(Vec::new()),
                    shadings: Arc::from(Vec::new()),
                    proof_spans: Arc::from(Vec::new()),
                    proof_squiggles: Arc::from(Vec::new()),
                    space_before_collapsed_pt: sb_col,
                    space_after_collapsed_pt: if is_complete {
                        built.para_style.space_after_pt
                    } else {
                        0.0
                    },
                    contextual_spacing_applied: ctx_a,
                    keep_next: built.para_style.keep_next(),
                    keep_lines: built.para_style.keep_lines(),
                    page_break_before: false,
                    vertical_mode: vert_mode,
                    sdt_controls: Arc::from(Vec::new()),
                })));
                cur_x = next_x;
                used_w += gap + content_rect.width();
                prev_p = Some(built.clone());
                if is_complete {
                    cursor.blk_idx += 1;
                    cursor.para_utf16_start = None;
                } else {
                    cursor.para_utf16_start = Some(built.lines[take].utf16_start);
                    break;
                }
            }
            LinkedSourceBlock::Other(raw_blk) => {
                let mut tmp_proof = Vec::new();
                let mut flow_ctx = FlowBuildContext {
                    read: pass.read,
                    proof_chunks: &mut tmp_proof,
                    comment_spans: None,
                };
                let out = layout_story_blocks_unbounded_with_depth(
                    std::slice::from_ref(raw_blk),
                    StoryFragmentOpts {
                        part_id,
                        col_width: inner_h,
                        page_info,
                        settlement: pass.prev_settlement,
                        is_pass_two: pass.is_pass_two,
                        note_ctx: NoteMarkContext::default(),
                        vertical_mode: vert_mode,
                        font_scale: 1.0,
                        ln_spc_reduction: 0.0,
                    },
                    &mut flow_ctx,
                    1,
                    None,
                )?;
                let mut sub_blocks = out.blocks;
                let s_min_x = sub_blocks.iter().map(|b| b.rect().x0).fold(f64::INFINITY, f64::min);
                let s_max_x = sub_blocks.iter().map(|b| b.rect().x1).fold(f64::NEG_INFINITY, f64::max);
                let sub_w = if s_min_x.is_finite() && s_max_x.is_finite() {
                    (s_max_x - s_min_x).max(0.0)
                } else {
                    0.0
                };
                if !placed.is_empty() && used_w + sub_w > inner_w + 0.5 {
                    break;
                }
                let target_x0 = if stacks_rl { cur_x - sub_w } else { cur_x };
                let dx = if s_min_x.is_finite() {
                    target_x0 - s_min_x
                } else {
                    0.0
                };
                crate::section::shift_blocks_xy(&mut sub_blocks, dx, 0.0);
                placed.extend(sub_blocks);
                cur_x = if stacks_rl { cur_x - sub_w } else { cur_x + sub_w };
                used_w += sub_w;
                prev_p = None;
                cursor.blk_idx += 1;
                cursor.para_utf16_start = None;
            }
        }
    }

    let overflow_remains = cursor.blk_idx < source.len();
    if !placed.is_empty() {
        let min_x = placed.iter().map(|b| b.rect().x0).fold(f64::INFINITY, f64::min);
        let max_x = placed.iter().map(|b| b.rect().x1).fold(f64::NEG_INFINITY, f64::max);
        let content_w = if min_x.is_finite() && max_x.is_finite() {
            (max_x - min_x).max(0.0)
        } else {
            0.0
        };
        let h_shift = crate::drawing::vertical_textbox_h_shift(
            inner_w,
            content_w,
            vert_mode,
            props.valign,
        );
        let norm_dx = if min_x.is_finite() { -min_x } else { 0.0 };
        crate::section::shift_blocks_xy(
            &mut placed,
            slot.rect.x0 + props.l_ins + norm_dx + h_shift,
            slot.rect.y0 + props.t_ins,
        );
    }
    Ok((Arc::from(placed), overflow_remains))
}

fn fill_single_linked_box(
    pass: &LayoutPassContext<'_>,
    part_id: &PartId,
    slot: &LinkedChainSlot,
    wsp_opt: Option<&OoxmlElement>,
    source: &[LinkedSourceBlock],
    page_info: &ParagraphPageInfo,
    cursor: &mut LinkedFillCursor,
) -> Result<(Arc<[BlockBox]>, bool), LayoutError> {
    let props = wsp_opt.map_or_else(
        crate::drawing::TextboxBodyProps::default,
        parse_textbox_body_layout_props,
    );
    let vert_mode = props.vert.to_layout_mode();
    if vert_mode.is_vertical_flow() {
        return fill_single_vertical_linked_box(
            pass,
            part_id,
            slot,
            (props, vert_mode, source),
            page_info,
            cursor,
        );
    }
    let inner_w = (slot.rect.width() - props.l_ins - props.r_ins).max(1.0);
    let inner_h = (slot.rect.height() - props.t_ins - props.b_ins).max(0.0);
    let fixed_spacing = pass
        .read
        .compat
        .applies(CompatibilityRule::FixedParagraphSpacing);

    let mut placed: Vec<BlockBox> = Vec::new();
    let mut cur_y = 0.0_f64;
    let mut prev_p: Option<Arc<BuiltParagraphLines>> = None;

    while cursor.blk_idx < source.len() {
        match &source[cursor.blk_idx] {
            LinkedSourceBlock::Paragraph(src) => {
                let built = Arc::new(build_linked_para_for_width(
                    pass,
                    src,
                    cursor.para_utf16_start,
                    inner_w,
                    VerticalLayoutMode::Horizontal,
                    page_info,
                )?);
                let (gap, sb_col, ctx_a) = if cursor.para_utf16_start.is_some() {
                    (0.0, 0.0, false)
                } else {
                    compute_inter_paragraph_gap(
                        prev_p.as_deref(),
                        &built,
                        placed.is_empty(),
                        fixed_spacing,
                    )
                };
                if built.lines.is_empty() {
                    if !push_empty_linked_para(
                        &built,
                        inner_h,
                        &mut cur_y,
                        (gap, sb_col, ctx_a),
                        inner_w,
                        &mut placed,
                    ) {
                        break;
                    }
                    prev_p = Some(built);
                    cursor.blk_idx += 1;
                    cursor.para_utf16_start = None;
                    continue;
                }
                let avail = (inner_h - cur_y - gap).max(0.0);
                let take = count_fitting_lines(&built.lines, avail);
                if take == 0 {
                    break;
                }
                cur_y = emit_fitting_para_lines(
                    &built,
                    prev_p.as_deref(),
                    take,
                    cur_y + gap,
                    inner_w,
                    (sb_col, ctx_a),
                    &mut placed,
                );
                let is_complete = take == built.lines.len();
                prev_p = Some(built.clone());
                if is_complete {
                    cursor.blk_idx += 1;
                    cursor.para_utf16_start = None;
                } else {
                    cursor.para_utf16_start = Some(built.lines[take].utf16_start);
                    break;
                }
            }
            LinkedSourceBlock::Other(raw_blk) => {
                let mut tmp_proof = Vec::new();
                let mut flow_ctx = FlowBuildContext {
                    read: pass.read,
                    proof_chunks: &mut tmp_proof,
                    comment_spans: None,
                };
                let out = layout_story_blocks_unbounded_with_depth(
                    std::slice::from_ref(raw_blk),
                    StoryFragmentOpts {
                        part_id,
                        col_width: inner_w,
                        page_info,
                        settlement: pass.prev_settlement,
                        is_pass_two: pass.is_pass_two,
                        note_ctx: NoteMarkContext::default(),
                        vertical_mode: VerticalLayoutMode::Horizontal,
                        font_scale: 1.0,
                        ln_spc_reduction: 0.0,
                    },
                    &mut flow_ctx,
                    1,
                    None,
                )?;
                let mut sub_blocks = out.blocks;
                let sub_h = out.height_pt;
                if cur_y + sub_h > inner_h + 0.5 {
                    break;
                }
                crate::section::shift_blocks_xy(&mut sub_blocks, 0.0, cur_y);
                placed.extend(sub_blocks);
                cur_y += sub_h;
                prev_p = None;
                cursor.blk_idx += 1;
                cursor.para_utf16_start = None;
            }
        }
    }

    let overflow_remains = cursor.blk_idx < source.len();
    if !placed.is_empty() {
        let v_shift = match props.valign {
            TextboxVAlign::Top => 0.0,
            TextboxVAlign::Center => ((inner_h - cur_y) * 0.5).max(0.0),
            TextboxVAlign::Bottom => (inner_h - cur_y).max(0.0),
        };
        crate::section::shift_blocks_xy(
            &mut placed,
            slot.rect.x0 + props.l_ins,
            slot.rect.y0 + props.t_ins + v_shift,
        );
    }
    Ok((Arc::from(placed), overflow_remains))
}

fn page_info_for_page(page: &PageLayout) -> ParagraphPageInfo {
    ParagraphPageInfo {
        page_index: page.page_index,
        display_page_number: page.display_page_number,
        formatted_page_number: page.formatted_page_number.as_ref().to_owned(),
        section_index: page.section_index,
        section_page_count: page.section_page_count,
        page_number_format: NumberFormat::Decimal,
        chapter_prefix: None,
    }
}

fn blocks_need_drawing_patch(
    blocks: &[BlockBox],
    patches: &BTreeMap<NodeId, &SettledDrawingPatch>,
) -> bool {
    for blk in blocks {
        match blk {
            BlockBox::Paragraph(p) => {
                for l in p.lines.iter() {
                    for sp in l.spacers.iter() {
                        if let InlineSpacerKind::InlineDrawing(Some(db)) = &sp.kind
                            && drawing_needs_patch(db, patches)
                        {
                            return true;
                        }
                    }
                }
            }
            BlockBox::Table(t) => {
                for r in t.rows.iter() {
                    for c in r.cells.iter() {
                        if blocks_need_drawing_patch(&c.blocks, patches) {
                            return true;
                        }
                    }
                }
            }
            BlockBox::SubDocument(_) => {}
        }
    }
    false
}

fn drawing_needs_patch(db: &DrawingBox, patches: &BTreeMap<NodeId, &SettledDrawingPatch>) -> bool {
    if let Some(p) = patches.get(&db.node_id)
        && (db.textbox_blocks != p.blocks
            || db.linked_txbx_id != p.linked_txbx_id
            || db.linked_txbx_seq != p.linked_txbx_seq
            || db.has_overflow != p.has_overflow)
    {
        return true;
    }
    blocks_need_drawing_patch(&db.textbox_blocks, patches)
}

fn apply_drawing_patch(db: &mut DrawingBox, patches: &BTreeMap<NodeId, &SettledDrawingPatch>) {
    if let Some(p) = patches.get(&db.node_id) {
        db.textbox_blocks = Arc::clone(&p.blocks);
        db.linked_txbx_id = p.linked_txbx_id;
        db.linked_txbx_seq = p.linked_txbx_seq;
        db.has_overflow = p.has_overflow;
    }
    if blocks_need_drawing_patch(&db.textbox_blocks, patches) {
        let mut inner: Vec<BlockBox> = db.textbox_blocks.iter().cloned().collect();
        apply_patches_to_blocks(&mut inner, patches);
        db.textbox_blocks = Arc::from(inner);
    }
}

fn apply_patches_to_blocks(
    blocks: &mut [BlockBox],
    patches: &BTreeMap<NodeId, &SettledDrawingPatch>,
) {
    for blk in blocks {
        match blk {
            BlockBox::Paragraph(p_arc) => {
                let p = Arc::make_mut(p_arc);
                for l in Arc::make_mut(&mut p.lines) {
                    for sp in Arc::make_mut(&mut l.spacers) {
                        if let InlineSpacerKind::InlineDrawing(Some(db_arc)) = &mut sp.kind
                            && drawing_needs_patch(db_arc, patches)
                        {
                            apply_drawing_patch(Arc::make_mut(db_arc), patches);
                        }
                    }
                }
            }
            BlockBox::Table(t_arc) => {
                let t = Arc::make_mut(t_arc);
                for r in Arc::make_mut(&mut t.rows) {
                    for c in Arc::make_mut(&mut r.cells) {
                        let mut inner: Vec<BlockBox> = c.blocks.iter().cloned().collect();
                        apply_patches_to_blocks(&mut inner, patches);
                        c.blocks = Arc::from(inner);
                    }
                }
            }
            BlockBox::SubDocument(_) => {}
        }
    }
}

fn apply_patches_to_page(
    page_arc: &mut Arc<PageLayout>,
    patches: &BTreeMap<NodeId, &SettledDrawingPatch>,
) {
    let needs_anchor = page_arc.floating_anchors.iter().any(|a| {
        a.drawing
            .as_deref()
            .is_some_and(|d| drawing_needs_patch(d, patches))
    });
    let needs_col = page_arc
        .columns
        .iter()
        .any(|c| blocks_need_drawing_patch(&c.blocks, patches));
    if !needs_anchor && !needs_col {
        return;
    }
    let page = Arc::make_mut(page_arc);
    if needs_anchor {
        for a in Arc::make_mut(&mut page.floating_anchors) {
            if let Some(db_arc) = &mut a.drawing
                && drawing_needs_patch(db_arc, patches)
            {
                apply_drawing_patch(Arc::make_mut(db_arc), patches);
            }
        }
    }
    if needs_col {
        for col in Arc::make_mut(&mut page.columns) {
            let mut blks: Vec<BlockBox> = col.blocks.iter().cloned().collect();
            apply_patches_to_blocks(&mut blks, patches);
            col.blocks = Arc::from(blks);
        }
    }
}

fn settle_single_chain(
    pass: &LayoutPassContext<'_>,
    part_id: &PartId,
    chain_id: u32,
    slots: &[LinkedChainSlot],
    part_idx: &PartTxbxIndex<'_>,
    pages: &[Arc<PageLayout>],
    patches_by_page: &mut BTreeMap<(usize, NodeId), SettledDrawingPatch>,
) -> Result<(), LayoutError> {
    let Some(txbx_content) = slots.iter().find_map(|s| {
        part_idx
            .drawings
            .get(&s.node_id)
            .and_then(|d| find_descendant_local_el(d, "wsp"))
            .and_then(|w| find_direct_local_el(w, "txbx"))
            .and_then(|tx| find_direct_local_el(tx, "txbxContent"))
    }) else {
        return Ok(());
    };
    let head_page_info = pages.get(slots[0].page_idx).map_or_else(
        || ParagraphPageInfo {
            page_index: 0,
            display_page_number: 1,
            formatted_page_number: "1".to_owned(),
            section_index: 0,
            section_page_count: 1,
            page_number_format: NumberFormat::Decimal,
            chapter_prefix: None,
        },
        |p| page_info_for_page(p),
    );
    let source = evaluate_linked_source_blocks(pass, part_id, txbx_content, &head_page_info);
    let mut cursor = LinkedFillCursor {
        blk_idx: 0,
        para_utf16_start: None,
    };
    let last_idx = slots.len().saturating_sub(1);
    for (idx, slot) in slots.iter().enumerate() {
        let wsp_opt = part_idx
            .drawings
            .get(&slot.node_id)
            .and_then(|d| find_descendant_local_el(d, "wsp"));
        let page_info = pages
            .get(slot.page_idx)
            .map_or_else(|| head_page_info.clone(), |p| page_info_for_page(p));
        let (blocks, still_more) = fill_single_linked_box(
            pass,
            part_id,
            slot,
            wsp_opt,
            &source,
            &page_info,
            &mut cursor,
        )?;
        patches_by_page.insert(
            (slot.page_idx, slot.node_id),
            SettledDrawingPatch {
                blocks,
                linked_txbx_id: Some(chain_id),
                linked_txbx_seq: Some(slot.seq),
                has_overflow: idx == last_idx && still_more,
            },
        );
    }
    Ok(())
}

fn settle_stale_unlinked_box(
    pass: &LayoutPassContext<'_>,
    part_id: &PartId,
    slot: &(usize, PartId, NodeId, Rect),
    part_idx: &PartTxbxIndex<'_>,
    pages: &[Arc<PageLayout>],
    patches_by_page: &mut BTreeMap<(usize, NodeId), SettledDrawingPatch>,
) -> Result<(), LayoutError> {
    let (page_idx, _, node_id, rect) = *slot;
    let wsp_opt = part_idx
        .drawings
        .get(&node_id)
        .and_then(|d| find_descendant_local_el(d, "wsp"));
    let txbx_content = wsp_opt
        .and_then(|w| find_direct_local_el(w, "txbx"))
        .and_then(|tx| find_direct_local_el(tx, "txbxContent"));
    let (blocks, has_overflow) = if let Some(tc) = txbx_content {
        let props = wsp_opt.map_or_else(
            crate::drawing::TextboxBodyProps::default,
            parse_textbox_body_layout_props,
        );
        let inner_w = (rect.width() - props.l_ins - props.r_ins).max(1.0);
        let inner_h = (rect.height() - props.t_ins - props.b_ins).max(0.0);
        let page_info = pages.get(page_idx).map_or_else(
            || ParagraphPageInfo {
                page_index: 0,
                display_page_number: 1,
                formatted_page_number: "1".to_owned(),
                section_index: 0,
                section_page_count: 1,
                page_number_format: NumberFormat::Decimal,
                chapter_prefix: None,
            },
            |p| page_info_for_page(p),
        );
        let (story_blocks, _) = walk_story_blocks_for_mode(
            part_id,
            tc,
            pass.read.options.markup_mode,
            &pass.read.options.markup_filter,
        );
        let mut dummy_proof = Vec::new();
        let mut flow_ctx = FlowBuildContext {
            read: pass.read,
            proof_chunks: &mut dummy_proof,
            comment_spans: None,
        };
        let vert_mode = props.vert.to_layout_mode();
        let inline_budget = if vert_mode.is_vertical_flow() {
            inner_h.max(1.0)
        } else {
            inner_w
        };
        let out = layout_story_blocks_unbounded_with_depth(
            &story_blocks,
            StoryFragmentOpts {
                part_id,
                col_width: inline_budget,
                page_info: &page_info,
                settlement: pass.prev_settlement,
                is_pass_two: pass.is_pass_two,
                note_ctx: NoteMarkContext::default(),
                vertical_mode: vert_mode,
                font_scale: 1.0,
                ln_spc_reduction: 0.0,
            },
            &mut flow_ctx,
            1,
            None,
        )?;
        let mut blocks = out.blocks;
        if vert_mode.is_vertical_flow() {
            let min_x = blocks.iter().map(|b| b.rect().x0).fold(f64::INFINITY, f64::min);
            let max_x = blocks.iter().map(|b| b.rect().x1).fold(f64::NEG_INFINITY, f64::max);
            let content_w = if min_x.is_finite() && max_x.is_finite() {
                (max_x - min_x).max(0.0)
            } else {
                0.0
            };
            let overflow = content_w > inner_w + 0.01;
            let h_shift = crate::drawing::vertical_textbox_h_shift(
                inner_w,
                content_w,
                vert_mode,
                props.valign,
            );
            let norm_dx = if min_x.is_finite() { -min_x } else { 0.0 };
            crate::section::shift_blocks_xy(
                &mut blocks,
                rect.x0 + props.l_ins + norm_dx + h_shift,
                rect.y0 + props.t_ins,
            );
            (Arc::from(blocks), overflow)
        } else {
            let content_h = out.height_pt;
            let overflow = content_h > inner_h + 0.01;
            let v_shift = match props.valign {
                TextboxVAlign::Top => 0.0,
                TextboxVAlign::Center => ((inner_h - content_h) * 0.5).max(0.0),
                TextboxVAlign::Bottom => (inner_h - content_h).max(0.0),
            };
            crate::section::shift_blocks_xy(
                &mut blocks,
                rect.x0 + props.l_ins,
                rect.y0 + props.t_ins + v_shift,
            );
            (Arc::from(blocks), overflow)
        }
    } else {
        (Arc::from([]), false)
    };
    patches_by_page.insert(
        (page_idx, node_id),
        SettledDrawingPatch {
            blocks,
            linked_txbx_id: None,
            linked_txbx_seq: None,
            has_overflow,
        },
    );
    Ok(())
}

fn settle_linked_textboxes_in_pages(
    pass: &LayoutPassContext<'_>,
    pages: &mut [Arc<PageLayout>],
) -> Result<(), LayoutError> {
    if !pages.iter().any(|p| page_has_linked_textbox(p)) {
        return Ok(());
    }
    let mut part_indices: BTreeMap<PartId, PartTxbxIndex<'_>> = BTreeMap::new();
    let main_id = pass.read.pkg.main_part_id().clone();
    part_indices.insert(
        main_id,
        build_part_txbx_index(&pass.read.pkg.main_part().root),
    );
    for (pid, part) in pass.read.pkg.parts() {
        part_indices
            .entry(pid.clone())
            .or_insert_with(|| build_part_txbx_index(&part.root));
    }

    let mut collected = CollectedLinkedState {
        chains: BTreeMap::new(),
        stale_unlinked: Vec::new(),
        seen: BTreeSet::new(),
    };
    for (p_idx, page) in pages.iter().enumerate() {
        for a in page.floating_anchors.iter() {
            if let Some(db) = &a.drawing {
                visit_drawing_for_linked_collect(db, p_idx, &part_indices, &mut collected);
            }
        }
        for col in page.columns.iter() {
            visit_blocks_for_linked_collect(&col.blocks, p_idx, &part_indices, &mut collected);
        }
    }

    let mut patches: BTreeMap<(usize, NodeId), SettledDrawingPatch> = BTreeMap::new();
    for ((part_id, cid), mut slots) in collected.chains {
        slots.sort_by_key(|s| (s.seq, s.page_idx, s.node_id.0));
        slots.dedup_by_key(|s| (s.page_idx, s.node_id));
        slots.truncate(MAX_LINKED_TEXTBOX_CHAIN);
        if slots.is_empty() {
            continue;
        }
        if let Some(part_idx) = part_indices.get(&part_id) {
            settle_single_chain(pass, &part_id, cid, &slots, part_idx, pages, &mut patches)?;
        }
    }
    for slot in &collected.stale_unlinked {
        if let Some(part_idx) = part_indices.get(&slot.1) {
            settle_stale_unlinked_box(pass, &slot.1, slot, part_idx, pages, &mut patches)?;
        }
    }

    let mut by_page: BTreeMap<usize, BTreeMap<NodeId, &SettledDrawingPatch>> = BTreeMap::new();
    for ((p_idx, nid), patch) in &patches {
        by_page.entry(*p_idx).or_default().insert(*nid, patch);
    }
    for (p_idx, page_patches) in by_page {
        if let Some(page_arc) = pages.get_mut(p_idx) {
            apply_patches_to_page(page_arc, &page_patches);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use kurbo::Point;
    use rocx_contracts::{MarkupFilter, MarkupViewMode, ResourceLimits, RevisionKind};
    use rocx_fonts::{DiscoveryMode, FontRegistry, ShapedTextMeasurer};
    use rocx_store::{
        CONTENT_TYPE_COMMENTS, CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_RELS, CONTENT_TYPE_STYLES,
        OPC_CONTENT_TYPES_NS, OPC_RELS_NS, OoxmlNode, OoxmlPackage, REL_TYPE_COMMENTS,
        REL_TYPE_OFFICE_DOCUMENT, REL_TYPE_STYLES, WML_NS, project_paragraph_for_markup_mode,
        write_zip_deterministic,
    };

    use super::{LayoutOptions, find_wml_child, layout_document_full};
    use crate::model::{BlockBox, ParagraphBox};
    use crate::query::{CaretPosition, HitTestScope, caret_at, hit_test};

    fn bundled_measurer() -> ShapedTextMeasurer {
        let reg = Arc::new(FontRegistry::new(DiscoveryMode::BundledOnly));
        ShapedTextMeasurer::new(reg)
    }

    fn build_markup_pkg(doc_xml: &str, comments_xml: Option<&str>) -> OoxmlPackage {
        let mut ct = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/>"#
        );
        let root_rels = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
        );
        let mut doc_rels = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/>"#
        );
        let styles = format!(
            r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:rPr><w:rFonts w:ascii="Calibri" w:hAnsi="Calibri"/><w:sz w:val="22"/></w:rPr></w:style></w:styles>"#
        );
        let mut entries = vec![
            ("word/document.xml".to_owned(), doc_xml.as_bytes().to_vec()),
            ("word/styles.xml".to_owned(), styles.as_bytes().to_vec()),
        ];
        if let Some(comments) = comments_xml {
            ct.push_str(&format!(
                r#"<Override PartName="/word/comments.xml" ContentType="{CONTENT_TYPE_COMMENTS}"/>"#
            ));
            doc_rels.push_str(&format!(
                r#"<Relationship Id="rId2" Type="{REL_TYPE_COMMENTS}" Target="comments.xml"/>"#
            ));
            entries.push(("word/comments.xml".to_owned(), comments.as_bytes().to_vec()));
        }
        ct.push_str("</Types>");
        doc_rels.push_str("</Relationships>");
        entries.push(("[Content_Types].xml".to_owned(), ct.into_bytes()));
        entries.push(("_rels/.rels".to_owned(), root_rels.into_bytes()));
        entries.push((
            "word/_rels/document.xml.rels".to_owned(),
            doc_rels.into_bytes(),
        ));
        let borrowed: Vec<(String, &[u8])> = entries
            .iter()
            .map(|(k, v)| (k.clone(), v.as_slice()))
            .collect();
        let zip = write_zip_deterministic(&borrowed).expect("zip");
        OoxmlPackage::from_bytes(&zip, &ResourceLimits::DEFAULT)
            .expect("open pkg")
            .0
    }

    fn body_paras(layout: &crate::DocumentLayout) -> Vec<&ParagraphBox> {
        let mut out = Vec::new();
        for col in layout.pages[0].columns.iter() {
            for blk in col.blocks.iter() {
                if let BlockBox::Paragraph(p) = blk {
                    out.push(p.as_ref());
                }
            }
        }
        out
    }

    fn layout_in_mode(
        pkg: &OoxmlPackage,
        measurer: &ShapedTextMeasurer,
        mode: MarkupViewMode,
    ) -> crate::model::DocumentLayout {
        layout_document_full(
            pkg,
            measurer,
            None,
            &LayoutOptions {
                markup_mode: mode,
                markup_filter: MarkupFilter::default(),
                ..LayoutOptions::default()
            },
        )
        .expect("layout for mode")
    }

    fn verify_all_markup_mode(pkg: &OoxmlPackage, measurer: &ShapedTextMeasurer) {
        let all_markup = layout_in_mode(pkg, measurer, MarkupViewMode::AllMarkup);
        let page_all = &all_markup.pages[0];
        let p0_all = body_paras(&all_markup)[0];
        let p1_all = body_paras(&all_markup)[1];
        assert_eq!(
            p0_all.utf16_len,
            "Keep added removed styled".encode_utf16().count() as u32
        );
        assert!(p0_all.lines[0].has_change_bar);
        assert!(p0_all.lines[0].change_bar_author_color.is_some());
        assert!(!p1_all.lines[0].has_change_bar);
        assert!(p0_all.lines[0].runs.iter().any(|r| {
            r.revision_decoration
                .is_some_and(|d| d.kind == RevisionKind::Insertion)
        }));
        assert!(p0_all.lines[0].runs.iter().any(|r| {
            r.revision_decoration
                .is_some_and(|d| d.kind == RevisionKind::Deletion)
        }));
        assert!(p0_all.lines[0].runs.iter().any(|r| {
            r.revision_decoration
                .is_some_and(|d| d.kind == RevisionKind::FormatChange)
        }));
        assert!(!page_all.comment_highlights.is_empty());
        assert!(
            page_all
                .comment_anchors
                .iter()
                .any(|a| a.comment_id == "1" && a.paragraph_id == p0_all.paragraph_id)
        );
        assert!(page_all.author_colors.contains_key("Alice"));
        assert!(page_all.author_colors.contains_key("Bob"));
    }

    fn verify_simple_and_original_modes(
        pkg: &OoxmlPackage,
        measurer: &ShapedTextMeasurer,
        p0_no: &ParagraphBox,
        clean_font: rocx_fonts::FontKey,
    ) {
        let simple_markup = layout_in_mode(pkg, measurer, MarkupViewMode::SimpleMarkup);
        let p0_simple = body_paras(&simple_markup)[0];
        assert_eq!(p0_simple.utf16_len, p0_no.utf16_len);
        assert_eq!(p0_simple.lines.len(), p0_no.lines.len());
        assert_eq!(p0_simple.lines[0].runs.len(), p0_no.lines[0].runs.len());
        assert!(p0_simple.lines[0].has_change_bar);
        assert!(
            p0_simple.lines[0]
                .runs
                .iter()
                .all(|r| r.revision_decoration.is_none())
        );
        assert!(
            simple_markup.pages[0]
                .comment_anchors
                .iter()
                .any(|a| a.comment_id == "1")
        );

        let original = layout_in_mode(pkg, measurer, MarkupViewMode::Original);
        let p0_orig = body_paras(&original)[0];
        assert_eq!(
            p0_orig.utf16_len,
            "Keep removed styled".encode_utf16().count() as u32
        );
        assert!(!p0_orig.lines[0].has_change_bar);
        assert!(
            p0_orig.lines[0]
                .runs
                .iter()
                .all(|r| r.revision_decoration.is_none())
        );
        assert!(original.pages[0].comment_highlights.is_empty());
        assert!(original.pages[0].comment_anchors.is_empty());
        let orig_styled_run = p0_orig.lines[0].runs.last().expect("original styled run");
        assert_eq!(orig_styled_run.font_key, clean_font);
        assert!(!orig_styled_run.synthesis.faux_bold);
    }

    #[test]
    fn markup_modes_produce_expected_visible_runs_change_bars_and_original_properties() {
        let doc = format!(
            r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p>
                    <w:commentRangeStart w:id="1"/>
                    <w:r><w:t xml:space="preserve">Keep </w:t></w:r>
                    <w:ins w:id="10" w:author="Alice"><w:r><w:t xml:space="preserve">added </w:t></w:r></w:ins>
                    <w:del w:id="11" w:author="Bob"><w:r><w:delText xml:space="preserve">removed </w:delText></w:r></w:del>
                    <w:r><w:rPr><w:b/><w:rPrChange w:id="12" w:author="Alice"><w:rPr/></w:rPrChange></w:rPr><w:t>styled</w:t></w:r>
                    <w:commentRangeEnd w:id="1"/>
                    <w:r><w:commentReference w:id="1"/></w:r>
                </w:p>
                <w:p><w:r><w:t>Clean</w:t></w:r></w:p>
            </w:body></w:document>"#
        );
        let comments = format!(
            r#"<w:comments xmlns:w="{WML_NS}"><w:comment w:id="1" w:author="Alice"><w:p><w:r><w:t>Check this</w:t></w:r></w:p></w:comment></w:comments>"#
        );
        let pkg = build_markup_pkg(&doc, Some(&comments));
        let measurer = bundled_measurer();

        let no_markup = layout_in_mode(&pkg, &measurer, MarkupViewMode::NoMarkup);
        let p0_no = body_paras(&no_markup)[0];
        let p1_no = body_paras(&no_markup)[1];
        assert!(no_markup.pages[0].comment_highlights.is_empty());
        assert!(no_markup.pages[0].comment_anchors.is_empty());
        assert!(no_markup.pages[0].author_colors.is_empty());
        assert!(!p0_no.lines[0].has_change_bar);
        assert_eq!(p0_no.lines[0].change_bar_author_color, None);
        assert!(
            p0_no.lines[0]
                .runs
                .iter()
                .all(|r| r.revision_decoration.is_none())
        );
        let no_bold_font = p0_no.lines[0].runs.last().expect("styled run").font_key;
        let clean_font = p1_no.lines[0].runs[0].font_key;
        assert_ne!(no_bold_font, clean_font);

        verify_all_markup_mode(&pkg, &measurer);
        verify_simple_and_original_modes(&pkg, &measurer, p0_no, clean_font);
    }

    #[test]
    fn point_and_range_comments_both_emit_highlights_and_anchors() {
        let doc = format!(
            r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p>
                    <w:commentRangeStart w:id="1"/>
                    <w:r><w:t xml:space="preserve">Range </w:t></w:r>
                    <w:commentRangeEnd w:id="1"/>
                    <w:r><w:commentReference w:id="1"/></w:r>
                    <w:r><w:t xml:space="preserve">and </w:t></w:r>
                    <w:commentRangeStart w:id="2"/>
                    <w:commentRangeEnd w:id="2"/>
                    <w:r><w:commentReference w:id="2"/></w:r>
                    <w:r><w:t>point</w:t></w:r>
                </w:p>
            </w:body></w:document>"#
        );
        let comments = format!(
            r#"<w:comments xmlns:w="{WML_NS}">
                <w:comment w:id="1" w:author="Alice"><w:p><w:r><w:t>Range note</w:t></w:r></w:p></w:comment>
                <w:comment w:id="2" w:author="Bob"><w:p><w:r><w:t>Point note</w:t></w:r></w:p></w:comment>
            </w:comments>"#
        );
        let pkg = build_markup_pkg(&doc, Some(&comments));
        let measurer = bundled_measurer();

        for mode in [MarkupViewMode::SimpleMarkup, MarkupViewMode::AllMarkup] {
            let layout = layout_in_mode(&pkg, &measurer, mode);
            let page = &layout.pages[0];
            for cid in ["1", "2"] {
                let hl = page
                    .comment_highlights
                    .iter()
                    .find(|h| h.comment_id == cid)
                    .unwrap_or_else(|| panic!("missing highlight for comment {cid} in {mode:?}"));
                assert!(hl.width_pt > 0.0 && hl.height_pt > 0.0);
                assert!(
                    page.comment_anchors.iter().any(|a| a.comment_id == cid),
                    "missing anchor for comment {cid} in {mode:?}"
                );
            }
        }

        for mode in [MarkupViewMode::NoMarkup, MarkupViewMode::Original] {
            let layout = layout_in_mode(&pkg, &measurer, mode);
            assert!(layout.pages[0].comment_highlights.is_empty());
            assert!(layout.pages[0].comment_anchors.is_empty());
        }
    }

    #[test]
    fn all_markup_hit_test_and_caret_align_with_projected_utf16_surrogates() {
        let doc = format!(
            r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p>
                    <w:r><w:t>😀</w:t><w:tab/></w:r>
                    <w:del w:id="1" w:author="Bob"><w:r><w:delText>old</w:delText></w:r></w:del>
                    <w:ins w:id="2" w:author="Alice"><w:r><w:t>new😀</w:t><w:br/></w:r></w:ins>
                    <w:r><w:t>end</w:t></w:r>
                </w:p>
            </w:body></w:document>"#
        );
        let pkg = build_markup_pkg(&doc, None);
        let measurer = bundled_measurer();
        let layout = layout_document_full(
            &pkg,
            &measurer,
            None,
            &LayoutOptions {
                markup_mode: MarkupViewMode::AllMarkup,
                markup_filter: MarkupFilter::default(),
                ..LayoutOptions::default()
            },
        )
        .expect("all markup layout");

        let body = pkg
            .main_part()
            .root
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|e| e.is_wml("body"))
            .expect("body");
        let para_el = find_wml_child(body, "p").expect("p");
        let projected = project_paragraph_for_markup_mode(
            para_el,
            MarkupViewMode::AllMarkup,
            &MarkupFilter::default(),
        );
        assert_eq!(projected.text, "😀\toldnew😀\nend");
        let expected_len = projected.text.encode_utf16().count() as u32;

        let p = body_paras(&layout)[0];
        assert_eq!(p.utf16_len, expected_len);
        assert_eq!(p.lines.len(), 2);

        // Verify valid UTF-16 caret offsets:
        // "😀" (0..2), "\t" (2..3), "old" (3..6), "new" (6..9), "😀" (9..11), "\n" (11..12), "end" (12..15)
        let line0_offsets = [0u32, 2, 3, 6, 9, 11];
        let mut prev_x = -1.0_f64;
        for off in line0_offsets {
            let caret = caret_at(
                &layout,
                &CaretPosition {
                    part_id: p.part_id.clone(),
                    paragraph_id: p.paragraph_id,
                    utf16_offset: off,
                },
            )
            .expect("caret on line 0");
            assert!(
                caret.x_pt >= prev_x,
                "caret X decreased at {off}: {} < {prev_x}",
                caret.x_pt
            );
            prev_x = caret.x_pt;
        }

        let caret_line1 = caret_at(
            &layout,
            &CaretPosition {
                part_id: p.part_id.clone(),
                paragraph_id: p.paragraph_id,
                utf16_offset: 12,
            },
        )
        .expect("caret on line 1");
        assert!(caret_line1.y_pt >= p.lines[1].rect.y0 - 0.1);

        // Hit-testing leading/trailing edges of surrogate emoji and runs must never land inside a surrogate pair.
        let emoji_run = &p.lines[0].runs[0];
        let emoji_mid_y = (p.lines[0].rect.y0 + p.lines[0].rect.y1) * 0.5;
        let hit_emoji_lead = hit_test(
            &layout,
            0,
            Point::new(emoji_run.x_pt + emoji_run.width_pt * 0.2, emoji_mid_y),
            HitTestScope::Body,
        )
        .expect("hit emoji lead");
        assert_eq!(hit_emoji_lead.position.utf16_offset, 0);

        let hit_emoji_trail = hit_test(
            &layout,
            0,
            Point::new(emoji_run.x_pt + emoji_run.width_pt * 0.8, emoji_mid_y),
            HitTestScope::Body,
        )
        .expect("hit emoji trail");
        assert_eq!(hit_emoji_trail.position.utf16_offset, 2);

        let del_run = p.lines[0]
            .runs
            .iter()
            .find(|r| {
                r.revision_decoration
                    .is_some_and(|d| d.kind == RevisionKind::Deletion)
            })
            .expect("del run");
        let hit_del_lead = hit_test(
            &layout,
            0,
            Point::new(del_run.x_pt + 0.2, emoji_mid_y),
            HitTestScope::Body,
        )
        .expect("hit del lead");
        assert_eq!(hit_del_lead.position.utf16_offset, 3);

        let ins_run = p.lines[0]
            .runs
            .iter()
            .find(|r| {
                r.revision_decoration
                    .is_some_and(|d| d.kind == RevisionKind::Insertion)
            })
            .expect("ins run");
        let ins_emoji_glyph = ins_run.glyphs.last().expect("ins emoji glyph");
        let hit_ins_emoji_trail = hit_test(
            &layout,
            0,
            Point::new(
                f64::from(ins_emoji_glyph.x_pt) + f64::from(ins_emoji_glyph.advance_pt) * 0.85,
                emoji_mid_y,
            ),
            HitTestScope::Body,
        )
        .expect("hit ins emoji trail");
        assert_eq!(hit_ins_emoji_trail.position.utf16_offset, 11);

        let end_run = &p.lines[1].runs[0];
        let line1_mid_y = (p.lines[1].rect.y0 + p.lines[1].rect.y1) * 0.5;
        let hit_end = hit_test(
            &layout,
            0,
            Point::new(end_run.x_pt + end_run.width_pt - 0.1, line1_mid_y),
            HitTestScope::Body,
        )
        .expect("hit end");
        assert_eq!(hit_end.position.utf16_offset, expected_len);
    }

    #[test]
    fn alignments_spacing_indents_tabs_and_line_breaks_cover_edge_cases() {
        let styles = format!(
            r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:rPr><w:rFonts w:ascii="Calibri" w:hAnsi="Calibri"/><w:sz w:val="22"/></w:rPr></w:style></w:styles>"#
        );
        let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
        let doc = format!(
            r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p><w:pPr><w:jc w:val="center"/></w:pPr><w:r><w:t>Centered</w:t></w:r></w:p>
                <w:p><w:pPr><w:jc w:val="right"/></w:pPr><w:r><w:t>Right</w:t></w:r></w:p>
                <w:p><w:pPr><w:jc w:val="both"/></w:pPr><w:r><w:t>SingleTokenJustify</w:t></w:r></w:p>
                <w:p><w:pPr><w:jc w:val="distribute"/><w:spacing w:line="300" w:lineRule="exact"/></w:pPr><w:r><w:t>Distribute spacing text</w:t></w:r></w:p>
                <w:p><w:pPr><w:spacing w:line="400" w:lineRule="atLeast"/><w:ind w:left="99999" w:right="99999" w:hanging="720"/></w:pPr><w:r><w:t>Extreme indent fallback</w:t></w:r></w:p>
                <w:p><w:pPr><w:tabs>
                    <w:tab w:val="left" w:pos="720" w:leader="dot"/>
                    <w:tab w:val="center" w:pos="2160" w:leader="hyphen"/>
                    <w:tab w:val="right" w:pos="3600" w:leader="underscore"/>
                    <w:tab w:val="decimal" w:pos="4320"/>
                    <w:tab w:val="bar" w:pos="5040"/>
                    <w:tab w:val="clear" w:pos="720"/>
                </w:tabs></w:pPr><w:r><w:tab/><w:t>12.34</w:t><w:tab/><w:t>R</w:t></w:r></w:p>
                <w:p><w:r><w:t>Before&#x00A0;NBSP&#x00AD;soft</w:t><w:br w:type="textWrapping" w:clear="all"/><w:t>AfterClear</w:t><w:cr/><w:t>Superlongunbreakabletoken0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789</w:t></w:r></w:p>
                <w:p><w:r><w:t>PreCol</w:t><w:br w:type="column"/><w:t>PostCol</w:t><w:br w:type="page"/><w:t>PageTwo</w:t></w:r></w:p>
                <w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
            </w:body></w:document>"#
        );
        let pkg = crate::tests::build_test_pkg(&doc, &styles, &settings, None, None);
        let measurer = bundled_measurer();
        let layout =
            layout_document_full(&pkg, &measurer, None, &LayoutOptions::default()).expect("layout");
        assert!(layout.pages.len() >= 2);
        let p0 = body_paras(&layout);
        assert!(p0.len() >= 5);
        assert!(p0[0].lines[0].rect.x0 > p0[0].content_rect.x0);
        assert!(p0[1].lines[0].rect.x0 > p0[0].lines[0].rect.x0);
        assert!(!p0[5].lines[0].tab_leaders.is_empty());
    }

    #[test]
    fn multicolumn_keep_rules_borders_shading_and_inline_omml_layout() {
        let m_ns = rocx_store::OMML_NS;
        let styles = format!(
            r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:rPr><w:rFonts w:ascii="Calibri" w:hAnsi="Calibri"/><w:sz w:val="22"/></w:rPr></w:style></w:styles>"#
        );
        let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
        let mut fillers = String::new();
        for idx in 0..38 {
            fillers.push_str(&format!(
                "<w:p><w:r><w:t>Column filler {idx}</w:t></w:r></w:p>"
            ));
        }
        let doc = format!(
            r#"<w:document xmlns:w="{WML_NS}" xmlns:m="{m_ns}"><w:body>
                <w:p><w:pPr><w:pBdr><w:top w:val="single" w:sz="6" w:color="112233"/><w:bottom w:val="single" w:sz="6" w:color="112233"/></w:pBdr><w:shd w:val="clear" w:fill="EFEFEF"/></w:pPr><w:r><w:t>Boxed </w:t></w:r><m:oMath><m:f><m:num><m:r><m:t>x</m:t></m:r></m:num><m:den><m:r><m:t>y</m:t></m:r></m:den></m:f></m:oMath></w:p>
                {fillers}
                <w:p><w:pPr><w:keepNext/><w:keepLines/><w:widowControl w:val="1"/></w:pPr><w:r><w:t>Heading stays attached line one and line two</w:t></w:r></w:p>
                <w:p><w:pPr><w:pageBreakBefore/></w:pPr><w:r><w:t>Forced new page</w:t></w:r></w:p>
                <w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/><w:cols w:num="2" w:sep="1" w:space="720"/></w:sectPr>
            </w:body></w:document>"#
        );
        let pkg = crate::tests::build_test_pkg(&doc, &styles, &settings, None, None);
        let measurer = bundled_measurer();
        let layout =
            layout_document_full(&pkg, &measurer, None, &LayoutOptions::default()).expect("layout");
        assert!(layout.pages.len() >= 2);
        assert_eq!(layout.pages[0].columns.len(), 2);
        assert!(!layout.pages[0].column_separators.is_empty());
        let first_p = body_paras(&layout)[0];
        assert!(!first_p.borders.is_empty());
        assert!(!first_p.shadings.is_empty());
    }

    #[test]
    fn formatting_marks_record_spaces_tabs_breaks_and_pilcrow_without_shifting_geometry() {
        let styles = format!(
            r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:rPr><w:rFonts w:ascii="Calibri" w:hAnsi="Calibri"/><w:sz w:val="22"/></w:rPr></w:style></w:styles>"#
        );
        let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
        let doc = format!(
            r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p><w:r><w:t xml:space="preserve">a b</w:t><w:tab/><w:t>c&#x00A0;d</w:t><w:br/></w:r></w:p>
                <w:p><w:r><w:t>Second&#x200F;para</w:t></w:r></w:p>
                <w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
            </w:body></w:document>"#
        );
        let pkg = crate::tests::build_test_pkg(&doc, &styles, &settings, None, None);
        let measurer = bundled_measurer();
        let full =
            layout_document_full(&pkg, &measurer, None, &LayoutOptions::default()).expect("full");
        let mut cache = crate::IncrementalLayoutCache::new();
        let inc = crate::layout_document_incremental(
            &pkg,
            &measurer,
            None,
            &LayoutOptions::default(),
            &mut cache,
            None,
        )
        .expect("incremental");
        assert_eq!(full.layout_hash(), inc.layout_hash());

        let paras = body_paras(&full);
        assert_eq!(paras.len(), 2);
        let line0 = &paras[0].lines[0];
        let kinds: Vec<crate::FormattingMarkKind> =
            line0.formatting_marks.iter().map(|m| m.kind).collect();
        assert_eq!(
            kinds,
            vec![
                crate::FormattingMarkKind::Space,
                crate::FormattingMarkKind::Tab,
                crate::FormattingMarkKind::NonBreakingSpace,
                crate::FormattingMarkKind::LineBreak,
                crate::FormattingMarkKind::ParagraphMark,
            ]
        );
        let mut prev_x = f64::NEG_INFINITY;
        for mark in line0.formatting_marks.iter() {
            assert!(
                mark.x_pt >= prev_x,
                "formatting mark x_pt decreased: {} < {prev_x}",
                mark.x_pt
            );
            assert!(
                mark.x_pt >= line0.rect.x0 - 1e-6 && mark.x_pt <= line0.rect.x1 + 1e-6,
                "formatting mark x_pt {} outside line bounds [{}, {}]",
                mark.x_pt,
                line0.rect.x0,
                line0.rect.x1
            );
            prev_x = mark.x_pt;
        }

        let line1 = &paras[1].lines[0];
        assert!(
            line1
                .formatting_marks
                .iter()
                .any(|m| m.kind == crate::FormattingMarkKind::BidiControl)
        );
        assert_eq!(
            line1.formatting_marks.last().map(|m| m.kind),
            Some(crate::FormattingMarkKind::ParagraphMark)
        );
    }

    #[test]
    fn formatting_marks_record_breaks_bidi_elements_alignment_and_table_shifts() {
        let doc = format!(
            r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p>
                    <w:pPr><w:jc w:val="center"/></w:pPr>
                    <w:dir w:val="rtl"><w:r><w:t xml:space="preserve">alpha beta</w:t></w:r></w:dir>
                    <w:bdo w:val="rtl"><w:r><w:t>xyz</w:t></w:r></w:bdo>
                    <w:r><w:br w:type="page"/></w:r>
                </w:p>
                <w:p/>
                <w:p>
                    <w:pPr>
                        <w:jc w:val="both"/>
                        <w:sectPr><w:pgSz w:w="12240" w:h="15840"/></w:sectPr>
                    </w:pPr>
                    <w:r><w:t xml:space="preserve">one two three four five six seven eight nine ten eleven twelve</w:t></w:r>
                </w:p>
                <w:tbl>
                    <w:tblPr><w:tblW w:w="5760" w:type="dxa"/></w:tblPr>
                    <w:tblGrid><w:gridCol w:w="5760"/></w:tblGrid>
                    <w:tr><w:tc>
                        <w:tcPr><w:tcW w:w="5760" w:type="dxa"/></w:tcPr>
                        <w:p><w:r><w:t xml:space="preserve">cell&#x00A0;text</w:t></w:r></w:p>
                    </w:tc></w:tr>
                </w:tbl>
                <w:p><w:r><w:t>tail</w:t></w:r></w:p>
                <w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
            </w:body></w:document>"#
        );
        let styles = format!(
            r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:rPr><w:rFonts w:ascii="Calibri" w:hAnsi="Calibri"/><w:sz w:val="22"/></w:rPr></w:style></w:styles>"#
        );
        let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
        let pkg = crate::tests::build_test_pkg(&doc, &styles, &settings, None, None);
        let measurer = bundled_measurer();
        let full =
            layout_document_full(&pkg, &measurer, None, &LayoutOptions::default()).expect("layout");
        let mut cache = crate::IncrementalLayoutCache::new();
        let inc = crate::layout_document_incremental(
            &pkg,
            &measurer,
            None,
            &LayoutOptions::default(),
            &mut cache,
            None,
        )
        .expect("incremental");
        assert_eq!(full.layout_hash(), inc.layout_hash());

        let all_marks: Vec<_> = full
            .pages
            .iter()
            .flat_map(|p| p.columns.iter())
            .flat_map(|c| c.blocks.iter())
            .filter_map(|b| match b {
                crate::BlockBox::Paragraph(p) => Some(p),
                crate::BlockBox::Table(_) | crate::BlockBox::SubDocument(_) => None,
            })
            .collect();

        // Empty paragraph retains `lines.is_empty()` invariant.
        assert!(all_marks.iter().any(|p| p.lines.is_empty()));

        // Centered paragraph with `<w:dir>`, `<w:bdo>`, and `<w:br w:type="page"/>` records BidiControl & PageBreak.
        let centered_line = &all_marks[0].lines[0];
        assert!(
            centered_line
                .formatting_marks
                .iter()
                .any(|m| m.kind == crate::FormattingMarkKind::BidiControl)
        );
        assert!(
            centered_line
                .formatting_marks
                .iter()
                .any(|m| m.kind == crate::FormattingMarkKind::PageBreak)
        );
        assert!(centered_line.formatting_marks.iter().all(|m| {
            m.x_pt.is_finite()
                && m.baseline_y_pt.is_finite()
                && m.x_pt >= centered_line.rect.x0 - 1.0
        }));

        // Section-break paragraph ends its last line with `SectionBreak`.
        let sec_para = all_marks
            .iter()
            .find(|p| {
                p.lines.iter().any(|l| {
                    l.formatting_marks
                        .iter()
                        .any(|m| m.kind == crate::FormattingMarkKind::SectionBreak)
                })
            })
            .expect("section break paragraph");
        let last_line = sec_para.lines.last().expect("last line");
        assert!(
            last_line
                .formatting_marks
                .iter()
                .any(|m| m.kind == crate::FormattingMarkKind::ParagraphMark)
        );

        // Table cell paragraph (`shift_line_contents_xy`) keeps formatting mark coordinates shifted into the cell rect.
        let table = full
            .pages
            .iter()
            .flat_map(|p| p.columns.iter())
            .flat_map(|c| c.blocks.iter())
            .find_map(|b| match b {
                crate::BlockBox::Table(t) => Some(t),
                crate::BlockBox::Paragraph(_) | crate::BlockBox::SubDocument(_) => None,
            })
            .expect("table");
        let crate::BlockBox::Paragraph(cell_p) = &table.rows[0].cells[0].blocks[0] else {
            panic!("expected cell paragraph");
        };
        let cell_line = &cell_p.lines[0];
        assert!(
            cell_line
                .formatting_marks
                .iter()
                .any(|m| m.kind == crate::FormattingMarkKind::NonBreakingSpace)
        );
        for m in cell_line.formatting_marks.iter() {
            assert!(m.baseline_y_pt >= cell_line.rect.y0 && m.baseline_y_pt <= cell_line.rect.y1);
            assert!(m.x_pt >= cell_line.rect.x0 - 1.0 && m.x_pt <= cell_line.rect.x1 + 2.0);
        }
    }

    #[test]
    fn ieee_citations_in_footnotes_endnotes_and_textboxes_settle_across_two_passes() {
        use rocx_fonts::script::FontFallbackSpec;
        use rocx_fonts::{ShapingOptions, TextMeasurer};
        use unicode_script::Script;

        fn shape_ids(measurer: &ShapedTextMeasurer, text: &str, font_size_pt: f32) -> Vec<u32> {
            let spec = FontFallbackSpec {
                ascii: Some("Calibri"),
                h_ansi: Some("Calibri"),
                east_asia: None,
                cs: None,
                hint: None,
            };
            let opts = ShapingOptions {
                font_size_pt: f64::from(font_size_pt),
                ..ShapingOptions::default()
            };
            measurer
                .shape_text(text, &spec, false, Script::Latin, &opts)
                .unwrap()
                .glyphs
                .iter()
                .map(|g| g.glyph_id)
                .collect()
        }

        fn collect_field_runs_glyphs(p: &ParagraphBox) -> Vec<(f32, Vec<u32>)> {
            let mut out = Vec::new();
            for line in p.lines.iter() {
                for sp in line.spacers.iter() {
                    if let crate::model::InlineSpacerKind::InlineDrawing(Some(db)) = &sp.kind {
                        for blk in db.textbox_blocks.iter() {
                            if let BlockBox::Paragraph(tp) = blk {
                                out.extend(collect_field_runs_glyphs(tp));
                            }
                        }
                    }
                }
                for run in line.runs.iter() {
                    if run.kind == crate::model::PositionedRunKind::FieldResult {
                        out.push((
                            run.font_size_pt,
                            run.glyphs.iter().map(|g| g.glyph_id).collect(),
                        ));
                    }
                }
            }
            out
        }

        let doc_xml = format!(
            r#"<w:document xmlns:w="{WML_NS}"
                xmlns:wp="http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing"
                xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main"
                xmlns:wps="http://schemas.microsoft.com/office/word/2010/wordprocessingShape">
                <w:body>
                    <w:p>
                        <w:r><w:drawing><wp:inline>
                            <wp:extent cx="1828800" cy="457200"/>
                            <wp:docPr id="1" name="TbxCite"/>
                            <a:graphic><a:graphicData uri="http://schemas.microsoft.com/office/word/2010/wordprocessingShape">
                                <wps:wsp>
                                    <wps:cNvSpPr/>
                                    <wps:spPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="1828800" cy="457200"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom></wps:spPr>
                                    <wps:txbx><w:txbxContent>
                                        <w:p>
                                            <w:r><w:t xml:space="preserve">Tbx </w:t></w:r>
                                            <w:r><w:fldChar w:fldCharType="begin"/></w:r>
                                            <w:r><w:instrText xml:space="preserve"> CITATION Tbx1 \l 1033 </w:instrText></w:r>
                                            <w:r><w:fldChar w:fldCharType="separate"/></w:r>
                                            <w:r><w:t>(stale)</w:t></w:r>
                                            <w:r><w:fldChar w:fldCharType="end"/></w:r>
                                        </w:p>
                                    </w:txbxContent></wps:txbx>
                                    <wps:bodyPr lIns="0" tIns="0" rIns="0" bIns="0"/>
                                </wps:wsp>
                            </a:graphicData></a:graphic>
                        </wp:inline></w:drawing></w:r>
                        <w:r><w:t xml:space="preserve"> Body </w:t></w:r>
                        <w:r><w:fldChar w:fldCharType="begin"/></w:r>
                        <w:r><w:instrText xml:space="preserve"> CITATION Body2 \l 1033 </w:instrText></w:r>
                        <w:r><w:fldChar w:fldCharType="separate"/></w:r>
                        <w:r><w:t>(stale)</w:t></w:r>
                        <w:r><w:fldChar w:fldCharType="end"/></w:r>
                    </w:p>
                    <w:p>
                        <w:r><w:t>Notes</w:t><w:footnoteReference w:id="1"/><w:endnoteReference w:id="1"/></w:r>
                    </w:p>
                    <w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
                </w:body>
            </w:document>"#
        );
        let footnotes_xml = format!(
            r#"<w:footnotes xmlns:w="{WML_NS}">
                <w:footnote w:type="separator" w:id="-1"><w:p><w:r><w:separator/></w:r></w:p></w:footnote>
                <w:footnote w:id="1"><w:p>
                    <w:r><w:footnoteRef/><w:t xml:space="preserve"> Fn </w:t></w:r>
                    <w:r><w:fldChar w:fldCharType="begin"/></w:r>
                    <w:r><w:instrText xml:space="preserve"> CITATION Foot3 \l 1033 </w:instrText></w:r>
                    <w:r><w:fldChar w:fldCharType="separate"/></w:r>
                    <w:r><w:t>(stale)</w:t></w:r>
                    <w:r><w:fldChar w:fldCharType="end"/></w:r>
                </w:p></w:footnote>
            </w:footnotes>"#
        );
        let endnotes_xml = format!(
            r#"<w:endnotes xmlns:w="{WML_NS}">
                <w:endnote w:type="separator" w:id="-1"><w:p><w:r><w:separator/></w:r></w:p></w:endnote>
                <w:endnote w:id="1"><w:p>
                    <w:r><w:endnoteRef/><w:t xml:space="preserve"> En </w:t></w:r>
                    <w:r><w:fldChar w:fldCharType="begin"/></w:r>
                    <w:r><w:instrText xml:space="preserve"> CITATION End4 \l 1033 </w:instrText></w:r>
                    <w:r><w:fldChar w:fldCharType="separate"/></w:r>
                    <w:r><w:t>(stale)</w:t></w:r>
                    <w:r><w:fldChar w:fldCharType="end"/></w:r>
                </w:p></w:endnote>
            </w:endnotes>"#
        );
        let styles = format!(
            r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:rPr><w:rFonts w:ascii="Calibri" w:hAnsi="Calibri"/><w:sz w:val="22"/></w:rPr></w:style></w:styles>"#
        );
        let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
        let extras = [
            crate::tests::ExtraTestPart {
                part_path: "word/footnotes.xml",
                content_type: rocx_store::CONTENT_TYPE_FOOTNOTES,
                rel_id: "rIdFn",
                rel_type: rocx_store::REL_TYPE_FOOTNOTES,
                target: "footnotes.xml",
                xml: &footnotes_xml,
            },
            crate::tests::ExtraTestPart {
                part_path: "word/endnotes.xml",
                content_type: rocx_store::CONTENT_TYPE_ENDNOTES,
                rel_id: "rIdEn",
                rel_type: rocx_store::REL_TYPE_ENDNOTES,
                target: "endnotes.xml",
                xml: &endnotes_xml,
            },
        ];
        let mut pkg =
            crate::tests::build_test_pkg_extra(&doc_xml, &styles, &settings, None, None, &extras);
        let mut bib = rocx_store::BibliographyStore {
            selected_style: rocx_contracts::CitationStyle::Ieee,
            ..rocx_store::BibliographyStore::default()
        };
        for (tag, title) in [
            ("Tbx1", "Textbox Ref"),
            ("Body2", "Body Ref"),
            ("Foot3", "Footnote Ref"),
            ("End4", "Endnote Ref"),
        ] {
            bib.sources.insert(
                tag.to_owned(),
                rocx_store::BibSource {
                    tag: tag.to_owned(),
                    source_type: rocx_store::BibSourceType::Book,
                    title: title.to_owned(),
                    year: "2024".to_owned(),
                    ..rocx_store::BibSource::default()
                },
            );
        }
        rocx_store::write_bibliography_to_package(&mut pkg, &bib).unwrap();

        let measurer = bundled_measurer();
        let layout =
            layout_document_full(&pkg, &measurer, None, &LayoutOptions::default()).unwrap();
        assert_eq!(
            layout.cited_tags.as_ref(),
            &["Tbx1", "Body2", "Foot3", "End4"]
        );

        let p0 = &layout.pages[0];
        let BlockBox::Paragraph(body_p0) = &p0.columns[0].blocks[0] else {
            panic!("expected body paragraph 0");
        };
        let body_fields = collect_field_runs_glyphs(body_p0);
        assert_eq!(
            body_fields.len(),
            2,
            "expected textbox + body citation fields"
        );
        assert_eq!(
            body_fields[0].1,
            shape_ids(&measurer, "[1]", body_fields[0].0)
        );
        assert_eq!(
            body_fields[1].1,
            shape_ids(&measurer, "[2]", body_fields[1].0)
        );

        let fn_fields: Vec<_> = p0
            .footnotes
            .iter()
            .filter_map(|b| match b {
                BlockBox::Paragraph(p) => Some(collect_field_runs_glyphs(p)),
                BlockBox::Table(_) | BlockBox::SubDocument(_) => None,
            })
            .flatten()
            .collect();
        assert_eq!(fn_fields.len(), 1);
        assert_eq!(fn_fields[0].1, shape_ids(&measurer, "[3]", fn_fields[0].0));

        let en_fields: Vec<_> = p0
            .endnotes
            .iter()
            .filter_map(|b| match b {
                BlockBox::Paragraph(p) => Some(collect_field_runs_glyphs(p)),
                BlockBox::Table(_) | BlockBox::SubDocument(_) => None,
            })
            .flatten()
            .collect();
        assert_eq!(en_fields.len(), 1);
        assert_eq!(en_fields[0].1, shape_ids(&measurer, "[4]", en_fields[0].0));
    }

    #[test]
    fn master_subdoc_placeholder_lays_out_deterministically_with_d12_parity() {
        use rocx_store::{LifecycleOp, TransactionOptions, TreeDocOp, TreePackageStore};

        let mut store = TreePackageStore::new(OoxmlPackage::new_blank());
        let first_p = store.body().index().paragraphs()[0];
        store
            .transact_story(
                rocx_store::StoryScope::Body,
                [TreeDocOp::InsertText {
                    paragraph_id: first_p,
                    offset: 0,
                    text: "Master Title".to_owned(),
                }],
                TransactionOptions::interactive(),
            )
            .unwrap();
        store
            .apply_lifecycle_op(
                &LifecycleOp::InsertSubDocument {
                    insert_after_block_id: Some(first_p),
                    target_path: "chapters/ch1.docx".to_owned(),
                },
                TransactionOptions::interactive(),
            )
            .unwrap();

        let measurer = bundled_measurer();
        let mut cache = crate::IncrementalLayoutCache::new();
        let opts = LayoutOptions::default();
        let full_1 = layout_document_full(store.package(), &measurer, None, &opts).unwrap();
        let inc_1 = crate::layout_document_incremental(
            store.package(),
            &measurer,
            None,
            &opts,
            &mut cache,
            None,
        )
        .unwrap();
        assert_eq!(full_1.pages.len(), 1);
        assert_eq!(
            full_1.pages[0].content_hash(),
            inc_1.pages[0].content_hash()
        );

        let subdoc_box = full_1.pages[0].columns[0]
            .blocks
            .iter()
            .find_map(|b| match b {
                BlockBox::SubDocument(s) => Some(s),
                _ => None,
            })
            .expect("expected laid-out SubDocumentBox placeholder");
        assert_eq!(subdoc_box.target_path, "chapters/ch1.docx");
        assert!(subdoc_box.rect.height() >= 24.0);
        assert!(subdoc_box.rect.width() >= 100.0);

        let change = store
            .transact_story(
                rocx_store::StoryScope::Body,
                [TreeDocOp::InsertText {
                    paragraph_id: first_p,
                    offset: 12,
                    text: " Edited".to_owned(),
                }],
                TransactionOptions::interactive(),
            )
            .unwrap();
        let full_2 = layout_document_full(store.package(), &measurer, None, &opts).unwrap();
        let inc_2 = crate::layout_document_incremental(
            store.package(),
            &measurer,
            None,
            &opts,
            &mut cache,
            Some(&change),
        )
        .unwrap();
        assert_eq!(
            full_2.pages[0].content_hash(),
            inc_2.pages[0].content_hash()
        );
    }

    #[test]
    fn word_spacing_control_desired_pct_scales_spaces_and_justified_min_max_clamps() {
        use rocx_contracts::{HyphenationSettings, WordSpacingControl};
        use rocx_store::{LifecycleOp, TransactionOptions, TreePackageStore};

        let styles = format!(
            r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:rPr><w:rFonts w:ascii="Calibri" w:hAnsi="Calibri"/><w:sz w:val="22"/></w:rPr></w:style></w:styles>"#
        );
        let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
        let tokens = vec!["o"; 33].join(" ");
        let doc = format!(
            r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p><w:r><w:t xml:space="preserve">alpha beta gamma delta</w:t></w:r></w:p>
                <w:p><w:pPr><w:jc w:val="both"/></w:pPr><w:r><w:t xml:space="preserve">alpha beta gamma delta</w:t></w:r></w:p>
                <w:p><w:pPr><w:jc w:val="both"/></w:pPr><w:r><w:t xml:space="preserve">{tokens}</w:t></w:r></w:p>
                <w:sectPr><w:pgSz w:w="3400" w:h="15840"/><w:pgMar w:top="720" w:right="360" w:bottom="720" w:left="360"/></w:sectPr>
            </w:body></w:document>"#
        );
        let pkg = crate::tests::build_test_pkg_extra(&doc, &styles, &settings, None, None, &[]);
        let measurer = bundled_measurer();
        let mut store = TreePackageStore::new(pkg);

        let default_layout =
            layout_document_full(store.package(), &measurer, None, &LayoutOptions::default())
                .expect("default");
        let scaled = HyphenationSettings {
            word_spacing: WordSpacingControl {
                enabled: true,
                min_pct: 70,
                desired_pct: 140,
                max_pct: 160,
            },
            ..HyphenationSettings::default()
        };
        store
            .apply_lifecycle_op(
                &LifecycleOp::SetHyphenationSettings(scaled),
                TransactionOptions::interactive(),
            )
            .expect("set word spacing");
        let ws_layout =
            layout_document_full(store.package(), &measurer, None, &LayoutOptions::default())
                .expect("scaled");

        let BlockBox::Paragraph(def_left) = &default_layout.pages[0].columns[0].blocks[0] else {
            panic!("p0");
        };
        let BlockBox::Paragraph(ws_left) = &ws_layout.pages[0].columns[0].blocks[0] else {
            panic!("p0 ws");
        };
        assert!(
            (ws_left.lines[0].runs[0].width_pt - def_left.lines[0].runs[0].width_pt).abs() < 1e-6,
            "Left-aligned paragraph must ignore WordSpacingControl"
        );

        let BlockBox::Paragraph(def_just_last) = &default_layout.pages[0].columns[0].blocks[1]
        else {
            panic!("p1");
        };
        let BlockBox::Paragraph(ws_just_last) = &ws_layout.pages[0].columns[0].blocks[1] else {
            panic!("p1 ws");
        };
        assert!(
            ws_just_last.lines[0].runs[0].width_pt > def_just_last.lines[0].runs[0].width_pt + 0.5,
            "desired_pct=140 must widen justified word spaces"
        );
        assert_ne!(default_layout.layout_hash(), ws_layout.layout_hash());

        // Justified shrink branch: MultiLine layout shrinks word spaces down to min_pct=60 when enabled,
        // while min_pct=98 rejects that tighter packing; also verify compute_justified_space_extra bounds.
        let shrink_opts = LayoutOptions {
            paragraph_composer: Some(rocx_contracts::ParagraphComposerMode::MultiLine),
            ..LayoutOptions::default()
        };

        let tight_min = HyphenationSettings {
            word_spacing: WordSpacingControl {
                enabled: true,
                min_pct: 98,
                desired_pct: 100,
                max_pct: 133,
            },
            ..HyphenationSettings::default()
        };
        store
            .apply_lifecycle_op(
                &LifecycleOp::SetHyphenationSettings(tight_min),
                TransactionOptions::interactive(),
            )
            .expect("set tight min_pct");
        let tight_ml =
            layout_document_full(store.package(), &measurer, None, &shrink_opts).expect("tight ml");

        let allow_shrink_cfg = HyphenationSettings {
            word_spacing: WordSpacingControl {
                enabled: true,
                min_pct: 60,
                desired_pct: 100,
                max_pct: 133,
            },
            ..HyphenationSettings::default()
        };
        store
            .apply_lifecycle_op(
                &LifecycleOp::SetHyphenationSettings(allow_shrink_cfg),
                TransactionOptions::interactive(),
            )
            .expect("set min_pct=60");
        let shrunk_ml = layout_document_full(store.package(), &measurer, None, &shrink_opts)
            .expect("shrunk ml");

        let BlockBox::Paragraph(p_tight) = &tight_ml.pages[0].columns[0].blocks[2] else {
            panic!("p2 tight");
        };
        let BlockBox::Paragraph(p_shrunk) = &shrunk_ml.pages[0].columns[0].blocks[2] else {
            panic!("p2 shrunk");
        };
        assert!(
            p_shrunk.lines.len() < p_tight.lines.len()
                && p_shrunk.lines[0].utf16_end > p_tight.lines[0].utf16_end,
            "allowing min_pct=60 shrink in MultiLine must pack more tokens onto line 0 ({} vs {}) and reduce line count ({} vs {})",
            p_shrunk.lines[0].utf16_end,
            p_tight.lines[0].utf16_end,
            p_shrunk.lines.len(),
            p_tight.lines.len(),
        );
        // Line 0 in p_shrunk must compress inter-word space deltas strictly tighter than p_tight.
        let shrunk_l0_run = &p_shrunk.lines[0].runs[0];
        let tight_l0_run = &p_tight.lines[0].runs[0];
        let min_gap = |run: &crate::model::PositionedRun| {
            run.glyphs
                .windows(2)
                .map(|w| w[1].x_pt - w[0].x_pt)
                .fold(f32::INFINITY, f32::min)
        };
        assert!(
            min_gap(shrunk_l0_run) < min_gap(tight_l0_run) - 0.1
                && tight_l0_run.glyphs.len() < shrunk_l0_run.glyphs.len(),
            "MultiLine shrink must compress space gaps on line 0 ({} vs {})",
            min_gap(shrunk_l0_run),
            min_gap(tight_l0_run),
        );

        use super::{LineAlignSpec, compute_justified_space_extra};
        use crate::cascade::ParagraphAlignment;
        use std::collections::BTreeSet;

        let mut base_run = p_shrunk.lines[0].runs[0].clone();
        let mut space_glyph = base_run.glyphs[0];
        space_glyph.advance_pt = 10.0;
        base_run.glyphs = Arc::from(vec![space_glyph]);
        let dummy_runs = vec![base_run];
        let mut eligible = BTreeSet::new();
        eligible.insert((0usize, 0usize));
        let reject_spec = LineAlignSpec {
            align: ParagraphAlignment::Both,
            is_rtl: false,
            start_rel: 0.0,
            end_rel: 95.0,
            is_last_line: false,
            ended_by_manual_break: false,
            ended_by_page_break: false,
            unstretched_manual_breaks: false,
            page_break_lines_stretch: true,
            forget_last_tab_alignment: false,
            allow_justified_shrink: true,
            word_spacing: WordSpacingControl {
                enabled: true,
                min_pct: 90,
                desired_pct: 100,
                max_pct: 133,
            },
        };
        assert_eq!(
            compute_justified_space_extra(&reject_spec, &eligible, &dummy_runs, 100.0),
            None,
            "excessive shrink -5pt on 10pt spaces with min_pct=90 (min_extra=-1pt) must be rejected"
        );
        let accept_spec = LineAlignSpec {
            word_spacing: WordSpacingControl {
                enabled: true,
                min_pct: 50,
                desired_pct: 100,
                max_pct: 133,
            },
            ..reject_spec
        };
        assert_eq!(
            compute_justified_space_extra(&accept_spec, &eligible, &dummy_runs, 99.0),
            Some(-4.0),
            "min_pct=50 accepts -4pt shrink inside [-5pt, 0]"
        );
        let clamp_tol_spec = LineAlignSpec {
            word_spacing: WordSpacingControl {
                enabled: true,
                min_pct: 90,
                desired_pct: 100,
                max_pct: 133,
            },
            end_rel: 98.8,
            ..reject_spec
        };
        assert_eq!(
            compute_justified_space_extra(&clamp_tol_spec, &eligible, &dummy_runs, 100.0),
            Some(-1.0),
            "extra within 0.5pt tolerance of min_extra clamps strictly to min_extra (-1.0pt)"
        );
    }

    #[test]
    fn wrap_reflow_move_word_moves_hyphenated_word_across_page_break() {
        use rocx_contracts::{HyphenationAcrossPageRule, HyphenationSettings};
        use rocx_store::{LifecycleOp, TransactionOptions, TreePackageStore};

        const WP_NS: &str =
            "http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing";
        const A_NS: &str = "http://schemas.openxmlformats.org/drawingml/2006/main";
        const WPS_NS: &str = "http://schemas.microsoft.com/office/word/2010/wordprocessingShape";

        let styles = format!(
            r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:rPr><w:rFonts w:ascii="Calibri" w:hAnsi="Calibri"/><w:sz w:val="22"/></w:rPr></w:style></w:styles>"#
        );
        let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
        // Content width = 5000 - 720 = 4280 twips = 214pt. Left wrapSquare obstacle = 106pt wide (1346200 EMU)
        // x 36pt tall (457200 EMU), leaving 108pt usable text width on page 0 beside the shape.
        // Page height = 1500 - 720 = 780 twips = 39pt (holds 2 lines per page).
        let text = "First line is quite nice. Hello internationalization gamma delta epsilon zeta";
        let doc = format!(
            r#"<w:document xmlns:w="{WML_NS}" xmlns:wp="{WP_NS}" xmlns:a="{A_NS}" xmlns:wps="{WPS_NS}"><w:body>
                <w:p>
                    <w:r><w:drawing>
                        <wp:anchor behindDoc="0" allowOverlap="1" distT="0" distB="0" distL="0" distR="0">
                            <wp:positionH relativeFrom="margin"><wp:posOffset>0</wp:posOffset></wp:positionH>
                            <wp:positionV relativeFrom="margin"><wp:posOffset>0</wp:posOffset></wp:positionV>
                            <wp:extent cx="1346200" cy="457200"/>
                            <wp:wrapSquare wrapText="bothSides"/>
                            <wp:docPr id="90" name="HyphWrapAnchor"/>
                            <a:graphic><a:graphicData uri="http://schemas.microsoft.com/office/word/2010/wordprocessingShape">
                                <wps:wsp>
                                    <wps:cNvSpPr/>
                                    <wps:spPr>
                                        <a:xfrm><a:off x="0" y="0"/><a:ext cx="1346200" cy="457200"/></a:xfrm>
                                        <a:prstGeom prst="rect"><a:avLst/></a:prstGeom>
                                    </wps:spPr>
                                    <wps:bodyPr/>
                                </wps:wsp>
                            </a:graphicData></a:graphic>
                        </wp:anchor>
                    </w:drawing></w:r>
                    <w:r><w:t xml:space="preserve">{text}</w:t></w:r>
                </w:p>
                <w:sectPr><w:pgSz w:w="5000" w:h="1500"/><w:pgMar w:top="360" w:right="360" w:bottom="360" w:left="360"/></w:sectPr>
            </w:body></w:document>"#
        );
        let pkg = crate::tests::build_test_pkg_extra(&doc, &styles, &settings, None, None, &[]);
        let measurer = bundled_measurer();
        let mut store = TreePackageStore::new(pkg);

        let allow_cfg = HyphenationSettings {
            auto_hyphenation: true,
            hyphenation_zone_twips: 100,
            across_page_rule: HyphenationAcrossPageRule::Allow,
            ..HyphenationSettings::default()
        };
        store
            .apply_lifecycle_op(
                &LifecycleOp::SetHyphenationSettings(allow_cfg),
                TransactionOptions::interactive(),
            )
            .expect("allow");
        let allow_layout =
            layout_document_full(store.package(), &measurer, None, &LayoutOptions::default())
                .expect("allow layout");
        let BlockBox::Paragraph(allow_p0) = &allow_layout.pages[0].columns[0].blocks[0] else {
            panic!("allow p0");
        };
        assert_eq!(allow_p0.lines.len(), 2);
        assert!(
            allow_p0.lines[1].ended_with_hyphen,
            "Allow setup must end page 0 wrap-reflow line 1 with hyphen"
        );

        let move_word_cfg = HyphenationSettings {
            across_page_rule: HyphenationAcrossPageRule::MoveWord,
            ..allow_cfg
        };
        store
            .apply_lifecycle_op(
                &LifecycleOp::SetHyphenationSettings(move_word_cfg),
                TransactionOptions::interactive(),
            )
            .expect("move_word");
        let mw_layout =
            layout_document_full(store.package(), &measurer, None, &LayoutOptions::default())
                .expect("move word wrap layout");
        assert!(mw_layout.total_pages() >= 2);
        let BlockBox::Paragraph(mw_p0) = &mw_layout.pages[0].columns[0].blocks[0] else {
            panic!("mw p0");
        };
        let BlockBox::Paragraph(mw_p1) = &mw_layout.pages[1].columns[0].blocks[0] else {
            panic!("mw p1");
        };
        assert_eq!(
            mw_p0.lines.len(),
            2,
            "MoveWord in wrap-reflow must keep non-hyphenated preceding word on page 0 line 1 rather than popping whole line"
        );
        assert!(!mw_p0.lines[1].ended_with_hyphen);
        // Paragraph has 1 UTF-16 unit for the preceding <w:drawing> anchor atom before `text`.
        let word_u16 = 1 + text.find("internationalization").expect("word") as u32;
        assert_eq!(mw_p1.lines[0].utf16_start, word_u16);
    }

    #[test]
    fn auto_hyphenation_edge_cases_zone_caps_punctuation_multiline_move_word_and_fallback() {
        use rocx_contracts::{
            HyphenationAcrossPageRule, HyphenationSettings, ParagraphComposerMode,
        };
        use rocx_store::{LifecycleOp, TransactionOptions, TreePackageStore};

        let styles = format!(
            r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:rPr><w:rFonts w:ascii="Calibri" w:hAnsi="Calibri"/><w:sz w:val="22"/></w:rPr></w:style></w:styles>"#
        );
        let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
        let doc = format!(
            r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p><w:r><w:t xml:space="preserve">Hello (internationalization), world</w:t></w:r></w:p>
                <w:p><w:r><w:t xml:space="preserve">Hello INTERNATIONALIZATION world</w:t></w:r></w:p>
                <w:sectPr><w:pgSz w:w="2880" w:h="15840"/><w:pgMar w:top="720" w:right="360" w:bottom="720" w:left="360"/></w:sectPr>
            </w:body></w:document>"#
        );
        let pkg = crate::tests::build_test_pkg_extra(&doc, &styles, &settings, None, None, &[]);
        let measurer = bundled_measurer();
        let mut store = TreePackageStore::new(pkg);

        // Large zone suppresses hyphenation; small zone enables punctuated hyphenation; hyphenate_caps=false skips CAPS.
        let wide_zone = HyphenationSettings {
            auto_hyphenation: true,
            hyphenation_zone_twips: 2160,
            hyphenate_caps: false,
            ..HyphenationSettings::default()
        };
        store
            .apply_lifecycle_op(
                &LifecycleOp::SetHyphenationSettings(wide_zone),
                TransactionOptions::interactive(),
            )
            .expect("wide zone");
        let wide_layout =
            layout_document_full(store.package(), &measurer, None, &LayoutOptions::default())
                .expect("wide layout");
        let BlockBox::Paragraph(p_wide) = &wide_layout.pages[0].columns[0].blocks[0] else {
            panic!("p0");
        };
        assert!(!p_wide.lines[0].ended_with_hyphen);

        let tight_no_caps = HyphenationSettings {
            auto_hyphenation: true,
            hyphenation_zone_twips: 40,
            hyphenate_caps: false,
            ..HyphenationSettings::default()
        };
        store
            .apply_lifecycle_op(
                &LifecycleOp::SetHyphenationSettings(tight_no_caps),
                TransactionOptions::interactive(),
            )
            .expect("tight no caps");
        let tight_layout =
            layout_document_full(store.package(), &measurer, None, &LayoutOptions::default())
                .expect("tight layout");
        let BlockBox::Paragraph(p_punct) = &tight_layout.pages[0].columns[0].blocks[0] else {
            panic!("p0 tight");
        };
        let BlockBox::Paragraph(p_caps_off) = &tight_layout.pages[0].columns[0].blocks[1] else {
            panic!("p1 caps off");
        };
        assert!(
            p_punct.lines[0].ended_with_hyphen,
            "punctuated '(internationalization),' must still auto-hyphenate"
        );
        assert!(
            !p_caps_off.lines[0].ended_with_hyphen,
            "hyphenate_caps=false must not hyphenate ALL-CAPS word"
        );

        let tight_caps_on = HyphenationSettings {
            hyphenate_caps: true,
            ..tight_no_caps
        };
        store
            .apply_lifecycle_op(
                &LifecycleOp::SetHyphenationSettings(tight_caps_on),
                TransactionOptions::interactive(),
            )
            .expect("caps on");
        let caps_on_layout =
            layout_document_full(store.package(), &measurer, None, &LayoutOptions::default())
                .expect("caps on layout");
        let BlockBox::Paragraph(p_caps_on) = &caps_on_layout.pages[0].columns[0].blocks[1] else {
            panic!("p1 caps on");
        };
        assert!(
            p_caps_on.lines[0].ended_with_hyphen,
            "hyphenate_caps=true must hyphenate ALL-CAPS word"
        );

        // MultiLine composer MoveWord across page + unbreakable-alone fallback.
        let doc_ml = format!(
            r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p><w:r><w:t xml:space="preserve">First line is quite nice. Hello internationalization gamma delta epsilon zeta.</w:t></w:r></w:p>
                <w:sectPr><w:pgSz w:w="2880" w:h="1500"/><w:pgMar w:top="360" w:right="360" w:bottom="360" w:left="360"/></w:sectPr>
            </w:body></w:document>"#
        );
        let mut ml_store = TreePackageStore::new(crate::tests::build_test_pkg_extra(
            &doc_ml,
            &styles,
            &settings,
            None,
            None,
            &[],
        ));
        ml_store
            .apply_lifecycle_op(
                &LifecycleOp::SetHyphenationSettings(HyphenationSettings {
                    auto_hyphenation: true,
                    hyphenation_zone_twips: 100,
                    across_page_rule: HyphenationAcrossPageRule::MoveWord,
                    ..HyphenationSettings::default()
                }),
                TransactionOptions::interactive(),
            )
            .expect("multiline moveword");
        let ml_opts = LayoutOptions {
            paragraph_composer: Some(ParagraphComposerMode::MultiLine),
            ..LayoutOptions::default()
        };
        let ml_layout =
            layout_document_full(ml_store.package(), &measurer, None, &ml_opts).expect("ml");
        assert!(ml_layout.total_pages() >= 2);
        let BlockBox::Paragraph(ml_p0) = &ml_layout.pages[0].columns[0].blocks[0] else {
            panic!("ml p0");
        };
        assert!(!ml_p0.lines.last().unwrap().ended_with_hyphen);

        // Solo hyphenated word on last line of page falls back gracefully when MoveWord cannot pull preceding word.
        let doc_solo = format!(
            r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p><w:r><w:t xml:space="preserve">First line is quite nice. Supercalifragilisticexpialidocious</w:t></w:r></w:p>
                <w:sectPr><w:pgSz w:w="2880" w:h="1500"/><w:pgMar w:top="360" w:right="360" w:bottom="360" w:left="360"/></w:sectPr>
            </w:body></w:document>"#
        );
        let mut solo_store = TreePackageStore::new(crate::tests::build_test_pkg_extra(
            &doc_solo,
            &styles,
            &settings,
            None,
            None,
            &[],
        ));
        solo_store
            .apply_lifecycle_op(
                &LifecycleOp::SetHyphenationSettings(HyphenationSettings {
                    auto_hyphenation: true,
                    hyphenation_zone_twips: 40,
                    across_page_rule: HyphenationAcrossPageRule::MoveWord,
                    ..HyphenationSettings::default()
                }),
                TransactionOptions::interactive(),
            )
            .expect("solo moveword");
        let solo_layout = layout_document_full(
            solo_store.package(),
            &measurer,
            None,
            &LayoutOptions::default(),
        )
        .expect("solo");
        assert!(solo_layout.total_pages() >= 2);
        let BlockBox::Paragraph(solo_p0) = &solo_layout.pages[0].columns[0].blocks[0] else {
            panic!("solo p0");
        };
        assert!(!solo_p0.lines.last().unwrap().ended_with_hyphen);
    }

    #[test]
    fn border_padding_without_visible_borders_expands_outer_bounds_without_strokes() {
        let doc_el = r#"<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">
            <w:body>
                <w:p>
                    <w:pPr>
                        <w:pBdr>
                            <w:top w:val="none" w:space="6"/>
                            <w:bottom w:val="none" w:space="10"/>
                            <w:left w:val="none" w:space="8"/>
                            <w:right w:val="none" w:space="12"/>
                        </w:pBdr>
                    </w:pPr>
                    <w:r><w:t>Padded paragraph</w:t></w:r>
                </w:p>
                <w:sectPr/>
            </w:body>
        </w:document>"#;
        let styles = r#"<w:styles xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style></w:styles>"#;
        let settings = r#"<w:settings xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"/>"#;
        let pkg = crate::tests::build_test_pkg_extra(doc_el, styles, settings, None, None, &[]);
        let measurer = bundled_measurer();
        let layout =
            layout_document_full(&pkg, &measurer, None, &LayoutOptions::default()).expect("layout");
        let BlockBox::Paragraph(para) = &layout.pages[0].columns[0].blocks[0] else {
            panic!("expected paragraph");
        };
        assert!(
            para.borders.is_empty(),
            "none-style borders must emit no strokes"
        );
        assert!(para.rect.height() >= para.content_rect.height() + 15.9);
        assert!(para.rect.width() >= para.content_rect.width() + 19.9);
    }

    #[test]
    fn word_authored_paragraph_subdoc_layouts_unlocked_by_default_and_propagates_locked_hook() {
        use rocx_contracts::ResourceLimits;
        use rocx_store::{
            CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_RELS, CONTENT_TYPE_STYLES,
            OPC_CONTENT_TYPES_NS, OPC_RELS_NS, OoxmlPackage, REL_TYPE_OFFICE_DOCUMENT,
            REL_TYPE_STYLES, REL_TYPE_SUBDOCUMENT, RELS_NS, write_zip_deterministic,
        };

        let ct = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/></Types>"#
        );
        let root_rels = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
        );
        let doc_rels = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="rId5" Type="{REL_TYPE_SUBDOCUMENT}" Target="chapters/ch1.docx" TargetMode="External"/></Relationships>"#
        );
        let doc = format!(
            r#"<w:document xmlns:w="{WML_NS}" xmlns:r="{RELS_NS}"><w:body><w:p><w:subDoc r:id="rId5"/></w:p><w:sectPr/></w:body></w:document>"#
        );
        let styles = format!(r#"<w:styles xmlns:w="{WML_NS}"/>"#);
        let zip = write_zip_deterministic(&[
            ("[Content_Types].xml".to_owned(), ct.as_bytes()),
            ("_rels/.rels".to_owned(), root_rels.as_bytes()),
            ("word/_rels/document.xml.rels".to_owned(), doc_rels.as_bytes()),
            ("word/document.xml".to_owned(), doc.as_bytes()),
            ("word/styles.xml".to_owned(), styles.as_bytes()),
        ])
        .expect("zip");
        let (pkg, _) = OoxmlPackage::from_bytes(&zip, &ResourceLimits::DEFAULT).expect("pkg");
        let measurer = bundled_measurer();
        let mut cache = crate::IncrementalLayoutCache::new();

        let default_opts = LayoutOptions::default();
        let full_unlocked = layout_document_full(&pkg, &measurer, None, &default_opts).unwrap();
        let inc_unlocked =
            crate::layout_document_incremental(&pkg, &measurer, None, &default_opts, &mut cache, None)
                .unwrap();
        assert_eq!(
            full_unlocked.pages[0].content_hash(),
            inc_unlocked.pages[0].content_hash()
        );
        let sub_unlocked = full_unlocked.pages[0].columns[0]
            .blocks
            .iter()
            .find_map(|b| match b {
                BlockBox::SubDocument(s) => Some(s),
                _ => None,
            })
            .expect("SubDocumentBox");
        assert_eq!(sub_unlocked.rel_id, "rId5");
        assert_eq!(sub_unlocked.target_path, "chapters/ch1.docx");
        assert!(!sub_unlocked.locked);

        let locked_opts = LayoutOptions {
            locked_subdoc_rel_ids: std::collections::BTreeSet::from(["rId5".to_owned()]),
            ..LayoutOptions::default()
        };
        let full_locked = layout_document_full(&pkg, &measurer, None, &locked_opts).unwrap();
        let inc_locked =
            crate::layout_document_incremental(&pkg, &measurer, None, &locked_opts, &mut cache, None)
                .unwrap();
        assert_eq!(
            full_locked.pages[0].content_hash(),
            inc_locked.pages[0].content_hash()
        );
        assert_ne!(
            full_unlocked.pages[0].content_hash(),
            full_locked.pages[0].content_hash()
        );
        let sub_locked = inc_locked.pages[0].columns[0]
            .blocks
            .iter()
            .find_map(|b| match b {
                BlockBox::SubDocument(s) => Some(s),
                _ => None,
            })
            .expect("locked SubDocumentBox");
        assert!(sub_locked.locked);
    }

    #[test]
    fn korean_hangul_eojeol_word_wrap_breaks_at_spaces_not_mid_word() {
        let text = "대한민국 헌법은 자유민주적 기본질서를 존중합니다.";
        let doc = format!(
            r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p>
                    <w:pPr><w:wordWrap w:val="1"/></w:pPr>
                    <w:r><w:t>{text}</w:t></w:r>
                </w:p>
                <w:sectPr><w:pgSz w:w="3000" w:h="4000"/><w:pgMar w:top="360" w:right="360" w:bottom="360" w:left="360"/></w:sectPr>
            </w:body></w:document>"#
        );
        let styles = format!(
            r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style></w:styles>"#
        );
        let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
        let pkg = crate::tests::build_test_pkg(&doc, &styles, &settings, None, None);
        let measurer = bundled_measurer();

        for mode in [
            rocx_contracts::ParagraphComposerMode::Greedy,
            rocx_contracts::ParagraphComposerMode::MultiLine,
        ] {
            let opts = LayoutOptions {
                paragraph_composer: Some(mode),
                ..LayoutOptions::default()
            };
            let layout = layout_document_full(&pkg, &measurer, None, &opts).expect("layout");
            let BlockBox::Paragraph(para) = &layout.pages[0].columns[0].blocks[0] else {
                panic!("expected paragraph");
            };
            assert!(
                para.lines.len() >= 2,
                "expected multiple wrapped lines in {mode:?}"
            );
            let chars: Vec<char> = text.chars().collect();
            for line in para.lines.iter().take(para.lines.len() - 1) {
                let end = line.utf16_end as usize;
                assert!(end > 0 && end < chars.len(), "unexpected line end {end}");
                let left = chars[end - 1];
                let right = chars[end];
                assert!(
                    left == ' ' || right == ' ',
                    "Hangul word split mid-word in {mode:?} at {end} between '{left}' and '{right}' in lines: {:?}",
                    para.lines
                        .iter()
                        .map(|l| chars[l.utf16_start as usize..l.utf16_end as usize]
                            .iter()
                            .collect::<String>())
                        .collect::<Vec<_>>()
                );
            }
        }

        // With wordWrap explicitly disabled, syllable-level breaking is permitted.
        let char_wrap_doc = format!(
            r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p>
                    <w:pPr><w:wordWrap w:val="0"/></w:pPr>
                    <w:r><w:t>{text}</w:t></w:r>
                </w:p>
                <w:sectPr><w:pgSz w:w="3000" w:h="4000"/><w:pgMar w:top="360" w:right="360" w:bottom="360" w:left="360"/></w:sectPr>
            </w:body></w:document>"#
        );
        let char_wrap_pkg =
            crate::tests::build_test_pkg(&char_wrap_doc, &styles, &settings, None, None);
        let char_layout =
            layout_document_full(&char_wrap_pkg, &measurer, None, &LayoutOptions::default())
                .expect("char wrap layout");
        let BlockBox::Paragraph(char_para) = &char_layout.pages[0].columns[0].blocks[0] else {
            panic!("expected paragraph");
        };
        assert!(char_para.lines.len() >= 2);
        let first_end = char_para.lines[0].utf16_end as usize;
        let chars: Vec<char> = text.chars().collect();
        assert!(
            chars[first_end - 1] != ' ' && chars[first_end] != ' ',
            "expected syllable-level break when wordWrap=0"
        );
    }

    #[test]
    fn overflowing_tabs_with_following_text_wrap_while_trailing_tabs_stay() {
        let styles = format!(
            r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:rPr><w:rFonts w:ascii="Arial" w:hAnsi="Arial"/><w:sz w:val="22"/></w:rPr></w:style></w:styles>"#
        );
        let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"><w:defaultTabStop w:val="708"/></w:settings>"#);

        let doc = format!(
            r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p>
                    <w:r><w:t>Left text filling almost the full line width before tabs ___________________________</w:t><w:tab/><w:tab/><w:tab/><w:tab/><w:tab/><w:tab/><w:tab/><w:tab/><w:t>RightLabel</w:t></w:r>
                </w:p>
                <w:p>
                    <w:r><w:t>Trailing text filling almost the full line width ___________________________</w:t><w:tab/><w:tab/><w:t>   </w:t></w:r>
                </w:p>
                <w:sectPr><w:pgSz w:w="11906" w:h="16838"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
            </w:body></w:document>"#
        );
        let pkg = crate::tests::build_test_pkg(&doc, &styles, &settings, None, None);
        let measurer = bundled_measurer();
        let layout = layout_document_full(&pkg, &measurer, None, &LayoutOptions::default())
            .expect("tab wrap layout");

        let BlockBox::Paragraph(p_wrap) = &layout.pages[0].columns[0].blocks[0] else {
            panic!("expected paragraph 0");
        };
        assert_eq!(p_wrap.lines.len(), 2, "overflowing tabs must wrap to line 2");
        let last_run = p_wrap.lines[1].runs.last().expect("RightLabel run");
        // Tab 1 lands on the final stop on line 1; the remaining 7 tabs (7 * 35.4pt = 247.8pt from left margin 72pt => 319.8pt) wrap onto line 2.
        assert!(
            (last_run.x_pt - 319.8).abs() < 1.0,
            "wrapped tabs should position RightLabel at ~319.8pt on line 2, got x_pt={}",
            last_run.x_pt
        );

        let BlockBox::Paragraph(p_trail) = &layout.pages[0].columns[0].blocks[1] else {
            panic!("expected paragraph 1");
        };
        assert_eq!(
            p_trail.lines.len(),
            1,
            "trailing whitespace/tabs at end of line must not create a blank line"
        );
    }

    #[test]
    fn center_and_right_alignment_shift_lines_with_left_or_default_tabs_not_anchored_tabs() {
        let styles = format!(
            r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:rPr><w:rFonts w:ascii="Arial" w:hAnsi="Arial"/><w:sz w:val="22"/></w:rPr></w:style></w:styles>"#
        );
        let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"><w:defaultTabStop w:val="720"/></w:settings>"#);
        // Content width = 10000 - 2*1000 = 8000 twips = 400pt (x=50..450 relative to page, 0..400 relative to col).
        let doc = format!(
            r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p>
                    <w:pPr><w:tabs><w:tab w:val="left" w:pos="2000" w:leader="dot"/></w:tabs><w:jc w:val="center"/></w:pPr>
                    <w:r><w:t>Start</w:t><w:tab/><w:t>End</w:t></w:r>
                </w:p>
                <w:p>
                    <w:pPr><w:jc w:val="right"/></w:pPr>
                    <w:r><w:t>A</w:t><w:tab/><w:t>B</w:t></w:r>
                </w:p>
                <w:p>
                    <w:pPr><w:tabs><w:tab w:val="right" w:pos="6000"/></w:tabs><w:jc w:val="center"/></w:pPr>
                    <w:r><w:t>Left</w:t><w:tab/><w:t>RightAnchored</w:t></w:r>
                </w:p>
                <w:sectPr><w:pgSz w:w="10000" w:h="14000"/><w:pgMar w:top="1000" w:right="1000" w:bottom="1000" w:left="1000"/></w:sectPr>
            </w:body></w:document>"#
        );
        let pkg = crate::tests::build_test_pkg(&doc, &styles, &settings, None, None);
        let measurer = bundled_measurer();
        let layout = layout_document_full(&pkg, &measurer, None, &LayoutOptions::default())
            .expect("tabbed alignment layout");

        let blocks = &layout.pages[0].columns[0].blocks;
        // 1) Centered paragraph with left dot-leader tab: symmetric in col [50..450] and leader moves with run.
        let BlockBox::Paragraph(p_ctr) = &blocks[0] else {
            panic!("expected p0");
        };
        let line0 = &p_ctr.lines[0];
        let x0 = line0.runs.first().unwrap().x_pt;
        let x1 = line0.runs.last().map(|r| r.x_pt + r.width_pt).unwrap();
        let left_gap = x0 - 50.0;
        let right_gap = 450.0 - x1;
        assert!(
            (left_gap - right_gap).abs() < 1.0 && left_gap > 100.0,
            "centered tabbed line must center symetrically in [50..450]: x0={x0}, x1={x1}"
        );
        assert_eq!(line0.tab_leaders.len(), 1);
        let tl = &line0.tab_leaders[0];
        assert!(
            tl.rect.x0 > x0 && tl.rect.x1 <= line0.runs.last().unwrap().x_pt + 0.5,
            "tab leader must shift along with centered runs"
        );

        // 2) Right-aligned paragraph with default tab: last run aligns flush to right margin x=450.
        let BlockBox::Paragraph(p_rgt) = &blocks[1] else {
            panic!("expected p1");
        };
        let r_end = p_rgt.lines[0].runs.last().map(|r| r.x_pt + r.width_pt).unwrap();
        assert!(
            (r_end - 450.0).abs() < 1.0,
            "right-aligned tabbed line must end at right margin 450.0, got {r_end}"
        );

        // 3) Centered paragraph with anchored right tab at 6000 twips (300pt from col left = x=350): must stay at 350.
        let BlockBox::Paragraph(p_anc) = &blocks[2] else {
            panic!("expected p2");
        };
        let first_x0 = p_anc.lines[0].runs.first().unwrap().x_pt;
        let anchored_x1 = p_anc.lines[0].runs.last().map(|r| r.x_pt + r.width_pt).unwrap();
        assert!(
            (first_x0 - 50.0).abs() < 0.5 && (anchored_x1 - 350.0).abs() < 1.0,
            "anchored right tab must not be double-shifted: first_x0={first_x0}, anchored_x1={anchored_x1}"
        );
    }

    #[test]
    fn center_and_right_alignment_ignore_trailing_spaces() {
        let styles = format!(
            r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:rPr><w:rFonts w:ascii="Arial" w:hAnsi="Arial"/><w:sz w:val="22"/></w:rPr></w:style></w:styles>"#
        );
        let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
        let doc = format!(
            r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p><w:pPr><w:jc w:val="center"/></w:pPr><w:r><w:t>Hello</w:t></w:r></w:p>
                <w:p><w:pPr><w:jc w:val="center"/></w:pPr><w:r><w:t xml:space="preserve">Hello                    </w:t></w:r></w:p>
                <w:p><w:pPr><w:jc w:val="right"/></w:pPr><w:r><w:t>End</w:t></w:r></w:p>
                <w:p><w:pPr><w:jc w:val="right"/></w:pPr><w:r><w:t xml:space="preserve">End          </w:t></w:r></w:p>
                <w:sectPr><w:pgSz w:w="10000" w:h="14000"/><w:pgMar w:top="1000" w:right="1000" w:bottom="1000" w:left="1000"/></w:sectPr>
            </w:body></w:document>"#
        );
        let pkg = crate::tests::build_test_pkg(&doc, &styles, &settings, None, None);
        let measurer = bundled_measurer();
        let layout = layout_document_full(&pkg, &measurer, None, &LayoutOptions::default())
            .expect("trailing spaces layout");

        let blocks = &layout.pages[0].columns[0].blocks;
        let x0_of = |idx: usize| -> f64 {
            let BlockBox::Paragraph(p) = &blocks[idx] else {
                panic!("expected para {idx}");
            };
            p.lines[0].runs[0].x_pt
        };
        assert!(
            (x0_of(0) - x0_of(1)).abs() < 0.5,
            "centered line with trailing spaces shifted: {} vs {}",
            x0_of(0),
            x0_of(1)
        );
        assert!(
            (x0_of(2) - x0_of(3)).abs() < 0.5,
            "right line with trailing spaces shifted: {} vs {}",
            x0_of(2),
            x0_of(3)
        );
    }

    #[test]
    fn hanging_indent_provides_automatic_left_tab_stop_unless_no_tab_hang_ind_is_set() {
        let styles = format!(
            r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:rPr><w:rFonts w:ascii="Arial" w:hAnsi="Arial"/><w:sz w:val="18"/></w:rPr></w:style></w:styles>"#
        );
        // Page width 7588 twips = 379.4pt, margins 1000 twips = 50pt => col [50..329.4] (width 279.4pt).
        let doc = format!(
            r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p>
                    <w:pPr><w:tabs><w:tab w:val="right" w:pos="9214"/></w:tabs><w:ind w:left="370" w:hanging="301"/></w:pPr>
                    <w:r><w:tab/><w:t>Anzahl</w:t><w:tab/><w:t>12</w:t></w:r>
                </w:p>
                <w:p>
                    <w:pPr><w:tabs><w:tab w:val="left" w:pos="500"/><w:tab w:val="right" w:pos="9214"/></w:tabs><w:ind w:left="720" w:hanging="360"/></w:pPr>
                    <w:r><w:tab/><w:t>CustomFirst</w:t></w:r>
                </w:p>
                <w:sectPr><w:pgSz w:w="7588" w:h="14000"/><w:pgMar w:top="1000" w:right="1000" w:bottom="1000" w:left="1000"/></w:sectPr>
            </w:body></w:document>"#
        );
        let default_settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
        let no_hang_settings = format!(
            r#"<w:settings xmlns:w="{WML_NS}"><w:compat><w:noTabHangInd/></w:compat></w:settings>"#
        );
        let measurer = bundled_measurer();

        let pkg_def = crate::tests::build_test_pkg(&doc, &styles, &default_settings, None, None);
        let lay_def = layout_document_full(&pkg_def, &measurer, None, &LayoutOptions::default())
            .expect("hanging auto tab layout");
        let BlockBox::Paragraph(p0) = &lay_def.pages[0].columns[0].blocks[0] else {
            panic!("expected p0");
        };
        assert_eq!(p0.lines.len(), 1);
        let first_x0 = p0.lines[0].runs[0].x_pt;
        let second_x1 = p0.lines[0].runs[1].x_pt + p0.lines[0].runs[1].width_pt;
        // First tab lands at margin (50pt) + left indent (370 twips = 18.5pt) = 68.5pt.
        assert!(
            (first_x0 - 68.5).abs() < 0.5,
            "first tab must land at hanging left indent 68.5pt, got {first_x0}"
        );
        // Second tab reaches clamped right tab at col right edge (50 + 279.4 = 329.4pt).
        assert!(
            (second_x1 - 329.4).abs() < 1.0,
            "second tab must land flush at right edge 329.4pt, got {second_x1}"
        );

        let BlockBox::Paragraph(p1) = &lay_def.pages[0].columns[0].blocks[1] else {
            panic!("expected p1");
        };
        // Custom tab at 500 twips (25pt, after line-0 start 18pt) precedes hanging indent (36pt), so it wins: 50 + 25 = 75pt.
        assert!(
            (p1.lines[0].runs[0].x_pt - 75.0).abs() < 0.5,
            "earlier custom tab at 75pt must override hanging indent, got {}",
            p1.lines[0].runs[0].x_pt
        );

        let pkg_no = crate::tests::build_test_pkg(&doc, &styles, &no_hang_settings, None, None);
        let lay_no = layout_document_full(&pkg_no, &measurer, None, &LayoutOptions::default())
            .expect("noTabHangInd layout");
        let BlockBox::Paragraph(p0_no) = &lay_no.pages[0].columns[0].blocks[0] else {
            panic!("expected p0 with noTabHangInd");
        };
        // With noTabHangInd, the first tab jumps directly to the right tab stop, overflowing "12" to line 2 or pushing right.
        assert!(
            p0_no.lines[0].runs[0].x_pt > 250.0,
            "noTabHangInd must skip hanging indent stop and jump to right tab stop, got {}",
            p0_no.lines[0].runs[0].x_pt
        );
    }

    #[test]
    fn tab_wraps_with_overflowing_first_unbreakable_word_onto_next_line() {
        let styles = format!(
            r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:rPr><w:rFonts w:ascii="Arial" w:hAnsi="Arial"/><w:sz w:val="22"/></w:rPr></w:style></w:styles>"#
        );
        let settings =
            format!(r#"<w:settings xmlns:w="{WML_NS}"><w:defaultTabStop w:val="709"/></w:settings>"#);
        // Content width = 10000 - 2000 = 8000 twips = 400pt (x=50..450). Custom left tab at 4111 twips = 205.55pt.
        let doc = format!(
            r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p>
                    <w:pPr><w:tabs><w:tab w:val="left" w:pos="4111"/></w:tabs><w:ind w:left="360" w:hanging="360"/></w:pPr>
                    <w:r><w:t>Abschlussdokumente, Pruefungsbescheide, alpha </w:t><w:tab/><w:t>Studienabschlussbescheinigungen</w:t></w:r>
                </w:p>
                <w:p>
                    <w:pPr><w:tabs><w:tab w:val="left" w:pos="4111"/></w:tabs></w:pPr>
                    <w:r><w:t>Short </w:t><w:tab/><w:t>Fits</w:t></w:r>
                </w:p>
                <w:p>
                    <w:r><w:tab/><w:t>SupercalifragilisticexpialidociousSupercalifragilisticexpialidociousSupercalifragilisticexpialidocious</w:t></w:r>
                </w:p>
                <w:sectPr><w:pgSz w:w="10000" w:h="14000"/><w:pgMar w:top="1000" w:right="1000" w:bottom="1000" w:left="1000"/></w:sectPr>
            </w:body></w:document>"#
        );
        let pkg = crate::tests::build_test_pkg(&doc, &styles, &settings, None, None);
        let measurer = bundled_measurer();
        let layout = layout_document_full(&pkg, &measurer, None, &LayoutOptions::default())
            .expect("tab word wrap layout");

        let blocks = &layout.pages[0].columns[0].blocks;
        // 1) Tab + overflowing unbreakable word wraps together to line 2 and aligns at custom tab stop (50 + 205.55 = 255.55pt).
        let BlockBox::Paragraph(p0) = &blocks[0] else {
            panic!("expected p0");
        };
        assert_eq!(p0.lines.len(), 2, "tab + overflowing word must wrap to line 2");
        assert_eq!(p0.lines[1].runs.len(), 1);
        assert!(
            (p0.lines[1].runs[0].x_pt - 255.55).abs() < 1.0,
            "wrapped tab must align word at 255.55pt, got {}",
            p0.lines[1].runs[0].x_pt
        );

        // 2) Tab + fitting word remains on line 1.
        let BlockBox::Paragraph(p1) = &blocks[1] else {
            panic!("expected p1");
        };
        assert_eq!(p1.lines.len(), 1);
        assert!((p1.lines[0].runs[1].x_pt - 255.55).abs() < 1.0);

        // 3) Leading tab + overlong unbreakable word terminates cleanly via emergency break.
        let BlockBox::Paragraph(p2) = &blocks[2] else {
            panic!("expected p2");
        };
        assert!(p2.lines.len() >= 2);
    }

    #[test]
    fn next_column_break_starts_new_page_when_column_or_page_geometry_changes() {
        let styles = format!(
            r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:rPr><w:rFonts w:ascii="Arial" w:hAnsi="Arial"/><w:sz w:val="22"/></w:rPr></w:style></w:styles>"#
        );
        let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
        let doc = format!(
            r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p><w:r><w:t>Two-col first paragraph</w:t></w:r></w:p>
                <w:p><w:pPr><w:sectPr><w:type w:val="continuous"/><w:pgSz w:w="12000" w:h="16000"/><w:pgMar w:top="1000" w:right="1000" w:bottom="1000" w:left="1000"/><w:cols w:num="2" w:space="400"/></w:sectPr></w:pPr></w:p>
                <w:p><w:pPr><w:jc w:val="center"/></w:pPr><w:r><w:t>Centered OneCol Heading</w:t></w:r></w:p>
                <w:p><w:pPr><w:sectPr><w:type w:val="nextColumn"/><w:pgSz w:w="12000" w:h="16000"/><w:pgMar w:top="1000" w:right="1000" w:bottom="1000" w:left="1000"/></w:sectPr></w:pPr></w:p>
                <w:p><w:r><w:t>Landscape SameColCount</w:t></w:r></w:p>
                <w:sectPr><w:type w:val="nextColumn"/><w:pgSz w:w="16000" w:h="12000" w:orient="landscape"/><w:pgMar w:top="1000" w:right="1000" w:bottom="1000" w:left="1000"/></w:sectPr>
            </w:body></w:document>"#
        );
        let pkg = crate::tests::build_test_pkg(&doc, &styles, &settings, None, None);
        let measurer = bundled_measurer();
        let layout = layout_document_full(&pkg, &measurer, None, &LayoutOptions::default())
            .expect("nextColumn geometry change layout");

        // Page 0: 2-col section; Page 1: 1-col nextColumn section (starts new page instead of column 2);
        // Page 2: landscape nextColumn section with different page size.
        assert_eq!(layout.pages.len(), 3);
        assert_eq!(layout.pages[1].columns.len(), 1);
        let BlockBox::Paragraph(heading) = &layout.pages[1].columns[0].blocks[0] else {
            panic!("expected centered heading on page 1");
        };
        let run = &heading.lines[0].runs[0];
        let center_x = run.x_pt + run.width_pt * 0.5;
        // Full 1-col width is 12000 twips = 600pt => center is 300.0pt.
        assert!(
            (center_x - 300.0).abs() < 1.5,
            "1-col nextColumn heading must center on full page (300pt), got {center_x}"
        );
        assert!(layout.pages[2].width_pt > layout.pages[2].height_pt);

        // Matching 2-col -> 2-col nextColumn advances into column 2 on the same page.
        let same_geom_doc = format!(
            r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p><w:r><w:t>Left Col Text</w:t></w:r></w:p>
                <w:p><w:pPr><w:sectPr><w:type w:val="nextColumn"/><w:pgSz w:w="12000" w:h="16000"/><w:pgMar w:top="1000" w:right="1000" w:bottom="1000" w:left="1000"/><w:cols w:num="2" w:space="400"/></w:sectPr></w:pPr></w:p>
                <w:p><w:r><w:t>Right Col Text</w:t></w:r></w:p>
                <w:sectPr><w:type w:val="nextColumn"/><w:pgSz w:w="12000" w:h="16000"/><w:pgMar w:top="1000" w:right="1000" w:bottom="1000" w:left="1000"/><w:cols w:num="2" w:space="400"/></w:sectPr>
            </w:body></w:document>"#
        );
        let pkg2 = crate::tests::build_test_pkg(&same_geom_doc, &styles, &settings, None, None);
        let lay2 = layout_document_full(&pkg2, &measurer, None, &LayoutOptions::default())
            .expect("matching nextColumn layout");
        assert_eq!(lay2.pages.len(), 1);
        assert_eq!(lay2.pages[0].columns.len(), 2);
        assert!(!lay2.pages[0].columns[0].blocks.is_empty());
        assert!(!lay2.pages[0].columns[1].blocks.is_empty());
    }

    #[test]
    fn tab_followed_by_leading_space_stays_on_line_while_word_wraps() {
        let styles = format!(
            r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:rPr><w:rFonts w:ascii="Arial" w:hAnsi="Arial"/><w:sz w:val="22"/></w:rPr></w:style></w:styles>"#
        );
        let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"><w:defaultTabStop w:val="720"/></w:settings>"#);
        // Content width = 6000 - 2000 = 4000 twips = 200pt (x=50..250). Custom tab at 3800 twips = 190pt fits on line 1.
        let doc = format!(
            r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p>
                    <w:pPr><w:tabs><w:tab w:val="left" w:pos="3800"/></w:tabs></w:pPr>
                    <w:r><w:t>Prefix text </w:t><w:tab/><w:t xml:space="preserve"> LongFollowingWord</w:t></w:r>
                </w:p>
                <w:sectPr><w:pgSz w:w="6000" w:h="14000"/><w:pgMar w:top="1000" w:right="1000" w:bottom="1000" w:left="1000"/></w:sectPr>
            </w:body></w:document>"#
        );
        let pkg = crate::tests::build_test_pkg(&doc, &styles, &settings, None, None);
        let measurer = bundled_measurer();
        let layout =
            layout_document_full(&pkg, &measurer, None, &LayoutOptions::default()).expect("tab leading space");
        let BlockBox::Paragraph(p) = &layout.pages[0].columns[0].blocks[0] else {
            panic!("expected paragraph");
        };
        assert_eq!(p.lines.len(), 2, "expected 2 lines, got {}", p.lines.len());
        assert!(
            (p.lines[1].runs[0].x_pt - 50.0).abs() < 1.0,
            "wrapped word after tab+space must start at left margin 50pt (not tab stop), got {}",
            p.lines[1].runs[0].x_pt
        );
    }

    #[test]
    fn attr_twips_f64_parses_decimal_and_signed_twips() {
        let styles = format!(
            r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:rPr><w:sz w:val="20"/></w:rPr></w:style></w:styles>"#
        );
        let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
        let doc = format!(
            r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:tbl>
                    <w:tblPr>
                        <w:tblpPr w:horzAnchor="page" w:vertAnchor="page" w:tblpX="108.0" w:tblpY="0.0"/>
                        <w:tblW w:w="4320.0" w:type="dxa"/>
                    </w:tblPr>
                    <w:tblGrid><w:gridCol w:w="2160.0"/><w:gridCol w:w="2160.0"/></w:tblGrid>
                    <w:tr>
                        <w:trPr><w:trHeight w:val="720.0" w:hRule="exact"/></w:trPr>
                        <w:tc><w:p><w:r><w:t>A</w:t></w:r></w:p></w:tc>
                        <w:tc><w:p><w:r><w:t>B</w:t></w:r></w:p></w:tc>
                    </w:tr>
                </w:tbl>
                <w:sectPr><w:pgSz w:w="10000" w:h="14000"/><w:pgMar w:top="1000" w:right="1000" w:bottom="1000" w:left="1000"/></w:sectPr>
            </w:body></w:document>"#
        );
        let pkg = crate::tests::build_test_pkg(&doc, &styles, &settings, None, None);
        let body = &pkg.main_part().root;
        let tbl = find_wml_child(find_wml_child(body, "body").expect("body"), "tbl").expect("tbl");
        let tbl_pr = find_wml_child(tbl, "tblPr").expect("tblPr");
        let tblp_pr = find_wml_child(tbl_pr, "tblpPr").expect("tblpPr");
        assert!((super::attr_twips_f64(tblp_pr, "tblpX").expect("108.0") - 5.4).abs() < 1e-6);
        assert_eq!(super::attr_twips_f64(tblp_pr, "tblpY"), Some(0.0));
        let grid = find_wml_child(tbl, "tblGrid").expect("tblGrid");
        let col = find_wml_child(grid, "gridCol").expect("gridCol");
        assert!((super::attr_twips_f64(col, "w").expect("2160.0") - 108.0).abs() < 1e-6);

        let measurer = bundled_measurer();
        let layout = layout_document_full(&pkg, &measurer, None, &LayoutOptions::default())
            .expect("decimal twips layout");
        let BlockBox::Table(t) = &layout.pages[0].columns[0].blocks[0] else {
            panic!("expected table");
        };
        assert!((t.rect.x0 - 5.4).abs() < 0.5);
        assert!((t.rect.height() - 36.0).abs() < 0.5);
    }

    #[test]
    fn odd_page_break_checks_physical_page_parity_across_pg_num_restart() {
        let styles = format!(
            r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:rPr><w:sz w:val="20"/></w:rPr></w:style></w:styles>"#
        );
        let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"><w:mirrorMargins/></w:settings>"#);
        let doc1 = format!(
            r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p><w:pPr><w:sectPr><w:type w:val="oddPage"/><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1077" w:bottom="1440" w:left="2160"/><w:pgNumType w:fmt="upperRoman"/></w:sectPr></w:pPr><w:r><w:t>Sec 1 odd</w:t></w:r></w:p>
                <w:p><w:pPr><w:sectPr><w:type w:val="oddPage"/><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1077" w:bottom="1440" w:left="2160"/><w:pgNumType w:start="1"/></w:sectPr></w:pPr><w:r><w:t>Sec 2 restart 1</w:t></w:r></w:p>
                <w:p><w:r><w:t>Sec 3 odd no restart</w:t></w:r></w:p>
                <w:sectPr><w:type w:val="oddPage"/><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1077" w:bottom="1440" w:left="2160"/></w:sectPr>
            </w:body></w:document>"#
        );
        let pkg1 = crate::tests::build_test_pkg(&doc1, &styles, &settings, None, None);
        let measurer = bundled_measurer();
        let lay1 = layout_document_full(&pkg1, &measurer, None, &LayoutOptions::default())
            .expect("oddPage restart layout");
        assert_eq!(lay1.pages.len(), 5, "expected 5 pages with fillers");
        assert!(!lay1.pages[0].is_blank_filler);
        assert!(lay1.pages[1].is_blank_filler);
        assert!(!lay1.pages[2].is_blank_filler);
        assert_eq!(lay1.pages[2].display_page_number, 1);
        assert!((lay1.pages[2].columns[0].rect.x0 - 108.0).abs() < 0.5);
        assert!(lay1.pages[3].is_blank_filler);
        assert!(!lay1.pages[4].is_blank_filler);
        assert_eq!(lay1.pages[4].display_page_number, 3);

        // Two-page Sec 1 ends on physical page 2 (even), so oddPage + w:start="1" must NOT insert a blank filler.
        let doc2 = format!(
            r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p><w:r><w:t>Sec 1 p1</w:t><w:br w:type="page"/><w:t>Sec 1 p2</w:t></w:r></w:p>
                <w:p><w:pPr><w:sectPr><w:type w:val="oddPage"/><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1077" w:bottom="1440" w:left="2160"/></w:sectPr></w:pPr></w:p>
                <w:p><w:r><w:t>Sec 2 restart 1 on p3</w:t></w:r></w:p>
                <w:sectPr><w:type w:val="oddPage"/><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1077" w:bottom="1440" w:left="2160"/><w:pgNumType w:start="1"/></w:sectPr>
            </w:body></w:document>"#
        );
        let pkg2 = crate::tests::build_test_pkg(&doc2, &styles, &settings, None, None);
        let lay2 = layout_document_full(&pkg2, &measurer, None, &LayoutOptions::default())
            .expect("even-ending oddPage layout");
        assert_eq!(lay2.pages.len(), 3, "no filler after 2-page Sec 1");
        assert!(!lay2.pages[2].is_blank_filler);
        assert_eq!(lay2.pages[2].display_page_number, 1);
    }

    #[test]
    fn empty_num_fmt_none_marker_does_not_emit_phantom_suffix_tab() {
        let styles = format!(
            r#"<w:styles xmlns:w="{WML_NS}">
                <w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:rPr><w:rFonts w:ascii="Times New Roman" w:hAnsi="Times New Roman"/><w:sz w:val="24"/></w:rPr></w:style>
                <w:style w:type="paragraph" w:styleId="ListPara"><w:basedOn w:val="Normal"/><w:pPr><w:ind w:left="720"/></w:pPr></w:style>
            </w:styles>"#
        );
        let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"><w:defaultTabStop w:val="708"/></w:settings>"#);
        let numbering = format!(
            r#"<w:numbering xmlns:w="{WML_NS}">
                <w:abstractNum w:abstractNumId="1">
                    <w:lvl w:ilvl="0">
                        <w:start w:val="1"/>
                        <w:numFmt w:val="none"/>
                        <w:lvlText w:val="%1"/>
                        <w:pPr><w:tabs><w:tab w:val="num" w:pos="0"/></w:tabs><w:ind w:left="0" w:firstLine="0"/></w:pPr>
                    </w:lvl>
                </w:abstractNum>
                <w:num w:numId="1"><w:abstractNumId w:val="1"/></w:num>
            </w:numbering>"#
        );
        let doc = format!(
            r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p>
                    <w:pPr><w:pStyle w:val="ListPara"/><w:numPr><w:ilvl w:val="0"/><w:numId w:val="1"/></w:numPr></w:pPr>
                    <w:r><w:tab/><w:tab/><w:t>Hello</w:t></w:r>
                </w:p>
                <w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
            </w:body></w:document>"#
        );
        let pkg = crate::tests::build_test_pkg(&doc, &styles, &settings, None, Some(&numbering));
        let measurer = bundled_measurer();
        let layout = layout_document_full(&pkg, &measurer, None, &LayoutOptions::default())
            .expect("empty marker tab layout");
        let BlockBox::Paragraph(p) = &layout.pages[0].columns[0].blocks[0] else {
            panic!("expected paragraph");
        };
        let hello_run = p.lines[0]
            .runs
            .iter()
            .find(|r| r.kind == crate::PositionedRunKind::Text)
            .expect("Hello text run");
        // Margin 72.0pt + level indent left=0 + two default tab stops (2 * 35.4pt = 70.8pt) = 142.8pt.
        assert!(
            (hello_run.x_pt - 142.8).abs() < 0.5,
            "empty numFmt=none marker must not add phantom suffix tab: expected 142.8pt, got {}",
            hello_run.x_pt
        );
    }

    #[test]
    fn bidi_paragraph_applies_left_and_first_line_indents_from_right_edge() {
        let styles = format!(
            r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:rPr><w:sz w:val="24"/></w:rPr></w:style></w:styles>"#
        );
        let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
        // A4 width 11906 dxa = 595.3pt, margins 1440 dxa = 72pt => content [72.0, 523.3].
        // <w:bidi/> with w:left="6480" (324pt) and w:firstLine="720" (36pt) => right edge = 523.3 - 360.0 = 163.3pt.
        let doc = format!(
            r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p>
                    <w:pPr><w:bidi/><w:ind w:left="6480" w:firstLine="720"/></w:pPr>
                    <w:r><w:rPr><w:rtl/></w:rPr><w:t>مرحبا</w:t></w:r>
                </w:p>
                <w:sectPr><w:pgSz w:w="11906" w:h="16838"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
            </w:body></w:document>"#
        );
        let pkg = crate::tests::build_test_pkg(&doc, &styles, &settings, None, None);
        let measurer = bundled_measurer();
        let layout = layout_document_full(&pkg, &measurer, None, &LayoutOptions::default())
            .expect("bidi indent layout");
        let BlockBox::Paragraph(p) = &layout.pages[0].columns[0].blocks[0] else {
            panic!("expected paragraph");
        };
        let rtl_run = p.lines[0]
            .runs
            .iter()
            .find(|r| r.kind == crate::PositionedRunKind::Text)
            .expect("rtl text run");
        let right_edge = rtl_run.x_pt + rtl_run.width_pt;
        assert!(
            (right_edge - 163.3).abs() < 1.0,
            "RTL w:left+w:firstLine indent must offset from right margin (163.3pt), got right_edge={right_edge}"
        );
    }

    #[test]
    fn bidi_paragraph_preserves_logical_leading_spaces_from_right_edge() {
        let styles = format!(
            r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:rPr><w:sz w:val="24"/></w:rPr></w:style></w:styles>"#
        );
        let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
        let spaces = "                    ";
        let doc = format!(
            r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p>
                    <w:pPr><w:bidi/></w:pPr>
                    <w:r><w:rPr><w:rtl/></w:rPr><w:t>مرحبا</w:t></w:r>
                </w:p>
                <w:p>
                    <w:pPr><w:bidi/></w:pPr>
                    <w:r><w:rPr><w:rtl/></w:rPr><w:t xml:space="preserve">{spaces}</w:t></w:r>
                    <w:r><w:rPr><w:rtl/></w:rPr><w:t>مرحبا</w:t></w:r>
                </w:p>
                <w:p>
                    <w:pPr><w:bidi/><w:jc w:val="both"/></w:pPr>
                    <w:r><w:rPr><w:rtl/></w:rPr><w:t xml:space="preserve">{spaces}</w:t></w:r>
                    <w:r><w:rPr><w:rtl/></w:rPr><w:t>مرحبا</w:t></w:r>
                </w:p>
                <w:sectPr><w:pgSz w:w="11906" w:h="16838"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
            </w:body></w:document>"#
        );
        let pkg = crate::tests::build_test_pkg(&doc, &styles, &settings, None, None);
        let measurer = bundled_measurer();
        let layout = layout_document_full(&pkg, &measurer, None, &LayoutOptions::default())
            .expect("bidi leading spaces layout");
        let col_right = layout.pages[0].columns[0].rect.x1;
        let non_space_x = |para_idx: usize| -> (f64, f64, f64) {
            let BlockBox::Paragraph(p) = &layout.pages[0].columns[0].blocks[para_idx] else {
                panic!("expected paragraph {para_idx}");
            };
            let line = &p.lines[0];
            let mut min_word_x = f64::INFINITY;
            let mut max_word_x = f64::NEG_INFINITY;
            let mut line_max_x = f64::NEG_INFINITY;
            for r in line.runs.iter().filter(|r| r.kind == crate::PositionedRunKind::Text) {
                line_max_x = line_max_x.max(r.x_pt + r.width_pt);
                if r.utf16_len == 5 {
                    min_word_x = min_word_x.min(r.x_pt);
                    max_word_x = max_word_x.max(r.x_pt + r.width_pt);
                }
            }
            (min_word_x, max_word_x, line_max_x)
        };

        let (p0_min, p0_max, _) = non_space_x(0);
        assert!(
            (p0_max - col_right).abs() < 1.0,
            "baseline RTL word should flush right to {col_right}, got {p0_max}"
        );

        for (idx, label) in [(1usize, "default RTL"), (2usize, "bidi both last line")] {
            let (pi_min, pi_max, pi_line_max) = non_space_x(idx);
            assert!(
                (pi_line_max - col_right).abs() < 1.0,
                "{label}: leading space run must anchor near right margin {col_right}, got {pi_line_max}"
            );
            let shift = p0_min - pi_min;
            assert!(
                shift >= 30.0 && (p0_max - pi_max) >= 30.0,
                "{label}: logical leading spaces must push word left >=30pt (got shift={shift}, p0_min={p0_min}, pi_min={pi_min}, p0_max={p0_max}, pi_max={pi_max})"
            );
        }
    }

    #[test]
    fn bidi_paragraph_trims_logical_trailing_spaces_for_center_and_left_alignment() {
        let styles = format!(
            r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:rPr><w:sz w:val="24"/></w:rPr></w:style></w:styles>"#
        );
        let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
        let spaces = "                    ";
        let doc = format!(
            r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p>
                    <w:pPr><w:bidi/><w:jc w:val="center"/></w:pPr>
                    <w:r><w:rPr><w:rtl/></w:rPr><w:t>مرحبا</w:t></w:r>
                </w:p>
                <w:p>
                    <w:pPr><w:bidi/><w:jc w:val="center"/></w:pPr>
                    <w:r><w:rPr><w:rtl/></w:rPr><w:t>مرحبا</w:t></w:r>
                    <w:r><w:rPr><w:rtl/></w:rPr><w:t xml:space="preserve">{spaces}</w:t></w:r>
                </w:p>
                <w:p>
                    <w:pPr><w:bidi/><w:jc w:val="right"/></w:pPr>
                    <w:r><w:rPr><w:rtl/></w:rPr><w:t>مرحبا</w:t></w:r>
                </w:p>
                <w:p>
                    <w:pPr><w:bidi/><w:jc w:val="right"/></w:pPr>
                    <w:r><w:rPr><w:rtl/></w:rPr><w:t>مرحبا</w:t></w:r>
                    <w:r><w:rPr><w:rtl/></w:rPr><w:t xml:space="preserve">{spaces}</w:t></w:r>
                </w:p>
                <w:sectPr><w:pgSz w:w="11906" w:h="16838"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
            </w:body></w:document>"#
        );
        let pkg = crate::tests::build_test_pkg(&doc, &styles, &settings, None, None);
        let measurer = bundled_measurer();
        let layout = layout_document_full(&pkg, &measurer, None, &LayoutOptions::default())
            .expect("bidi trailing spaces layout");
        let col_left = layout.pages[0].columns[0].rect.x0;
        let word_x0 = |para_idx: usize| -> f64 {
            let BlockBox::Paragraph(p) = &layout.pages[0].columns[0].blocks[para_idx] else {
                panic!("expected paragraph {para_idx}");
            };
            p.lines[0]
                .runs
                .iter()
                .filter(|r| {
                    r.kind == crate::PositionedRunKind::Text && r.utf16_len == 5
                })
                .map(|r| r.x_pt)
                .reduce(f64::min)
                .expect("non-space rtl word run")
        };

        let c0 = word_x0(0);
        let c1 = word_x0(1);
        assert!(
            (c0 - c1).abs() < 1.0,
            "centered RTL must trim logical trailing spaces on visual left: c0={c0}, c1={c1}"
        );

        let l0 = word_x0(2);
        let l1 = word_x0(3);
        assert!(
            (l0 - col_left).abs() < 1.0 && (l1 - col_left).abs() < 1.0,
            "visual-left RTL must trim logical trailing spaces on visual left: col_left={col_left}, l0={l0}, l1={l1}"
        );
    }

    #[test]
    fn cjk_balance_single_byte_double_byte_width_does_not_double_add_east_asian_space() {
        let styles = format!(
            r#"<w:styles xmlns:w="{WML_NS}">
                <w:style w:type="paragraph" w:default="1" w:styleId="Normal">
                    <w:rPr>
                        <w:rFonts w:ascii="Times New Roman" w:hAnsi="Times New Roman" w:eastAsia="宋体"/>
                        <w:sz w:val="28"/>
                    </w:rPr>
                </w:style>
            </w:styles>"#
        );
        let settings = format!(
            r#"<w:settings xmlns:w="{WML_NS}"><w:compat><w:balanceSingleByteDoubleByteWidth/></w:compat></w:settings>"#
        );
        let spaces = "              "; // 14 ASCII spaces * 7.0pt (0.5em @ 14pt) = 98.0pt
        let doc = format!(
            r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p><w:r><w:t xml:space="preserve">{spaces}方式查阅</w:t></w:r></w:p>
                <w:p><w:r><w:t xml:space="preserve">{spaces}</w:t></w:r><w:r><w:t>方式查阅</w:t></w:r></w:p>
                <w:p><w:r><w:t xml:space="preserve">{spaces}方式查阅甲方有关的会计账目及财务凭证记录明细清单</w:t></w:r></w:p>
                <w:sectPr><w:pgSz w:w="11906" w:h="16838"/><w:pgMar w:top="1200" w:right="1460" w:bottom="1200" w:left="1600"/></w:sectPr>
            </w:body></w:document>"#
        );
        let pkg = crate::tests::build_test_pkg(&doc, &styles, &settings, None, None);
        let measurer = bundled_measurer();
        let layout = layout_document_full(&pkg, &measurer, None, &LayoutOptions::default())
            .expect("cjk balanced space layout");
        let col_left = layout.pages[0].columns[0].rect.x0;

        let first_cjk_x = |para_idx: usize| -> f64 {
            let BlockBox::Paragraph(p) = &layout.pages[0].columns[0].blocks[para_idx] else {
                panic!("expected paragraph {para_idx}");
            };
            let line = &p.lines[0];
            for r in line
                .runs
                .iter()
                .filter(|r| r.kind == crate::PositionedRunKind::Text)
            {
                if r.utf16_len == 18
                    && let Some(g) = r.glyphs.get(14)
                {
                    return f64::from(g.x_pt);
                }
                if r.utf16_len == 4
                    && let Some(g) = r.glyphs.first()
                {
                    return f64::from(g.x_pt);
                }
            }
            panic!("missing CJK glyph in para {para_idx}");
        };

        let x0 = first_cjk_x(0);
        let x1 = first_cjk_x(1);
        let offset0 = x0 - col_left;
        let offset1 = x1 - col_left;
        assert!(
            (offset0 - 98.0).abs() < 1.5,
            "single-run CJK balanced spaces must equal 14 * 7.0pt = 98.0pt, got {offset0}"
        );
        assert!(
            (offset1 - 98.0).abs() < 1.5,
            "split-run CJK balanced spaces must equal 14 * 7.0pt = 98.0pt, got {offset1}"
        );
        assert!(
            (x0 - x1).abs() < 0.5,
            "single-run and split-run leading CJK spaces must match: x0={x0}, x1={x1}"
        );

        let BlockBox::Paragraph(p2) = &layout.pages[0].columns[0].blocks[2] else {
            panic!("expected paragraph 2");
        };
        let line0 = &p2.lines[0];
        let glyph_end_x = line0
            .runs
            .iter()
            .filter_map(|r| r.glyphs.last().map(|g| f64::from(g.x_pt + g.advance_pt)))
            .reduce(f64::max)
            .expect("last glyph");
        let run_end_x = line0
            .runs
            .iter()
            .map(|r| r.x_pt + r.width_pt)
            .reduce(f64::max)
            .expect("last run");
        assert!(
            (glyph_end_x - run_end_x).abs() < 0.5,
            "measured width and emitted glyph positions must stay consistent: glyph_end_x={glyph_end_x}, run_end_x={run_end_x}"
        );
    }

    #[test]
    fn bidi_kashida_last_line_aligns_right_without_stretching_letters() {
        let styles = format!(
            r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:rPr><w:sz w:val="28"/><w:szCs w:val="28"/></w:rPr></w:style></w:styles>"#
        );
        let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
        let doc = format!(
            r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p><w:pPr><w:bidi/><w:jc w:val="lowKashida"/></w:pPr><w:r><w:rPr><w:rtl/></w:rPr><w:t>مرحبا بالعالم</w:t></w:r></w:p>
                <w:p><w:pPr><w:bidi/><w:jc w:val="mediumKashida"/></w:pPr><w:r><w:rPr><w:rtl/></w:rPr><w:t>مرحبا بالعالم</w:t></w:r></w:p>
                <w:p><w:pPr><w:bidi/><w:jc w:val="highKashida"/></w:pPr><w:r><w:rPr><w:rtl/></w:rPr><w:t>مرحبا بالعالم</w:t></w:r></w:p>
                <w:sectPr><w:pgSz w:w="11906" w:h="16838"/><w:pgMar w:top="1134" w:right="1134" w:bottom="1134" w:left="1134"/></w:sectPr>
            </w:body></w:document>"#
        );
        let pkg = crate::tests::build_test_pkg(&doc, &styles, &settings, None, None);
        let measurer = bundled_measurer();
        let layout = layout_document_full(&pkg, &measurer, None, &LayoutOptions::default())
            .expect("bidi kashida layout");
        let col_right = layout.pages[0].columns[0].rect.x1;
        for (idx, label) in ["lowKashida", "mediumKashida", "highKashida"]
            .into_iter()
            .enumerate()
        {
            let BlockBox::Paragraph(p) = &layout.pages[0].columns[0].blocks[idx] else {
                panic!("expected paragraph {idx}");
            };
            let line = &p.lines[0];
            let min_x = line
                .runs
                .iter()
                .map(|r| r.x_pt)
                .reduce(f64::min)
                .expect("run");
            let max_x = line
                .runs
                .iter()
                .map(|r| r.x_pt + r.width_pt)
                .reduce(f64::max)
                .expect("run");
            assert!(
                (max_x - col_right).abs() < 1.0,
                "{label}: last line must align right to {col_right}, got {max_x}"
            );
            let span = max_x - min_x;
            assert!(
                span < 150.0,
                "{label}: last line must not stretch letters across line width (span={span})"
            );
        }
    }

    #[test]
    fn bidi_tabbed_paragraph_advances_from_right_margin_leftward() {
        let styles = format!(
            r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:rPr><w:sz w:val="28"/><w:szCs w:val="28"/></w:rPr></w:style></w:styles>"#
        );
        let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
        let doc = format!(
            r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p>
                    <w:pPr><w:bidi/><w:jc w:val="lowKashida"/></w:pPr>
                    <w:r><w:tab/></w:r>
                    <w:r><w:rPr><w:rtl/></w:rPr><w:t>قسم : العلوم</w:t></w:r>
                </w:p>
                <w:p>
                    <w:pPr><w:bidi/></w:pPr>
                    <w:r><w:rPr><w:rtl/></w:rPr><w:t>أول</w:t></w:r>
                    <w:r><w:tab/></w:r>
                    <w:r><w:rPr><w:rtl/></w:rPr><w:t>ثاني</w:t></w:r>
                </w:p>
                <w:sectPr><w:pgSz w:w="11906" w:h="16838"/><w:pgMar w:top="1134" w:right="1134" w:bottom="1134" w:left="1134"/></w:sectPr>
            </w:body></w:document>"#
        );
        let pkg = crate::tests::build_test_pkg(&doc, &styles, &settings, None, None);
        let measurer = bundled_measurer();
        let layout = layout_document_full(&pkg, &measurer, None, &LayoutOptions::default())
            .expect("bidi tabbed layout");
        let col_right = layout.pages[0].columns[0].rect.x1;

        let BlockBox::Paragraph(p0) = &layout.pages[0].columns[0].blocks[0] else {
            panic!("expected paragraph 0");
        };
        let p0_right = p0.lines[0]
            .runs
            .iter()
            .filter(|r| r.kind == crate::PositionedRunKind::Text)
            .map(|r| r.x_pt + r.width_pt)
            .reduce(f64::max)
            .expect("p0 text run");
        assert!(
            (p0_right - (col_right - 36.0)).abs() < 1.0,
            "leading RTL tab must stop at col_right - 36pt ({}), got {p0_right}",
            col_right - 36.0
        );

        let BlockBox::Paragraph(p1) = &layout.pages[0].columns[0].blocks[1] else {
            panic!("expected paragraph 1");
        };
        let text_runs: Vec<_> = p1.lines[0]
            .runs
            .iter()
            .filter(|r| r.kind == crate::PositionedRunKind::Text)
            .collect();
        assert_eq!(text_runs.len(), 2);
        let seg0 = text_runs
            .iter()
            .copied()
            .min_by_key(|r| r.utf16_start)
            .expect("seg0");
        let seg1 = text_runs
            .iter()
            .copied()
            .max_by_key(|r| r.utf16_start)
            .expect("seg1");
        assert!(
            (seg0.x_pt + seg0.width_pt - col_right).abs() < 1.0,
            "RTL first segment must flush right at {col_right}, got {}",
            seg0.x_pt + seg0.width_pt
        );
        assert!(
            seg1.x_pt + seg1.width_pt < seg0.x_pt - 1.0
                && (seg1.x_pt + seg1.width_pt - (col_right - 36.0)).abs() < 1.0,
            "RTL second tabbed segment [{}, {}] must sit at col_right - 36pt ({}) strictly left of first segment [{}, {}]",
            seg1.x_pt,
            seg1.x_pt + seg1.width_pt,
            col_right - 36.0,
            seg0.x_pt,
            seg0.x_pt + seg0.width_pt
        );
    }

    #[test]
    fn empty_paragraph_uses_mark_run_style_for_height_and_cs_lane() {
        let styles = format!(
            r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:rPr><w:sz w:val="24"/><w:szCs w:val="24"/></w:rPr></w:style></w:styles>"#
        );
        let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
        let doc = format!(
            r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p>
                    <w:pPr><w:rPr><w:sz w:val="2"/><w:szCs w:val="22"/></w:rPr></w:pPr>
                </w:p>
                <w:p>
                    <w:pPr><w:bidi/><w:rPr><w:rtl/><w:sz w:val="12"/><w:szCs w:val="36"/></w:rPr></w:pPr>
                </w:p>
                <w:p>
                    <w:pPr><w:rPr><w:sz w:val="12"/><w:szCs w:val="36"/></w:rPr></w:pPr>
                </w:p>
                <w:p/>
                <w:p>
                    <w:pPr><w:rPr><w:rFonts w:ascii="Times New Roman" w:hAnsi="Times New Roman"/><w:sz w:val="24"/></w:rPr></w:pPr>
                </w:p>
                <w:p>
                    <w:r><w:rPr><w:rFonts w:ascii="Times New Roman" w:hAnsi="Times New Roman"/><w:sz w:val="24"/></w:rPr><w:t>X</w:t></w:r>
                </w:p>
                <w:sectPr><w:pgSz w:w="11906" w:h="16838"/><w:pgMar w:top="1134" w:right="1134" w:bottom="1134" w:left="1134"/></w:sectPr>
            </w:body></w:document>"#
        );
        let pkg = crate::tests::build_test_pkg(&doc, &styles, &settings, None, None);
        let measurer = bundled_measurer();
        let layout = layout_document_full(&pkg, &measurer, None, &LayoutOptions::default())
            .expect("empty paragraph mark style layout");
        let blocks = &layout.pages[0].columns[0].blocks;

        let BlockBox::Paragraph(p_ltr_tiny) = &blocks[0] else {
            panic!("expected paragraph 0");
        };
        let BlockBox::Paragraph(p_rtl_cs) = &blocks[1] else {
            panic!("expected paragraph 1");
        };
        let BlockBox::Paragraph(p_ltr_small) = &blocks[2] else {
            panic!("expected paragraph 2");
        };
        let BlockBox::Paragraph(p_default) = &blocks[3] else {
            panic!("expected paragraph 3");
        };
        let BlockBox::Paragraph(p_tnr_empty) = &blocks[4] else {
            panic!("expected paragraph 4");
        };
        let BlockBox::Paragraph(p_tnr_text) = &blocks[5] else {
            panic!("expected paragraph 5");
        };

        let h_ltr_tiny = p_ltr_tiny.empty_line_height_pt;
        let h_rtl_cs = p_rtl_cs.empty_line_height_pt;
        let h_ltr_small = p_ltr_small.empty_line_height_pt;
        let h_default = p_default.empty_line_height_pt;
        let h_tnr_empty = p_tnr_empty.empty_line_height_pt;
        let h_tnr_text = p_tnr_text.lines[0].rect.height();

        assert!(
            h_ltr_tiny < 3.0 && p_ltr_tiny.rect.height() < 3.0,
            "1pt LTR mark_run_style must shrink empty paragraph height, got empty={h_ltr_tiny} rect={}",
            p_ltr_tiny.rect.height()
        );
        assert!(
            h_rtl_cs > 18.0 && h_rtl_cs > h_ltr_small * 2.0,
            "18pt RTL/CS mark_run_style ({h_rtl_cs}) must outweigh 6pt LTR mark ({h_ltr_small})"
        );
        assert!(
            h_default > 12.0 && p_default.rect.height() > 12.0,
            "empty paragraph without pPr/rPr must retain 12pt default_run_style height, got empty={h_default} rect={}",
            p_default.rect.height()
        );
        assert!(
            (h_tnr_empty - h_tnr_text).abs() < 0.1,
            "empty 12pt TNR height ({h_tnr_empty}) must match non-empty line height ({h_tnr_text}) within 0.1pt"
        );
    }

    #[test]
    fn mirror_indents_swaps_left_right_on_even_pages_and_across_page_splits() {
        let styles = format!(
            r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:rPr><w:sz w:val="22"/></w:rPr></w:style></w:styles>"#
        );
        let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
        let long_mirror = "Word ".repeat(350);
        let doc = format!(
            r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p>
                    <w:pPr>
                        <w:mirrorIndents/>
                        <w:ind w:left="1440" w:right="360"/>
                        <w:pBdr><w:left w:val="single" w:sz="8" w:space="4" w:color="112233"/></w:pBdr>
                    </w:pPr>
                    <w:r><w:t>Odd page mirrored paragraph</w:t></w:r>
                </w:p>
                <w:p><w:r><w:br w:type="page"/></w:r></w:p>
                <w:p>
                    <w:pPr>
                        <w:mirrorIndents/>
                        <w:ind w:left="1440" w:right="360"/>
                        <w:pBdr><w:left w:val="single" w:sz="8" w:space="4" w:color="112233"/></w:pBdr>
                    </w:pPr>
                    <w:r><w:t>Even page mirrored paragraph</w:t></w:r>
                </w:p>
                <w:p>
                    <w:pPr><w:mirrorIndents/><w:ind w:left="1440" w:right="360"/></w:pPr>
                </w:p>
                <w:p><w:r><w:br w:type="page"/></w:r></w:p>
                <w:p>
                    <w:pPr><w:mirrorIndents/><w:ind w:left="1440" w:right="360"/></w:pPr>
                    <w:r><w:t>{long_mirror}</w:t></w:r>
                </w:p>
                <w:sectPr><w:pgSz w:w="12240" w:h="4320"/><w:pgMar w:top="720" w:right="1440" w:bottom="720" w:left="1440"/></w:sectPr>
            </w:body></w:document>"#
        );
        let pkg = crate::tests::build_test_pkg(&doc, &styles, &settings, None, None);
        let measurer = bundled_measurer();
        let layout = layout_document_full(&pkg, &measurer, None, &LayoutOptions::default())
            .expect("mirror indents layout");
        assert!(
            layout.pages.len() >= 5,
            "long_mirror must split across odd (p3) -> even (p4) -> odd (p5), got {} pages",
            layout.pages.len()
        );

        let BlockBox::Paragraph(p_odd) = &layout.pages[0].columns[0].blocks[0] else {
            panic!("expected p_odd");
        };
        let BlockBox::Paragraph(p_even) = &layout.pages[1].columns[0].blocks[0] else {
            panic!("expected p_even");
        };
        let BlockBox::Paragraph(p_even_empty) = &layout.pages[1].columns[0].blocks[1] else {
            panic!("expected p_even_empty");
        };
        let BlockBox::Paragraph(p_split_odd1) = &layout.pages[2].columns[0].blocks[0] else {
            panic!("expected p_split_odd1");
        };
        let BlockBox::Paragraph(p_split_even) = &layout.pages[3].columns[0].blocks[0] else {
            panic!("expected p_split_even");
        };
        let BlockBox::Paragraph(p_split_odd2) = &layout.pages[4].columns[0].blocks[0] else {
            panic!("expected p_split_odd2");
        };

        // Same paragraph splits across odd -> even -> odd boundaries.
        assert_eq!(p_split_odd1.paragraph_id, p_split_even.paragraph_id);
        assert_eq!(p_split_even.paragraph_id, p_split_odd2.paragraph_id);

        // Page 1 (odd): margin_left=72 + indent_left=72 = 144pt.
        assert!((p_odd.lines[0].rect.x0 - 144.0).abs() < 0.5);
        // Page 2 (even): left/right swapped -> margin_left=72 + indent_right=18 = 90pt!
        assert!((p_even.lines[0].rect.x0 - 90.0).abs() < 0.5);
        assert!((p_even_empty.empty_caret_x_pt - 90.0).abs() < 0.5);
        // Split paragraph: Page 3 (odd) x0=144pt, Page 4 (even) x0=90pt, Page 5 (odd) x0=144pt.
        assert!((p_split_odd1.lines[0].rect.x0 - 144.0).abs() < 0.5);
        assert!((p_split_even.lines[0].rect.x0 - 90.0).abs() < 0.5);
        assert!((p_split_odd2.lines[0].rect.x0 - 144.0).abs() < 0.5);
        let even_max_x1 = p_split_even
            .lines
            .iter()
            .map(|l| l.rect.x1)
            .fold(0.0_f64, f64::max);
        assert!(
            even_max_x1 <= 468.5,
            "even page swapped right indent (72pt) must keep lines <= 468pt, got {even_max_x1}"
        );
        // Paragraph border left edge follows swapped indent on even page.
        let bdr_odd = p_odd
            .borders
            .iter()
            .find(|b| b.edge == crate::BorderEdgeKind::Left)
            .expect("odd left border");
        let bdr_even = p_even
            .borders
            .iter()
            .find(|b| b.edge == crate::BorderEdgeKind::Left)
            .expect("even left border");
        assert!(bdr_even.rect.x1 < bdr_odd.rect.x1 - 40.0);

        // MultiLine composer on even page matches explicit swapped indents under MultiLine.
        let ml_text = "Alpha beta gamma delta epsilon zeta eta theta iota kappa lambda mu nu xi omicron pi rho sigma tau.";
        let ml_mirrored_doc = format!(
            r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p><w:r><w:t>Page 1</w:t></w:r></w:p>
                <w:p><w:r><w:br w:type="page"/></w:r></w:p>
                <w:p>
                    <w:pPr><w:mirrorIndents/><w:ind w:left="1440" w:right="360"/></w:pPr>
                    <w:r><w:t>{ml_text}</w:t></w:r>
                </w:p>
                <w:sectPr><w:pgSz w:w="6480" w:h="15840"/><w:pgMar w:top="720" w:right="720" w:bottom="720" w:left="720"/></w:sectPr>
            </w:body></w:document>"#
        );
        let ml_swapped_doc = format!(
            r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p><w:r><w:t>Page 1</w:t></w:r></w:p>
                <w:p><w:r><w:br w:type="page"/></w:r></w:p>
                <w:p>
                    <w:pPr><w:ind w:left="360" w:right="1440"/></w:pPr>
                    <w:r><w:t>{ml_text}</w:t></w:r>
                </w:p>
                <w:sectPr><w:pgSz w:w="6480" w:h="15840"/><w:pgMar w:top="720" w:right="720" w:bottom="720" w:left="720"/></w:sectPr>
            </w:body></w:document>"#
        );
        let ml_opts = LayoutOptions {
            paragraph_composer: Some(rocx_contracts::ParagraphComposerMode::MultiLine),
            ..LayoutOptions::default()
        };
        let ml_mirrored = layout_document_full(
            &crate::tests::build_test_pkg(&ml_mirrored_doc, &styles, &settings, None, None),
            &measurer,
            None,
            &ml_opts,
        )
        .expect("ml mirrored");
        let ml_swapped = layout_document_full(
            &crate::tests::build_test_pkg(&ml_swapped_doc, &styles, &settings, None, None),
            &measurer,
            None,
            &ml_opts,
        )
        .expect("ml swapped");
        let BlockBox::Paragraph(p_ml_m) = &ml_mirrored.pages[1].columns[0].blocks[0] else {
            panic!("p_ml_m");
        };
        let BlockBox::Paragraph(p_ml_s) = &ml_swapped.pages[1].columns[0].blocks[0] else {
            panic!("p_ml_s");
        };
        assert!(p_ml_m.lines.len() >= 3);
        let m_breaks: Vec<(u32, u32)> = p_ml_m
            .lines
            .iter()
            .map(|l| (l.utf16_start, l.utf16_end))
            .collect();
        let s_breaks: Vec<(u32, u32)> = p_ml_s
            .lines
            .iter()
            .map(|l| (l.utf16_start, l.utf16_end))
            .collect();
        assert_eq!(m_breaks, s_breaks);
        assert!((p_ml_m.lines[0].rect.x0 - 54.0).abs() < 0.5);
    }

    #[test]
    fn compat_swap_borders_facing_pages_and_suppress_sp_bf_after_pg_brk() {
        let styles = format!(
            r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:rPr><w:sz w:val="22"/></w:rPr></w:style></w:styles>"#
        );
        let doc = format!(
            r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p>
                    <w:pPr><w:pBdr><w:left w:val="single" w:sz="12" w:space="4" w:color="FF0000"/></w:pBdr></w:pPr>
                    <w:r><w:t>Odd page border</w:t></w:r>
                </w:p>
                <w:p><w:r><w:br w:type="page"/></w:r></w:p>
                <w:p>
                    <w:pPr>
                        <w:spacing w:before="480"/>
                        <w:pBdr><w:left w:val="single" w:sz="12" w:space="4" w:color="FF0000"/></w:pBdr>
                    </w:pPr>
                    <w:r><w:t>Even page after break</w:t></w:r>
                </w:p>
                <w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
            </w:body></w:document>"#
        );
        let measurer = bundled_measurer();

        // Without suppressSpBfAfterPgBrk (Legacy): space_before=24pt kept after explicit page break.
        let s_swap = format!(
            r#"<w:settings xmlns:w="{WML_NS}"><w:compat><w:swapBordersFacingPages/></w:compat></w:settings>"#
        );
        let l_swap = layout_document_full(
            &crate::tests::build_test_pkg(&doc, &styles, &s_swap, None, None),
            &measurer,
            None,
            &LayoutOptions::default(),
        )
        .expect("swap borders layout");
        let BlockBox::Paragraph(p_odd) = &l_swap.pages[0].columns[0].blocks[0] else {
            panic!("expected p_odd");
        };
        let BlockBox::Paragraph(p_even) = &l_swap.pages[1].columns[0].blocks[0] else {
            panic!("expected p_even");
        };
        assert!(p_odd.borders.iter().any(|b| b.edge == crate::BorderEdgeKind::Right));
        assert!(!p_odd.borders.iter().any(|b| b.edge == crate::BorderEdgeKind::Left));
        assert!(p_even.borders.iter().any(|b| b.edge == crate::BorderEdgeKind::Left));
        assert!((p_even.space_before_collapsed_pt - 24.0).abs() < 0.1);

        // With suppressSpBfAfterPgBrk: space_before is suppressed after explicit page break.
        let s_supp = format!(
            r#"<w:settings xmlns:w="{WML_NS}"><w:compat><w:suppressSpBfAfterPgBrk/></w:compat></w:settings>"#
        );
        let l_supp = layout_document_full(
            &crate::tests::build_test_pkg(&doc, &styles, &s_supp, None, None),
            &measurer,
            None,
            &LayoutOptions::default(),
        )
        .expect("suppress sp_bf layout");
        let BlockBox::Paragraph(p_even_supp) = &l_supp.pages[1].columns[0].blocks[0] else {
            panic!("expected p_even_supp");
        };
        assert!((p_even_supp.space_before_collapsed_pt - 0.0).abs() < 0.01);
    }

    #[test]
    fn compat_spacing_flags_space_for_ul_no_leading_wp6_top_and_bottom() {
        let styles = format!(
            r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:rPr><w:sz w:val="24"/></w:rPr></w:style></w:styles>"#
        );
        let ul_doc = format!(
            r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p><w:r><w:rPr><w:u w:val="single"/></w:rPr><w:t>Underlined line</w:t></w:r></w:p>
                <w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
            </w:body></w:document>"#
        );
        let measurer = bundled_measurer();
        let l_base = layout_document_full(
            &crate::tests::build_test_pkg(
                &ul_doc,
                &styles,
                &format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#),
                None,
                None,
            ),
            &measurer,
            None,
            &LayoutOptions::default(),
        )
        .expect("base ul");
        let l_ul = layout_document_full(
            &crate::tests::build_test_pkg(
                &ul_doc,
                &styles,
                &format!(r#"<w:settings xmlns:w="{WML_NS}"><w:compat><w:spaceForUL/></w:compat></w:settings>"#),
                None,
                None,
            ),
            &measurer,
            None,
            &LayoutOptions::default(),
        )
        .expect("spaceForUL");
        let BlockBox::Paragraph(p_base) = &l_base.pages[0].columns[0].blocks[0] else {
            panic!("base p");
        };
        let BlockBox::Paragraph(p_ul) = &l_ul.pages[0].columns[0].blocks[0] else {
            panic!("ul p");
        };
        assert!(p_ul.lines[0].rect.height() > p_base.lines[0].rect.height() + 0.5);

        let l_wp6 = layout_document_full(
            &crate::tests::build_test_pkg(
                &ul_doc,
                &styles,
                &format!(r#"<w:settings xmlns:w="{WML_NS}"><w:compat><w:noLeading/><w:truncateFontHeightsLikeWP6/></w:compat></w:settings>"#),
                None,
                None,
            ),
            &measurer,
            None,
            &LayoutOptions::default(),
        )
        .expect("wp6");
        let BlockBox::Paragraph(p_wp6) = &l_wp6.pages[0].columns[0].blocks[0] else {
            panic!("wp6 p");
        };
        assert!(
            (p_wp6.lines[0].rect.height() - p_wp6.lines[0].rect.height().floor()).abs() < 1e-6
        );

        // suppressTopSpacing collapses exact 36pt line spacing on page top line.
        // suppressBottomSpacing keeps last line on page when exact spacing (36pt) overflows slightly.
        let top_bot_doc = format!(
            r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p><w:pPr><w:spacing w:line="720" w:lineRule="exact"/></w:pPr><w:r><w:t>Line 1</w:t></w:r></w:p>
                <w:p><w:pPr><w:spacing w:line="720" w:lineRule="exact"/></w:pPr><w:r><w:t>Line 2</w:t></w:r></w:p>
                <w:sectPr><w:pgSz w:w="6000" w:h="2000"/><w:pgMar w:top="200" w:right="400" w:bottom="280" w:left="400"/></w:sectPr>
            </w:body></w:document>"#
        );
        // Page height = 100pt, top=10pt, bottom=14pt -> avail_h = 76pt (Line1 normal=36, Line2 normal=36, both fit = 72pt).
        // Make avail_h = 62pt (bottom=560 -> 28pt, top=200 -> 10pt, height=2000 -> 100pt => avail_h=62pt):
        // Base: 36 + 36 = 72 > 62 -> 2 pages. With suppressTopSpacing + suppressBottomSpacing: both fit on 1 page!
        let tight_doc = top_bot_doc.replace(r#"w:bottom="280""#, r#"w:bottom="560""#);
        let l_tight_base = layout_document_full(
            &crate::tests::build_test_pkg(
                &tight_doc,
                &styles,
                &format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#),
                None,
                None,
            ),
            &measurer,
            None,
            &LayoutOptions::default(),
        )
        .expect("tight base");
        assert_eq!(l_tight_base.pages.len(), 2);

        let l_tight_supp = layout_document_full(
            &crate::tests::build_test_pkg(
                &tight_doc,
                &styles,
                &format!(r#"<w:settings xmlns:w="{WML_NS}"><w:compat><w:suppressTopSpacing/><w:suppressBottomSpacing/></w:compat></w:settings>"#),
                None,
                None,
            ),
            &measurer,
            None,
            &LayoutOptions::default(),
        )
        .expect("tight suppressed");
        assert_eq!(l_tight_supp.pages.len(), 1);
        let BlockBox::Paragraph(p_top) = &l_tight_supp.pages[0].columns[0].blocks[0] else {
            panic!("top p");
        };
        assert!(p_top.lines[0].rect.height() < 25.0);
    }

    #[test]
    fn compat_line_break_flags_wrap_trail_spaces_forget_tab_backslash_hangul_and_ea_rules() {
        let styles = format!(
            r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:rPr><w:sz w:val="22"/></w:rPr></w:style></w:styles>"#
        );
        let measurer = bundled_measurer();

        // 1) wrapTrailSpaces wraps overflowing trailing spaces onto line 2.
        let spaces = " ".repeat(40);
        let trail_doc = format!(
            r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p><w:r><w:t xml:space="preserve">Alpha{spaces}</w:t></w:r></w:p>
                <w:sectPr><w:pgSz w:w="2880" w:h="7200"/><w:pgMar w:top="360" w:right="360" w:bottom="360" w:left="360"/></w:sectPr>
            </w:body></w:document>"#
        );
        let l_no_wrap = layout_document_full(
            &crate::tests::build_test_pkg(
                &trail_doc,
                &styles,
                &format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#),
                None,
                None,
            ),
            &measurer,
            None,
            &LayoutOptions::default(),
        )
        .expect("no wrap trail");
        let l_wrap_trail = layout_document_full(
            &crate::tests::build_test_pkg(
                &trail_doc,
                &styles,
                &format!(r#"<w:settings xmlns:w="{WML_NS}"><w:compat><w:wrapTrailSpaces/></w:compat></w:settings>"#),
                None,
                None,
            ),
            &measurer,
            None,
            &LayoutOptions::default(),
        )
        .expect("wrap trail");
        let BlockBox::Paragraph(p_no_wt) = &l_no_wrap.pages[0].columns[0].blocks[0] else {
            panic!("p_no_wt");
        };
        let BlockBox::Paragraph(p_wt) = &l_wrap_trail.pages[0].columns[0].blocks[0] else {
            panic!("p_wt");
        };
        assert_eq!(p_no_wt.lines.len(), 1);
        assert!(p_wt.lines.len() >= 2);

        // 2) forgetLastTabAlignment aligns right-aligned paragraph with trailing tab.
        let tab_doc = format!(
            r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p>
                    <w:pPr><w:jc w:val="right"/><w:tabs><w:tab w:val="right" w:pos="2880"/></w:tabs></w:pPr>
                    <w:r><w:t>Title</w:t><w:tab/></w:r>
                </w:p>
                <w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
            </w:body></w:document>"#
        );
        let l_tab_def = layout_document_full(
            &crate::tests::build_test_pkg(
                &tab_doc,
                &styles,
                &format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#),
                None,
                None,
            ),
            &measurer,
            None,
            &LayoutOptions::default(),
        )
        .expect("tab def");
        let l_tab_forget = layout_document_full(
            &crate::tests::build_test_pkg(
                &tab_doc,
                &styles,
                &format!(r#"<w:settings xmlns:w="{WML_NS}"><w:compat><w:forgetLastTabAlignment/></w:compat></w:settings>"#),
                None,
                None,
            ),
            &measurer,
            None,
            &LayoutOptions::default(),
        )
        .expect("tab forget");
        let BlockBox::Paragraph(p_td) = &l_tab_def.pages[0].columns[0].blocks[0] else {
            panic!("p_td");
        };
        let BlockBox::Paragraph(p_tf) = &l_tab_forget.pages[0].columns[0].blocks[0] else {
            panic!("p_tf");
        };
        assert!(p_tf.lines[0].runs[0].x_pt > p_td.lines[0].runs[0].x_pt + 200.0);

        // 3) doNotLeaveBackslashAlone maps `\` to `¥` with identical UTF-16 span.
        let bs_doc = format!(
            r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p><w:r><w:t>C:\dir</w:t></w:r></w:p>
                <w:p><w:r><w:t>C:¥dir</w:t></w:r></w:p>
            </w:body></w:document>"#
        );
        let l_bs = layout_document_full(
            &crate::tests::build_test_pkg(
                &bs_doc,
                &styles,
                &format!(r#"<w:settings xmlns:w="{WML_NS}"><w:compat><w:doNotLeaveBackslashAlone/></w:compat></w:settings>"#),
                None,
                None,
            ),
            &measurer,
            None,
            &LayoutOptions::default(),
        )
        .expect("backslash yen");
        let BlockBox::Paragraph(p_bs) = &l_bs.pages[0].columns[0].blocks[0] else {
            panic!("p_bs");
        };
        let BlockBox::Paragraph(p_yen) = &l_bs.pages[0].columns[0].blocks[1] else {
            panic!("p_yen");
        };
        assert_eq!(p_bs.utf16_len, p_yen.utf16_len);
        assert!((p_bs.lines[0].runs[0].width_pt - p_yen.lines[0].runs[0].width_pt).abs() < 0.01);

        // 4) displayHangulFixedWidth + useWord97LineBreakRules + useAsianBreakRules + doNotWrapTextWithPunct.
        let hangul_doc = format!(
            r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p><w:r><w:rPr><w:sz w:val="24"/></w:rPr><w:t>가나다라마바사아자차카타파하</w:t></w:r></w:p>
                <w:sectPr><w:pgSz w:w="2160" w:h="7200"/><w:pgMar w:top="360" w:right="360" w:bottom="360" w:left="360"/></w:sectPr>
            </w:body></w:document>"#
        );
        let l_hangul_w97 = layout_document_full(
            &crate::tests::build_test_pkg(
                &hangul_doc,
                &styles,
                &format!(r#"<w:settings xmlns:w="{WML_NS}"><w:compat><w:useWord97LineBreakRules/><w:displayHangulFixedWidth/></w:compat></w:settings>"#),
                None,
                None,
            ),
            &measurer,
            None,
            &LayoutOptions::default(),
        )
        .expect("hangul w97");
        let BlockBox::Paragraph(p_hw97) = &l_hangul_w97.pages[0].columns[0].blocks[0] else {
            panic!("p_hw97");
        };
        assert!(p_hw97.lines.len() >= 2);
        assert!(
            (f64::from(p_hw97.lines[0].runs[0].glyphs[0].advance_pt) - 12.0).abs() < 0.01,
            "displayHangulFixedWidth must use 12pt (1em) advance"
        );

        let punct_doc = format!(
            r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p><w:r><w:rPr><w:sz w:val="24"/></w:rPr><w:t>Alpha Beta。NextWord</w:t></w:r></w:p>
                <w:sectPr><w:pgSz w:w="1880" w:h="7200"/><w:pgMar w:top="360" w:right="360" w:bottom="360" w:left="360"/></w:sectPr>
            </w:body></w:document>"#
        );
        let l_punct_hang = layout_document_full(
            &crate::tests::build_test_pkg(
                &punct_doc,
                &styles,
                &format!(r#"<w:settings xmlns:w="{WML_NS}"><w:compat><w:useAsianBreakRules/></w:compat></w:settings>"#),
                None,
                None,
            ),
            &measurer,
            None,
            &LayoutOptions::default(),
        )
        .expect("punct hang");
        let l_punct_nowrap = layout_document_full(
            &crate::tests::build_test_pkg(
                &punct_doc,
                &styles,
                &format!(r#"<w:settings xmlns:w="{WML_NS}"><w:compat><w:useAsianBreakRules/><w:doNotWrapTextWithPunct/></w:compat></w:settings>"#),
                None,
                None,
            ),
            &measurer,
            None,
            &LayoutOptions::default(),
        )
        .expect("punct nowrap");
        let BlockBox::Paragraph(p_ph) = &l_punct_hang.pages[0].columns[0].blocks[0] else {
            panic!("p_ph");
        };
        let BlockBox::Paragraph(p_pnw) = &l_punct_nowrap.pages[0].columns[0].blocks[0] else {
            panic!("p_pnw");
        };
        assert!(
            p_pnw.lines.len() > p_ph.lines.len(),
            "doNotWrapTextWithPunct must break before punctuation instead of hanging (hang={}, nowrap={})",
            p_ph.lines.len(),
            p_pnw.lines.len()
        );
        assert!(p_ph.lines[0].utf16_end > p_pnw.lines[0].utf16_end);
    }

    #[test]
    fn compat_page_break_lines_stretch_and_expand_shift_return_modes() {
        let word_uri = "http://schemas.microsoft.com/office/word";
        let styles = format!(
            r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:rPr><w:sz w:val="22"/></w:rPr></w:style></w:styles>"#
        );
        let doc = format!(
            r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p>
                    <w:pPr><w:jc w:val="both"/></w:pPr>
                    <w:r><w:t>Before page break</w:t><w:br w:type="page"/><w:t>After page break</w:t></w:r>
                </w:p>
                <w:p>
                    <w:pPr><w:jc w:val="both"/></w:pPr>
                    <w:r><w:t>Shift line one</w:t><w:br/><w:t>Shift line two</w:t></w:r>
                </w:p>
                <w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
            </w:body></w:document>"#
        );
        let measurer = bundled_measurer();

        let s_legacy = format!(
            r#"<w:settings xmlns:w="{WML_NS}"><w:compat>
                <w:compatSetting w:name="compatibilityMode" w:uri="{word_uri}" w:val="14"/>
                <w:doNotExpandShiftReturn/>
                <w:expandShiftReturn/>
            </w:compat></w:settings>"#
        );
        let l_legacy = layout_document_full(
            &crate::tests::build_test_pkg(&doc, &styles, &s_legacy, None, None),
            &measurer,
            None,
            &LayoutOptions::default(),
        )
        .expect("legacy stretch");
        let BlockBox::Paragraph(p0_leg) = &l_legacy.pages[0].columns[0].blocks[0] else {
            panic!("p0_leg");
        };
        let BlockBox::Paragraph(p1_leg) = &l_legacy.pages[1].columns[0].blocks[1] else {
            panic!("p1_leg");
        };
        assert!(p0_leg.lines[0].rect.width() > 400.0);
        assert!(p1_leg.lines[0].rect.width() > 400.0);

        let s_modern = format!(
            r#"<w:settings xmlns:w="{WML_NS}"><w:compat>
                <w:compatSetting w:name="compatibilityMode" w:uri="{word_uri}" w:val="15"/>
            </w:compat></w:settings>"#
        );
        let l_modern = layout_document_full(
            &crate::tests::build_test_pkg(&doc, &styles, &s_modern, None, None),
            &measurer,
            None,
            &LayoutOptions::default(),
        )
        .expect("modern unstretched page break");
        let BlockBox::Paragraph(p0_mod) = &l_modern.pages[0].columns[0].blocks[0] else {
            panic!("p0_mod");
        };
        assert!(p0_mod.lines[0].rect.width() < 200.0);

        // shapeLayoutLikeWW8 under compatibilityMode=15 disables Modern top-margin clamping on wrapped anchors.
        let wp_ns = rocx_store::WP_NS;
        let a_ns = rocx_store::DRAWINGML_NS;
        let anchor_doc = format!(
            r#"<w:document xmlns:w="{WML_NS}" xmlns:wp="{wp_ns}" xmlns:a="{a_ns}"><w:body>
                <w:p><w:r><w:drawing>
                    <wp:anchor allowOverlap="1" behindDoc="0" distT="0" distB="0" distL="0" distR="0" relativeHeight="0" simplePos="0">
                        <wp:simplePos x="0" y="0"/>
                        <wp:positionH relativeFrom="column"><wp:posOffset>0</wp:posOffset></wp:positionH>
                        <wp:positionV relativeFrom="paragraph"><wp:posOffset>-457200</wp:posOffset></wp:positionV>
                        <wp:extent cx="914400" cy="457200"/>
                        <wp:effectExtent l="0" t="0" r="0" b="0"/>
                        <wp:wrapSquare wrapText="bothSides" distT="0" distB="0" distL="0" distR="0"/>
                        <wp:docPr id="1" name="Shape"/>
                        <a:graphic><a:graphicData uri="http://schemas.openxmlformats.org/drawingml/2006/picture"/></a:graphic>
                    </wp:anchor>
                </w:drawing></w:r><w:r><w:t>Anchor host</w:t></w:r></w:p>
                <w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
            </w:body></w:document>"#
        );
        let l_anchor_mod = layout_document_full(
            &crate::tests::build_test_pkg(&anchor_doc, &styles, &s_modern, None, None),
            &measurer,
            None,
            &LayoutOptions::default(),
        )
        .expect("modern anchor");
        let s_ww8 = format!(
            r#"<w:settings xmlns:w="{WML_NS}"><w:compat>
                <w:compatSetting w:name="compatibilityMode" w:uri="{word_uri}" w:val="15"/>
                <w:shapeLayoutLikeWW8/>
            </w:compat></w:settings>"#
        );
        let l_anchor_ww8 = layout_document_full(
            &crate::tests::build_test_pkg(&anchor_doc, &styles, &s_ww8, None, None),
            &measurer,
            None,
            &LayoutOptions::default(),
        )
        .expect("ww8 anchor");
        assert!(l_anchor_mod.pages[0].floating_anchors[0].rect.y0 >= 71.5);
        assert!(l_anchor_ww8.pages[0].floating_anchors[0].rect.y0 < 50.0);
    }

    #[test]
    fn clear_and_prune_warm_fn_state_clears_col_reserves_and_caps() {
        let mut fn_neg = crate::notes::FootnoteNegotiationState::default();
        fn_neg.warm_inherited_pages.insert(0);
        fn_neg.warm_inherited_pages.insert(1);
        fn_neg.page_reserves_pt.insert(1, 24.0);
        fn_neg.page_max_body_y_pt.insert(1, 300.0);
        fn_neg.col_reserves_pt.insert((0, 0), 32.0);
        fn_neg.col_reserves_pt.insert((0, 1), 18.0);
        fn_neg.col_max_body_y_pt.insert((0, 0), 210.0);
        fn_neg.col_reserves_pt.insert((2, 0), 40.0);
        fn_neg.col_max_body_y_pt.insert((2, 1), 180.0);

        assert!(super::clear_warm_page_fn_state(&mut fn_neg, 0));
        assert!(!fn_neg.col_reserves_pt.contains_key(&(0, 0)));
        assert!(!fn_neg.col_reserves_pt.contains_key(&(0, 1)));
        assert!(!fn_neg.col_max_body_y_pt.contains_key(&(0, 0)));
        assert!(!super::clear_warm_page_fn_state(&mut fn_neg, 0));

        super::prune_stale_warm_fn_pages(&mut fn_neg, 2);
        assert!(fn_neg.page_reserves_pt.contains_key(&1));
        assert!(!fn_neg.col_reserves_pt.contains_key(&(2, 0)));
        assert!(!fn_neg.col_max_body_y_pt.contains_key(&(2, 1)));

        assert!(!super::clear_col_fn_state_for_page(&mut fn_neg, 1, 0));
        assert!(super::clear_page_span_fn_state(&mut fn_neg, 1));
        assert!(fn_neg.page_reserves_pt.is_empty());
        assert!(fn_neg.page_max_body_y_pt.is_empty());
    }
}
