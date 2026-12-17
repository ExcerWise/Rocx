use super::{
    Arc, AttachmentCardAtom, BTreeSet, BorderBox, CharGridSpec, CompatibilityProfile, DrawingAtom,
    FormattingMarkBox, FormattingMarkKind, HyphenationSettings, InlineSpacerBox, LineBuildCtx,
    ListMarkerImage, MathAtom, NodeId, NoteRefAtom, NoteSeparatorAtom, OrnamentGroupAtom,
    ParagraphAlignment, PartId, PositionedRun, PositionedRunKind, ResolvedParagraphStyle,
    ResolvedRunStyle, RevisionDecoration, RubyAtom, ShadingBox, TabLeaderBox,
    VerticalRunOrientation, WordSpacingControl, effective_run_font_size,
    push_glyph_formatting_marks, push_spacer_formatting_marks, push_unmapped_bidi_marks,
};

#[derive(Clone, Copy)]
pub(super) struct RunGlyphMarkRef {
    pub(super) run_idx: usize,
    pub(super) glyph_idx: usize,
    pub(super) kind: FormattingMarkKind,
}

#[derive(Clone, Copy)]
pub(super) struct UnmappedBidiMarkRef {
    pub(super) run_idx: usize,
    pub(super) fallback_glyph_idx: Option<usize>,
    pub(super) is_rtl: bool,
    pub(super) font_size_pt: f32,
}

#[derive(Clone, Copy)]
pub(super) struct SpacerMarkRef {
    pub(super) spacer_idx: usize,
    pub(super) kind: FormattingMarkKind,
    pub(super) font_size_pt: f32,
}

#[derive(Clone, Copy)]
pub(super) struct PointMarkRef {
    pub(super) kind: FormattingMarkKind,
    pub(super) x_pt: f64,
    pub(super) font_size_pt: f32,
}

#[derive(Default)]
pub(super) struct LineMarkCollector {
    pub(super) run_glyph_marks: Vec<RunGlyphMarkRef>,
    pub(super) unmapped_bidi_marks: Vec<UnmappedBidiMarkRef>,
    pub(super) spacer_marks: Vec<SpacerMarkRef>,
    pub(super) point_marks: Vec<PointMarkRef>,
}

impl LineMarkCollector {
    pub(super) fn merge_segment(
        &mut self,
        other: Self,
        run_base: usize,
        spacer_base: usize,
        shift: f64,
    ) {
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

    pub(super) fn finalize(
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

pub(super) struct SegmentOut<'a> {
    pub(super) runs: &'a mut Vec<PositionedRun>,
    pub(super) spacers: &'a mut Vec<InlineSpacerBox>,
    pub(super) shadings: &'a mut Vec<ShadingBox>,
    pub(super) inline_borders: &'a mut Vec<BorderBox>,
    pub(super) word_space_glyphs: &'a mut BTreeSet<(usize, usize)>,
    pub(super) marks: &'a mut LineMarkCollector,
    pub(super) max_line_gap_pt: &'a mut f64,
    pub(super) first_decimal_x_pt: &'a mut Option<f64>,
}

pub(super) struct SpanSlice<'a> {
    pub(super) byte_start: usize,
    pub(super) utf16_start: u32,
    pub(super) utf16_len: u32,
    pub(super) style: &'a ResolvedRunStyle,
    pub(super) hyperlink: Option<&'a Arc<str>>,
    pub(super) kind: PositionedRunKind,
    pub(super) revision_decoration: Option<RevisionDecoration>,
}

pub(super) enum VisualEntry<'a> {
    Span(SpanSlice<'a>),
    Drawing(&'a DrawingAtom),
    AttachmentCard(&'a AttachmentCardAtom),
    Math(&'a MathAtom),
    Ruby(&'a RubyAtom),
    OrnamentGroup(&'a OrnamentGroupAtom),
    NoteRef(&'a NoteRefAtom),
    NoteSeparator(&'a NoteSeparatorAtom),
}

pub(super) struct SegByteTarget<'a> {
    pub(super) byte_start: usize,
    pub(super) byte_end: usize,
    pub(super) entry: VisualEntry<'a>,
}

pub(super) struct BidiVisualRangeInput<'a> {
    pub(super) ctx: &'a LineBuildCtx<'a>,
    pub(super) seg_text: &'a str,
    pub(super) targets: &'a [SegByteTarget<'a>],
    pub(super) vis_range: std::ops::Range<usize>,
    pub(super) is_rtl: bool,
    pub(super) pen_x: f64,
}

pub(super) struct SubrunEmitSpec<'a> {
    pub(super) part_id: &'a PartId,
    pub(super) paragraph_id: NodeId,
    pub(super) text: &'a str,
    pub(super) utf16_start: u32,
    pub(super) source_utf16_len: u32,
    pub(super) is_rtl: bool,
    pub(super) x_pt: f64,
    pub(super) style: &'a ResolvedRunStyle,
    pub(super) hyperlink: Option<&'a Arc<str>>,
    pub(super) kind: PositionedRunKind,
    pub(super) revision_decoration: Option<RevisionDecoration>,
    pub(super) para_style: &'a ResolvedParagraphStyle,
    pub(super) para_has_cjk: bool,
    pub(super) compat: &'a CompatibilityProfile,
    pub(super) hyphenation: HyphenationSettings,
    pub(super) char_grid: CharGridSpec,
    pub(super) default_ea_font_size_pt: f64,
    pub(super) vertical_orientation: VerticalRunOrientation,
}

pub(super) struct TopLinePunctTargets<'a> {
    pub(super) runs: &'a mut [PositionedRun],
    pub(super) spacers: &'a mut [InlineSpacerBox],
    pub(super) shadings: &'a mut [ShadingBox],
    pub(super) inline_borders: &'a mut [BorderBox],
    pub(super) point_marks: &'a mut [PointMarkRef],
}

#[derive(Default)]
pub(super) struct TextMarkOffsets {
    pub(super) spaces: Vec<u32>,
    pub(super) nbsps: Vec<u32>,
    pub(super) bidis: Vec<u32>,
}

pub(super) fn collect_space_utf16_offsets(text: &str, include_nbsp: bool) -> Vec<u32> {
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

pub(super) struct LineAlignSpec {
    pub(super) align: ParagraphAlignment,
    pub(super) is_rtl: bool,
    pub(super) start_rel: f64,
    pub(super) end_rel: f64,
    pub(super) is_last_line: bool,
    pub(super) ended_by_manual_break: bool,
    pub(super) ended_by_page_break: bool,
    pub(super) unstretched_manual_breaks: bool,
    pub(super) page_break_lines_stretch: bool,
    pub(super) forget_last_tab_alignment: bool,
    pub(super) allow_justified_shrink: bool,
    pub(super) word_spacing: WordSpacingControl,
}

pub(super) struct LineAlignTargets<'a> {
    pub(super) runs: &'a mut [PositionedRun],
    pub(super) spacers: &'a mut [InlineSpacerBox],
    pub(super) shadings: &'a mut [ShadingBox],
    pub(super) inline_borders: &'a mut [BorderBox],
    pub(super) point_marks: &'a mut [PointMarkRef],
    pub(super) tab_leaders: &'a mut [TabLeaderBox],
    pub(super) list_bullet_image: Option<&'a mut ListMarkerImage>,
}

pub(super) struct EligibleWordSpaces {
    pub(super) spaces: BTreeSet<(usize, usize)>,
    pub(super) effective_end: f64,
    pub(super) left_trim: f64,
}

#[derive(Debug, Clone, Copy)]
pub(super) struct JustificationSlot {
    pub(super) run_idx: usize,
    pub(super) glyph_idx: usize,
    pub(super) orig_right_x: f64,
    pub(super) delta_x: f64,
}
