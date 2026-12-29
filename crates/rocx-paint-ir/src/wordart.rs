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
    pub(crate) fn from_blocks(
        warp: &TextWarpSpec,
        box_rect: Rect,
        blocks: &[BlockBox],
    ) -> Option<Self> {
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

    pub(crate) fn from_runs(
        warp: &TextWarpSpec,
        box_rect: Rect,
        runs: &[PositionedRun],
    ) -> Option<Self> {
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
        .map(|g| {
            (
                g.glyph_id,
                Affine::translate((f64::from(g.x), f64::from(g.y))),
            )
        })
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
                        let steps = ((dist / seg_lim).ceil() as usize)
                            .clamp(2, MAX_LINE_SUBDIVISIONS)
                            .min(room + 1);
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
        if out_x.is_finite() {
            out_x
        } else {
            dst_rect.x0
        },
        if out_y.is_finite() {
            out_y
        } else {
            dst_rect.y0
        },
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
    let start_deg = adj1.map_or(180.0, |raw| (raw / 60_000.0).clamp(180.0, 265.0));
    let sweep = 2.0 * (270.0 - start_deg);
    let theta = (start_deg + u * sweep).to_radians();
    let r = 1.0 - v * (1.0 - inner_frac);
    (0.5 + 0.5 * r * theta.cos(), 1.0 + r * theta.sin())
}

fn eval_arch_down(u: f64, v: f64, adj1: Option<f64>, inner_frac: f64) -> (f64, f64) {
    let end_deg = adj1.map_or(0.0, |raw| (raw / 60_000.0).clamp(0.0, 85.0));
    let start_deg = 180.0 - end_deg;
    let theta = (start_deg - u * (start_deg - end_deg)).to_radians();
    let r = inner_frac + v * (1.0 - inner_frac);
    (0.5 + 0.5 * r * theta.cos(), r * theta.sin())
}

fn eval_circle(u: f64, v: f64, adj1: Option<f64>, inner_frac: f64) -> (f64, f64) {
    let start_deg = adj1.map_or(-180.0, |raw| (raw / 60_000.0).clamp(-359.0, 359.0));
    let theta = (start_deg + u * 360.0).to_radians();
    let r = 1.0 - v * (1.0 - inner_frac);
    (0.5 + 0.5 * r * theta.cos(), 0.5 + 0.5 * r * theta.sin())
}

fn eval_button(u: f64, v: f64, adj1: Option<f64>, inner_frac: f64) -> (f64, f64) {
    let start_deg = adj1.map_or(195.0, |raw| (raw / 60_000.0).clamp(180.0, 260.0));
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

fn wave_envelope(u: f64, v: f64, warp: &TextWarpSpec, cycles: f64, phase: f64) -> (f64, f64, f64) {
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
mod tests;
