use super::{
    AnchorPlacement, Arc, AuthorColorIndex, BTreeMap, BTreeSet, BibliographyStore, BlockBox,
    CharGridSpec, CollectedTaField, CollectedTocEntry, CompatibilityProfile, FieldEvalRuntime,
    FieldSettlementState, FootnoteNegotiationState, FrameVAnchor, HeaderFooterCatalog,
    HfLayoutCache, HyphenationSettings, HyphenatorRegistry, LayoutError, LayoutOptions, LineAtom,
    LineBox, MarkupCatalog, MarkupViewMode, NodeId, NoteCatalog, NoteMarkContext,
    NumberingResolver, OmmlParaAlign, OoxmlPackage, PackageMetadata, PageLayout, ParaChangeMarker,
    ParaCommentSpan, ParagraphPageInfo, ParsedAnchoredDrawing, PartId, PreparedTable,
    ResolvedListItem, ResolvedNoteMarks, ResolvedParagraphStyle, ResolvedRunStyle, ResolvedTabStop,
    SdtControlBox, SectionSpec, StoryParagraph, StoryTable, StyleCascade, TextMeasurer,
    ThemeCatalog, ToaRegion, ToaSpec, TocRegion, TocSpec, VerticalLayoutMode, WalkedParagraph,
    build_synthesized_toc_row, build_toa_entries, strip_caption_label_and_number,
};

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

pub(super) struct SettledFieldMeta<'a> {
    pub(super) pkg: &'a OoxmlPackage,
    pub(super) cascade: StyleCascade,
    pub(super) metadata: PackageMetadata,
    pub(super) bibliography: BibliographyStore,
    pub(super) style_meta: StyleCatalogMeta,
    pub(super) markup_catalog: MarkupCatalog,
    pub(super) section_specs: Vec<SectionSpec>,
    pub(super) prewalked: Vec<PrewalkedSection>,
    pub(super) hf_catalog: HeaderFooterCatalog,
    pub(super) note_catalog: NoteCatalog,
    pub(super) settlement: FieldSettlementState,
    pub(super) package_byte_size: Option<u64>,
}

pub(super) struct SettledFieldWalkCtx<'a> {
    pub(super) options: &'a LayoutOptions<'a>,
    pub(super) meta: &'a SettledFieldMeta<'a>,
    pub(super) seq_counters: &'a mut BTreeMap<String, u32>,
    pub(super) field_runtime: &'a mut FieldEvalRuntime,
    pub(super) out: &'a mut BTreeMap<NodeId, String>,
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
    pub(crate) has_any_field: bool,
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
    pub(crate) format: Option<rocx_proof::OwnedRunFormat>,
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

pub(super) struct UnboundedStoryResult {
    pub(super) blocks: Vec<BlockBox>,
    pub(super) height_pt: f64,
    pub(super) cited_tags: Vec<String>,
    pub(super) frame_anchors: Vec<FrameAnchorEntry>,
    pub(super) float_tables: Vec<HfFloatingTableEntry>,
}

/// Header/footer unbounded story layout output, including flow blocks and floating anchors.
pub(crate) struct HfUnboundedStoryResult {
    pub(crate) blocks: Vec<BlockBox>,
    pub(crate) height_pt: f64,
    pub(crate) frame_anchors: Vec<FrameAnchorEntry>,
    pub(crate) float_tables: Vec<HfFloatingTableEntry>,
}

pub(super) struct BuildPassBlockState<'a> {
    pub(super) numbering: &'a mut NumberingResolver,
    pub(super) seq_counters: &'a mut BTreeMap<String, u32>,
    pub(super) field_runtime: &'a mut FieldEvalRuntime,
    pub(super) built_items: &'a mut Vec<PendingSectionItem>,
    pub(super) proof_chunks: &'a mut Vec<(NodeId, Vec<ProofChunkSpec>)>,
}

#[derive(Clone)]
pub(crate) struct CachedTocStyleOverride {
    pub(crate) tab_stops: Option<Arc<[ResolvedTabStop]>>,
    pub(crate) default_run_style: ResolvedRunStyle,
}

pub(super) struct SynthTocRowArgs<'a> {
    pub(super) anchor: &'a PrewalkedParagraph,
    pub(super) cached_styles: &'a BTreeMap<String, CachedTocStyleOverride>,
    pub(super) style_id: &'a str,
    pub(super) number_prefix: Option<&'a str>,
    pub(super) title: String,
    pub(super) page_number: &'a str,
    pub(super) bookmark: Option<&'a String>,
    pub(super) hyperlinked: bool,
    pub(super) omit_pg: bool,
    pub(super) page_bold: bool,
    pub(super) page_italic: bool,
    pub(super) entry_separator: Option<&'a str>,
    pub(super) col_width: f64,
    pub(super) grid_pitch_pt: Option<f64>,
    pub(super) pass: &'a LayoutPassContext<'a>,
}

pub(super) fn build_synthesized_toc_paragraphs(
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

pub(super) fn build_synthesized_toa_paragraphs(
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

pub(super) fn toc_entry_matches_spec(entry: &CollectedTocEntry, spec: &TocSpec) -> bool {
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
