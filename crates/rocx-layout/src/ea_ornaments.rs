#![forbid(unsafe_code)]

//! East Asian inline ornaments: phonetic guides (`w:ruby`), `w:fitText`,
//! two-lines-in-one (`w:eastAsianLayout/@w:combine`), and Tate-chu-yoko (`w:eastAsianLayout/@w:vert`).

use std::sync::Arc;

use kurbo::Rect;
use rocx_contracts::{CombineBrackets, FitTextSpec, NodeId, PartId, RubyAlign};
use rocx_fonts::{
    GlyphSynthesis, ShapedRun, TextMeasurer, VerticalLayoutMode, VerticalRunOrientation,
};

use crate::LayoutError;
use crate::cascade::{ResolvedRunStyle, UnderlineStyle};
use crate::compat::CompatibilityProfile;
use crate::line_break::{
    LineAtom, TextAtom, effective_run_font_size, shape_slice_with_vertical, split_by_script,
    split_vertical_runs_in_slice,
};
use crate::model::{
    GlyphPositionSlot, PositionedRun, PositionedRunExtras, PositionedRunKind, RubyLayoutBox,
};
use crate::theme::RgbColor;
use crate::walker::{RubyRunPart, RubyWalkData};

#[derive(Debug, Clone)]
pub(crate) struct RubyAtom {
    pub(crate) node_id: NodeId,
    pub(crate) utf16_start: u32,
    pub(crate) utf16_len: u32,
    pub(crate) ruby: RubyLayoutBox,
}

#[derive(Debug, Clone)]
pub(crate) struct OrnamentGroupAtom {
    pub(crate) utf16_start: u32,
    pub(crate) utf16_len: u32,
    pub(crate) width_pt: f64,
    pub(crate) ascent_pt: f64,
    pub(crate) descent_pt: f64,
    pub(crate) runs: Arc<[PositionedRun]>,
}

pub(crate) struct EaLayoutEnv<'a> {
    pub(crate) part_id: &'a PartId,
    pub(crate) paragraph_id: NodeId,
    pub(crate) compat: &'a CompatibilityProfile,
    pub(crate) measurer: &'a dyn TextMeasurer,
    pub(crate) vertical_mode: VerticalLayoutMode,
    pub(crate) is_rtl: bool,
}

#[derive(Clone, Copy, PartialEq)]
enum GroupKind {
    None,
    FitText {
        width_pt: f32,
        id: Option<i32>,
    },
    Combine {
        id: Option<i32>,
        brackets: CombineBrackets,
    },
    TateChuYoko {
        id: Option<i32>,
        compress: bool,
    },
}

fn classify_text_atom(atom: &TextAtom, vertical_mode: VerticalLayoutMode) -> GroupKind {
    if atom.kind != PositionedRunKind::Text || atom.text.is_empty() {
        return GroupKind::None;
    }
    if let Some(ea) = atom.style.east_asian_layout() {
        if ea.combine {
            return GroupKind::Combine {
                id: ea.id,
                brackets: ea.combine_brackets,
            };
        }
        if ea.vert && vertical_mode.is_vertical_flow() {
            return GroupKind::TateChuYoko {
                id: ea.id,
                compress: ea.vert_compress,
            };
        }
    }
    if let Some(FitTextSpec { width_pt, id }) = atom.style.fit_text()
        && width_pt > 0.0
    {
        return GroupKind::FitText { width_pt, id };
    }
    GroupKind::None
}

fn kinds_can_merge(a: GroupKind, b: GroupKind) -> bool {
    match (a, b) {
        (GroupKind::FitText { id: Some(ia), .. }, GroupKind::FitText { id: Some(ib), .. }) => {
            ia == ib
        }
        (GroupKind::Combine { id: Some(ia), .. }, GroupKind::Combine { id: Some(ib), .. }) => {
            ia == ib
        }
        (
            GroupKind::TateChuYoko { id: Some(ia), .. },
            GroupKind::TateChuYoko { id: Some(ib), .. },
        ) => ia == ib,
        _ => false,
    }
}

/// Groups contiguous East Asian ornament `TextAtom`s (`fitText`, `combine`, `vert`) into atomic
/// `LineAtom::OrnamentGroup` items. Fast-path no-op when no EA ornaments exist.
pub(crate) fn group_ea_ornament_atoms(
    atoms: &mut Vec<LineAtom>,
    env: &EaLayoutEnv<'_>,
) -> Result<(), LayoutError> {
    let needs_work = atoms.iter().any(|a| match a {
        LineAtom::Text(t) => classify_text_atom(t, env.vertical_mode) != GroupKind::None,
        _ => false,
    });
    if !needs_work {
        return Ok(());
    }

    let old = std::mem::take(atoms);
    let mut out = Vec::with_capacity(old.len());
    let mut idx = 0usize;
    while idx < old.len() {
        let LineAtom::Text(ref first) = old[idx] else {
            out.push(old[idx].clone());
            idx += 1;
            continue;
        };
        let first_kind = classify_text_atom(first, env.vertical_mode);
        if first_kind == GroupKind::None {
            out.push(old[idx].clone());
            idx += 1;
            continue;
        }
        let mut end = idx + 1;
        while end < old.len() {
            let LineAtom::Text(ref next_t) = old[end] else {
                break;
            };
            let next_kind = classify_text_atom(next_t, env.vertical_mode);
            if !kinds_can_merge(first_kind, next_kind) {
                break;
            }
            end += 1;
        }
        let group_slice: Vec<&TextAtom> = old[idx..end]
            .iter()
            .filter_map(|a| match a {
                LineAtom::Text(t) => Some(t),
                _ => None,
            })
            .collect();
        let og = build_ornament_group(&group_slice, first_kind, env)?;
        out.push(LineAtom::OrnamentGroup(og));
        idx = end;
    }
    *atoms = out;
    Ok(())
}

fn build_ornament_group(
    group: &[&TextAtom],
    kind: GroupKind,
    env: &EaLayoutEnv<'_>,
) -> Result<OrnamentGroupAtom, LayoutError> {
    match kind {
        GroupKind::FitText { width_pt, .. } => {
            build_fit_text_group(group, f64::from(width_pt), env)
        }
        GroupKind::Combine { brackets, .. } => build_combined_lines_group(group, brackets, env),
        GroupKind::TateChuYoko { compress, .. } => build_tate_chu_yoko_group(group, compress, env),
        GroupKind::None => unreachable!("GroupKind::None filtered out"),
    }
}

struct RunShapeSpec<'a> {
    part_id: &'a PartId,
    paragraph_id: NodeId,
    text: &'a str,
    utf16_start: u32,
    style: &'a ResolvedRunStyle,
    orient_override: Option<VerticalRunOrientation>,
    is_rtl: bool,
    synthetic_text: bool,
}

fn shape_text_to_positioned_runs(
    spec: RunShapeSpec<'_>,
    x_start: f64,
    env: &EaLayoutEnv<'_>,
) -> Result<(f64, f64, f64, Vec<PositionedRun>), LayoutError> {
    let text = spec.text;
    let style = spec.style;
    if text.is_empty() {
        let size = effective_run_font_size(style);
        return Ok((
            0.0,
            f64::from(size) * 0.8,
            f64::from(size) * 0.2,
            Vec::new(),
        ));
    }
    let size = effective_run_font_size(style);
    let color = style.color.unwrap_or(RgbColor::new(0, 0, 0));
    let mut runs = Vec::new();
    let mut cur_x = x_start;
    let mut max_asc = f64::from(size) * 0.75;
    let mut max_desc = f64::from(size) * 0.2;

    let mut sub_byte = 0usize;
    for (sub_text, script) in split_by_script(text) {
        let v_segs = match spec.orient_override {
            Some(orient) => vec![(0usize, sub_text, orient)],
            None if env.vertical_mode == VerticalLayoutMode::Horizontal => {
                vec![(0usize, sub_text, VerticalRunOrientation::Horizontal)]
            }
            None => split_vertical_runs_in_slice(
                sub_text,
                style,
                script,
                env.vertical_mode,
                env.measurer,
            ),
        };
        for (v_rel, v_text, orient) in v_segs {
            let abs_b = sub_byte + v_rel;
            let prefix_u16 = text[..abs_b].encode_utf16().count() as u32;
            let seg_u16_start = spec.utf16_start.saturating_add(prefix_u16);
            let shaped = shape_slice_with_vertical(
                v_text,
                style,
                spec.is_rtl,
                script,
                env.compat,
                env.measurer,
                orient.is_upright_vertical(),
            )?;
            let run_asc = shaped.ascent_pt.max(f64::from(size) * 0.75);
            let run_desc = shaped.descent_pt.max(f64::from(size) * 0.2);
            max_asc = max_asc.max(run_asc);
            max_desc = max_desc.max(run_desc);
            append_shaped_spans(
                &shaped,
                &spec,
                (v_text, seg_u16_start, size, color, orient),
                &mut cur_x,
                &mut runs,
            );
        }
        sub_byte += sub_text.len();
    }
    Ok((cur_x - x_start, max_asc, max_desc, runs))
}

fn slice_utf16_range(text: &str, start_u16: u32, end_u16: u32) -> String {
    let mut out = String::new();
    let mut cur = 0u32;
    for ch in text.chars() {
        let next = cur.saturating_add(ch.len_utf16() as u32);
        if next > start_u16 && cur < end_u16 {
            out.push(ch);
        }
        cur = next;
    }
    out
}

fn append_shaped_spans(
    shaped: &ShapedRun,
    spec: &RunShapeSpec<'_>,
    (seg_text, base_u16_start, size, color, orient): (
        &str,
        u32,
        f32,
        RgbColor,
        VerticalRunOrientation,
    ),
    cur_x: &mut f64,
    out: &mut Vec<PositionedRun>,
) {
    let style = spec.style;
    let span_ranges: Vec<(usize, usize, rocx_fonts::FontKey, GlyphSynthesis)> =
        if shaped.font_spans.is_empty() {
            vec![(0, shaped.glyphs.len(), shaped.font_key, shaped.synthesis)]
        } else {
            shaped
                .font_spans
                .iter()
                .map(|s| (s.glyph_start, s.glyph_end, s.font_key, s.synthesis))
                .collect()
        };
    let mut last_idx = 0usize;
    for &(gs, ge, fk, syn) in &span_ranges {
        let gs = gs.clamp(last_idx, shaped.glyphs.len());
        let ge = ge.clamp(gs, shaped.glyphs.len());
        last_idx = ge;
        let mut glyphs = Vec::with_capacity(ge.saturating_sub(gs));
        let mut span_w = 0.0_f64;
        let mut min_u16 = u32::MAX;
        let mut max_u16_end = 0u32;
        for g in &shaped.glyphs[gs..ge] {
            let adv = if shaped.is_vertical {
                g.y_advance_pt.abs().max(f64::from(size))
            } else {
                g.x_advance_pt
            };
            let gx = *cur_x
                + span_w
                + if shaped.is_vertical {
                    0.0
                } else {
                    g.x_offset_pt
                };
            let gy = if shaped.is_vertical {
                0.0
            } else {
                g.y_offset_pt
            };
            let c_u16 = base_u16_start.saturating_add(g.cluster_utf16);
            let c_len = 1u16;
            min_u16 = min_u16.min(c_u16);
            max_u16_end = max_u16_end.max(c_u16.saturating_add(u32::from(c_len)));
            glyphs.push(GlyphPositionSlot {
                glyph_id: g.glyph_id,
                cluster_utf16: c_u16,
                x_pt: gx as f32,
                y_pt: gy as f32,
                advance_pt: adv as f32,
                utf16_len: c_len,
            });
            span_w += adv;
        }
        if glyphs.is_empty() && shaped.width_pt > 0.0 {
            span_w = shaped.width_pt;
        }
        let (run_u16_s, run_u16_l) = if min_u16 == u32::MAX {
            (base_u16_start, 0)
        } else {
            (min_u16, max_u16_end.saturating_sub(min_u16))
        };
        let synthetic_text = if spec.synthetic_text && !seg_text.is_empty() {
            let txt = if span_ranges.len() == 1 || min_u16 == u32::MAX {
                seg_text.to_owned()
            } else {
                slice_utf16_range(
                    seg_text,
                    min_u16.saturating_sub(base_u16_start),
                    max_u16_end.saturating_sub(base_u16_start),
                )
            };
            (!txt.is_empty()).then(|| Arc::new(txt))
        } else {
            None
        };
        out.push(PositionedRun {
            part_id: spec.part_id.clone(),
            paragraph_id: spec.paragraph_id,
            utf16_start: run_u16_s,
            utf16_len: run_u16_l,
            is_rtl: spec.is_rtl,
            x_pt: *cur_x,
            baseline_y_pt: 0.0,
            width_pt: span_w,
            ascent_pt: shaped.ascent_pt.max(f64::from(size) * 0.75),
            descent_pt: shaped.descent_pt.max(f64::from(size) * 0.2),
            font_key: fk,
            font_size_pt: size,
            synthesis: syn,
            color,
            underline: style.underline,
            underline_color: if style.underline == UnderlineStyle::None {
                None
            } else {
                style.underline_color()
            },
            strike: style.is_strike(),
            double_strike: style.is_double_strike(),
            baseline_shift_pt: style.baseline_shift_pt,
            vertical_align: style.vertical_align,
            kind: PositionedRunKind::Text,
            revision_decoration: None,
            hyperlink_target: None,
            glyphs: Arc::from(glyphs),
            extras: PositionedRunExtras::pack(
                style.variations().map(|v| Arc::new(v.to_vec())),
                synthetic_text,
                style.text_effects_arc(),
            ),
            vertical_orientation: orient,
            emphasis_mark: style.emphasis_mark(),
            legacy_effects: style.legacy_effects(),
        });
        *cur_x += span_w;
    }
}

fn collect_cluster_offsets(runs: &[PositionedRun]) -> Vec<(usize, usize, u32)> {
    let mut clusters = Vec::new();
    let mut prev_key: Option<u32> = None;
    for (ri, r) in runs.iter().enumerate() {
        for (gi, g) in r.glyphs.iter().enumerate() {
            if prev_key != Some(g.cluster_utf16) {
                clusters.push((ri, gi, g.cluster_utf16));
                prev_key = Some(g.cluster_utf16);
            }
        }
    }
    clusters
}

fn distribute_clusters_evenly(
    runs: &mut [PositionedRun],
    extra: f64,
    target_w: f64,
    mode: RubyAlign,
) {
    let clusters = collect_cluster_offsets(runs);
    let n = clusters.len();
    if n == 0 {
        return;
    }
    if n == 1 {
        shift_positioned_runs(runs, extra * 0.5, 0.0);
        if let Some(r) = runs.first_mut() {
            r.width_pt = target_w;
        }
        return;
    }
    let (lead, step) = if mode == RubyAlign::DistributeLetter {
        (0.0, extra / ((n - 1) as f64))
    } else {
        let gap = extra / (n as f64);
        (gap * 0.5, gap)
    };
    let mut cluster_idx_for_glyph: Vec<Vec<usize>> =
        runs.iter().map(|r| vec![0usize; r.glyphs.len()]).collect();
    let mut cur_c = 0usize;
    let mut prev_u16: Option<u32> = None;
    for (ri, r) in runs.iter().enumerate() {
        for (gi, g) in r.glyphs.iter().enumerate() {
            if let Some(pu) = prev_u16
                && pu != g.cluster_utf16
            {
                cur_c += 1;
            }
            prev_u16 = Some(g.cluster_utf16);
            cluster_idx_for_glyph[ri][gi] = cur_c;
        }
    }
    let origin_x = runs[0].x_pt;
    let runs_len = runs.len();
    for (ri, r) in runs.iter_mut().enumerate() {
        let first_c = cluster_idx_for_glyph[ri].first().copied().unwrap_or(0);
        let run_shift = lead + (first_c as f64) * step;
        let last_c = cluster_idx_for_glyph[ri].last().copied().unwrap_or(first_c);
        let internal_gaps = ((last_c.saturating_sub(first_c)) as f64) * step;
        let end_pad = if ri + 1 == runs_len && mode == RubyAlign::DistributeSpace {
            lead
        } else {
            0.0
        };
        if ri == 0 {
            r.x_pt = origin_x;
            r.width_pt += run_shift + internal_gaps + end_pad;
        } else {
            r.x_pt += run_shift;
            r.width_pt += internal_gaps + end_pad;
        }
        for (gi, g) in Arc::make_mut(&mut r.glyphs).iter_mut().enumerate() {
            let g_shift = lead + (cluster_idx_for_glyph[ri][gi] as f64) * step;
            g.x_pt = (f64::from(g.x_pt) + g_shift) as f32;
        }
    }
}

fn distribute_runs_to_width(
    runs: &mut [PositionedRun],
    current_w: f64,
    target_w: f64,
    mode: RubyAlign,
) {
    if runs.is_empty() || (current_w - target_w).abs() <= 1e-4 {
        return;
    }
    if current_w > target_w {
        let scale = (target_w / current_w).max(0.05);
        let origin_x = runs[0].x_pt;
        for r in runs.iter_mut() {
            r.x_pt = origin_x + (r.x_pt - origin_x) * scale;
            r.width_pt *= scale;
            for g in Arc::make_mut(&mut r.glyphs) {
                g.x_pt = (origin_x + (f64::from(g.x_pt) - origin_x) * scale) as f32;
                g.advance_pt = (f64::from(g.advance_pt) * scale) as f32;
            }
        }
        return;
    }
    let extra = target_w - current_w;
    match mode {
        RubyAlign::Left => {}
        RubyAlign::Right => shift_positioned_runs(runs, extra, 0.0),
        RubyAlign::Center | RubyAlign::RightVertical => {
            shift_positioned_runs(runs, extra * 0.5, 0.0)
        }
        RubyAlign::DistributeLetter | RubyAlign::DistributeSpace => {
            distribute_clusters_evenly(runs, extra, target_w, mode);
        }
    }
}

fn build_fit_text_group(
    group: &[&TextAtom],
    target_w: f64,
    env: &EaLayoutEnv<'_>,
) -> Result<OrnamentGroupAtom, LayoutError> {
    let mut all_runs = Vec::new();
    let mut cur_x = 0.0_f64;
    let mut max_asc = 0.0_f64;
    let mut max_desc = 0.0_f64;
    for atom in group {
        let (w, asc, desc, mut runs) = shape_text_to_positioned_runs(
            RunShapeSpec {
                part_id: env.part_id,
                paragraph_id: atom.node_id,
                text: &atom.text,
                utf16_start: atom.utf16_start,
                style: &atom.style,
                orient_override: None,
                is_rtl: env.is_rtl,
                synthetic_text: false,
            },
            cur_x,
            env,
        )?;
        for r in &mut runs {
            r.paragraph_id = env.paragraph_id;
            r.hyperlink_target = atom
                .hyperlink
                .as_ref()
                .map(|h| Arc::new(h.as_ref().to_owned()));
            r.revision_decoration = atom.revision_decoration;
        }
        cur_x += w;
        max_asc = max_asc.max(asc);
        max_desc = max_desc.max(desc);
        all_runs.extend(runs);
    }

    if cur_x > target_w + 1e-4 && cur_x > 0.0 {
        let ratio = target_w / cur_x;
        let mut rescaled_runs = Vec::new();
        let mut r_x = 0.0_f64;
        for atom in group {
            let mut scaled_style = atom.style.clone();
            let next_pct = (f64::from(scaled_style.horizontal_scale_pct) * ratio)
                .round()
                .clamp(1.0, 600.0) as u16;
            scaled_style.horizontal_scale_pct = next_pct;
            let (w, _, _, mut runs) = shape_text_to_positioned_runs(
                RunShapeSpec {
                    part_id: env.part_id,
                    paragraph_id: atom.node_id,
                    text: &atom.text,
                    utf16_start: atom.utf16_start,
                    style: &scaled_style,
                    orient_override: None,
                    is_rtl: env.is_rtl,
                    synthetic_text: false,
                },
                r_x,
                env,
            )?;
            for r in &mut runs {
                r.paragraph_id = env.paragraph_id;
                r.hyperlink_target = atom
                    .hyperlink
                    .as_ref()
                    .map(|h| Arc::new(h.as_ref().to_owned()));
                r.revision_decoration = atom.revision_decoration;
            }
            r_x += w;
            rescaled_runs.extend(runs);
        }
        all_runs = rescaled_runs;
        cur_x = r_x;
    }

    distribute_runs_to_width(&mut all_runs, cur_x, target_w, RubyAlign::DistributeLetter);

    let first = group[0];
    let last = group[group.len() - 1];
    let u16_end = last.utf16_start.saturating_add(last.utf16_len);
    Ok(OrnamentGroupAtom {
        utf16_start: first.utf16_start,
        utf16_len: u16_end.saturating_sub(first.utf16_start),
        width_pt: target_w,
        ascent_pt: max_asc,
        descent_pt: max_desc,
        runs: Arc::from(all_runs),
    })
}

fn split_combined_text_atoms(group: &[&TextAtom]) -> (String, String, u32) {
    let mut full = String::new();
    for a in group {
        full.push_str(&a.text);
    }
    let total_chars = full.chars().count();
    let split_chars = total_chars.div_ceil(2);
    let split_byte = full
        .char_indices()
        .nth(split_chars)
        .map_or(full.len(), |(idx, _)| idx);
    let upper = full[..split_byte].to_owned();
    let lower = full[split_byte..].to_owned();
    let upper_u16 = upper.encode_utf16().count() as u32;
    (upper, lower, upper_u16)
}

fn build_combined_lines_group(
    group: &[&TextAtom],
    brackets: CombineBrackets,
    env: &EaLayoutEnv<'_>,
) -> Result<OrnamentGroupAtom, LayoutError> {
    let first = group[0];
    let last = group[group.len() - 1];
    let u16_start = first.utf16_start;
    let u16_end = last.utf16_start.saturating_add(last.utf16_len);
    let base_size = effective_run_font_size(&first.style);
    let half_size = (base_size * 0.5).max(1.0);
    let (upper_text, lower_text, upper_u16) = split_combined_text_atoms(group);

    let mut upper_style = first.style.clone();
    upper_style.font_size_pt = half_size;
    upper_style.baseline_shift_pt += base_size * 0.43;

    let mut lower_style = first.style.clone();
    lower_style.font_size_pt = half_size;
    lower_style.baseline_shift_pt -= base_size * 0.15;

    let (open_str, close_str) = brackets.bracket_pair().unwrap_or(("", ""));
    let (open_w, open_asc, open_desc, mut open_runs) = if !open_str.is_empty() {
        shape_text_to_positioned_runs(
            RunShapeSpec {
                part_id: env.part_id,
                paragraph_id: env.paragraph_id,
                text: open_str,
                utf16_start: u16_start,
                style: &first.style,
                orient_override: None,
                is_rtl: env.is_rtl,
                synthetic_text: true,
            },
            0.0,
            env,
        )?
    } else {
        (0.0, 0.0, 0.0, Vec::new())
    };
    for r in &mut open_runs {
        r.utf16_len = 0;
        r.kind = PositionedRunKind::Text;
    }

    let (up_w, up_asc, _, mut up_runs) = shape_text_to_positioned_runs(
        RunShapeSpec {
            part_id: env.part_id,
            paragraph_id: env.paragraph_id,
            text: &upper_text,
            utf16_start: u16_start,
            style: &upper_style,
            orient_override: None,
            is_rtl: env.is_rtl,
            synthetic_text: false,
        },
        0.0,
        env,
    )?;
    let (lo_w, _, lo_desc, mut lo_runs) = shape_text_to_positioned_runs(
        RunShapeSpec {
            part_id: env.part_id,
            paragraph_id: env.paragraph_id,
            text: &lower_text,
            utf16_start: u16_start.saturating_add(upper_u16),
            style: &lower_style,
            orient_override: None,
            is_rtl: env.is_rtl,
            synthetic_text: false,
        },
        0.0,
        env,
    )?;

    let row_w = up_w.max(lo_w);
    let up_dx = open_w + 0.5 * (row_w - up_w);
    let lo_dx = open_w + 0.5 * (row_w - lo_w);
    shift_positioned_runs(&mut up_runs, up_dx, 0.0);
    shift_positioned_runs(&mut lo_runs, lo_dx, 0.0);

    let close_x = open_w + row_w;
    let (close_w, close_asc, close_desc, mut close_runs) = if !close_str.is_empty() {
        shape_text_to_positioned_runs(
            RunShapeSpec {
                part_id: env.part_id,
                paragraph_id: env.paragraph_id,
                text: close_str,
                utf16_start: u16_end,
                style: &first.style,
                orient_override: None,
                is_rtl: env.is_rtl,
                synthetic_text: true,
            },
            close_x,
            env,
        )?
    } else {
        (0.0, 0.0, 0.0, Vec::new())
    };
    for r in &mut close_runs {
        r.utf16_len = 0;
        r.kind = PositionedRunKind::Text;
    }

    let mut runs =
        Vec::with_capacity(open_runs.len() + up_runs.len() + lo_runs.len() + close_runs.len());
    runs.extend(open_runs);
    runs.extend(up_runs);
    runs.extend(lo_runs);
    runs.extend(close_runs);
    let hyperlink_target = first
        .hyperlink
        .as_ref()
        .map(|h| Arc::new(h.as_ref().to_owned()));
    for r in &mut runs {
        r.hyperlink_target = hyperlink_target.clone();
        r.revision_decoration = first.revision_decoration;
    }

    let full_asc = f64::from(base_size) * 0.85;
    let full_desc = f64::from(base_size) * 0.25;
    let shifted_up_asc = up_asc + f64::from(upper_style.baseline_shift_pt).max(0.0);
    let shifted_lo_desc = lo_desc + (-f64::from(lower_style.baseline_shift_pt)).max(0.0);
    Ok(OrnamentGroupAtom {
        utf16_start: u16_start,
        utf16_len: u16_end.saturating_sub(u16_start),
        width_pt: open_w + row_w + close_w,
        ascent_pt: full_asc.max(open_asc).max(close_asc).max(shifted_up_asc),
        descent_pt: full_desc
            .max(open_desc)
            .max(close_desc)
            .max(shifted_lo_desc),
        runs: Arc::from(runs),
    })
}

fn build_tate_chu_yoko_group(
    group: &[&TextAtom],
    compress: bool,
    env: &EaLayoutEnv<'_>,
) -> Result<OrnamentGroupAtom, LayoutError> {
    let first = group[0];
    let last = group[group.len() - 1];
    let u16_start = first.utf16_start;
    let u16_end = last.utf16_start.saturating_add(last.utf16_len);
    let mut full = String::new();
    for a in group {
        full.push_str(&a.text);
    }
    let base_size = effective_run_font_size(&first.style);
    let mut eff_style = first.style.clone();
    let (mut w, mut asc, mut desc, mut runs) = shape_text_to_positioned_runs(
        RunShapeSpec {
            part_id: env.part_id,
            paragraph_id: env.paragraph_id,
            text: &full,
            utf16_start: u16_start,
            style: &eff_style,
            orient_override: Some(VerticalRunOrientation::Horizontal),
            is_rtl: false,
            synthetic_text: false,
        },
        0.0,
        env,
    )?;

    let target_1em = f64::from(base_size);
    if compress && w > target_1em && w > 0.0 {
        let ratio = target_1em / w;
        eff_style.horizontal_scale_pct = (f64::from(eff_style.horizontal_scale_pct) * ratio)
            .round()
            .clamp(15.0, 100.0) as u16;
        let (sw, sa, sd, sruns) = shape_text_to_positioned_runs(
            RunShapeSpec {
                part_id: env.part_id,
                paragraph_id: env.paragraph_id,
                text: &full,
                utf16_start: u16_start,
                style: &eff_style,
                orient_override: Some(VerticalRunOrientation::Horizontal),
                is_rtl: false,
                synthetic_text: false,
            },
            0.0,
            env,
        )?;
        w = sw;
        asc = sa;
        desc = sd;
        runs = sruns;
        if w > target_1em {
            distribute_runs_to_width(&mut runs, w, target_1em, RubyAlign::Center);
            w = target_1em;
        }
    }

    let slot_advance = target_1em.max(asc + desc);
    let half_w = (w * 0.5).max(asc);
    let half_d = (w * 0.5).max(desc);
    for r in &mut runs {
        r.hyperlink_target = first
            .hyperlink
            .as_ref()
            .map(|h| Arc::new(h.as_ref().to_owned()));
        r.revision_decoration = first.revision_decoration;
    }

    Ok(OrnamentGroupAtom {
        utf16_start: u16_start,
        utf16_len: u16_end.saturating_sub(u16_start),
        width_pt: slot_advance,
        ascent_pt: half_w,
        descent_pt: half_d,
        runs: Arc::from(runs),
    })
}

fn shape_ruby_parts(
    parts: &[RubyRunPart],
    env: &EaLayoutEnv<'_>,
) -> Result<(f64, f64, f64, Vec<PositionedRun>, String), LayoutError> {
    let mut cur_x = 0.0_f64;
    let mut max_asc = 0.0_f64;
    let mut max_desc = 0.0_f64;
    let mut runs = Vec::new();
    let mut plain = String::new();
    for part in parts {
        plain.push_str(&part.text);
        let (w, asc, desc, mut part_runs) = shape_text_to_positioned_runs(
            RunShapeSpec {
                part_id: env.part_id,
                paragraph_id: env.paragraph_id,
                text: &part.text,
                utf16_start: 0,
                style: &part.style,
                orient_override: None,
                is_rtl: env.is_rtl,
                synthetic_text: true,
            },
            cur_x,
            env,
        )?;
        for r in &mut part_runs {
            r.revision_decoration = part.revision_decoration;
            r.utf16_len = 0;
        }
        cur_x += w;
        max_asc = max_asc.max(asc);
        max_desc = max_desc.max(desc);
        runs.extend(part_runs);
    }
    Ok((cur_x, max_asc, max_desc, runs, plain))
}

pub(crate) fn layout_ruby_atom(
    node_id: NodeId,
    utf16_start: u32,
    data: &RubyWalkData,
    fallback_style: &ResolvedRunStyle,
    env: &EaLayoutEnv<'_>,
) -> Result<RubyAtom, LayoutError> {
    let (base_w, mut base_asc, mut base_desc, mut base_runs, base_text) =
        shape_ruby_parts(&data.base_runs, env)?;
    let (rt_w, rt_asc, rt_desc, mut rt_runs, rt_text) = shape_ruby_parts(&data.rt_runs, env)?;

    let fallback_base_sz = f64::from(
        data.hps_base_pt
            .unwrap_or_else(|| effective_run_font_size(fallback_style)),
    );
    let fallback_rt_sz = f64::from(data.hps_pt.unwrap_or((fallback_base_sz * 0.5) as f32));
    if data.base_runs.is_empty() {
        base_asc = fallback_base_sz * 0.8;
        base_desc = fallback_base_sz * 0.2;
    }

    let inline_w = base_w.max(rt_w).max(1.0);
    if rt_w < inline_w {
        distribute_runs_to_width(&mut rt_runs, rt_w, inline_w, data.align);
    }
    if base_w < inline_w {
        distribute_runs_to_width(&mut base_runs, base_w, inline_w, data.align);
    }

    let default_raise = if env.vertical_mode.is_vertical_flow() {
        0.5 * fallback_base_sz + 0.5 * fallback_rt_sz + 1.0
    } else {
        base_asc + rt_desc + 0.5
    };
    let raise_pt = data.hps_raise_pt.map_or(default_raise, f64::from);

    let (ascent_pt, descent_pt) = if env.vertical_mode.is_vertical_flow() {
        let half_col = (raise_pt + 0.5 * fallback_rt_sz).max(0.5 * fallback_base_sz);
        (half_col, half_col)
    } else {
        let asc = base_asc.max(raise_pt + rt_asc);
        (asc, base_desc)
    };

    // In local horizontal coordinates before line placement:
    // y = 0 is top of RubyLayoutBox, y = ascent_pt is base baseline, y = ascent_pt - raise_pt is rt baseline.
    shift_positioned_runs(&mut base_runs, 0.0, ascent_pt);
    shift_positioned_runs(&mut rt_runs, 0.0, ascent_pt - raise_pt);

    let box_layout = RubyLayoutBox {
        rect: Rect::new(0.0, 0.0, inline_w, ascent_pt + descent_pt),
        inline_width_pt: inline_w,
        ascent_pt,
        descent_pt,
        align: data.align,
        raise_pt,
        base_runs: Arc::from(base_runs),
        rt_runs: Arc::from(rt_runs),
        vertical_mode: env.vertical_mode,
        base_text: Arc::from(base_text),
        rt_text: Arc::from(rt_text),
    };

    Ok(RubyAtom {
        node_id,
        utf16_start,
        utf16_len: 1,
        ruby: box_layout,
    })
}

pub(crate) fn shift_positioned_runs(runs: &mut [PositionedRun], dx: f64, dy: f64) {
    if dx == 0.0 && dy == 0.0 {
        return;
    }
    for r in runs {
        r.x_pt += dx;
        r.baseline_y_pt += dy;
        for g in Arc::make_mut(&mut r.glyphs) {
            g.x_pt += dx as f32;
            g.y_pt += dy as f32;
        }
    }
}

fn orient_single_ruby_run(
    r: &mut PositionedRun,
    target_cx: f64,
    (old_sp_x, new_sp_y, inline_w, col_len): (f64, f64, f64, f64),
    btt: bool,
) {
    let run_local_x = r.x_pt - old_sp_x;
    match r.vertical_orientation {
        VerticalRunOrientation::RotatedCw90 => {
            r.x_pt = target_cx - 0.5 * (r.ascent_pt - r.descent_pt);
            r.baseline_y_pt = new_sp_y + run_local_x;
            for g in Arc::make_mut(&mut r.glyphs) {
                let g_local = f64::from(g.x_pt) - old_sp_x;
                g.x_pt = r.x_pt as f32;
                g.y_pt = (new_sp_y + g_local) as f32;
            }
        }
        VerticalRunOrientation::RotatedCcw90 => {
            r.x_pt = target_cx + 0.5 * (r.ascent_pt - r.descent_pt);
            r.baseline_y_pt = col_len - (old_sp_x + run_local_x);
            for g in Arc::make_mut(&mut r.glyphs) {
                let g_local = f64::from(g.x_pt) - old_sp_x;
                g.x_pt = r.x_pt as f32;
                g.y_pt = (col_len - (old_sp_x + g_local)) as f32;
            }
        }
        VerticalRunOrientation::UprightVertical | VerticalRunOrientation::Horizontal => {
            r.vertical_orientation = VerticalRunOrientation::UprightVertical;
            r.x_pt = target_cx;
            r.baseline_y_pt = if btt {
                new_sp_y + inline_w - run_local_x
            } else {
                new_sp_y + run_local_x
            };
            for g in Arc::make_mut(&mut r.glyphs) {
                let g_local = f64::from(g.x_pt) - old_sp_x;
                g.x_pt = target_cx as f32;
                g.y_pt = if btt {
                    (new_sp_y + inline_w - g_local) as f32
                } else {
                    (new_sp_y + g_local) as f32
                };
            }
        }
    }
}

/// Transforms a `RubyLayoutBox` into vertical page coordinates inside `orient_line_box_vertical`.
pub(crate) fn orient_ruby_box_vertical(
    rb: &mut RubyLayoutBox,
    line_h: f64,
    col_len: f64,
    old_sp_x: f64,
    new_sp_y: f64,
    btt: bool,
) {
    let cx_base = 0.5 * line_h;
    let cx_rt = if btt {
        cx_base - rb.raise_pt
    } else {
        cx_base + rb.raise_pt
    };
    let inline_w = rb.inline_width_pt;
    let geom = (old_sp_x, new_sp_y, inline_w, col_len);
    for r in Arc::make_mut(&mut rb.base_runs) {
        orient_single_ruby_run(r, cx_base, geom, btt);
    }
    for r in Arc::make_mut(&mut rb.rt_runs) {
        orient_single_ruby_run(r, cx_rt, geom, btt);
    }
    rb.rect = Rect::new(0.0, new_sp_y, line_h, new_sp_y + inline_w);
}
