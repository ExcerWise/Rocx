use super::{
    Arc, AuthorColorIndex, BTreeSet, BorderBox, CharGridSpec, CollectedTaField,
    CompatibilityProfile, EaLayoutEnv, FieldSettlementState, FlowReadEnv, HyphenationSettings,
    HyphenatorRegistry, InlineAttachmentCard, InlineBreakKind, InlineSpacerBox, KinsokuSettings,
    LineMarkCollector, MathLayoutBox, NodeId, OmmlParaAlign, OrnamentGroupAtom, ParaChangeMarker,
    ParagraphComposerMode, ParagraphPageInfo, ParsedAnchoredDrawing, PartId, PositionalTabSpec,
    PositionedRun, PositionedRunKind, PrewalkedParagraph, ProofChunkSpec, ResolvedInlineDrawing,
    ResolvedInlinePiece, ResolvedListItem, ResolvedNoteMarks, ResolvedParagraphStyle,
    ResolvedRunStyle, RevisionDecoration, RubyAtom, ShadingBox, StyleCascade, StyleCatalogMeta,
    TabLeaderBox, TextMeasurer, VerticalLayoutMode,
};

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

pub(super) struct AtomPushCtx<'a, 'b> {
    pub(super) part_id: &'a PartId,
    pub(super) paragraph_id: NodeId,
    pub(super) measurer: &'a dyn TextMeasurer,
    pub(super) read_env: Option<FlowReadEnv<'a>>,
    pub(super) textbox_depth: usize,
    pub(super) layout_tbx: Option<crate::drawing::TextboxLayoutFn<'b>>,
    pub(super) floating_anchors: &'a mut Vec<ParsedAnchoredDrawing>,
    pub(super) atoms: &'a mut Vec<LineAtom>,
    pub(super) visible_text: &'a mut String,
    pub(super) proof_chunks: &'a mut Vec<ProofChunkSpec>,
    pub(super) web_layout: bool,
    pub(super) ea_env: &'a EaLayoutEnv<'a>,
    pub(super) anchor_rel_bounds: Option<(kurbo::Rect, kurbo::Rect)>,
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

pub(super) struct LogicalLineSpec {
    pub(super) atoms: Vec<LineAtom>,
    pub(super) ended_manual: bool,
    pub(super) ended_page: bool,
    pub(super) had_emergency_break: bool,
}

#[derive(Clone, Copy)]
pub(super) struct ConsumeLineOpts {
    pub(super) line_idx: usize,
    pub(super) avail: f64,
    pub(super) line_start_override: Option<f64>,
    pub(super) allow_auto_hyphen: bool,
}

pub(super) struct ConsumedLineStep {
    pub(super) atoms: Vec<LineAtom>,
    pub(super) ended_manual: bool,
    pub(super) ended_page: bool,
    pub(super) ended_with_hyphen: bool,
    pub(super) had_emergency_break: bool,
    pub(super) replaced_atom: Option<(usize, LineAtom)>,
}

impl ConsumedLineStep {
    pub(super) fn plain(atoms: Vec<LineAtom>, ended_manual: bool, ended_page: bool) -> Self {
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

pub(super) struct LineSplitInputs<'a> {
    pub(super) cur_w: f64,
    pub(super) boundary_gap: f64,
    pub(super) avail: f64,
    pub(super) rem: f64,
    pub(super) line_idx: usize,
    pub(super) allow_auto_hyphen: bool,
    pub(super) prev_char: Option<char>,
    pub(super) cur_atoms: &'a [LineAtom],
}

pub(super) struct SplitTextOutcome {
    pub(super) head: Option<TextAtom>,
    pub(super) synthetic_hyphen: Option<TextAtom>,
    pub(super) tail: Option<TextAtom>,
    pub(super) had_emergency_break: bool,
}

#[derive(Default)]
pub(super) struct TrimmedWidthAcc {
    pub(super) w: f64,
    pub(super) trimmed_w: f64,
    pub(super) all_spaces_w: f64,
    pub(super) internal_spaces_w: f64,
    pub(super) prev_text_end: Option<(char, ResolvedRunStyle)>,
}

pub(super) struct SingleLineBounds {
    pub(super) line_index: usize,
    pub(super) is_last_line: bool,
    pub(super) ended_by_manual_break: bool,
    pub(super) ended_by_page_break: bool,
    pub(super) start_rel: f64,
    pub(super) end_rel: f64,
}

#[derive(Default)]
pub(super) struct SegmentBuffers {
    pub(super) runs: Vec<PositionedRun>,
    pub(super) spacers: Vec<InlineSpacerBox>,
    pub(super) shadings: Vec<ShadingBox>,
    pub(super) borders: Vec<BorderBox>,
    pub(super) spaces: BTreeSet<(usize, usize)>,
    pub(super) marks: LineMarkCollector,
}

pub(super) struct TabbedSegmentOut<'a> {
    pub(super) runs: &'a mut Vec<PositionedRun>,
    pub(super) spacers: &'a mut Vec<InlineSpacerBox>,
    pub(super) tab_leaders: &'a mut Vec<TabLeaderBox>,
    pub(super) shadings: &'a mut Vec<ShadingBox>,
    pub(super) inline_borders: &'a mut Vec<BorderBox>,
    pub(super) word_space_glyphs: &'a mut BTreeSet<(usize, usize)>,
    pub(super) marks: &'a mut LineMarkCollector,
    pub(super) max_line_gap_pt: &'a mut f64,
}
