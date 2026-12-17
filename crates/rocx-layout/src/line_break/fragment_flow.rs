use super::{
    Arc, BTreeSet, BuiltParagraphLines, CompatibilityProfile, Cow, HyphenationAcrossPageRule,
    LineAtom, LineBox, LineBuildCtx, PageMarginOracle, Rect, SectionSpec, WrapObstacle,
};

#[derive(Clone, Copy, Default)]
pub(super) struct ParaSecEndBehavior {
    pub(super) suppress_trailing_page_break: bool,
    pub(super) absorb_empty_sec_term_overflow: bool,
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

pub(super) struct AcrossPageLoopState<'a> {
    pub(super) cur_lines: Cow<'a, [LineBox]>,
    pub(super) cur_lines_mirrored: bool,
    pub(super) suppressed_boundary_lines: BTreeSet<usize>,
    pub(super) across_page_rule: HyphenationAcrossPageRule,
    pub(super) compat: &'a CompatibilityProfile,
    pub(super) line_start: usize,
    pub(super) total_lines: usize,
    pub(super) recorded_start: bool,
    pub(super) first_anchors_ck: Option<AnchorCheckpoint>,
}

pub(super) struct AcrossPageFragPlan {
    pub(super) col_w: f64,
    pub(super) is_top: bool,
    pub(super) frag_y0: f64,
    pub(super) space_before_col: f64,
    pub(super) ctx_applied: bool,
    pub(super) move_whole_to_next: bool,
    pub(super) take: usize,
    pub(super) frag_break_kind: Option<bool>,
}

pub(super) struct WholeFragCheck<'a> {
    pub(super) p: &'a BuiltParagraphLines,
    pub(super) next_para: Option<&'a BuiltParagraphLines>,
    pub(super) rem_lines: &'a [LineBox],
    pub(super) avail_h: f64,
    pub(super) fitting: usize,
    pub(super) is_top: bool,
    pub(super) fixed_spacing: bool,
    pub(super) explicit_break_before_end: Option<(usize, bool)>,
}

pub(super) struct ParagraphFragEmitParams<'a> {
    pub(super) p: &'a Arc<BuiltParagraphLines>,
    pub(super) next_para: Option<&'a BuiltParagraphLines>,
    pub(super) content_rect: Rect,
    pub(super) is_first_frag: bool,
    pub(super) is_final_frag: bool,
    pub(super) space_before_col: f64,
    pub(super) ctx_applied: bool,
    pub(super) collect_tc: bool,
    pub(super) swap_borders_facing_pages: bool,
    pub(super) frag_lines: Vec<LineBox>,
}

pub(super) struct AcrossPageBoundary {
    pub(super) boundary_idx: usize,
    pub(super) take: usize,
    pub(super) is_top: bool,
    pub(super) col_w: f64,
}

pub(super) enum AcrossPageOutcome {
    Keep,
    UpdatedLines { new_total: usize },
    DecrementTake,
    AdvanceToNext,
}

#[derive(Clone, Copy)]
pub(super) struct AnchorCheckpoint {
    pub(super) anchors_len: usize,
    pub(super) obstacles_len: usize,
}

pub(super) struct ReflowBandCtx<'a> {
    pub(super) line_ctx: LineBuildCtx<'a>,
    pub(super) col_x0: f64,
    pub(super) col_w: f64,
    pub(super) est_h: f64,
}

pub(super) enum BandAdvance {
    Emitted(f64),
    SkippedTo(f64),
}

pub(super) struct ReflowLineStep {
    pub(super) atom_cursor_before: usize,
    pub(super) replaced_atom: Option<(usize, LineAtom)>,
    pub(super) line_idx_before: usize,
    pub(super) consecutive_hyphens_before: u16,
    pub(super) band_y: f64,
    pub(super) seg_idx: usize,
}

pub(super) enum WrapReflowStep {
    Done,
    RetryAfterMoveFirstFrag,
}

pub(super) struct ReflowCursorState<'a> {
    pub(super) work_atoms: &'a mut [LineAtom],
    pub(super) atom_cursor: usize,
    pub(super) logical_line_idx: usize,
    pub(super) consecutive_hyphens: u16,
    pub(super) suppress_hyphen_once: bool,
}

pub(super) struct ReflowColumnFill<'a> {
    pub(super) band: ReflowBandCtx<'a>,
    pub(super) col_bottom: f64,
    pub(super) is_top: bool,
    pub(super) start_y: f64,
}

impl ReflowBandCtx<'_> {
    pub(super) fn col_width_val(&self) -> f64 {
        self.col_w
    }
}

pub(super) struct WrapReflowCtx<'a> {
    pub(super) p: &'a Arc<BuiltParagraphLines>,
    pub(super) next_para: Option<&'a BuiltParagraphLines>,
    pub(super) orcl: PageMarginOracle<'a>,
}

pub(super) struct WrapReflowBuffers<'a> {
    pub(super) work_atoms: &'a mut [LineAtom],
    pub(super) state: &'a mut WrapReflowLoopState,
    pub(super) frag_lines: Vec<LineBox>,
    pub(super) checkpoints: Vec<ReflowLineStep>,
    pub(super) cur_y: f64,
}

#[derive(Default)]
pub(super) struct WrapReflowLoopState {
    pub(super) atom_cursor: usize,
    pub(super) logical_line_idx: usize,
    pub(super) consecutive_hyphens: u16,
    pub(super) first_frag_emitted: bool,
    pub(super) recorded_start: bool,
}

impl WrapReflowLoopState {
    pub(super) fn cursor_tuple(&self) -> (usize, usize, u16) {
        (
            self.atom_cursor,
            self.logical_line_idx,
            self.consecutive_hyphens,
        )
    }

    pub(super) fn restore_tuple(&mut self, t: (usize, usize, u16)) {
        self.atom_cursor = t.0;
        self.logical_line_idx = t.1;
        self.consecutive_hyphens = t.2;
    }

    pub(super) fn sync_from(&mut self, s: &ReflowCursorState<'_>) {
        self.atom_cursor = s.atom_cursor;
        self.logical_line_idx = s.logical_line_idx;
        self.consecutive_hyphens = s.consecutive_hyphens;
    }
}

pub(super) enum EmptyReflowOutcome {
    KeepGoing,
    ContinueLoop,
    ReturnStep(WrapReflowStep),
}

pub(super) struct WrapFragEmitMeta {
    pub(super) is_first_frag: bool,
    pub(super) collect_tc: bool,
    pub(super) swap_borders_facing_pages: bool,
}

pub(super) struct WrapReflowColGeom {
    pub(super) col_x0: f64,
    pub(super) col_w: f64,
    pub(super) col_bottom: f64,
    pub(super) is_top: bool,
    pub(super) sb_col: f64,
    pub(super) ctx_a: bool,
    pub(super) start_y: f64,
}

pub(super) struct MoveWrapReflowCheck<'a> {
    pub(super) p: &'a BuiltParagraphLines,
    pub(super) next_para: Option<&'a BuiltParagraphLines>,
    pub(super) geom: &'a WrapReflowColGeom,
    pub(super) frag_lines: &'a [LineBox],
    pub(super) cur_y: f64,
    pub(super) obstacles: &'a [WrapObstacle],
    pub(super) compat: &'a CompatibilityProfile,
    pub(super) cursor: &'a PaginationCursor<'a>,
    pub(super) is_first_frag: bool,
    pub(super) all_consumed: bool,
    pub(super) single_line_rem: bool,
    pub(super) need_page_break: bool,
}

pub(super) struct PoppedReflowLine {
    pub(super) line: LineBox,
    pub(super) ck: ReflowLineStep,
    pub(super) modified_atom: Option<(usize, LineAtom)>,
}

pub(super) struct WrapReflowAdjustCtx {
    pub(super) start_y: f64,
    pub(super) widow_control: bool,
    pub(super) single_line_rem: bool,
    pub(super) need_page_break: bool,
    pub(super) virtual_unbounded: bool,
    pub(super) across_page_rule: HyphenationAcrossPageRule,
    pub(super) is_top: bool,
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
