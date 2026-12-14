#![forbid(unsafe_code)]

//! DrawingML WordArt text warp (`a:prstTxWarp`) path flattening, bounded subdivision,
//! parametric warping across 37 presets, and styled path emission.

use std::f64::consts::PI;

use kurbo::{Affine, BezPath, PathEl, Point, Rect};
use rocx_fonts::FontRegistry;
use rocx_layout::{BlockBox, PositionedRun, TextWarpPreset, TextWarpSpec};

use crate::effects::paint_styled_warped_path;
use crate::{PageDisplayList, PositionedGlyph, Rgba8};

/// Maximum vertices allowed for a single flattened+subdivided glyph outline.
pub(crate) const MAX_WARP_VERTICES_PER_GLYPH: usize = 512;
/// Maximum vertices allowed across an entire warped run.
pub(crate) const MAX_WARP_VERTICES_PER_RUN: usize = 16_384;
/// Maximum glyphs warped in a single WordArt drawing box.
pub(crate) const MAX_WARP_GLYPHS_PER_DRAWING: usize = 512;

const MAX_WARP_COORD_PT: f64 = 100_000.0;
const MAX_LINE_SUBDIVISIONS: usize = 32;

/// Context for warping textbox runs inside a `DrawingBox` with `a:prstTxWarp`.
#[derive(Debug, Clone)]
pub(crate) struct WordArtWarpContext {
    pub warp: TextWarpSpec,
    pub box_rect: Rect,
    pub text_y_bounds: (f64, f64),
    pub remaining_glyph_budget: usize,
}

impl WordArtWarpContext {
    pub(crate) fn from_blocks(warp: &TextWarpSpec, box_rect: Rect, blocks: &[BlockBox]) -> Option<Self> {
        if warp.preset.is_identity() || !rect_is_positive_finite(box_rect) {
            return None;
        }
        let y_bounds = compute_blocks_y_bounds(blocks)?;
        Some(Self {
            warp: warp.clone(),
            box_rect,
            text_y_bounds: y_bounds,
            remaining_glyph_budget: MAX_WARP_GLYPHS_PER_DRAWING,
        })
    }

    pub(crate) fn from_runs(warp: &TextWarpSpec, box_rect: Rect, runs: &[PositionedRun]) -> Option<Self> {
        if warp.preset.is_identity() || !rect_is_positive_finite(box_rect) {
            return None;
        }
        let y_bounds = compute_runs_y_bounds(runs)?;
        Some(Self {
            warp: warp.clone(),
            box_rect,
            text_y_bounds: y_bounds,
            remaining_glyph_budget: MAX_WARP_GLYPHS_PER_DRAWING,
        })
    }
}

fn rect_is_positive_finite(r: Rect) -> bool {
    r.x0.is_finite()
        && r.y0.is_finite()
        && r.x1.is_finite()
        && r.y1.is_finite()
        && r.width() > 0.1
        && r.height() > 0.1
}

fn compute_runs_y_bounds(runs: &[PositionedRun]) -> Option<(f64, f64)> {
    use rocx_fonts::VerticalRunOrientation;

    let mut y0 = f64::INFINITY;
    let mut y1 = f64::NEG_INFINITY;
    for r in runs {
        if r.glyphs.is_empty() {
            continue;
        }
        let shift = if r.baseline_shift_pt.is_finite() {
            f64::from(r.baseline_shift_pt)
        } else {
            0.0
        };
        let asc = r.ascent_pt.max(f64::from(r.font_size_pt) * 0.72);
        let desc = r.descent_pt.max(f64::from(r.font_size_pt) * 0.18);
        if !(asc.is_finite() && desc.is_finite()) {
            continue;
        }
        if r.vertical_orientation == VerticalRunOrientation::Horizontal {
            let by = r.baseline_y_pt - shift;
            if by.is_finite() {
                y0 = y0.min(by - asc);
                y1 = y1.max(by + desc);
            }
        }
        for g in r.glyphs.iter() {
            let gy = f64::from(g.y_pt);
            if !gy.is_finite() {
                continue;
            }
            let adv = f64::from(g.advance_pt.max(0.0));
            match r.vertical_orientation {
                VerticalRunOrientation::Horizontal => {
                    y0 = y0.min(gy - shift - asc);
                    y1 = y1.max(gy - shift + desc);
                }
                VerticalRunOrientation::UprightVertical => {
                    y0 = y0.min(gy - asc);
                    y1 = y1.max(gy + desc);
                }
                VerticalRunOrientation::RotatedCw90 => {
                    y0 = y0.min(gy);
                    y1 = y1.max(gy + adv.max(desc));
                }
                VerticalRunOrientation::RotatedCcw90 => {
                    y0 = y0.min(gy - adv.max(asc));
                    y1 = y1.max(gy);
                }
            }
        }
    }
    (y0.is_finite() && y1.is_finite() && y1 > y0).then_some((y0, y1))
}

fn compute_blocks_y_bounds(blocks: &[BlockBox]) -> Option<(f64, f64)> {
    let mut y0 = f64::INFINITY;
    let mut y1 = f64::NEG_INFINITY;
    for blk in blocks {
        if let BlockBox::Paragraph(para) = blk {
            for line in para.lines.iter() {
                if let Some((ly0, ly1)) = compute_runs_y_bounds(&line.runs) {
                    y0 = y0.min(ly0);
                    y1 = y1.max(ly1);
                }
            }
        }
    }
    (y0.is_finite() && y1.is_finite() && y1 > y0).then_some((y0, y1))
}

/// Extracts, flattens/subdivides within strict vertex bounds, warps, and paints a run
/// inside a WordArt box, returning the primary semantic command index for PDF `ActualText`.
pub(crate) fn paint_warped_run(
    warp_ctx: &mut WordArtWarpContext,
    fonts: &FontRegistry,
    run: &PositionedRun,
    glyphs: &[PositionedGlyph],
    base_color: Rgba8,
    dark_canvas: bool,
    list: &mut PageDisplayList,
) -> Option<usize> {
    if glyphs.is_empty() || warp_ctx.remaining_glyph_budget == 0 {
        return None;
    }
    let mapped: Vec<(u32, Affine)> = glyphs
        .iter()
        .filter(|g| g.x.is_finite() && g.y.is_finite())
        .map(|g| (g.glyph_id, Affine::translate((f64::from(g.x), f64::from(g.y)))))
        .collect();
    let input = WarpedGlyphsInput {
        run,
        glyphs: &mapped,
        base_color,
        dark_canvas,
    };
    paint_warped_run_glyphs(warp_ctx, fonts, &input, list)
}

/// Page-space glyph outline batch input for warped WordArt painting.
pub(crate) struct WarpedGlyphsInput<'a> {
    pub run: &'a PositionedRun,
    pub glyphs: &'a [(u32, Affine)],
    pub base_color: Rgba8,
    pub dark_canvas: bool,
}

/// Extracts glyph outlines transformed directly into page coordinates via per-glyph
/// `Affine` transforms, flattens/subdivides within vertex caps, warps, and paints.
pub(crate) fn paint_warped_run_glyphs(
    warp_ctx: &mut WordArtWarpContext,
    fonts: &FontRegistry,
    input: &WarpedGlyphsInput<'_>,
    list: &mut PageDisplayList,
) -> Option<usize> {
    if input.glyphs.is_empty() || warp_ctx.remaining_glyph_budget == 0 {
        return None;
    }
    let min_dim = warp_ctx.box_rect.width().min(warp_ctx.box_rect.height());
    let max_seg_len = (min_dim.max(8.0) * 0.04).clamp(1.0, 4.0);
    let mut warped_run_path = BezPath::new();
    let mut run_vertices = 0_usize;
    let coords = input.run.variation_coords();

    for &(glyph_id, page_xf) in input.glyphs {
        if warp_ctx.remaining_glyph_budget == 0 || run_vertices >= MAX_WARP_VERTICES_PER_RUN {
            break;
        }
        if !page_xf.as_coeffs().iter().all(|c| c.is_finite()) {
            continue;
        }
        let Some(mut outline) = fonts.glyph_outline_styled_with_variations(
            input.run.font_key,
            glyph_id,
            input.run.font_size_pt,
            input.run.synthesis,
            coords,
        ) else {
            continue;
        };
        if outline.elements().is_empty() {
            continue;
        }
        warp_ctx.remaining_glyph_budget -= 1;
        outline.apply_affine(page_xf);

        let remaining_run = MAX_WARP_VERTICES_PER_RUN.saturating_sub(run_vertices);
        let glyph_cap = MAX_WARP_VERTICES_PER_GLYPH.min(remaining_run);
        let flattened = flatten_and_subdivide(&outline, max_seg_len, glyph_cap);
        for el in flattened.elements() {
            match *el {
                PathEl::MoveTo(p) => {
                    run_vertices += 1;
                    warped_run_path.move_to(warp_point(
                        &warp_ctx.warp,
                        warp_ctx.box_rect,
                        warp_ctx.text_y_bounds,
                        p,
                    ));
                }
                PathEl::LineTo(p) => {
                    run_vertices += 1;
                    warped_run_path.line_to(warp_point(
                        &warp_ctx.warp,
                        warp_ctx.box_rect,
                        warp_ctx.text_y_bounds,
                        p,
                    ));
                }
                PathEl::ClosePath => {
                    warped_run_path.close_path();
                }
                PathEl::QuadTo(..) | PathEl::CurveTo(..) => {}
            }
        }
    }

    if warped_run_path.elements().is_empty() {
        return None;
    }
    paint_styled_warped_path(
        &warped_run_path,
        input.run,
        input.base_color,
        input.dark_canvas,
        list,
    )
}

/// Flattens Bézier curves and subdivides long straight edges within `max_vertices`.
pub(crate) fn flatten_and_subdivide(
    path: &BezPath,
    max_seg_len: f64,
    max_vertices: usize,
) -> BezPath {
    if max_vertices == 0 || path.elements().is_empty() {
        return BezPath::new();
    }
    let mut flat = flatten_with_tolerance(path, 0.25, max_vertices);
    if flat.elements().len() >= max_vertices {
        flat = flatten_with_tolerance(path, 1.0, max_vertices);
    }
    subdivide_polyline(&flat, max_seg_len, max_vertices)
}

fn flatten_with_tolerance(path: &BezPath, tol: f64, max_vertices: usize) -> BezPath {
    let mut out = BezPath::new();
    let mut count = 0_usize;
    kurbo::flatten(path.elements().iter().copied(), tol.max(0.1), |el| {
        if count >= max_vertices {
            return;
        }
        match el {
            PathEl::MoveTo(p) => {
                count += 1;
                out.move_to(p);
            }
            PathEl::LineTo(p) => {
                count += 1;
                out.line_to(p);
            }
            PathEl::ClosePath => {
                out.close_path();
            }
            PathEl::QuadTo(..) | PathEl::CurveTo(..) => {}
        }
    });
    out
}

fn subdivide_polyline(flat: &BezPath, max_seg_len: f64, max_vertices: usize) -> BezPath {
    let mut out = BezPath::new();
    let mut verts = 0_usize;
    let mut start_pt: Option<Point> = None;
    let mut cur_pt: Option<Point> = None;
    let seg_lim = max_seg_len.max(0.5);

    for &el in flat.elements() {
        if verts >= max_vertices {
            break;
        }
        match el {
            PathEl::MoveTo(p) => {
                out.move_to(p);
                verts += 1;
                start_pt = Some(p);
                cur_pt = Some(p);
            }
            PathEl::LineTo(p) => {
                if let Some(prev) = cur_pt {
                    verts += emit_subdivided_edge(&mut out, prev, p, seg_lim, max_vertices - verts);
                } else {
                    out.line_to(p);
                    verts += 1;
                }
                cur_pt = Some(p);
            }
            PathEl::ClosePath => {
                if let (Some(prev), Some(st)) = (cur_pt, start_pt) {
                    let dist = prev.distance(st);
                    if dist > seg_lim && verts + 2 < max_vertices {
                        let room = max_vertices.saturating_sub(verts);
                        let steps = ((dist / seg_lim).ceil() as usize).clamp(2, MAX_LINE_SUBDIVISIONS).min(room + 1);
                        for i in 1..steps {
                            let t = (i as f64) / (steps as f64);
                            out.line_to(prev.lerp(st, t));
                            verts += 1;
                        }
                    }
                }
                out.close_path();
                cur_pt = start_pt;
            }
            PathEl::QuadTo(..) | PathEl::CurveTo(..) => {}
        }
    }
    out
}

fn emit_subdivided_edge(
    out: &mut BezPath,
    p0: Point,
    p1: Point,
    seg_lim: f64,
    room: usize,
) -> usize {
    if room == 0 {
        return 0;
    }
    let dist = p0.distance(p1);
    let steps = if dist > seg_lim && room >= 2 {
        ((dist / seg_lim).ceil() as usize)
            .clamp(1, MAX_LINE_SUBDIVISIONS)
            .min(room)
    } else {
        1
    };
    for i in 1..=steps {
        let t = (i as f64) / (steps as f64);
        out.line_to(p0.lerp(p1, t));
    }
    steps
}

/// Evaluates the bounded parametric WordArt warp `W(pt)` inside `dst_rect`.
#[must_use]
pub(crate) fn warp_point(
    warp: &TextWarpSpec,
    dst_rect: Rect,
    src_y_bounds: (f64, f64),
    pt: Point,
) -> Point {
    if !rect_is_positive_finite(dst_rect) || !pt.x.is_finite() || !pt.y.is_finite() {
        return Point::ZERO;
    }
    let w = dst_rect.width();
    let h = dst_rect.height();
    let u = ((pt.x - dst_rect.x0) / w).clamp(-0.1, 1.1);
    let y_span = (src_y_bounds.1 - src_y_bounds.0).max(1.0);
    let v = ((pt.y - src_y_bounds.0) / y_span).clamp(-0.25, 1.25);

    let (nx, ny) = eval_normalized_warp(warp, u, v);
    let out_x = (dst_rect.x0 + nx * w).clamp(-MAX_WARP_COORD_PT, MAX_WARP_COORD_PT);
    let out_y = (dst_rect.y0 + ny * h).clamp(-MAX_WARP_COORD_PT, MAX_WARP_COORD_PT);
    Point::new(
        if out_x.is_finite() { out_x } else { dst_rect.x0 },
        if out_y.is_finite() { out_y } else { dst_rect.y0 },
    )
}

fn eval_normalized_warp(warp: &TextWarpSpec, u: f64, v: f64) -> (f64, f64) {
    match warp.preset {
        TextWarpPreset::NoShape | TextWarpPreset::Plain => (u, v),
        TextWarpPreset::ArchUp => eval_arch_up(u, v, warp.adj1, 0.55),
        TextWarpPreset::ArchUpPour => {
            let inner = pct_adj(warp.adj2, 0.50).clamp(0.15, 0.85);
            eval_arch_up(u, v, warp.adj1, inner)
        }
        TextWarpPreset::ArchDown => eval_arch_down(u, v, warp.adj1, 0.55),
        TextWarpPreset::ArchDownPour => {
            let inner = pct_adj(warp.adj2, 0.50).clamp(0.15, 0.85);
            eval_arch_down(u, v, warp.adj1, inner)
        }
        TextWarpPreset::Circle => eval_circle(u, v, warp.adj1, 0.55),
        TextWarpPreset::CirclePour => {
            let inner = pct_adj(warp.adj2, 0.50).clamp(0.15, 0.85);
            eval_circle(u, v, warp.adj1, inner)
        }
        TextWarpPreset::Button => eval_button(u, v, warp.adj1, 0.55),
        TextWarpPreset::ButtonPour => {
            let inner = pct_adj(warp.adj2, 0.45).clamp(0.15, 0.85);
            eval_button(u, v, warp.adj1, inner)
        }
        _ => eval_envelope_warp(warp, u, v),
    }
}

fn eval_arch_up(u: f64, v: f64, adj1: Option<f64>, inner_frac: f64) -> (f64, f64) {
    let start_deg = adj1
        .map_or(180.0, |raw| (raw / 60_000.0).clamp(180.0, 265.0));
    let sweep = 2.0 * (270.0 - start_deg);
    let theta = (start_deg + u * sweep).to_radians();
    let r = 1.0 - v * (1.0 - inner_frac);
    (0.5 + 0.5 * r * theta.cos(), 1.0 + r * theta.sin())
}

fn eval_arch_down(u: f64, v: f64, adj1: Option<f64>, inner_frac: f64) -> (f64, f64) {
    let end_deg = adj1
        .map_or(0.0, |raw| (raw / 60_000.0).clamp(0.0, 85.0));
    let start_deg = 180.0 - end_deg;
    let theta = (start_deg - u * (start_deg - end_deg)).to_radians();
    let r = inner_frac + v * (1.0 - inner_frac);
    (0.5 + 0.5 * r * theta.cos(), r * theta.sin())
}

fn eval_circle(u: f64, v: f64, adj1: Option<f64>, inner_frac: f64) -> (f64, f64) {
    let start_deg = adj1
        .map_or(-180.0, |raw| (raw / 60_000.0).clamp(-359.0, 359.0));
    let theta = (start_deg + u * 360.0).to_radians();
    let r = 1.0 - v * (1.0 - inner_frac);
    (0.5 + 0.5 * r * theta.cos(), 0.5 + 0.5 * r * theta.sin())
}

fn eval_button(u: f64, v: f64, adj1: Option<f64>, inner_frac: f64) -> (f64, f64) {
    let start_deg = adj1
        .map_or(195.0, |raw| (raw / 60_000.0).clamp(180.0, 260.0));
    let sweep = 2.0 * (270.0 - start_deg);
    let theta = (start_deg + u * sweep).to_radians();
    let r = 1.0 - v * (1.0 - inner_frac);
    (0.5 + 0.5 * r * theta.cos(), 0.78 + 0.78 * r * theta.sin())
}

fn eval_envelope_warp(warp: &TextWarpSpec, u: f64, v: f64) -> (f64, f64) {
    let (fx, y_top, y_bot) = match warp.preset {
        TextWarpPreset::CurveUp => {
            let s = pct_adj(warp.adj1, 0.45).clamp(0.05, 0.85);
            (u, 0.0, 1.0 - s * u * u)
        }
        TextWarpPreset::CurveDown => {
            let s = pct_adj(warp.adj1, 0.45).clamp(0.05, 0.85);
            let t = 1.0 - u;
            (u, 0.0, 1.0 - s * t * t)
        }
        TextWarpPreset::CanUp => {
            let s = pct_adj(warp.adj1, 0.25).clamp(0.0, 0.65);
            let lift = s * (1.0 - (PI * u).sin());
            (u, lift, (1.0 - s) + lift)
        }
        TextWarpPreset::CanDown => {
            let s = pct_adj(warp.adj1, 0.25).clamp(0.0, 0.65);
            let drop = s * (PI * u).sin();
            (u, drop, (1.0 - s) + drop)
        }
        TextWarpPreset::Wave1 => wave_envelope(u, v, warp, 1.0, 0.0),
        TextWarpPreset::Wave2 => wave_envelope(u, v, warp, 1.0, PI),
        TextWarpPreset::Wave4 => wave_envelope(u, v, warp, 2.0, 0.0),
        TextWarpPreset::DoubleWave1 => wave_envelope(u, v, warp, 2.0, PI * 0.5),
        TextWarpPreset::Inflate => {
            let s = pct_adj(warp.adj1, 0.1875).clamp(0.0, 0.45);
            let edge = s * (2.0 * u - 1.0).powi(2);
            (u, edge, 1.0 - edge)
        }
        TextWarpPreset::Deflate => {
            let s = pct_adj(warp.adj1, 0.1875).clamp(0.0, 0.45);
            let mid = s * (1.0 - (2.0 * u - 1.0).powi(2));
            (u, mid, 1.0 - mid)
        }
        TextWarpPreset::InflateBottom => {
            let s = pct_adj(warp.adj1, 0.375).clamp(0.0, 0.75);
            let edge = s * (2.0 * u - 1.0).powi(2);
            (u, 0.0, 1.0 - edge)
        }
        TextWarpPreset::DeflateBottom => {
            let s = pct_adj(warp.adj1, 0.375).clamp(0.0, 0.75);
            let mid = s * (1.0 - (2.0 * u - 1.0).powi(2));
            (u, 0.0, 1.0 - mid)
        }
        TextWarpPreset::InflateTop => {
            let s = pct_adj(warp.adj1, 0.375).clamp(0.0, 0.75);
            let edge = s * (2.0 * u - 1.0).powi(2);
            (u, edge, 1.0)
        }
        TextWarpPreset::DeflateTop => {
            let s = pct_adj(warp.adj1, 0.375).clamp(0.0, 0.75);
            let mid = s * (1.0 - (2.0 * u - 1.0).powi(2));
            (u, mid, 1.0)
        }
        TextWarpPreset::Chevron => {
            let s = pct_adj(warp.adj1, 0.25).clamp(0.0, 0.65);
            let lift = s * (1.0 - (2.0 * u - 1.0).abs());
            (u, s - lift, 1.0 - lift)
        }
        TextWarpPreset::ChevronInverted => {
            let s = pct_adj(warp.adj1, 0.25).clamp(0.0, 0.65);
            let drop = s * (1.0 - (2.0 * u - 1.0).abs());
            (u, drop, (1.0 - s) + drop)
        }
        TextWarpPreset::Triangle => {
            let s = pct_adj(warp.adj1, 0.5).clamp(0.05, 0.95);
            (u, s * (2.0 * u - 1.0).abs(), 1.0)
        }
        TextWarpPreset::TriangleInverted => {
            let s = pct_adj(warp.adj1, 0.5).clamp(0.05, 0.95);
            (u, 0.0, 1.0 - s * (2.0 * u - 1.0).abs())
        }
        TextWarpPreset::SlantUp => {
            let s = pct_adj(warp.adj1, 0.55).clamp(0.0, 0.9);
            (u, (1.0 - u) * s, 1.0 - u * s)
        }
        TextWarpPreset::SlantDown => {
            let s = pct_adj(warp.adj1, 0.55).clamp(0.0, 0.9);
            (u, u * s, 1.0 - (1.0 - u) * s)
        }
        TextWarpPreset::CascadeUp => {
            let s = pct_adj(warp.adj1, 0.55).clamp(0.0, 0.9);
            (u, 0.0, 1.0 - s * u)
        }
        TextWarpPreset::CascadeDown => {
            let s = pct_adj(warp.adj1, 0.55).clamp(0.0, 0.9);
            (u, 0.0, (1.0 - s) + s * u)
        }
        TextWarpPreset::FadeRight => {
            let s = pct_adj(warp.adj1, 0.33333).clamp(0.0, 0.48);
            (u, s * u, 1.0 - s * u)
        }
        TextWarpPreset::FadeLeft => {
            let s = pct_adj(warp.adj1, 0.33333).clamp(0.0, 0.48);
            (u, s * (1.0 - u), 1.0 - s * (1.0 - u))
        }
        TextWarpPreset::FadeUp => {
            let s = pct_adj(warp.adj1, 0.33333).clamp(0.0, 0.48);
            let top_x = s + (1.0 - 2.0 * s) * u;
            let fx = (1.0 - v) * top_x + v * u;
            (fx, 0.0, 1.0)
        }
        TextWarpPreset::FadeDown => {
            let s = pct_adj(warp.adj1, 0.33333).clamp(0.0, 0.48);
            let bot_x = s + (1.0 - 2.0 * s) * u;
            let fx = (1.0 - v) * u + v * bot_x;
            (fx, 0.0, 1.0)
        }
        TextWarpPreset::Stop => {
            let s = pct_adj(warp.adj1, 0.25).clamp(0.01, 0.45);
            let t = if u < s {
                (s - u) / s
            } else if u > 1.0 - s {
                (u - (1.0 - s)) / s
            } else {
                0.0
            };
            (u, s * t, 1.0 - s * t)
        }
        _ => (u, 0.0, 1.0),
    };
    (fx, y_top + v * (y_bot - y_top))
}

fn wave_envelope(
    u: f64,
    v: f64,
    warp: &TextWarpSpec,
    cycles: f64,
    phase: f64,
) -> (f64, f64, f64) {
    let amp = pct_adj(warp.adj1, 0.125).clamp(0.0, 0.45);
    let slant = pct_adj(warp.adj2, 0.0).clamp(-0.35, 0.35);
    let dy = amp * (2.0 * PI * cycles * u + phase).sin();
    let fx = u + slant * (0.5 - v);
    (fx, amp + dy, (1.0 - amp) + dy)
}

fn pct_adj(raw: Option<f64>, default: f64) -> f64 {
    raw.map_or(default, |v| {
        let f = v / 100_000.0;
        if f.is_finite() { f } else { default }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::{BTreeMap, BTreeSet};
    use std::sync::Arc;
    use kurbo::Shape as _;
    use rocx_contracts::ResourceLimits;
    use rocx_fonts::{DiscoveryMode, ShapedTextMeasurer};
    use rocx_layout::{LayoutOptions, layout_document_full};
    use rocx_store::{
        CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_RELS, CONTENT_TYPE_SETTINGS, CONTENT_TYPE_STYLES,
        DRAWINGML_NS, OPC_CONTENT_TYPES_NS, OPC_RELS_NS, OoxmlPackage, REL_TYPE_OFFICE_DOCUMENT,
        REL_TYPE_SETTINGS, REL_TYPE_STYLES, W14_NS, WML_NS, WPS_NS, write_zip_deterministic,
    };
    use crate::DisplayCommand;
    use crate::painter::PaintOptions;

    fn all_presets() -> [TextWarpPreset; 37] {
        [
            TextWarpPreset::NoShape,
            TextWarpPreset::Plain,
            TextWarpPreset::ArchUp,
            TextWarpPreset::ArchDown,
            TextWarpPreset::ArchUpPour,
            TextWarpPreset::ArchDownPour,
            TextWarpPreset::Circle,
            TextWarpPreset::CirclePour,
            TextWarpPreset::Button,
            TextWarpPreset::ButtonPour,
            TextWarpPreset::CurveUp,
            TextWarpPreset::CurveDown,
            TextWarpPreset::CanUp,
            TextWarpPreset::CanDown,
            TextWarpPreset::Wave1,
            TextWarpPreset::Wave2,
            TextWarpPreset::Wave4,
            TextWarpPreset::DoubleWave1,
            TextWarpPreset::Inflate,
            TextWarpPreset::Deflate,
            TextWarpPreset::InflateBottom,
            TextWarpPreset::DeflateBottom,
            TextWarpPreset::InflateTop,
            TextWarpPreset::DeflateTop,
            TextWarpPreset::Chevron,
            TextWarpPreset::ChevronInverted,
            TextWarpPreset::Triangle,
            TextWarpPreset::TriangleInverted,
            TextWarpPreset::SlantUp,
            TextWarpPreset::SlantDown,
            TextWarpPreset::CascadeUp,
            TextWarpPreset::CascadeDown,
            TextWarpPreset::FadeRight,
            TextWarpPreset::FadeLeft,
            TextWarpPreset::FadeUp,
            TextWarpPreset::FadeDown,
            TextWarpPreset::Stop,
        ]
    }

    #[test]
    fn all_37_wordart_presets_produce_finite_non_degenerate_warps() {
        let rect = Rect::new(40.0, 60.0, 440.0, 180.0);
        let y_bounds = (70.0, 170.0);
        let samples = [
            Point::new(60.0, 80.0),
            Point::new(240.0, 120.0),
            Point::new(420.0, 160.0),
        ];
        let mut signatures = BTreeSet::new();
        for preset in all_presets() {
            let warp = TextWarpSpec {
                preset,
                adj1: None,
                adj2: None,
            };
            let mut sig = Vec::new();
            for &pt in &samples {
                let out = warp_point(&warp, rect, y_bounds, pt);
                assert!(out.x.is_finite() && out.y.is_finite(), "{preset:?}");
                assert!(
                    out.x.abs() <= MAX_WARP_COORD_PT && out.y.abs() <= MAX_WARP_COORD_PT,
                    "{preset:?} out of bounds: {out:?}"
                );
                sig.push((out.x * 100.0).round() as i64);
                sig.push((out.y * 100.0).round() as i64);
            }
            if !preset.is_identity() {
                assert!(signatures.insert(sig), "duplicate warp signature for {preset:?}");
            }
        }
        assert_eq!(signatures.len(), 35);
    }

    #[test]
    fn flatten_and_subdivide_enforces_vertex_budget_and_handles_degenerate_rects() {
        let mut rect_path = BezPath::new();
        rect_path.move_to((0.0, 0.0));
        rect_path.line_to((200.0, 0.0));
        rect_path.curve_to((220.0, 40.0), (220.0, 80.0), (200.0, 120.0));
        rect_path.line_to((0.0, 120.0));
        rect_path.close_path();

        let sub = flatten_and_subdivide(&rect_path, 4.0, MAX_WARP_VERTICES_PER_GLYPH);
        let vert_count = sub
            .elements()
            .iter()
            .filter(|e| matches!(e, PathEl::MoveTo(_) | PathEl::LineTo(_)))
            .count();
        assert!(vert_count > 10, "long straight edges and curves should subdivide");
        assert!(vert_count <= MAX_WARP_VERTICES_PER_GLYPH);

        // Tight hostile cap strictly enforces limit.
        let capped = flatten_and_subdivide(&rect_path, 0.5, 16);
        let capped_verts = capped
            .elements()
            .iter()
            .filter(|e| matches!(e, PathEl::MoveTo(_) | PathEl::LineTo(_)))
            .count();
        assert!(capped_verts <= 16);

        // Zero-size / NaN box bounds and NaN points are safe no-ops.
        let warp = TextWarpSpec {
            preset: TextWarpPreset::ArchUp,
            adj1: None,
            adj2: None,
        };
        assert!(WordArtWarpContext::from_runs(&warp, Rect::ZERO, &[]).is_none());
        assert!(
            WordArtWarpContext::from_runs(&warp, Rect::new(0.0, 0.0, f64::NAN, 100.0), &[])
                .is_none()
        );
        let pt = warp_point(&warp, Rect::ZERO, (0.0, 10.0), Point::new(f64::NAN, 5.0));
        assert_eq!(pt, Point::ZERO);
    }

    #[test]
    fn wordart_drawing_box_emits_warped_commands_and_actual_text_metadata() {
        let wp_ns = "http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing";
        let doc_xml = format!(
            r#"<w:document xmlns:w="{WML_NS}" xmlns:w14="{W14_NS}" xmlns:wp="{wp_ns}" xmlns:a="{DRAWINGML_NS}" xmlns:wps="{WPS_NS}">
                <w:body>
                    <w:p><w:r><w:drawing><wp:inline>
                        <wp:extent cx="3657600" cy="1097280"/>
                        <a:graphic><a:graphicData uri="{WPS_NS}">
                            <wps:wsp>
                                <wps:spPr><a:prstGeom prst="rect"><a:avLst/></a:prstGeom></wps:spPr>
                                <wps:txbx><w:txbxContent><w:p><w:r>
                                    <w:rPr>
                                        <w:sz w:val="48"/>
                                        <w14:glow w14:rad="50800"><w14:srgbClr w14:val="FFD700"/></w14:glow>
                                        <w14:textOutline w14:w="12700"><w14:solidFill><w14:srgbClr w14:val="002266"/></w14:solidFill></w14:textOutline>
                                        <w14:textFill><w14:gradFill>
                                            <w14:gsLst>
                                                <w14:gs w14:pos="0"><w14:srgbClr w14:val="FF4400"/></w14:gs>
                                                <w14:gs w14:pos="100000"><w14:srgbClr w14:val="FFCC00"/></w14:gs>
                                            </w14:gsLst>
                                            <w14:lin w14:ang="5400000"/>
                                        </w14:gradFill></w14:textFill>
                                    </w:rPr>
                                    <w:t>WarpArt</w:t>
                                </w:r></w:p></w:txbxContent></wps:txbx>
                                <wps:bodyPr>
                                    <a:prstTxWarp prst="textArchUp"><a:avLst/></a:prstTxWarp>
                                </wps:bodyPr>
                            </wps:wsp>
                        </a:graphicData></a:graphic>
                    </wp:inline></w:drawing></w:r></w:p>
                    <w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
                </w:body>
            </w:document>"#
        );
        let styles_xml = format!(r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:rPr><w:rFonts w:ascii="Calibri" w:hAnsi="Calibri"/></w:rPr></w:style></w:styles>"#);
        let settings_xml = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
        let ct = format!(r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/></Types>"#);
        let root_rels = format!(r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#);
        let doc_rels = format!(r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="rId2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/></Relationships>"#);
        let mut parts = BTreeMap::new();
        parts.insert("[Content_Types].xml".to_owned(), ct.into_bytes());
        parts.insert("_rels/.rels".to_owned(), root_rels.into_bytes());
        parts.insert("word/_rels/document.xml.rels".to_owned(), doc_rels.into_bytes());
        parts.insert("word/document.xml".to_owned(), doc_xml.into_bytes());
        parts.insert("word/styles.xml".to_owned(), styles_xml.into_bytes());
        parts.insert("word/settings.xml".to_owned(), settings_xml.into_bytes());
        let borrowed: Vec<(String, &[u8])> = parts.iter().map(|(k, v)| (k.clone(), v.as_slice())).collect();
        let zip = write_zip_deterministic(&borrowed).expect("zip");
        let pkg = OoxmlPackage::from_bytes(&zip, &ResourceLimits::DEFAULT).expect("pkg").0;

        let fonts = Arc::new(FontRegistry::new(DiscoveryMode::BundledOnly));
        let measurer = ShapedTextMeasurer::new(Arc::clone(&fonts));
        let layout = layout_document_full(&pkg, &measurer, None, &LayoutOptions::default()).expect("layout");
        let (pages, semantics) = crate::paint_document_layout_with_semantics(
            &layout,
            &pkg,
            &fonts,
            &PaintOptions::default(),
        )
        .expect("paint");
        let cmds = &pages[0].commands;
        assert!(
            cmds.iter().any(|c| matches!(c, DisplayCommand::PushLayer { blur_radius_pt, .. } if *blur_radius_pt > 0.0)),
            "expected w14:glow blurred layer around warped path"
        );
        assert!(
            cmds.iter().any(|c| matches!(c, DisplayCommand::FillPathBrush(_))),
            "expected linear gradient FillPathBrush for warped WordArt text"
        );
        assert!(
            cmds.iter().any(|c| matches!(c, DisplayCommand::StrokePathBrush(_))),
            "expected StrokePathBrush for warped WordArt w14:textOutline"
        );
        assert!(
            semantics[0].run_texts.values().any(|s| s.text.contains("WarpArt")),
            "expected PDF ActualText semantic metadata recorded on warped WordArt command"
        );
    }

    #[test]
    fn vertical_wordart_textbox_warps_in_page_space_and_gates_decorations() {
        let wp_ns = "http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing";
        let doc_xml = format!(
            r#"<w:document xmlns:w="{WML_NS}" xmlns:w14="{W14_NS}" xmlns:wp="{wp_ns}" xmlns:a="{DRAWINGML_NS}" xmlns:wps="{WPS_NS}">
                <w:body>
                    <w:p><w:r><w:drawing><wp:inline>
                        <wp:extent cx="1463040" cy="2743200"/>
                        <a:graphic><a:graphicData uri="{WPS_NS}">
                            <wps:wsp>
                                <wps:spPr><a:prstGeom prst="rect"><a:avLst/></a:prstGeom></wps:spPr>
                                <wps:txbx><w:txbxContent><w:p><w:r>
                                    <w:rPr>
                                        <w:sz w:val="36"/>
                                        <w:u w:val="single"/>
                                        <w:strike/>
                                        <w:em w:val="dot"/>
                                        <w14:textFill><w14:solidFill><w14:srgbClr w14:val="2266CC"/></w14:solidFill></w14:textFill>
                                    </w:rPr>
                                    <w:t>VertArt</w:t>
                                </w:r></w:p></w:txbxContent></wps:txbx>
                                <wps:bodyPr vert="vert270">
                                    <a:prstTxWarp prst="textWave1"><a:avLst/></a:prstTxWarp>
                                </wps:bodyPr>
                            </wps:wsp>
                        </a:graphicData></a:graphic>
                    </wp:inline></w:drawing></w:r>
                    <w:r><w:drawing><wp:inline>
                        <wp:extent cx="1463040" cy="2743200"/>
                        <a:graphic><a:graphicData uri="{WPS_NS}">
                            <wps:wsp>
                                <wps:spPr><a:prstGeom prst="rect"><a:avLst/></a:prstGeom></wps:spPr>
                                <wps:txbx><w:txbxContent><w:p><w:r>
                                    <w:rPr><w:sz w:val="36"/><w:u w:val="single"/><w:em w:val="dot"/></w:rPr>
                                    <w:t>漢字Ab</w:t>
                                </w:r></w:p></w:txbxContent></wps:txbx>
                                <wps:bodyPr vert="eaVert">
                                    <a:prstTxWarp prst="textArchUp"><a:avLst/></a:prstTxWarp>
                                </wps:bodyPr>
                            </wps:wsp>
                        </a:graphicData></a:graphic>
                    </wp:inline></w:drawing></w:r></w:p>
                    <w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
                </w:body>
            </w:document>"#
        );
        let styles_xml = format!(r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:rPr><w:rFonts w:ascii="Calibri" w:hAnsi="Calibri"/></w:rPr></w:style></w:styles>"#);
        let settings_xml = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
        let ct = format!(r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/></Types>"#);
        let root_rels = format!(r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#);
        let doc_rels = format!(r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="rId2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/></Relationships>"#);
        let mut parts = BTreeMap::new();
        parts.insert("[Content_Types].xml".to_owned(), ct.into_bytes());
        parts.insert("_rels/.rels".to_owned(), root_rels.into_bytes());
        parts.insert("word/_rels/document.xml.rels".to_owned(), doc_rels.into_bytes());
        parts.insert("word/document.xml".to_owned(), doc_xml.into_bytes());
        parts.insert("word/styles.xml".to_owned(), styles_xml.into_bytes());
        parts.insert("word/settings.xml".to_owned(), settings_xml.into_bytes());
        let borrowed: Vec<(String, &[u8])> = parts.iter().map(|(k, v)| (k.clone(), v.as_slice())).collect();
        let zip = write_zip_deterministic(&borrowed).expect("zip");
        let pkg = OoxmlPackage::from_bytes(&zip, &ResourceLimits::DEFAULT).expect("pkg").0;

        let fonts = Arc::new(FontRegistry::new(DiscoveryMode::BundledOnly));
        let measurer = ShapedTextMeasurer::new(Arc::clone(&fonts));
        let layout = layout_document_full(&pkg, &measurer, None, &LayoutOptions::default()).expect("layout");
        let (pages, semantics) = crate::paint_document_layout_with_semantics(
            &layout,
            &pkg,
            &fonts,
            &PaintOptions::default(),
        )
        .expect("paint");

        // Verify compute_runs_y_bounds expands across the full vertical column for vert270.
        let vertical_drawings: Vec<_> = layout.pages[0].columns[0].blocks.iter().filter_map(|b| match b {
            BlockBox::Paragraph(p) => Some(p.lines.iter().flat_map(|l| l.spacers.iter())),
            _ => None,
        }).flatten().filter_map(|sp| match &sp.kind {
            rocx_layout::InlineSpacerKind::InlineDrawing(Some(d)) => Some(d),
            _ => None,
        }).collect();
        assert_eq!(vertical_drawings.len(), 2);
        let y_bounds_0 = compute_blocks_y_bounds(&vertical_drawings[0].textbox_blocks).expect("vert270 y bounds");
        assert!(y_bounds_0.1 - y_bounds_0.0 > 30.0, "vert270 column y_bounds must cover glyph span: {y_bounds_0:?}");

        let cmds = &pages[0].commands;
        let warped_fills: Vec<kurbo::Rect> = cmds
            .iter()
            .filter_map(|c| match c {
                DisplayCommand::FillPath { path, .. } => Some(path.bounding_box()),
                _ => None,
            })
            .collect();
        assert!(warped_fills.len() >= 2, "expected warped FillPath commands for vertical textboxes");
        for bb in &warped_fills {
            assert!(
                bb.width() > 2.0 && bb.height() > 2.0 && bb.x0 >= 40.0 && bb.y0 >= 40.0 && bb.x1 <= 560.0 && bb.y1 <= 400.0,
                "warped vertical glyph path must live directly in page textbox bounds, got {bb:?}"
            );
        }
        assert!(
            !cmds.iter().any(|c| matches!(c, DisplayCommand::PushTransform(_))),
            "vertical/rotated WordArt must warp directly in page space without enclosing PushTransform"
        );
        assert!(
            !cmds.iter().skip(1).any(|c| matches!(
                c,
                DisplayCommand::FillRect { .. } | DisplayCommand::StrokePath { .. } | DisplayCommand::DrawGlyphRun { .. }
            )),
            "unwarped underlines, strikes, and emphasis marks must be suppressed on vertical WordArt: {cmds:#?}"
        );
        assert!(
            semantics[0].run_texts.values().any(|s| s.text.contains("VertArt")),
            "expected PDF ActualText for vert270 WordArt"
        );
    }
}
