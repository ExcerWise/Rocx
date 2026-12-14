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

/// Optimal line breaks across a paragraph's inline atom slice when eligible.
///
/// Returns `Ok(None)` when multi-line composition falls back cleanly to greedy breaking
/// (tabs, drop caps, oversized item counts, unsupported alignments, or zero multi-line segments).
pub(crate) fn compose_atoms_multi_line(
    ctx: &LineBuildCtx<'_>,
    atoms: &[LineAtom],
) -> Result<Option<Vec<ComposedLogicalLine>>, LayoutError> {
    if !is_paragraph_eligible(ctx, atoms) {
        return Ok(None);
    }

    let eff_align = effective_line_alignment(ctx.para_style);
    let segments = split_forced_segments(atoms);
    if segments.is_empty() {
        return Ok(None);
    }

    let line0_offset = initial_line0_cursor_offset(ctx)?;
    let avail_line0 = (line_available_width(ctx, 0) - line0_offset).max(12.0);
    let avail_subseq = line_available_width(ctx, 1).max(12.0);
    let allow_shrink = ctx.compat.applies(CompatibilityRule::JustifiedSpaceShrink);
    let unstretched_manual = ctx
        .compat
        .applies(CompatibilityRule::UnstretchedManualBreakLines);

    let mut tokenized = Vec::with_capacity(segments.len());
    let mut has_multi_line_segment = false;
    let mut total_chunks = 0usize;

    for (seg_idx, seg) in segments.iter().enumerate() {
        let first_avail = if seg_idx == 0 {
            avail_line0
        } else {
            avail_subseq
        };
        let Some(tok) = tokenize_segment(ctx, seg, avail_subseq)? else {
            return Ok(None);
        };
        total_chunks += tok.chunks.len();
        if total_chunks > MAX_COMPOSER_ITEMS {
            return Ok(None);
        }
        if tok.total_trimmed_width() > first_avail + FIT_EPS {
            has_multi_line_segment = true;
        }
        tokenized.push(tok);
    }

    if !has_multi_line_segment {
        return Ok(None);
    }

    let word_spacing = ctx.hyphenation.word_spacing;
    let consecutive_hyphen_limit = ctx.hyphenation.consecutive_hyphen_limit;
    let hyphenation_zone_pt = f64::from(ctx.hyphenation.hyphenation_zone_twips) / 20.0;
    let seg_count = segments.len();
    let mut out_lines = Vec::new();
    for (seg_idx, (seg, tok)) in segments.iter().zip(tokenized.iter()).enumerate() {
        let cfg = SegmentComposeCfg {
            is_first_segment: seg_idx == 0,
            is_para_final_seg: seg_idx + 1 == seg_count,
            has_list_marker: ctx.marker.is_some(),
            avail_line0,
            avail_subseq,
            eff_align,
            allow_shrink,
            unstretched_manual,
            word_spacing,
            consecutive_hyphen_limit,
            hyphenation_zone_pt,
        };
        if !compose_single_segment(seg, tok, cfg, &mut out_lines) {
            return Ok(None);
        }
    }

    Ok(Some(out_lines))
}

fn is_paragraph_eligible(ctx: &LineBuildCtx<'_>, atoms: &[LineAtom]) -> bool {
    if atoms.is_empty() || atoms.len() > MAX_COMPOSER_ITEMS {
        return false;
    }
    if ctx.para_style.drop_cap.is_some() {
        return false;
    }
    let eff_align = effective_line_alignment(ctx.para_style);
    if !matches!(
        eff_align,
        ParagraphAlignment::Left
            | ParagraphAlignment::Center
            | ParagraphAlignment::Right
            | ParagraphAlignment::Both
    ) {
        return false;
    }
    if ctx.display_math_align.is_some()
        && atoms
            .iter()
            .any(|a| matches!(a, LineAtom::Math(m) if m.is_display))
    {
        return false;
    }
    !atoms.iter().any(|a| matches!(a, LineAtom::Tab(_)))
}

struct ForcedSegment<'a> {
    atoms: &'a [LineAtom],
    trailing_break: Option<&'a BreakAtom>,
    ended_manual: bool,
    ended_page: bool,
}

fn split_forced_segments(atoms: &[LineAtom]) -> Vec<ForcedSegment<'_>> {
    let mut out = Vec::new();
    let mut start = 0usize;
    for (idx, atom) in atoms.iter().enumerate() {
        if let LineAtom::Break(brk) = atom {
            out.push(ForcedSegment {
                atoms: &atoms[start..idx],
                trailing_break: Some(brk),
                ended_manual: brk.kind == InlineBreakKind::Line,
                ended_page: brk.kind == InlineBreakKind::Page,
            });
            start = idx + 1;
        }
    }
    if start < atoms.len() {
        out.push(ForcedSegment {
            atoms: &atoms[start..],
            trailing_break: None,
            ended_manual: false,
            ended_page: false,
        });
    }
    out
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

fn tokenize_segment(
    ctx: &LineBuildCtx<'_>,
    seg: &ForcedSegment<'_>,
    avail_subseq: f64,
) -> Result<Option<TokenizedSegment>, LayoutError> {
    let mut scan_str = String::new();
    let mut units = Vec::new();
    let mut zw_atoms = Vec::new();

    for (orig_idx, atom) in seg.atoms.iter().enumerate() {
        push_atom_to_scan(orig_idx, atom, &mut scan_str, &mut units, &mut zw_atoms);
    }

    if scan_str.is_empty() {
        return Ok(Some(TokenizedSegment {
            chunks: Vec::new(),
            prefix_full_w: vec![0.0],
            prefix_space_w: vec![0.0],
            trailing_zw: zw_atoms.into_iter().map(|z| z.kind).collect(),
        }));
    }

    let breaks = collect_break_boundaries(ctx, &scan_str, &units, seg.atoms);
    if breaks.len() > MAX_COMPOSER_ITEMS {
        return Ok(None);
    }

    let auto_hyphen_active =
        ctx.hyphenation.auto_hyphenation && !ctx.para_style.suppress_auto_hyphens();
    let mut chunks = Vec::with_capacity(breaks.len());
    let mut prev_b = 0usize;
    for next_b in breaks {
        if next_b <= prev_b {
            continue;
        }
        let slices = collect_span_slices(&units, prev_b, next_b);
        if auto_hyphen_active
            && let Some(sub_chunks) =
                try_hyphenate_chunk_slices(ctx, seg.atoms, &scan_str, (prev_b, next_b), &slices)?
        {
            for sub in sub_chunks {
                append_chunk_with_oversize_split(ctx, seg.atoms, sub, avail_subseq, &mut chunks)?;
            }
        } else {
            let built = build_chunk_from_slices(ctx, seg.atoms, prev_b, next_b, slices)?;
            append_chunk_with_oversize_split(ctx, seg.atoms, built, avail_subseq, &mut chunks)?;
        }
        if chunks.len() > MAX_COMPOSER_ITEMS {
            return Ok(None);
        }
        prev_b = next_b;
    }

    let trailing_zw = attach_zero_width_atoms(&mut chunks, zw_atoms);
    populate_cjk_gaps(ctx, &mut chunks);
    let (prefix_full_w, prefix_space_w) = build_prefix_sums(&chunks);

    Ok(Some(TokenizedSegment {
        chunks,
        prefix_full_w,
        prefix_space_w,
        trailing_zw,
    }))
}

fn push_atom_to_scan(
    orig_idx: usize,
    atom: &LineAtom,
    scan_str: &mut String,
    units: &mut Vec<ScanUnit>,
    zw_atoms: &mut Vec<AnchoredZeroWidth>,
) {
    let scan_start = scan_str.len();
    match atom {
        LineAtom::Text(txt) if txt.text.is_empty() => {
            zw_atoms.push(AnchoredZeroWidth {
                scan_pos: scan_start,
                kind: ZeroWidthKind::EmptyText(txt.clone()),
            });
        }
        LineAtom::Text(txt) => {
            scan_str.push_str(&txt.text);
            units.push(ScanUnit {
                scan_start,
                scan_end: scan_str.len(),
                piece: ScanPiece::Text { orig_idx },
            });
        }
        LineAtom::Hidden(h) => {
            zw_atoms.push(AnchoredZeroWidth {
                scan_pos: scan_start,
                kind: ZeroWidthKind::Hidden(h.clone()),
            });
        }
        LineAtom::BidiControl(b) => {
            zw_atoms.push(AnchoredZeroWidth {
                scan_pos: scan_start,
                kind: ZeroWidthKind::BidiControl(b.clone()),
            });
        }
        LineAtom::SoftHyphen(sh) => {
            scan_str.push('\u{00AD}');
            units.push(ScanUnit {
                scan_start,
                scan_end: scan_str.len(),
                piece: ScanPiece::SoftHyphen(sh.clone()),
            });
        }
        LineAtom::Drawing(d) => {
            scan_str.push('\u{FFFC}');
            units.push(ScanUnit {
                scan_start,
                scan_end: scan_str.len(),
                piece: ScanPiece::Drawing(d.clone()),
            });
        }
        LineAtom::AttachmentCard(card) => {
            scan_str.push('\u{FFFC}');
            units.push(ScanUnit {
                scan_start,
                scan_end: scan_str.len(),
                piece: ScanPiece::AttachmentCard(card.clone()),
            });
        }
        LineAtom::Math(m) => {
            scan_str.push('\u{FFFC}');
            units.push(ScanUnit {
                scan_start,
                scan_end: scan_str.len(),
                piece: ScanPiece::Math(m.clone()),
            });
        }
        LineAtom::Ruby(r) => {
            scan_str.push('\u{FFFC}');
            units.push(ScanUnit {
                scan_start,
                scan_end: scan_str.len(),
                piece: ScanPiece::Ruby(r.clone()),
            });
        }
        LineAtom::OrnamentGroup(og) => {
            scan_str.push('\u{FFFC}');
            units.push(ScanUnit {
                scan_start,
                scan_end: scan_str.len(),
                piece: ScanPiece::OrnamentGroup(og.clone()),
            });
        }
        LineAtom::NoteRef(nr) => {
            scan_str.push('\u{FFFC}');
            units.push(ScanUnit {
                scan_start,
                scan_end: scan_str.len(),
                piece: ScanPiece::NoteRef(nr.clone()),
            });
        }
        LineAtom::NoteSeparator(ns) => {
            scan_str.push('\u{FFFC}');
            units.push(ScanUnit {
                scan_start,
                scan_end: scan_str.len(),
                piece: ScanPiece::NoteSeparator(ns.clone()),
            });
        }
        LineAtom::Tab(_) | LineAtom::Break(_) => {}
    }
}

fn style_at_scan_byte<'a>(
    ctx: &'a LineBuildCtx<'a>,
    units: &[ScanUnit],
    seg_atoms: &'a [LineAtom],
    byte_idx: usize,
) -> &'a ResolvedRunStyle {
    let idx = units.partition_point(|u| u.scan_end <= byte_idx);
    if let Some(unit) = units.get(idx)
        && unit.scan_start <= byte_idx
        && let ScanPiece::Text { orig_idx } = unit.piece
        && let LineAtom::Text(txt) = &seg_atoms[orig_idx]
    {
        return &txt.style;
    }
    &ctx.para_style.default_run_style
}

fn collect_break_boundaries(
    ctx: &LineBuildCtx<'_>,
    scan_str: &str,
    units: &[ScanUnit],
    seg_atoms: &[LineAtom],
) -> Vec<usize> {
    let mut out = collect_text_break_candidates(ctx, scan_str, |byte_idx| {
        style_at_scan_byte(ctx, units, seg_atoms, byte_idx)
    });
    if out.last().copied() != Some(scan_str.len()) {
        out.push(scan_str.len());
    }
    out
}

fn collect_span_slices(units: &[ScanUnit], span_start: usize, span_end: usize) -> Vec<ChunkSlice> {
    let mut slices = Vec::new();
    for u in units {
        if u.scan_end <= span_start {
            continue;
        }
        if u.scan_start >= span_end {
            break;
        }
        match &u.piece {
            ScanPiece::Text { orig_idx } => {
                let b0 = span_start.saturating_sub(u.scan_start);
                let b1 = span_end.min(u.scan_end) - u.scan_start;
                if b0 < b1 {
                    slices.push(ChunkSlice::Text {
                        orig_idx: *orig_idx,
                        byte_start: b0,
                        byte_end: b1,
                    });
                }
            }
            ScanPiece::SoftHyphen(sh) => slices.push(ChunkSlice::SoftHyphen(sh.clone())),
            ScanPiece::Drawing(d) => slices.push(ChunkSlice::Drawing(d.clone())),
            ScanPiece::AttachmentCard(c) => slices.push(ChunkSlice::AttachmentCard(c.clone())),
            ScanPiece::Math(m) => slices.push(ChunkSlice::Math(m.clone())),
            ScanPiece::Ruby(r) => slices.push(ChunkSlice::Ruby(r.clone())),
            ScanPiece::OrnamentGroup(og) => slices.push(ChunkSlice::OrnamentGroup(og.clone())),
            ScanPiece::NoteRef(nr) => slices.push(ChunkSlice::NoteRef(nr.clone())),
            ScanPiece::NoteSeparator(ns) => slices.push(ChunkSlice::NoteSeparator(ns.clone())),
        }
    }
    slices
}

fn try_hyphenate_chunk_slices(
    ctx: &LineBuildCtx<'_>,
    seg_atoms: &[LineAtom],
    scan_str: &str,
    scan_range: (usize, usize),
    slices: &[ChunkSlice],
) -> Result<Option<Vec<ComposerChunk>>, LayoutError> {
    let [
        ChunkSlice::Text {
            orig_idx,
            byte_start,
            byte_end,
        },
    ] = slices
    else {
        return Ok(None);
    };
    let LineAtom::Text(orig_txt) = &seg_atoms[*orig_idx] else {
        return Ok(None);
    };
    if orig_txt.kind != PositionedRunKind::Text {
        return Ok(None);
    }
    let (prev_b, _next_b) = scan_range;
    if *byte_start == 0
        && prev_b > 0
        && scan_str[..prev_b]
            .chars()
            .next_back()
            .is_some_and(char::is_alphabetic)
    {
        return Ok(None);
    }
    let chunk_text = &orig_txt.text[*byte_start..*byte_end];
    let Some((word_rel_start, word)) = extract_hyphenatable_word(chunk_text) else {
        return Ok(None);
    };
    let lang_tag = LanguageTag::from_ooxml(orig_txt.style.lang.as_deref());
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

    let hyphen_w = measure_text_advance(ctx, "-", &orig_txt.style)?;
    let mut split_points: Vec<usize> = splits
        .into_iter()
        .map(|rel| *byte_start + word_rel_start + rel)
        .filter(|&abs_b| abs_b > *byte_start && abs_b < *byte_end)
        .collect();
    split_points.dedup();
    if split_points.is_empty() {
        return Ok(None);
    }

    let mut out = Vec::with_capacity(split_points.len() + 1);
    let mut sub_start = *byte_start;
    let mut scan_cursor = prev_b;
    for sub_end in split_points {
        let span_len = sub_end - sub_start;
        let mut chunk = build_chunk_from_slices(
            ctx,
            seg_atoms,
            scan_cursor,
            scan_cursor + span_len,
            vec![ChunkSlice::Text {
                orig_idx: *orig_idx,
                byte_start: sub_start,
                byte_end: sub_end,
            }],
        )?;
        if !orig_txt.text[..sub_end].ends_with('-') {
            chunk.auto_hyphen_width = hyphen_w;
            chunk.ends_with_hyphen = true;
        }
        out.push(chunk);
        scan_cursor += span_len;
        sub_start = sub_end;
    }
    let tail_len = *byte_end - sub_start;
    let tail_chunk = build_chunk_from_slices(
        ctx,
        seg_atoms,
        scan_cursor,
        scan_cursor + tail_len,
        vec![ChunkSlice::Text {
            orig_idx: *orig_idx,
            byte_start: sub_start,
            byte_end: *byte_end,
        }],
    )?;
    out.push(tail_chunk);
    Ok(Some(out))
}

fn append_chunk_with_oversize_split(
    ctx: &LineBuildCtx<'_>,
    seg_atoms: &[LineAtom],
    chunk: ComposerChunk,
    avail_subseq: f64,
    out: &mut Vec<ComposerChunk>,
) -> Result<(), LayoutError> {
    if chunk.trimmed_width <= avail_subseq + FIT_EPS || chunk.slices.len() != 1 {
        out.push(chunk);
        return Ok(());
    }
    let Some(&ChunkSlice::Text {
        orig_idx,
        byte_start,
        byte_end,
    }) = chunk.slices.first()
    else {
        out.push(chunk);
        return Ok(());
    };
    let LineAtom::Text(orig_txt) = &seg_atoms[orig_idx] else {
        out.push(chunk);
        return Ok(());
    };

    let trailing_auto_w = chunk.auto_hyphen_width;
    let mut cur_b = byte_start;
    let mut scan_cursor = chunk.scan_start;
    while cur_b < byte_end {
        if out.len() > MAX_COMPOSER_ITEMS {
            return Ok(());
        }
        let next_b = find_char_prefix_end(ctx, orig_txt, cur_b, byte_end, avail_subseq)?;
        let span_len = next_b - cur_b;
        let sub_slice = vec![ChunkSlice::Text {
            orig_idx,
            byte_start: cur_b,
            byte_end: next_b,
        }];
        let mut sub_chunk = build_chunk_from_slices(
            ctx,
            seg_atoms,
            scan_cursor,
            scan_cursor + span_len,
            sub_slice,
        )?;
        if next_b == byte_end && trailing_auto_w > 0.0 {
            sub_chunk.auto_hyphen_width = trailing_auto_w;
            sub_chunk.ends_with_hyphen = true;
        }
        out.push(sub_chunk);
        scan_cursor += span_len;
        cur_b = next_b;
    }
    Ok(())
}

fn find_char_prefix_end(
    ctx: &LineBuildCtx<'_>,
    txt: &TextAtom,
    start: usize,
    end: usize,
    max_w: f64,
) -> Result<usize, LayoutError> {
    let seg = &txt.text[start..end];
    let mut best = seg
        .char_indices()
        .nth(1)
        .map_or(end, |(offset, _)| start + offset);
    for (offset, _) in seg.char_indices().skip(1) {
        let candidate_end = start + offset;
        let w = measure_text_advance(ctx, &txt.text[start..candidate_end], &txt.style)?;
        if w > max_w + FIT_EPS {
            break;
        }
        best = candidate_end;
    }
    Ok(best)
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

fn build_chunk_from_slices(
    ctx: &LineBuildCtx<'_>,
    seg_atoms: &[LineAtom],
    scan_start: usize,
    scan_end: usize,
    slices: Vec<ChunkSlice>,
) -> Result<ComposerChunk, LayoutError> {
    let mut state = ChunkMeasureState::default();
    let last_slice_idx = slices.len().saturating_sub(1);

    for (idx, slice) in slices.iter().enumerate() {
        let is_last = idx == last_slice_idx;
        measure_chunk_slice(ctx, seg_atoms, slice, is_last, &mut state)?;
    }

    let leading_top_punct_compress_w = if !state.has_leading_non_text
        && ctx.para_style.top_line_punct()
        && !ctx.para_style.bidi()
        && ctx.vertical_mode == VerticalLayoutMode::Horizontal
        && let Some((first_ch, ref st)) = state.first_char_style
        && is_ea_opening_punct(first_ch)
    {
        let mut buf = [0u8; 4];
        (measure_text_advance(ctx, first_ch.encode_utf8(&mut buf), st)? * 0.5).max(0.0)
    } else {
        0.0
    };
    let trailing_overflow_punct_w = if is_overflow_punct_enabled(ctx)
        && !state.has_trailing_space
        && let Some((last_ch, ref st)) = state.last_char_style
        && is_ea_overflow_punct(last_ch)
    {
        let mut buf = [0u8; 4];
        let w = measure_text_advance(ctx, last_ch.encode_utf8(&mut buf), st)?;
        let max_hang = f64::from(effective_run_font_size(st)) * 1.05;
        if w <= max_hang + FIT_EPS { w.max(0.0) } else { 0.0 }
    } else {
        0.0
    };

    Ok(ComposerChunk {
        scan_start,
        scan_end,
        slices,
        zw_prefix: Vec::new(),
        zw_suffix: Vec::new(),
        trimmed_width: state.trimmed_w,
        full_width: state.full_w,
        gap_after: 0.0,
        total_spaces_w: state.total_spaces_w,
        internal_spaces_w: state.internal_spaces_w,
        has_internal_space: state.has_internal_space,
        ends_with_hyphen: state.ends_with_hyphen,
        auto_hyphen_width: 0.0,
        first_char_style: state.first_char_style,
        last_char_style: state.last_char_style,
        has_trailing_space: state.has_trailing_space,
        leading_top_punct_compress_w,
        trailing_overflow_punct_w,
    })
}

fn measure_chunk_slice(
    ctx: &LineBuildCtx<'_>,
    seg_atoms: &[LineAtom],
    slice: &ChunkSlice,
    is_last: bool,
    state: &mut ChunkMeasureState,
) -> Result<(), LayoutError> {
    match slice {
        ChunkSlice::Text {
            orig_idx,
            byte_start,
            byte_end,
        } => {
            let LineAtom::Text(txt) = &seg_atoms[*orig_idx] else {
                return Ok(());
            };
            let sub = &txt.text[*byte_start..*byte_end];
            measure_text_slice(ctx, sub, &txt.style, is_last, state)
        }
        ChunkSlice::Drawing(d) => {
            if state.first_char_style.is_none() {
                state.has_leading_non_text = true;
            }
            state.full_w += d.width_pt;
            state.trimmed_w = state.full_w;
            state.prev_text_end = None;
            state.last_char_style = None;
            state.ends_with_hyphen = false;
            state.has_trailing_space = false;
            Ok(())
        }
        ChunkSlice::AttachmentCard(c) => {
            if state.first_char_style.is_none() {
                state.has_leading_non_text = true;
            }
            state.full_w += c.card.rect.width();
            state.trimmed_w = state.full_w;
            state.prev_text_end = None;
            state.last_char_style = None;
            state.ends_with_hyphen = false;
            state.has_trailing_space = false;
            Ok(())
        }
        ChunkSlice::Math(m) => {
            if state.first_char_style.is_none() {
                state.has_leading_non_text = true;
            }
            state.full_w += m.math.rect.width();
            state.trimmed_w = state.full_w;
            state.prev_text_end = None;
            state.last_char_style = None;
            state.ends_with_hyphen = false;
            state.has_trailing_space = false;
            Ok(())
        }
        ChunkSlice::Ruby(r) => {
            if state.first_char_style.is_none() {
                state.has_leading_non_text = true;
            }
            state.full_w += r.ruby.inline_width_pt;
            state.trimmed_w = state.full_w;
            state.prev_text_end = None;
            state.last_char_style = None;
            state.ends_with_hyphen = false;
            state.has_trailing_space = false;
            Ok(())
        }
        ChunkSlice::OrnamentGroup(og) => {
            if state.first_char_style.is_none() {
                state.has_leading_non_text = true;
            }
            state.full_w += og.width_pt;
            state.trimmed_w = state.full_w;
            state.prev_text_end = None;
            state.last_char_style = None;
            state.ends_with_hyphen = false;
            state.has_trailing_space = false;
            Ok(())
        }
        ChunkSlice::NoteRef(nr) => {
            if state.first_char_style.is_none() {
                state.has_leading_non_text = true;
            }
            let label = resolve_note_ref_label(nr, ctx.note_marks, ctx.active_note_id);
            let nr_style = note_ref_run_style(nr);
            if !label.is_empty() {
                state.full_w += measure_text_advance(ctx, &label, &nr_style)?;
            }
            state.trimmed_w = state.full_w;
            state.prev_text_end = None;
            state.last_char_style = None;
            state.ends_with_hyphen = false;
            state.has_trailing_space = false;
            Ok(())
        }
        ChunkSlice::NoteSeparator(ns) => {
            if state.first_char_style.is_none() {
                state.has_leading_non_text = true;
            }
            state.full_w += note_separator_rule_width(ctx.col_width, ns.is_continuation);
            state.trimmed_w = state.full_w;
            state.prev_text_end = None;
            state.last_char_style = None;
            state.ends_with_hyphen = false;
            state.has_trailing_space = false;
            Ok(())
        }
        ChunkSlice::SoftHyphen(_) => {
            if is_last {
                state.ends_with_hyphen = true;
                state.has_trailing_space = false;
            }
            Ok(())
        }
    }
}

fn measure_text_slice(
    ctx: &LineBuildCtx<'_>,
    sub: &str,
    style: &ResolvedRunStyle,
    is_last: bool,
    state: &mut ChunkMeasureState,
) -> Result<(), LayoutError> {
    let gap = state
        .prev_text_end
        .as_ref()
        .and_then(|(pc, ps)| {
            sub.chars()
                .next()
                .map(|fc| {
                    cjk_boundary_gap(
                        *pc,
                        ps,
                        fc,
                        style,
                        ctx.para_style,
                        ctx.compat,
                        ctx.char_grid.grid_type,
                    )
                })
        })
        .unwrap_or(0.0);
    if state.first_char_style.is_none()
        && let Some(first_ch) = sub.chars().next()
    {
        state.first_char_style = Some((first_ch, style.clone()));
    }

    let full_piece_w = measure_text_advance(ctx, sub, style)?;
    let trimmed_sub = if ctx.compat.applies(CompatibilityRule::WrapTrailSpaces) {
        sub
    } else {
        sub.trim_end_matches(' ')
    };
    let trailing_spaces = sub.len() - trimmed_sub.len();
    let trimmed_piece_w = if trailing_spaces == 0 {
        full_piece_w
    } else if trimmed_sub.is_empty() {
        0.0
    } else {
        measure_text_advance(ctx, trimmed_sub, style)?
    };
    let trailing_space_w = (full_piece_w - trimmed_piece_w).max(0.0);

    let int_space_count = trimmed_sub.bytes().filter(|&b| b == b' ').count();
    let int_space_w = if int_space_count > 0 {
        state.has_internal_space = true;
        measure_text_advance(ctx, " ", style)? * int_space_count as f64
    } else {
        0.0
    };

    if is_last && trailing_spaces > 0 {
        state.trimmed_w = if trimmed_sub.is_empty() {
            state.trimmed_w
        } else {
            state.full_w + gap + trimmed_piece_w
        };
        state.internal_spaces_w += int_space_w;
        state.has_trailing_space = true;
        state.ends_with_hyphen = false;
    } else {
        state.trimmed_w = state.full_w + gap + full_piece_w;
        state.internal_spaces_w += int_space_w + trailing_space_w;
        state.has_trailing_space = false;
        if trailing_spaces > 0 {
            state.has_internal_space = true;
        }
        if is_last {
            state.ends_with_hyphen = sub.ends_with(['-', '\u{00AD}', '\u{2010}']);
        }
    }

    state.full_w += gap + full_piece_w;
    state.total_spaces_w += int_space_w + trailing_space_w;
    if let Some(last_ch) = sub.chars().last() {
        state.prev_text_end = Some((last_ch, style.clone()));
        state.last_char_style = Some((last_ch, style.clone()));
    }
    Ok(())
}

fn attach_zero_width_atoms(
    chunks: &mut [ComposerChunk],
    zw_atoms: Vec<AnchoredZeroWidth>,
) -> Vec<ZeroWidthKind> {
    if chunks.is_empty() {
        return zw_atoms.into_iter().map(|z| z.kind).collect();
    }
    let mut trailing = Vec::new();
    for zw in zw_atoms {
        let idx = chunks.partition_point(|c| c.scan_end <= zw.scan_pos);
        if idx < chunks.len() {
            chunks[idx].zw_prefix.push(zw.kind);
        } else if let Some(last) = chunks.last_mut() {
            last.zw_suffix.push(zw.kind);
        } else {
            trailing.push(zw.kind);
        }
    }
    trailing
}

fn populate_cjk_gaps(ctx: &LineBuildCtx<'_>, chunks: &mut [ComposerChunk]) {
    for i in 0..chunks.len().saturating_sub(1) {
        if chunks[i].has_trailing_space {
            continue;
        }
        if let (Some((lc, ls)), Some((fc, fs))) = (
            chunks[i].last_char_style.as_ref(),
            chunks[i + 1].first_char_style.as_ref(),
        ) {
            chunks[i].gap_after = cjk_boundary_gap(
                *lc,
                ls,
                *fc,
                fs,
                ctx.para_style,
                ctx.compat,
                ctx.char_grid.grid_type,
            );
        }
    }
}

fn build_prefix_sums(chunks: &[ComposerChunk]) -> (Vec<f64>, Vec<f64>) {
    let mut full = Vec::with_capacity(chunks.len() + 1);
    let mut space = Vec::with_capacity(chunks.len() + 1);
    full.push(0.0);
    space.push(0.0);
    for c in chunks {
        let prev_f = *full.last().unwrap_or(&0.0);
        let prev_s = *space.last().unwrap_or(&0.0);
        full.push(prev_f + c.full_width + c.gap_after);
        space.push(prev_s + c.total_spaces_w);
    }
    (full, space)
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

fn hyphen_bucket_count(limit: u16) -> usize {
    if limit == 0 {
        2
    } else {
        usize::from(limit).min(50) + 1
    }
}

fn state_index(fitness_class: u8, consec_hyphen: usize, buckets: usize) -> usize {
    usize::from(fitness_class.min(3)) * buckets + consec_hyphen.min(buckets - 1)
}

fn state_parts(idx: usize, buckets: usize) -> (u8, usize) {
    ((idx / buckets) as u8, idx % buckets)
}

fn fitness_class_for_ratio(r: f64) -> u8 {
    if r < -0.5 {
        0
    } else if r <= 0.5 {
        1
    } else if r <= 1.0 {
        2
    } else {
        3
    }
}

fn compose_single_segment(
    seg: &ForcedSegment<'_>,
    tok: &TokenizedSegment,
    cfg: SegmentComposeCfg,
    out_lines: &mut Vec<ComposedLogicalLine>,
) -> bool {
    if tok.chunks.is_empty() {
        let mut atoms = Vec::with_capacity(tok.trailing_zw.len() + 1);
        for zw in &tok.trailing_zw {
            atoms.push(zw.clone().into_atom());
        }
        if let Some(brk) = seg.trailing_break {
            atoms.push(LineAtom::Break(brk.clone()));
        }
        out_lines.push((atoms, seg.ended_manual, seg.ended_page));
        return true;
    }

    let passes = [
        DpPassOpt {
            max_stretch_ratio: Some(2.5),
            ws_max_stretch_ratio: Some(1.0 + FIT_EPS),
            allow_forced_overfull: false,
        },
        DpPassOpt {
            max_stretch_ratio: Some(8.0),
            ws_max_stretch_ratio: Some(8.0),
            allow_forced_overfull: false,
        },
        DpPassOpt {
            max_stretch_ratio: None,
            ws_max_stretch_ratio: None,
            allow_forced_overfull: true,
        },
    ];

    for pass in passes {
        if let Some(ranges) = run_knuth_plass_dp(tok, cfg, pass) {
            emit_segment_lines(seg, tok, &ranges, out_lines);
            return true;
        }
    }
    false
}

fn run_knuth_plass_dp(
    tok: &TokenizedSegment,
    cfg: SegmentComposeCfg,
    pass: DpPassOpt,
) -> Option<Vec<(usize, usize)>> {
    let n = tok.chunks.len();
    let buckets = hyphen_bucket_count(cfg.consecutive_hyphen_limit);
    let row_len = 4 * buckets;
    let mut dp: Vec<Vec<Option<DpNodeState>>> = vec![vec![None; row_len]; n + 1];
    dp[0][state_index(1, 0, buckets)] = Some(DpNodeState {
        cost: 0.0,
        prev_chunk: 0,
        prev_state: 0,
    });

    for i in 0..n {
        let avail = if cfg.is_first_segment && i == 0 {
            cfg.avail_line0
        } else {
            cfg.avail_subseq
        };
        let states_i = dp[i].clone();
        if states_i.iter().all(Option::is_none) {
            continue;
        }
        expand_node_transitions(tok, cfg, pass, avail, i, &states_i, &mut dp);
    }

    reconstruct_dp_ranges(&dp, n)
}

fn expand_node_transitions(
    tok: &TokenizedSegment,
    cfg: SegmentComposeCfg,
    pass: DpPassOpt,
    avail: f64,
    i: usize,
    states_i: &[Option<DpNodeState>],
    dp: &mut [Vec<Option<DpNodeState>>],
) {
    let n = tok.chunks.len();
    let max_j = (i + MAX_COMPOSER_LOOKAHEAD).min(n);
    let buckets = hyphen_bucket_count(cfg.consecutive_hyphen_limit);

    let top_compress = if cfg.is_first_segment && i == 0 && cfg.has_list_marker {
        0.0
    } else {
        tok.chunks[i].leading_top_punct_compress_w
    };

    for (j_offset, dp_row) in dp[(i + 1)..=max_j].iter_mut().enumerate() {
        let j = i + 1 + j_offset;
        let base_content_w = (tok.content_width(i, j) - top_compress).max(0.0);
        let hang_punct = tok.chunks[j - 1].trailing_overflow_punct_w;
        let spaces_w = tok.spaces_width(i, j);
        let shrink_allowance = if cfg.word_spacing.enabled {
            let desired = f64::from(cfg.word_spacing.desired_pct.max(1));
            let min_p = f64::from(cfg.word_spacing.min_pct);
            (spaces_w * (1.0 - min_p / desired)).max(0.0)
        } else {
            spaces_w * 0.4
        };
        if j > i + 1 && base_content_w - hang_punct > avail + shrink_allowance + 1.0 {
            break;
        }
        let extra_hyphen_w = if j < n {
            tok.chunks[j - 1].auto_hyphen_width
        } else {
            0.0
        };
        let raw_content_w = base_content_w + extra_hyphen_w;
        let content_w = if hang_punct > 0.0
            && raw_content_w > avail
            && raw_content_w - hang_punct <= avail + FIT_EPS
        {
            avail
        } else {
            raw_content_w
        };

        for (prev_s_idx, prev_opt) in states_i.iter().enumerate() {
            let Some(prev_node) = prev_opt else {
                continue;
            };
            let Some((step_cost, next_fc, next_consec)) = eval_dp_transition(
                tok,
                cfg,
                pass,
                TransitionIn {
                    avail,
                    i,
                    j,
                    content_w,
                    spaces_w,
                    prev_state_idx: prev_s_idx,
                },
            ) else {
                continue;
            };
            let total_cost = prev_node.cost + step_cost;
            let next_s_idx = state_index(next_fc, next_consec, buckets);
            let slot = &mut dp_row[next_s_idx];
            if should_replace_dp_state(*slot, total_cost, i, prev_s_idx) {
                *slot = Some(DpNodeState {
                    cost: total_cost,
                    prev_chunk: i,
                    prev_state: prev_s_idx,
                });
            }
        }
    }
}

fn should_replace_dp_state(
    existing: Option<DpNodeState>,
    new_cost: f64,
    new_prev_chunk: usize,
    new_prev_state: usize,
) -> bool {
    let Some(cur) = existing else {
        return true;
    };
    if new_cost < cur.cost - TIE_EPS {
        return true;
    }
    if (new_cost - cur.cost).abs() <= TIE_EPS {
        return (new_prev_chunk, new_prev_state) < (cur.prev_chunk, cur.prev_state);
    }
    false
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

fn compute_next_consecutive_hyphens(
    cur_hyphen: bool,
    prev_consec: usize,
    consecutive_hyphen_limit: u16,
    allow_single_forced: bool,
) -> Option<usize> {
    if !cur_hyphen {
        return Some(0);
    }
    if consecutive_hyphen_limit == 0 {
        return Some(1);
    }
    let limit = usize::from(consecutive_hyphen_limit);
    if prev_consec >= limit && !allow_single_forced {
        return None;
    }
    Some((prev_consec + 1).min(limit))
}

struct TransitionDemeritsCtx {
    cur_hyphen: bool,
    is_auto_hyphen: bool,
    is_justified: bool,
    prev_fc: u8,
    cur_fc: u8,
    prev_consec: usize,
}

fn eval_transition_extra_demerits(
    tok: &TokenizedSegment,
    cfg: SegmentComposeCfg,
    tr: TransitionIn,
    dctx: TransitionDemeritsCtx,
) -> f64 {
    let n = tok.chunks.len();
    let mut extra = 0.0_f64;
    if dctx.cur_hyphen {
        let hyph_penalty = if !dctx.is_auto_hyphen {
            SOFT_HYPHEN_PENALTY
        } else if dctx.is_justified {
            AUTO_HYPHEN_PENALTY
        } else {
            AUTO_HYPHEN_PENALTY.max(cfg.hyphenation_zone_pt.powi(2))
        };
        extra += hyph_penalty;
        if dctx.prev_consec > 0 {
            extra += CONSECUTIVE_HYPHEN_PENALTY;
        }
    }
    if tr.i > 0
        && dctx.is_justified
        && (i16::from(dctx.prev_fc) - i16::from(dctx.cur_fc)).abs() >= 2
    {
        extra += FITNESS_JUMP_PENALTY;
    }
    let is_single_chunk = tr.j == tr.i + 1;
    if tr.j == n
        && tr.i > 0
        && is_single_chunk
        && !tok.chunks[tr.i].has_internal_space
        && tr.content_w < tr.avail * 0.25
    {
        extra += ORPHAN_LAST_LINE_PENALTY;
    }
    extra
}

fn eval_dp_transition(
    tok: &TokenizedSegment,
    cfg: SegmentComposeCfg,
    pass: DpPassOpt,
    tr: TransitionIn,
) -> Option<(f64, u8, usize)> {
    let n = tok.chunks.len();
    let is_single_chunk = tr.j == tr.i + 1;
    let line_is_para_final = cfg.is_para_final_seg && tr.j == n;
    let line_is_unstretched_manual = !cfg.is_para_final_seg && tr.j == n && cfg.unstretched_manual;
    let is_justified = cfg.eff_align == ParagraphAlignment::Both
        && !line_is_para_final
        && !line_is_unstretched_manual;

    let (base_cost, cur_fc) = if is_justified {
        eval_justified_cost(
            tr.avail,
            tr.content_w,
            tr.spaces_w,
            is_single_chunk,
            cfg,
            pass,
        )?
    } else {
        eval_ragged_cost(
            tr.avail,
            tr.content_w,
            tr.j == n,
            is_single_chunk,
            pass.allow_forced_overfull,
        )?
    };

    let buckets = hyphen_bucket_count(cfg.consecutive_hyphen_limit);
    let (prev_fc, prev_consec) = state_parts(tr.prev_state_idx, buckets);
    let cur_hyphen = tr.j < n && tok.chunks[tr.j - 1].ends_with_hyphen;
    let is_auto_hyphen = tr.j < n && tok.chunks[tr.j - 1].auto_hyphen_width > 0.0;
    let next_consec = compute_next_consecutive_hyphens(
        cur_hyphen,
        prev_consec,
        cfg.consecutive_hyphen_limit,
        pass.allow_forced_overfull && is_single_chunk,
    )?;

    let extra = eval_transition_extra_demerits(
        tok,
        cfg,
        tr,
        TransitionDemeritsCtx {
            cur_hyphen,
            is_auto_hyphen,
            is_justified,
            prev_fc,
            cur_fc,
            prev_consec,
        },
    );
    Some((LINE_PENALTY + base_cost + extra, cur_fc, next_consec))
}

fn compute_adjustment_ratio(
    avail: f64,
    content_w: f64,
    spaces_w: f64,
    cfg: SegmentComposeCfg,
) -> Option<(f64, bool)> {
    let slack = avail - content_w;
    if slack >= -FIT_EPS {
        if slack <= FIT_EPS {
            return Some((0.0, false));
        }
        if cfg.word_spacing.enabled {
            let desired_pct = f64::from(cfg.word_spacing.desired_pct.max(1));
            let base_w = spaces_w * (100.0 / desired_pct);
            let max_stretch =
                (base_w * (f64::from(cfg.word_spacing.max_pct) / 100.0) - spaces_w).max(0.0);
            let ratio = if max_stretch > FIT_EPS {
                slack / max_stretch
            } else {
                10.0
            };
            return Some((ratio, false));
        }
        let ratio = if spaces_w > FIT_EPS {
            slack / (spaces_w * 0.5)
        } else {
            10.0
        };
        return Some((ratio, false));
    }
    if cfg.word_spacing.enabled && spaces_w > FIT_EPS {
        let desired_pct = f64::from(cfg.word_spacing.desired_pct.max(1));
        let base_w = spaces_w * (100.0 / desired_pct);
        let max_shrink =
            (spaces_w - base_w * (f64::from(cfg.word_spacing.min_pct) / 100.0)).max(0.0);
        if max_shrink > FIT_EPS
            && (cfg.allow_shrink || cfg.word_spacing.min_pct < cfg.word_spacing.desired_pct)
        {
            let ratio = slack / max_shrink;
            if ratio >= -1.0 - FIT_EPS {
                return Some((ratio, true));
            }
        }
        return None;
    }
    if cfg.allow_shrink && spaces_w > FIT_EPS {
        let max_shrink = spaces_w / 3.0;
        let ratio = slack / max_shrink;
        if ratio >= -1.0 - FIT_EPS {
            return Some((ratio, true));
        }
    }
    None
}

fn eval_justified_cost(
    avail: f64,
    content_w: f64,
    spaces_w: f64,
    is_single_chunk: bool,
    cfg: SegmentComposeCfg,
    pass: DpPassOpt,
) -> Option<(f64, u8)> {
    let Some((ratio, is_shrink)) = compute_adjustment_ratio(avail, content_w, spaces_w, cfg) else {
        if pass.allow_forced_overfull && is_single_chunk {
            return Some((
                OVERFULL_EMERGENCY_PENALTY + (content_w - avail).max(0.0).powi(2),
                0,
            ));
        }
        return None;
    };
    if is_shrink {
        let badness = 100.0 * ratio.abs().powi(3);
        return Some((badness, fitness_class_for_ratio(ratio)));
    }
    let effective_max_r = if cfg.word_spacing.enabled {
        pass.ws_max_stretch_ratio
    } else {
        pass.max_stretch_ratio
    };
    if !is_single_chunk && effective_max_r.is_some_and(|max_r| ratio > max_r) {
        return None;
    }
    let badness = 100.0 * ratio.min(20.0).powi(3);
    Some((badness, fitness_class_for_ratio(ratio)))
}

fn eval_ragged_cost(
    avail: f64,
    content_w: f64,
    is_seg_last: bool,
    is_single_chunk: bool,
    allow_forced_overfull: bool,
) -> Option<(f64, u8)> {
    let slack = avail - content_w;
    if slack < -FIT_EPS {
        if allow_forced_overfull && is_single_chunk {
            return Some((OVERFULL_EMERGENCY_PENALTY + (-slack).powi(2), 1));
        }
        return None;
    }
    let cost = if is_seg_last {
        0.0
    } else {
        slack.max(0.0).powi(2)
    };
    Some((cost, 1))
}

fn reconstruct_dp_ranges(dp: &[Vec<Option<DpNodeState>>], n: usize) -> Option<Vec<(usize, usize)>> {
    let mut best_s: Option<(usize, &DpNodeState)> = None;
    for (s_idx, node_opt) in dp[n].iter().enumerate() {
        let Some(node) = node_opt else {
            continue;
        };
        let replace = match best_s {
            None => true,
            Some((best_idx, best_node)) => {
                if node.cost < best_node.cost - TIE_EPS {
                    true
                } else if (node.cost - best_node.cost).abs() <= TIE_EPS {
                    (node.prev_chunk, s_idx) < (best_node.prev_chunk, best_idx)
                } else {
                    false
                }
            }
        };
        if replace {
            best_s = Some((s_idx, node));
        }
    }

    let (mut cur_s, _) = best_s?;
    let mut cur_j = n;
    let mut ranges = Vec::new();
    while cur_j > 0 {
        let node = dp[cur_j][cur_s]?;
        ranges.push((node.prev_chunk, cur_j));
        cur_j = node.prev_chunk;
        cur_s = node.prev_state;
    }
    ranges.reverse();
    Some(ranges)
}

fn build_synthetic_hyphen_atom(line_atoms: &[LineAtom]) -> Option<TextAtom> {
    let last_txt = line_atoms.iter().rev().find_map(|a| match a {
        LineAtom::Text(t) => Some(t),
        _ => None,
    })?;
    Some(TextAtom {
        node_id: last_txt.node_id,
        text: "-".to_owned(),
        utf16_start: last_txt.utf16_start.saturating_add(last_txt.utf16_len),
        utf16_len: 0,
        style: last_txt.style.clone(),
        hyperlink: last_txt.hyperlink.clone(),
        kind: PositionedRunKind::SyntheticHyphen,
        revision_decoration: last_txt.revision_decoration,
    })
}

fn emit_segment_lines(
    seg: &ForcedSegment<'_>,
    tok: &TokenizedSegment,
    ranges: &[(usize, usize)],
    out_lines: &mut Vec<ComposedLogicalLine>,
) {
    let last_line_idx = ranges.len().saturating_sub(1);
    for (line_pos, &(c_start, c_end)) in ranges.iter().enumerate() {
        let is_seg_last = line_pos == last_line_idx;
        let mut line_atoms = Vec::new();
        let mut open_text_span: Option<(usize, usize, usize)> = None;
        let line_chunk_count = c_end - c_start;

        for (offset, chunk) in tok.chunks[c_start..c_end].iter().enumerate() {
            for zw in &chunk.zw_prefix {
                flush_open_text_span(seg.atoms, &mut open_text_span, &mut line_atoms);
                line_atoms.push(zw.clone().into_atom());
            }
            for slice in &chunk.slices {
                emit_chunk_slice(seg.atoms, slice, &mut open_text_span, &mut line_atoms);
            }
            if !is_seg_last && offset + 1 == line_chunk_count && chunk.auto_hyphen_width > 0.0 {
                flush_open_text_span(seg.atoms, &mut open_text_span, &mut line_atoms);
                if let Some(syn) = build_synthetic_hyphen_atom(&line_atoms) {
                    line_atoms.push(LineAtom::Text(syn));
                }
            }
            for zw in &chunk.zw_suffix {
                flush_open_text_span(seg.atoms, &mut open_text_span, &mut line_atoms);
                line_atoms.push(zw.clone().into_atom());
            }
        }
        flush_open_text_span(seg.atoms, &mut open_text_span, &mut line_atoms);

        if is_seg_last {
            for zw in &tok.trailing_zw {
                line_atoms.push(zw.clone().into_atom());
            }
            if let Some(brk) = seg.trailing_break {
                line_atoms.push(LineAtom::Break(brk.clone()));
            }
            out_lines.push((line_atoms, seg.ended_manual, seg.ended_page));
        } else {
            out_lines.push((line_atoms, false, false));
        }
    }
}

fn emit_chunk_slice(
    seg_atoms: &[LineAtom],
    slice: &ChunkSlice,
    open_text_span: &mut Option<(usize, usize, usize)>,
    out: &mut Vec<LineAtom>,
) {
    match slice {
        ChunkSlice::Text {
            orig_idx,
            byte_start,
            byte_end,
        } => {
            if let Some((prev_idx, prev_s, prev_e)) = *open_text_span
                && prev_idx == *orig_idx
                && prev_e == *byte_start
            {
                *open_text_span = Some((prev_idx, prev_s, *byte_end));
                return;
            }
            flush_open_text_span(seg_atoms, open_text_span, out);
            *open_text_span = Some((*orig_idx, *byte_start, *byte_end));
        }
        ChunkSlice::SoftHyphen(sh) => {
            flush_open_text_span(seg_atoms, open_text_span, out);
            out.push(LineAtom::SoftHyphen(sh.clone()));
        }
        ChunkSlice::Drawing(d) => {
            flush_open_text_span(seg_atoms, open_text_span, out);
            out.push(LineAtom::Drawing(d.clone()));
        }
        ChunkSlice::AttachmentCard(c) => {
            flush_open_text_span(seg_atoms, open_text_span, out);
            out.push(LineAtom::AttachmentCard(c.clone()));
        }
        ChunkSlice::Math(m) => {
            flush_open_text_span(seg_atoms, open_text_span, out);
            out.push(LineAtom::Math(m.clone()));
        }
        ChunkSlice::Ruby(r) => {
            flush_open_text_span(seg_atoms, open_text_span, out);
            out.push(LineAtom::Ruby(r.clone()));
        }
        ChunkSlice::OrnamentGroup(og) => {
            flush_open_text_span(seg_atoms, open_text_span, out);
            out.push(LineAtom::OrnamentGroup(og.clone()));
        }
        ChunkSlice::NoteRef(nr) => {
            flush_open_text_span(seg_atoms, open_text_span, out);
            out.push(LineAtom::NoteRef(nr.clone()));
        }
        ChunkSlice::NoteSeparator(ns) => {
            flush_open_text_span(seg_atoms, open_text_span, out);
            out.push(LineAtom::NoteSeparator(ns.clone()));
        }
    }
}

fn flush_open_text_span(
    seg_atoms: &[LineAtom],
    open_text_span: &mut Option<(usize, usize, usize)>,
    out: &mut Vec<LineAtom>,
) {
    let Some((orig_idx, byte_start, byte_end)) = open_text_span.take() else {
        return;
    };
    let LineAtom::Text(orig) = &seg_atoms[orig_idx] else {
        return;
    };
    out.push(LineAtom::Text(slice_text_atom(orig, byte_start, byte_end)));
}

fn slice_text_atom(orig: &TextAtom, byte_start: usize, byte_end: usize) -> TextAtom {
    if byte_start == 0 && byte_end == orig.text.len() {
        return orig.clone();
    }
    let sub = &orig.text[byte_start..byte_end];
    let prefix_u16 = orig.text[..byte_start].encode_utf16().count() as u32;
    let slice_u16 = sub.encode_utf16().count() as u32;
    let (utf16_start, utf16_len) = if orig.kind == PositionedRunKind::Text {
        (orig.utf16_start.saturating_add(prefix_u16), slice_u16)
    } else {
        let clamped_prefix = prefix_u16.min(orig.utf16_len);
        let rem = orig.utf16_len.saturating_sub(clamped_prefix);
        (
            orig.utf16_start.saturating_add(clamped_prefix),
            slice_u16.min(rem),
        )
    };
    TextAtom {
        node_id: orig.node_id,
        text: sub.to_owned(),
        utf16_start,
        utf16_len,
        style: orig.style.clone(),
        hyperlink: orig.hyperlink.clone(),
        kind: orig.kind,
        revision_decoration: orig.revision_decoration,
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use rocx_contracts::{DropCapMode, NodeId, ParagraphComposerMode, PartId};
    use rocx_fonts::{DiscoveryMode, FontRegistry, ShapedTextMeasurer};
    use rocx_store::WML_NS;

    use super::*;
    use crate::CompatibilityProfile;
    use crate::cascade::{
        DropCapLayoutSpec, ParagraphAlignment, ResolvedParagraphStyle, ResolvedRunStyle,
    };
    use crate::line_break::{DEFAULT_FONT_FAMILY, EMPTY_KINSOKU_SETTINGS};
    use crate::section::CharGridSpec;

    fn test_compat(modern: bool) -> CompatibilityProfile {
        let compat_xml = if modern {
            r#"<w:compat><w:compatSetting w:name="compatibilityMode" w:uri="http://schemas.microsoft.com/office/word" w:val="15"/></w:compat>"#
        } else {
            ""
        };
        let doc = format!(
            r#"<w:document xmlns:w="{WML_NS}"><w:body><w:p/><w:sectPr/></w:body></w:document>"#
        );
        let styles = format!(r#"<w:styles xmlns:w="{WML_NS}"/>"#);
        let settings = format!(r#"<w:settings xmlns:w="{WML_NS}">{compat_xml}</w:settings>"#);
        let pkg = crate::tests::build_test_pkg(&doc, &styles, &settings, None, None);
        CompatibilityProfile::from_package(&pkg)
    }

    fn text_atom(text: &str, style: &ResolvedRunStyle) -> LineAtom {
        LineAtom::Text(TextAtom {
            node_id: NodeId(1),
            text: text.to_owned(),
            utf16_start: 0,
            utf16_len: text.encode_utf16().count() as u32,
            style: style.clone(),
            hyperlink: None,
            kind: PositionedRunKind::Text,
            revision_decoration: None,
        })
    }

    fn run_style(size_pt: f32) -> ResolvedRunStyle {
        let mut s = ResolvedRunStyle::default();
        s.font_family = Some(Arc::from(DEFAULT_FONT_FAMILY));
        s.font_size_pt = size_pt;
        s
    }

    fn make_para_style(
        alignment: ParagraphAlignment,
        default_run_style: ResolvedRunStyle,
        drop_cap: Option<DropCapLayoutSpec>,
    ) -> ResolvedParagraphStyle {
        let mut p = ResolvedParagraphStyle::default();
        p.alignment = alignment;
        p.default_run_style = default_run_style;
        p.drop_cap = drop_cap.map(Arc::new);
        p
    }

    fn build_ctx<'a>(
        part: &'a PartId,
        para_style: &'a ResolvedParagraphStyle,
        compat: &'a CompatibilityProfile,
        measurer: &'a ShapedTextMeasurer,
        col_width: f64,
    ) -> LineBuildCtx<'a> {
        LineBuildCtx {
            part_id: part,
            paragraph_id: NodeId(1),
            para_style,
            marker: None,
            col_width,
            default_tab_stop_pt: 36.0,
            compat,
            measurer,
            empty_ascent_pt: 11.0,
            empty_height_pt: 14.0,
            para_has_cjk: false,
            grid_pitch_pt: None,
            char_grid: CharGridSpec::default(),
            default_ea_font_size_pt: 10.0,
            kinsoku_settings: EMPTY_KINSOKU_SETTINGS,
            default_ea_lang: None,
            note_marks: None,
            active_note_id: None,
            display_math_align: None,
            change_markers: &[],
            ppr_change_author: None,
            has_section_break: false,
            no_wrap: false,
            vertical_mode: rocx_fonts::VerticalLayoutMode::Horizontal,
            paragraph_composer: ParagraphComposerMode::MultiLine,
            hyphenation: rocx_contracts::HyphenationSettings::default(),
            hyphenators: crate::line_break::bundled_hyphenator_registry(),
        }
    }

    #[test]
    fn ragged_balancing_avoids_extreme_short_intermediate_line() {
        let measurer =
            ShapedTextMeasurer::new(Arc::new(FontRegistry::new(DiscoveryMode::BundledOnly)));
        let part = PartId::new("word/document.xml").expect("part");
        let compat = test_compat(true);
        let style = run_style(11.0);
        let para_style = make_para_style(ParagraphAlignment::Left, style.clone(), None);
        let probe_ctx = build_ctx(&part, &para_style, &compat, &measurer, 400.0);
        let w_line0 = measure_text_advance(&probe_ctx, "alpha beta gamma", &style).expect("m");
        // Set col_width so Greedy packs "alpha beta gamma" on line 0 and strands "oo" alone
        // before "supercalifragilistic", while MultiLine pulls "gamma" onto line 1 with "oo".
        let ctx = build_ctx(&part, &para_style, &compat, &measurer, w_line0 + 2.0);
        let atoms = vec![text_atom(
            "alpha beta gamma oo supercalifragilistic trailing words",
            &style,
        )];
        let lines = compose_atoms_multi_line(&ctx, &atoms)
            .expect("compose")
            .expect("should produce multi-line breaks");
        assert!(lines.len() >= 3);
        let line_text = |idx: usize| -> String {
            lines[idx]
                .0
                .iter()
                .filter_map(|a| match a {
                    LineAtom::Text(t) => Some(t.text.as_str()),
                    _ => None,
                })
                .collect()
        };
        let l0 = line_text(0);
        let l1 = line_text(1);
        assert!(
            l1.trim().contains("gamma"),
            "expected MultiLine to balance line 1 by pulling 'gamma' down: l0={l0:?}, l1={l1:?}"
        );
    }

    #[test]
    fn soft_hyphen_and_consecutive_hyphen_penalties_govern_breaks() {
        let measurer =
            ShapedTextMeasurer::new(Arc::new(FontRegistry::new(DiscoveryMode::BundledOnly)));
        let part = PartId::new("word/document.xml").expect("part");
        let compat = test_compat(true);
        let style = run_style(11.0);
        let para_style = make_para_style(ParagraphAlignment::Both, style.clone(), None);
        let ctx = build_ctx(&part, &para_style, &compat, &measurer, 110.0);
        let shy = LineAtom::SoftHyphen(SoftHyphenAtom {
            node_id: NodeId(2),
            utf16_start: 10,
            utf16_len: 1,
        });
        let atoms = vec![
            text_atom("alpha beta su", &style),
            shy,
            text_atom("percalifragilistic ending words", &style),
        ];
        let lines = compose_atoms_multi_line(&ctx, &atoms)
            .expect("compose")
            .expect("multi-line");
        assert!(lines.len() >= 2);
        // SoftHyphen must be preserved in atom stream exactly once.
        let shy_count: usize = lines
            .iter()
            .flat_map(|l| l.0.iter())
            .filter(|a| matches!(a, LineAtom::SoftHyphen(_)))
            .count();
        assert_eq!(shy_count, 1);
    }

    #[test]
    fn justified_space_shrink_differs_between_modern_and_legacy_compat() {
        let measurer =
            ShapedTextMeasurer::new(Arc::new(FontRegistry::new(DiscoveryMode::BundledOnly)));
        let part = PartId::new("word/document.xml").expect("part");
        let modern = test_compat(true);
        let legacy = test_compat(false);
        let style = run_style(11.0);
        let para_style = make_para_style(ParagraphAlignment::Both, style.clone(), None);
        let sample = "word1 word2 word3 word4 word5";
        let w_sample = measure_text_advance(
            &build_ctx(&part, &para_style, &modern, &measurer, 300.0),
            sample,
            &style,
        )
        .expect("measure");
        // Set col_width 2pt narrower than natural width of 5 words so Modern shrinks into 1+tail vs 2 lines.
        let atoms = vec![text_atom(
            &format!("{sample} tail1 tail2 tail3 tail4 tail5"),
            &style,
        )];
        let ctx_modern = build_ctx(&part, &para_style, &modern, &measurer, w_sample - 2.0);
        let ctx_legacy = build_ctx(&part, &para_style, &legacy, &measurer, w_sample - 2.0);
        let res_modern = compose_atoms_multi_line(&ctx_modern, &atoms)
            .expect("modern")
            .expect("multi");
        let res_legacy = compose_atoms_multi_line(&ctx_legacy, &atoms)
            .expect("legacy")
            .expect("multi");
        let first_line_text = |res: &[(Vec<LineAtom>, bool, bool)]| -> String {
            res[0]
                .0
                .iter()
                .filter_map(|a| match a {
                    LineAtom::Text(t) => Some(t.text.as_str()),
                    _ => None,
                })
                .collect()
        };
        let fm = first_line_text(&res_modern);
        let fl = first_line_text(&res_legacy);
        assert!(
            fm.contains("word5") && !fl.contains("word5"),
            "Modern shrink fits 'word5' on line 0 whereas Legacy cannot: modern={fm:?}, legacy={fl:?}"
        );
    }

    #[test]
    fn fallback_returns_none_for_tabs_dropcap_single_line_and_oversized() {
        let measurer =
            ShapedTextMeasurer::new(Arc::new(FontRegistry::new(DiscoveryMode::BundledOnly)));
        let part = PartId::new("word/document.xml").expect("part");
        let compat = test_compat(true);
        let style = run_style(11.0);

        // Single-line paragraph -> Ok(None).
        let p_default = make_para_style(ParagraphAlignment::Left, style.clone(), None);
        let ctx_ok = build_ctx(&part, &p_default, &compat, &measurer, 400.0);
        assert!(
            compose_atoms_multi_line(&ctx_ok, &[text_atom("Short single line.", &style)])
                .expect("short")
                .is_none()
        );

        // Drop cap -> Ok(None).
        let p_drop = make_para_style(
            ParagraphAlignment::Left,
            style.clone(),
            Some(DropCapLayoutSpec {
                mode: DropCapMode::Dropped,
                lines: 3,
                distance_pt: 0.0,
            }),
        );
        let ctx_drop = build_ctx(&part, &p_drop, &compat, &measurer, 150.0);
        assert!(
            compose_atoms_multi_line(&ctx_drop, &[text_atom("a b c d e f g h i j", &style)])
                .expect("drop")
                .is_none()
        );

        // Tab -> Ok(None).
        let tab = LineAtom::Tab(crate::line_break::TabAtom {
            node_id: NodeId(2),
            utf16_start: 1,
            utf16_len: 1,
            style: style.clone(),
            positional: None,
        });
        assert!(
            compose_atoms_multi_line(
                &ctx_ok,
                &[text_atom("a", &style), tab, text_atom("b c d e", &style)],
            )
            .expect("tab")
            .is_none()
        );

        // Oversized (> MAX_COMPOSER_ITEMS) -> Ok(None).
        let huge = vec!["word"; MAX_COMPOSER_ITEMS + 10].join(" ");
        let ctx_narrow = build_ctx(&part, &p_default, &compat, &measurer, 150.0);
        assert!(
            compose_atoms_multi_line(&ctx_narrow, &[text_atom(&huge, &style)])
                .expect("huge")
                .is_none()
        );
    }

    #[test]
    fn multi_run_word_not_split_and_hidden_atoms_preserved() {
        let measurer =
            ShapedTextMeasurer::new(Arc::new(FontRegistry::new(DiscoveryMode::BundledOnly)));
        let part = PartId::new("word/document.xml").expect("part");
        let compat = test_compat(true);
        let style = run_style(11.0);
        let alt_style = run_style(13.0);
        let para_style = make_para_style(ParagraphAlignment::Left, style.clone(), None);
        let ctx = build_ctx(&part, &para_style, &compat, &measurer, 90.0);
        let hidden = LineAtom::Hidden(HiddenAtom {
            node_id: NodeId(9),
            utf16_start: 6,
            utf16_len: 3,
            style: style.clone(),
        });
        let atoms = vec![
            text_atom("First ", &style),
            hidden,
            text_atom("split", &style),
            text_atom("word ", &alt_style),
            text_atom("tail end", &style),
        ];
        let lines = compose_atoms_multi_line(&ctx, &atoms)
            .expect("compose")
            .expect("multi");
        let reconstructed: String = lines
            .iter()
            .flat_map(|l| l.0.iter())
            .filter_map(|a| match a {
                LineAtom::Text(t) => Some(t.text.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(reconstructed, "First splitword tail end");
        // Hidden atom preserved once and "split"+"word" landed on the same line.
        let hidden_cnt: usize = lines
            .iter()
            .flat_map(|l| l.0.iter())
            .filter(|a| matches!(a, LineAtom::Hidden(_)))
            .count();
        assert_eq!(hidden_cnt, 1);
        assert!(
            lines.iter().any(|l| {
                let s: String =
                    l.0.iter()
                        .filter_map(|a| match a {
                            LineAtom::Text(t) => Some(t.text.as_str()),
                            _ => None,
                        })
                        .collect();
                s.contains("splitword")
            }),
            "multi-run word 'split'+'word' must never break across run boundary"
        );
    }

    #[test]
    fn auto_hyphenation_consecutive_limit_and_word_spacing_bounds() {
        use crate::model::PositionedRunKind;
        use rocx_contracts::HyphenationSettings;

        let measurer =
            ShapedTextMeasurer::new(Arc::new(FontRegistry::new(DiscoveryMode::BundledOnly)));
        let part = PartId::new("word/document.xml").expect("part");
        let compat = test_compat(true);
        let style = run_style(11.0);
        let para_style = make_para_style(ParagraphAlignment::Both, style.clone(), None);

        let mut ctx = build_ctx(&part, &para_style, &compat, &measurer, 110.0);
        ctx.hyphenation = HyphenationSettings {
            auto_hyphenation: true,
            hyphenation_zone_twips: 60,
            consecutive_hyphen_limit: 1,
            word_spacing: WordSpacingControl {
                enabled: true,
                min_pct: 80,
                desired_pct: 100,
                max_pct: 140,
            },
            ..HyphenationSettings::default()
        };
        let atoms = vec![text_atom(
            "Alpha internationalization electroencephalography uncharacteristically beta gamma delta epsilon.",
            &style,
        )];
        let lines = compose_atoms_multi_line(&ctx, &atoms)
            .expect("compose")
            .expect("multi");

        let has_syn_hyphen = lines.iter().any(|l| {
            l.0.iter().any(|a| {
                matches!(
                    a,
                    LineAtom::Text(t)
                        if t.kind == PositionedRunKind::SyntheticHyphen && t.utf16_len == 0
                )
            })
        });
        assert!(
            has_syn_hyphen,
            "expected SyntheticHyphen atom from composer"
        );
        for pair in lines.windows(2) {
            let h0 = pair[0].0.iter().any(
                |a| matches!(a, LineAtom::Text(t) if t.kind == PositionedRunKind::SyntheticHyphen),
            );
            let h1 = pair[1].0.iter().any(
                |a| matches!(a, LineAtom::Text(t) if t.kind == PositionedRunKind::SyntheticHyphen),
            );
            assert!(
                !(h0 && h1),
                "consecutive_hyphen_limit=1 violated in DP composer"
            );
        }

        // Reject overly tight max_pct / shrink min_pct edge cases cleanly via compute_adjustment_ratio.
        let cfg_shrink = SegmentComposeCfg {
            is_first_segment: true,
            is_para_final_seg: true,
            has_list_marker: false,
            avail_line0: 100.0,
            avail_subseq: 100.0,
            eff_align: ParagraphAlignment::Both,
            allow_shrink: true,
            unstretched_manual: false,
            word_spacing: WordSpacingControl {
                enabled: true,
                min_pct: 85,
                desired_pct: 120,
                max_pct: 140,
            },
            consecutive_hyphen_limit: 0,
            hyphenation_zone_pt: 3.0,
        };
        let r_shrink = compute_adjustment_ratio(100.0, 120.0, 30.0, cfg_shrink);
        assert!(r_shrink.is_none());

        let cfg_stretch = SegmentComposeCfg {
            word_spacing: WordSpacingControl {
                enabled: true,
                min_pct: 80,
                desired_pct: 100,
                max_pct: 200,
            },
            ..cfg_shrink
        };
        let r_stretch = compute_adjustment_ratio(100.0, 80.0, 25.0, cfg_stretch);
        assert!(r_stretch.is_some());
    }

    #[test]
    fn multiline_composer_enforces_kinsoku_overflow_punct_and_top_line_punct() {
        let measurer =
            ShapedTextMeasurer::new(Arc::new(FontRegistry::new(DiscoveryMode::BundledOnly)));
        let part = PartId::new("word/document.xml").expect("part");
        let compat = test_compat(true);
        let style = run_style(12.0);

        // 1) overflowPunct lets trailing CJK period hang on line 0 when preceding text fits.
        let p_hang = make_para_style(ParagraphAlignment::Left, style.clone(), None);
        let ctx_probe = build_ctx(&part, &p_hang, &compat, &measurer, 400.0);
        let w_three = measure_text_advance(&ctx_probe, "あいう", &style).expect("w3");
        let w_four = measure_text_advance(&ctx_probe, "あいうえ", &style).expect("w4");
        assert!(w_four > w_three);
        let w_open_plus_2 = measure_text_advance(&ctx_probe, "「あい", &style).expect("w_open2");
        let w_open_1 = measure_text_advance(&ctx_probe, "「", &style).expect("w_open1");

        let atoms = vec![LineAtom::Text(TextAtom {
            node_id: NodeId(10),
            text: "あいう。えおかき".to_owned(),
            utf16_start: 0,
            utf16_len: 8,
            style: style.clone(),
            hyperlink: None,
            kind: PositionedRunKind::Text,
            revision_decoration: None,
        })];

        let ctx_hang = build_ctx(&part, &p_hang, &compat, &measurer, w_three + 0.5);
        let composed_hang = compose_atoms_multi_line(&ctx_hang, &atoms)
            .expect("compose hang")
            .expect("multi-line hang");
        let line0_hang: String = composed_hang[0]
            .0
            .iter()
            .filter_map(|a| match a {
                LineAtom::Text(t) => Some(t.text.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(line0_hang, "あいう。");

        // Disabling overflowPunct while keeping kinsoku forces 'う' to wrap with '。' onto line 1.
        let p_no_hang_xml = format!(
            r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:pPr><w:overflowPunct w:val="0"/></w:pPr><w:rPr><w:sz w:val="24"/></w:rPr></w:style></w:styles>"#
        );
        let doc_xml = format!(r#"<w:document xmlns:w="{WML_NS}"><w:body><w:p/></w:body></w:document>"#);
        let pkg_nh = crate::tests::build_test_pkg(
            &doc_xml,
            &p_no_hang_xml,
            &format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#),
            None,
            None,
        );
        let cascade_nh = crate::StyleCascade::from_package(&pkg_nh, &crate::ThemeCatalog::default(), &compat);
        let p_no_hang = cascade_nh.resolve_paragraph(Some("Normal"), None, None);
        let ctx_no_hang = build_ctx(&part, &p_no_hang, &compat, &measurer, w_three + 0.5);
        let composed_no_hang = compose_atoms_multi_line(&ctx_no_hang, &atoms)
            .expect("compose no hang")
            .expect("multi-line no hang");
        let line1_no_hang: String = composed_no_hang[1]
            .0
            .iter()
            .filter_map(|a| match a {
                LineAtom::Text(t) => Some(t.text.as_str()),
                _ => None,
            })
            .collect();
        assert!(
            !line1_no_hang.starts_with('。'),
            "kinsoku must prevent line 1 starting with '。': got {line1_no_hang:?}"
        );

        // 2) topLinePunct compresses leading opening bracket so an extra half-width fits on line 0.
        let top_styles = format!(
            r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:pPr><w:topLinePunct/><w:overflowPunct w:val="0"/></w:pPr><w:rPr><w:sz w:val="24"/></w:rPr></w:style></w:styles>"#
        );
        let pkg_top = crate::tests::build_test_pkg(
            &doc_xml,
            &top_styles,
            &format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#),
            None,
            None,
        );
        let cascade_top =
            crate::StyleCascade::from_package(&pkg_top, &crate::ThemeCatalog::default(), &compat);
        let p_top = cascade_top.resolve_paragraph(Some("Normal"), None, None);
        let tight_w = w_open_plus_2 - w_open_1 * 0.45;
        let top_atoms = vec![LineAtom::Text(TextAtom {
            node_id: NodeId(11),
            text: "「あいうえお".to_owned(),
            utf16_start: 0,
            utf16_len: 6,
            style,
            hyperlink: None,
            kind: PositionedRunKind::Text,
            revision_decoration: None,
        })];
        let ctx_top = build_ctx(&part, &p_top, &compat, &measurer, tight_w);
        let composed_top = compose_atoms_multi_line(&ctx_top, &top_atoms)
            .expect("compose top")
            .expect("multi-line top");
        let line0_top: String = composed_top[0]
            .0
            .iter()
            .filter_map(|a| match a {
                LineAtom::Text(t) => Some(t.text.as_str()),
                _ => None,
            })
            .collect();
        assert!(
            line0_top.starts_with("「あい"),
            "topLinePunct must compress leading '「' to fit '「あい': got {line0_top:?}"
        );
    }
}
