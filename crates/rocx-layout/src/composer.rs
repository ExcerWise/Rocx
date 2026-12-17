//! Bounded Knuth-Plass Multi-Line Paragraph Composer (`O(N * W)` DP).

use rocx_contracts::WordSpacingControl;
use rocx_fonts::VerticalLayoutMode;
use rocx_proof::{HyphenationWordOptions, LanguageTag};

use crate::LayoutError;
use crate::cascade::{ParagraphAlignment, ResolvedRunStyle};
use crate::compat::CompatibilityRule;
use crate::ea_ornaments::{OrnamentGroupAtom, RubyAtom};
use crate::line_break::{
    AttachmentCardAtom, BidiControlAtom, BreakAtom, DrawingAtom, HiddenAtom, LineAtom,
    LineBuildCtx, MathAtom, NoteRefAtom, NoteSeparatorAtom, SoftHyphenAtom, TextAtom,
    cjk_boundary_gap, collect_text_break_candidates, effective_line_alignment,
    effective_run_font_size, extract_hyphenatable_word, initial_line0_cursor_offset,
    is_ea_opening_punct, is_ea_overflow_punct, is_overflow_punct_enabled, line_available_width,
    measure_text_advance, note_ref_run_style, resolve_note_ref_label,
};
use crate::model::PositionedRunKind;
use crate::notes::note_separator_rule_width;
use crate::walker::InlineBreakKind;

/// Maximum inline atoms or tokenized break items eligible for multi-line DP before greedy fallback.
pub const MAX_COMPOSER_ITEMS: usize = 4_096;

/// Maximum forward break-candidate lookahead window per DP node (`O(N * W)`).
pub const MAX_COMPOSER_LOOKAHEAD: usize = 64;

const LINE_PENALTY: f64 = 10.0;
const SOFT_HYPHEN_PENALTY: f64 = 50.0;
const AUTO_HYPHEN_PENALTY: f64 = 50.0;
const CONSECUTIVE_HYPHEN_PENALTY: f64 = 3_000.0;
const FITNESS_JUMP_PENALTY: f64 = 3_000.0;
const ORPHAN_LAST_LINE_PENALTY: f64 = 2_000.0;
const OVERFULL_EMERGENCY_PENALTY: f64 = 1.0e9;
const FIT_EPS: f64 = 1.0e-6;
const TIE_EPS: f64 = 1.0e-9;

/// Single composed logical line: `(atoms, ended_by_manual_break, ended_by_page_break)`.
pub(crate) type ComposedLogicalLine = (Vec<LineAtom>, bool, bool);

mod measure_chunk_slice;
pub(crate) use self::measure_chunk_slice::compose_atoms_multi_line;

mod expand_node_transitions;
#[cfg(test)]
use self::expand_node_transitions::compute_adjustment_ratio;
use self::expand_node_transitions::{
    attach_zero_width_atoms, build_prefix_sums, compose_single_segment, populate_cjk_gaps,
};

struct ForcedSegment<'a> {
    atoms: &'a [LineAtom],
    trailing_break: Option<&'a BreakAtom>,
    ended_manual: bool,
    ended_page: bool,
}

#[derive(Debug, Clone)]
enum ZeroWidthKind {
    Hidden(HiddenAtom),
    BidiControl(BidiControlAtom),
    EmptyText(TextAtom),
}

impl ZeroWidthKind {
    fn into_atom(self) -> LineAtom {
        match self {
            Self::Hidden(h) => LineAtom::Hidden(h),
            Self::BidiControl(b) => LineAtom::BidiControl(b),
            Self::EmptyText(t) => LineAtom::Text(t),
        }
    }
}

#[derive(Debug, Clone)]
struct AnchoredZeroWidth {
    scan_pos: usize,
    kind: ZeroWidthKind,
}

#[derive(Debug, Clone)]
enum ScanPiece {
    Text { orig_idx: usize },
    SoftHyphen(SoftHyphenAtom),
    Drawing(DrawingAtom),
    AttachmentCard(AttachmentCardAtom),
    Math(MathAtom),
    Ruby(RubyAtom),
    OrnamentGroup(OrnamentGroupAtom),
    NoteRef(NoteRefAtom),
    NoteSeparator(NoteSeparatorAtom),
}

#[derive(Debug, Clone)]
struct ScanUnit {
    scan_start: usize,
    scan_end: usize,
    piece: ScanPiece,
}

#[derive(Debug, Clone)]
enum ChunkSlice {
    Text {
        orig_idx: usize,
        byte_start: usize,
        byte_end: usize,
    },
    SoftHyphen(SoftHyphenAtom),
    Drawing(DrawingAtom),
    AttachmentCard(AttachmentCardAtom),
    Math(MathAtom),
    Ruby(RubyAtom),
    OrnamentGroup(OrnamentGroupAtom),
    NoteRef(NoteRefAtom),
    NoteSeparator(NoteSeparatorAtom),
}

#[derive(Debug, Clone)]
struct ComposerChunk {
    scan_start: usize,
    scan_end: usize,
    slices: Vec<ChunkSlice>,
    zw_prefix: Vec<ZeroWidthKind>,
    zw_suffix: Vec<ZeroWidthKind>,
    trimmed_width: f64,
    full_width: f64,
    gap_after: f64,
    total_spaces_w: f64,
    internal_spaces_w: f64,
    has_internal_space: bool,
    ends_with_hyphen: bool,
    auto_hyphen_width: f64,
    first_char_style: Option<(char, ResolvedRunStyle)>,
    last_char_style: Option<(char, ResolvedRunStyle)>,
    has_trailing_space: bool,
    leading_top_punct_compress_w: f64,
    trailing_overflow_punct_w: f64,
}

struct TokenizedSegment {
    chunks: Vec<ComposerChunk>,
    prefix_full_w: Vec<f64>,
    prefix_space_w: Vec<f64>,
    trailing_zw: Vec<ZeroWidthKind>,
}

impl TokenizedSegment {
    fn total_trimmed_width(&self) -> f64 {
        let Some(last) = self.chunks.last() else {
            return 0.0;
        };
        let last_idx = self.chunks.len() - 1;
        self.prefix_full_w[last_idx] + last.trimmed_width
    }

    fn content_width(&self, start: usize, end_excl: usize) -> f64 {
        let last_idx = end_excl - 1;
        (self.prefix_full_w[last_idx] - self.prefix_full_w[start])
            + self.chunks[last_idx].trimmed_width
    }

    fn spaces_width(&self, start: usize, end_excl: usize) -> f64 {
        let last_idx = end_excl - 1;
        (self.prefix_space_w[last_idx] - self.prefix_space_w[start])
            + self.chunks[last_idx].internal_spaces_w
    }
}

#[derive(Default)]
struct ChunkMeasureState {
    full_w: f64,
    trimmed_w: f64,
    total_spaces_w: f64,
    internal_spaces_w: f64,
    has_internal_space: bool,
    prev_text_end: Option<(char, ResolvedRunStyle)>,
    first_char_style: Option<(char, ResolvedRunStyle)>,
    last_char_style: Option<(char, ResolvedRunStyle)>,
    ends_with_hyphen: bool,
    has_trailing_space: bool,
    has_leading_non_text: bool,
}

#[derive(Clone, Copy)]
struct SegmentComposeCfg {
    is_first_segment: bool,
    is_para_final_seg: bool,
    has_list_marker: bool,
    avail_line0: f64,
    avail_subseq: f64,
    eff_align: ParagraphAlignment,
    allow_shrink: bool,
    unstretched_manual: bool,
    word_spacing: WordSpacingControl,
    consecutive_hyphen_limit: u16,
    hyphenation_zone_pt: f64,
}

#[derive(Clone, Copy)]
struct DpNodeState {
    cost: f64,
    prev_chunk: usize,
    prev_state: usize,
}

#[derive(Clone, Copy)]
struct DpPassOpt {
    max_stretch_ratio: Option<f64>,
    ws_max_stretch_ratio: Option<f64>,
    allow_forced_overfull: bool,
}

#[derive(Clone, Copy)]
struct TransitionIn {
    avail: f64,
    i: usize,
    j: usize,
    content_w: f64,
    spaces_w: f64,
    prev_state_idx: usize,
}

struct TransitionDemeritsCtx {
    cur_hyphen: bool,
    is_auto_hyphen: bool,
    is_justified: bool,
    prev_fc: u8,
    cur_fc: u8,
    prev_consec: usize,
}

#[cfg(test)]
mod tests;
