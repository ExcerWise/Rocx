//! Isometric 3D chart projection (`bar3D`, `line3D`, `area3D`, `pie3D`),
//! surface contour/wireframe plots, trendline regression, error bars, and data labels.

use std::f64::consts::{FRAC_PI_2, TAU};

use kurbo::{BezPath, Point, Rect, Shape};
use rocx_contracts::ShapeStrokeDash;

use crate::chart::{
    AxisScale, AxisStyle, BarGrouping, ChartCtx, ChartKind, ChartTextStyle,
    ParsedPlot, ParsedSeries, TrendlineSpec, View3DSpec, compute_value_domain, format_tick_num,
    make_box, push_shape, push_text_shape, shade_rgb, theme_series_color,
};
use crate::smartart::DiagramShapeBox;
use crate::theme::RgbColor;

const MAX_TRENDLINE_SAMPLES: usize = 36;

/// Helper context for projecting `(x_frac, y_val, z_frac)` onto 2D isometric/oblique canvas.
#[derive(Clone, Copy)]
struct IsoProj {
    front_rect: Rect,
    dx: f64,
    dy: f64,
    y_scale: AxisScale,
}

impl IsoProj {
    fn new(plot_rect: Rect, view: View3DSpec, y_scale: AxisScale) -> Self {
        let rx_rad = (f64::from(view.rot_x).clamp(-60.0, 60.0)).to_radians();
        let ry_rad = (f64::from(view.rot_y).clamp(-60.0, 60.0)).to_radians();
        let d_mult = (f64::from(view.depth_percent) / 100.0).clamp(0.2, 2.5);
        let h_mult = (f64::from(view.h_percent) / 100.0).clamp(0.3, 2.0);
        let sign_x = if ry_rad < 0.0 { -1.0 } else { 1.0 };
        let dx = sign_x * (plot_rect.width() * 0.14 * d_mult).min(plot_rect.width() * 0.24);
        let tilt = rx_rad.sin().abs().max(0.28);
        let dy = -(plot_rect.height() * 0.14 * d_mult * tilt * h_mult.sqrt())
            .min(plot_rect.height() * 0.24);

        let x0 = if dx < 0.0 {
            plot_rect.x0 - dx
        } else {
            plot_rect.x0
        };
        let x1 = if dx > 0.0 {
            plot_rect.x1 - dx
        } else {
            plot_rect.x1
        };
        let y0 = if dy < 0.0 {
            plot_rect.y0 - dy
        } else {
            plot_rect.y0
        };
        let y1 = if dy > 0.0 {
            plot_rect.y1 - dy
        } else {
            plot_rect.y1
        };
        let front_rect = Rect::new(x0, y0, x1.max(x0 + 8.0), y1.max(y0 + 8.0));
        Self {
            front_rect,
            dx,
            dy,
            y_scale,
        }
    }

    fn pt(&self, x_front: f64, y_front: f64, z_frac: f64) -> Point {
        Point::new(x_front + z_frac * self.dx, y_front + z_frac * self.dy)
    }

    fn map_y(&self, val: f64) -> f64 {
        self.y_scale.map_vertical(val, self.front_rect)
    }
}

fn quad_path(pts: [Point; 4]) -> BezPath {
    let mut p = BezPath::new();
    p.move_to(pts[0]);
    p.line_to(pts[1]);
    p.line_to(pts[2]);
    p.line_to(pts[3]);
    p.close_path();
    p
}

fn emit_3d_walls(proj: IsoProj, out: &mut Vec<DiagramShapeBox>) {
    let r = proj.front_rect;
    let back = quad_path([
        proj.pt(r.x0, r.y0, 1.0),
        proj.pt(r.x1, r.y0, 1.0),
        proj.pt(r.x1, r.y1, 1.0),
        proj.pt(r.x0, r.y1, 1.0),
    ]);
    push_shape(
        out,
        make_box(
            back.bounding_box(),
            Some(back),
            Some(RgbColor::new(244, 244, 244)),
            None,
            Some(RgbColor::new(210, 210, 210)),
            0.75,
            ShapeStrokeDash::Solid,
        ),
    );
    let side_x = if proj.dx >= 0.0 { r.x0 } else { r.x1 };
    let side = quad_path([
        proj.pt(side_x, r.y0, 0.0),
        proj.pt(side_x, r.y0, 1.0),
        proj.pt(side_x, r.y1, 1.0),
        proj.pt(side_x, r.y1, 0.0),
    ]);
    push_shape(
        out,
        make_box(
            side.bounding_box(),
            Some(side),
            Some(RgbColor::new(232, 232, 232)),
            None,
            Some(RgbColor::new(205, 205, 205)),
            0.75,
            ShapeStrokeDash::Solid,
        ),
    );
    let floor = quad_path([
        proj.pt(r.x0, r.y1, 0.0),
        proj.pt(r.x1, r.y1, 0.0),
        proj.pt(r.x1, r.y1, 1.0),
        proj.pt(r.x0, r.y1, 1.0),
    ]);
    push_shape(
        out,
        make_box(
            floor.bounding_box(),
            Some(floor),
            Some(RgbColor::new(222, 222, 222)),
            None,
            Some(RgbColor::new(200, 200, 200)),
            0.75,
            ShapeStrokeDash::Solid,
        ),
    );
}

struct PrismParams {
    x0: f64,
    x1: f64,
    y0: f64,
    y1: f64,
    z0: f64,
    z1: f64,
    color: RgbColor,
    stroke: Option<RgbColor>,
}

fn emit_3d_prism(proj: IsoProj, p: &PrismParams, out: &mut Vec<DiagramShapeBox>) {
    let x_lo = p.x0.min(p.x1);
    let x_hi = p.x0.max(p.x1);
    let y_lo = p.y0.min(p.y1);
    let y_hi = p.y0.max(p.y1);
    let border = p.stroke.unwrap_or_else(|| shade_rgb(p.color, 0.72));

    // Top or bottom face visible depending on dy sign.
    let cap_y = if proj.dy <= 0.0 { y_lo } else { y_hi };
    let cap = quad_path([
        proj.pt(x_lo, cap_y, p.z0),
        proj.pt(x_hi, cap_y, p.z0),
        proj.pt(x_hi, cap_y, p.z1),
        proj.pt(x_lo, cap_y, p.z1),
    ]);
    push_shape(
        out,
        make_box(
            cap.bounding_box(),
            Some(cap),
            Some(shade_rgb(p.color, 1.16)),
            None,
            Some(border),
            0.5,
            ShapeStrokeDash::Solid,
        ),
    );

    // Side face visible depending on dx sign.
    let side_x = if proj.dx >= 0.0 { x_hi } else { x_lo };
    let side = quad_path([
        proj.pt(side_x, y_lo, p.z0),
        proj.pt(side_x, y_lo, p.z1),
        proj.pt(side_x, y_hi, p.z1),
        proj.pt(side_x, y_hi, p.z0),
    ]);
    push_shape(
        out,
        make_box(
            side.bounding_box(),
            Some(side),
            Some(shade_rgb(p.color, 0.76)),
            None,
            Some(border),
            0.5,
            ShapeStrokeDash::Solid,
        ),
    );

    // Front face.
    let front = quad_path([
        proj.pt(x_lo, y_lo, p.z0),
        proj.pt(x_hi, y_lo, p.z0),
        proj.pt(x_hi, y_hi, p.z0),
        proj.pt(x_lo, y_hi, p.z0),
    ]);
    push_shape(
        out,
        make_box(
            front.bounding_box(),
            Some(front),
            Some(p.color),
            None,
            Some(border),
            0.6,
            ShapeStrokeDash::Solid,
        ),
    );
}

struct Bar3DGeom<'a> {
    ctx: &'a ChartCtx<'a>,
    plot: &'a ParsedPlot,
    proj: IsoProj,
    y_scale: AxisScale,
    cat_reversed: bool,
    is_horz: bool,
    n_pts: usize,
    band: f64,
    zero_v: f64,
    plot_rect: Rect,
}

fn bar3d_series_color(ctx: &ChartCtx<'_>, ser: &ParsedSeries, raw_i: usize, s_idx: usize) -> RgbColor {
    ser.point_fills
        .get(&raw_i)
        .copied()
        .or(ser.style.fill_color)
        .unwrap_or_else(|| theme_series_color(ctx.theme, s_idx))
}

fn bar3d_bar_bounds(g: &Bar3DGeom<'_>, vis_i: usize, inset: f64, v0: f64, v1: f64) -> (f64, f64, f64, f64) {
    if g.is_horz {
        (
            g.y_scale.map_horizontal(v0, g.proj.front_rect),
            g.y_scale.map_horizontal(v1, g.proj.front_rect),
            g.proj.front_rect.y0 + vis_i as f64 * g.band + inset,
            g.proj.front_rect.y0 + (vis_i + 1) as f64 * g.band - inset,
        )
    } else {
        (
            g.proj.front_rect.x0 + vis_i as f64 * g.band + inset,
            g.proj.front_rect.x0 + (vis_i + 1) as f64 * g.band - inset,
            g.proj.map_y(v0),
            g.proj.map_y(v1),
        )
    }
}

fn bar3d_clustered_bounds(g: &Bar3DGeom<'_>, vis_i: usize, s_idx: usize, val: f64) -> (f64, f64, f64, f64) {
    if g.plot.standard_3d_depth {
        return bar3d_bar_bounds(g, vis_i, g.band * 0.22, g.zero_v, val);
    }
    let n_ser = g.plot.series.len().max(1);
    let group_w = g.band * 0.72;
    let sub_w = (group_w / n_ser as f64).max(2.0);
    let start = (g.band - group_w) * 0.5;
    if g.is_horz {
        let ya = g.proj.front_rect.y0 + vis_i as f64 * g.band + start + s_idx as f64 * sub_w;
        (
            g.y_scale.map_horizontal(g.zero_v, g.proj.front_rect),
            g.y_scale.map_horizontal(val, g.proj.front_rect),
            ya,
            ya + sub_w,
        )
    } else {
        let xa = g.proj.front_rect.x0 + vis_i as f64 * g.band + start + s_idx as f64 * sub_w;
        (xa, xa + sub_w, g.proj.map_y(g.zero_v), g.proj.map_y(val))
    }
}

fn render_bar_3d_stacked(g: &Bar3DGeom<'_>, cat_order: &[usize], out: &mut Vec<DiagramShapeBox>) {
    let is_pct = g.plot.grouping == BarGrouping::PercentStacked;
    for &raw_i in cat_order {
        let vis_i = if g.cat_reversed { g.n_pts - 1 - raw_i } else { raw_i };
        let pct_total = if is_pct {
            g.plot
                .series
                .iter()
                .map(|s| s.values.get(raw_i).copied().unwrap_or(0.0).abs())
                .sum::<f64>()
                .max(1e-9)
        } else {
            1.0
        };
        let mut pos_acc = 0.0;
        let mut neg_acc = 0.0;
        for (s_idx, ser) in g.plot.series.iter().enumerate() {
            let raw = ser.values.get(raw_i).copied().unwrap_or(0.0);
            let val = if is_pct { (raw / pct_total) * 100.0 } else { raw };
            let (v0, v1) = if val >= 0.0 {
                let prev = pos_acc;
                pos_acc += val;
                (prev, pos_acc)
            } else {
                let prev = neg_acc;
                neg_acc += val;
                (neg_acc, prev)
            };
            let (x0, x1, y0, y1) = bar3d_bar_bounds(g, vis_i, g.band * 0.22, v0, v1);
            emit_3d_prism(
                g.proj,
                &PrismParams {
                    x0,
                    x1,
                    y0,
                    y1,
                    z0: 0.15,
                    z1: 0.85,
                    color: bar3d_series_color(g.ctx, ser, raw_i, s_idx),
                    stroke: ser.style.stroke_color,
                },
                out,
            );
            let tip_front = if g.is_horz {
                g.proj.pt(if val >= 0.0 { x1 } else { x0 }, 0.5 * (y0 + y1), 0.15)
            } else {
                g.proj.pt(0.5 * (x0 + x1), if val >= 0.0 { y1 } else { y0 }, 0.15)
            };
            let cat_name = ser.categories.get(raw_i).map(String::as_str).unwrap_or("");
            emit_data_label(
                g.ctx,
                &g.plot.d_lbls,
                &PointLabelInput {
                    ser,
                    pt_idx: raw_i,
                    anchor: tip_front,
                    outer_anchor: None,
                    category: cat_name,
                    val: raw,
                    pct: is_pct.then_some(raw / pct_total),
                    default_pos: if g.is_horz { "r" } else { "outEnd" },
                    bounds: g.plot_rect,
                },
                out,
            );
        }
    }
}

fn render_bar_3d_clustered(g: &Bar3DGeom<'_>, cat_order: &[usize], out: &mut Vec<DiagramShapeBox>) {
    let n_ser = g.plot.series.len().max(1);
    for s_idx in (0..n_ser).rev() {
        let ser = &g.plot.series[s_idx];
        let (z0, z1) = if g.plot.standard_3d_depth {
            let slice = 1.0 / n_ser as f64;
            (s_idx as f64 * slice + 0.05 * slice, (s_idx + 1) as f64 * slice - 0.05 * slice)
        } else {
            (0.15, 0.85)
        };
        for &raw_i in cat_order {
            let vis_i = if g.cat_reversed { g.n_pts - 1 - raw_i } else { raw_i };
            let val = ser.values.get(raw_i).copied().unwrap_or(0.0);
            let (x0, x1, y0, y1) = bar3d_clustered_bounds(g, vis_i, s_idx, val);
            emit_3d_prism(
                g.proj,
                &PrismParams {
                    x0,
                    x1,
                    y0,
                    y1,
                    z0,
                    z1,
                    color: bar3d_series_color(g.ctx, ser, raw_i, s_idx),
                    stroke: ser.style.stroke_color,
                },
                out,
            );
            let tip_front = if g.is_horz {
                g.proj.pt(x1, 0.5 * (y0 + y1), z0)
            } else {
                g.proj.pt(0.5 * (x0 + x1), y1, z0)
            };
            let cat_name = ser.categories.get(raw_i).map(String::as_str).unwrap_or("");
            emit_data_label(
                g.ctx,
                &g.plot.d_lbls,
                &PointLabelInput {
                    ser,
                    pt_idx: raw_i,
                    anchor: tip_front,
                    outer_anchor: None,
                    category: cat_name,
                    val,
                    pct: None,
                    default_pos: if g.is_horz { "r" } else { "outEnd" },
                    bounds: g.plot_rect,
                },
                out,
            );
        }
    }
}

/// Renders `bar3DChart` (clustered, stacked, percentStacked, standard Z-depth, col & bar).
pub(crate) fn render_bar_3d(
    ctx: &ChartCtx<'_>,
    plot: &ParsedPlot,
    view: View3DSpec,
    y_scale: AxisScale,
    cat_ax: &AxisStyle,
    plot_rect: Rect,
    out: &mut Vec<DiagramShapeBox>,
) {
    let n_pts = plot
        .series
        .iter()
        .map(|s| s.values.len().max(s.categories.len()))
        .max()
        .unwrap_or(0);
    if n_pts == 0 || plot.series.is_empty() {
        return;
    }
    let proj = IsoProj::new(plot_rect, view, y_scale);
    emit_3d_walls(proj, out);

    let is_horz = plot.kind == ChartKind::Bar3DHorz;
    let zero_v = if y_scale.log_base.is_some() {
        y_scale.lo
    } else {
        0.0_f64.clamp(y_scale.lo, y_scale.hi)
    };
    let band = if is_horz {
        proj.front_rect.height() / n_pts as f64
    } else {
        proj.front_rect.width() / n_pts as f64
    };
    let cat_order: Vec<usize> = if cat_ax.reversed ^ (proj.dx < 0.0 && !is_horz) {
        (0..n_pts).rev().collect()
    } else {
        (0..n_pts).collect()
    };
    let geom = Bar3DGeom {
        ctx,
        plot,
        proj,
        y_scale,
        cat_reversed: cat_ax.reversed,
        is_horz,
        n_pts,
        band,
        zero_v,
        plot_rect,
    };
    if matches!(plot.grouping, BarGrouping::Stacked | BarGrouping::PercentStacked) {
        render_bar_3d_stacked(&geom, &cat_order, out);
    } else {
        render_bar_3d_clustered(&geom, &cat_order, out);
    }
}

/// Renders `line3DChart` as extruded 3D ribbons back-to-front.
pub(crate) fn render_line_3d(
    ctx: &ChartCtx<'_>,
    plot: &ParsedPlot,
    view: View3DSpec,
    y_scale: AxisScale,
    cat_ax: &AxisStyle,
    plot_rect: Rect,
    out: &mut Vec<DiagramShapeBox>,
) {
    let n_pts = plot
        .series
        .iter()
        .map(|s| s.values.len().max(s.categories.len()))
        .max()
        .unwrap_or(0);
    if n_pts == 0 || plot.series.is_empty() {
        return;
    }
    let proj = IsoProj::new(plot_rect, view, y_scale);
    emit_3d_walls(proj, out);

    let n_ser = plot.series.len().max(1);
    let band = proj.front_rect.width() / n_pts as f64;
    for s_idx in (0..n_ser).rev() {
        let ser = &plot.series[s_idx];
        if ser.values.is_empty() {
            continue;
        }
        let z0 = (s_idx as f64 + 0.15) / n_ser as f64;
        let z1 = (s_idx as f64 + 0.85) / n_ser as f64;
        let col = ser
            .style
            .stroke_color
            .or(ser.style.fill_color)
            .unwrap_or_else(|| theme_series_color(ctx.theme, s_idx));
        let mut pts = Vec::with_capacity(ser.values.len());
        for (i, &v) in ser.values.iter().enumerate() {
            let vis_i = if cat_ax.reversed { n_pts - 1 - i } else { i };
            let x = proj.front_rect.x0 + (vis_i as f64 + 0.5) * band;
            let y = proj.map_y(v);
            pts.push((x, y));
        }
        for pair in pts.windows(2) {
            let ((x0, y0), (x1, y1)) = (pair[0], pair[1]);
            let ribbon = quad_path([
                proj.pt(x0, y0, z0),
                proj.pt(x1, y1, z0),
                proj.pt(x1, y1, z1),
                proj.pt(x0, y0, z1),
            ]);
            push_shape(
                out,
                make_box(
                    ribbon.bounding_box(),
                    Some(ribbon),
                    Some(col),
                    None,
                    Some(shade_rgb(col, 0.72)),
                    0.6,
                    ShapeStrokeDash::Solid,
                ),
            );
        }
        for (i, &(x, y)) in pts.iter().enumerate() {
            let val = ser.values.get(i).copied().unwrap_or(0.0);
            let cat_name = ser.categories.get(i).map(String::as_str).unwrap_or("");
            emit_data_label(
                ctx,
                &plot.d_lbls,
                &PointLabelInput {
                    ser,
                    pt_idx: i,
                    anchor: proj.pt(x, y, z0),
                    outer_anchor: None,
                    category: cat_name,
                    val,
                    pct: None,
                    default_pos: "t",
                    bounds: plot_rect,
                },
                out,
            );
        }
    }
}

/// Renders `area3DChart` (standard Z-depth slices, stacked, or percentStacked).
pub(crate) fn render_area_3d(
    ctx: &ChartCtx<'_>,
    plot: &ParsedPlot,
    view: View3DSpec,
    y_scale: AxisScale,
    cat_ax: &AxisStyle,
    plot_rect: Rect,
    out: &mut Vec<DiagramShapeBox>,
) {
    let n_pts = plot
        .series
        .iter()
        .map(|s| s.values.len().max(s.categories.len()))
        .max()
        .unwrap_or(0);
    if n_pts == 0 || plot.series.is_empty() {
        return;
    }
    let proj = IsoProj::new(plot_rect, view, y_scale);
    emit_3d_walls(proj, out);

    let n_ser = plot.series.len().max(1);
    let step_x = if n_pts > 1 {
        proj.front_rect.width() / (n_pts - 1) as f64
    } else {
        proj.front_rect.width()
    };
    let zero_v = if y_scale.log_base.is_some() {
        y_scale.lo
    } else {
        0.0_f64.clamp(y_scale.lo, y_scale.hi)
    };
    let is_stacked = matches!(plot.grouping, BarGrouping::Stacked | BarGrouping::PercentStacked);
    let mut prev_top = vec![0.0_f64; n_pts];

    struct Area3DBand {
        pts: Vec<(f64, f64, f64)>,
        lbls: Vec<(usize, f64, Option<f64>)>,
        z0: f64,
        z1: f64,
        col: RgbColor,
    }

    // Precompute per-series top/bot arrays so stacked draws cleanly while Z-depth draws back-to-front.
    let mut series_bands: Vec<Area3DBand> = Vec::with_capacity(n_ser);
    for (s_idx, ser) in plot.series.iter().enumerate() {
        let mut pts = Vec::with_capacity(n_pts);
        let mut lbls = Vec::with_capacity(n_pts);
        for (i, prev_slot) in prev_top.iter_mut().enumerate().take(n_pts) {
            let vis_i = if cat_ax.reversed { n_pts - 1 - i } else { i };
            let x = proj.front_rect.x0 + vis_i as f64 * step_x;
            let raw = ser.values.get(i).copied().unwrap_or(0.0);
            let (val, pct_opt) = if plot.grouping == BarGrouping::PercentStacked {
                let sum: f64 = plot
                    .series
                    .iter()
                    .map(|s| s.values.get(i).copied().unwrap_or(0.0).abs())
                    .sum::<f64>()
                    .max(1e-9);
                ((raw / sum) * 100.0, Some(raw / sum))
            } else {
                (raw, None)
            };
            let (yb, yt) = if is_stacked {
                let b = *prev_slot;
                let t = b + val;
                *prev_slot = t;
                (proj.map_y(b), proj.map_y(t))
            } else {
                (proj.map_y(zero_v), proj.map_y(val))
            };
            pts.push((x, yt, yb));
            lbls.push((i, raw, pct_opt));
        }
        let (z0, z1) = if is_stacked {
            (0.2, 0.8)
        } else {
            ((s_idx as f64 + 0.1) / n_ser as f64, (s_idx as f64 + 0.9) / n_ser as f64)
        };
        let col = ser
            .style
            .fill_color
            .unwrap_or_else(|| theme_series_color(ctx.theme, s_idx));
        series_bands.push(Area3DBand {
            pts,
            lbls,
            z0,
            z1,
            col,
        });
    }

    let order: Vec<usize> = if is_stacked {
        (0..series_bands.len()).collect()
    } else {
        (0..series_bands.len()).rev().collect()
    };
    for idx in order {
        let Area3DBand {
            pts,
            lbls,
            z0,
            z1,
            col,
        } = &series_bands[idx];
        let ser = &plot.series[idx];
        let z0 = *z0;
        let z1 = *z1;
        let col = *col;
        if pts.is_empty() {
            continue;
        }
        let border = shade_rgb(col, 0.72);
        // Top depth ribbon.
        for w in pts.windows(2) {
            let top_quad = quad_path([
                proj.pt(w[0].0, w[0].1, z0),
                proj.pt(w[1].0, w[1].1, z0),
                proj.pt(w[1].0, w[1].1, z1),
                proj.pt(w[0].0, w[0].1, z1),
            ]);
            push_shape(
                out,
                make_box(
                    top_quad.bounding_box(),
                    Some(top_quad),
                    Some(shade_rgb(col, 1.14)),
                    None,
                    Some(border),
                    0.5,
                    ShapeStrokeDash::Solid,
                ),
            );
        }
        // Right side depth cap.
        if let Some(last) = pts.last() {
            let side = quad_path([
                proj.pt(last.0, last.1, z0),
                proj.pt(last.0, last.1, z1),
                proj.pt(last.0, last.2, z1),
                proj.pt(last.0, last.2, z0),
            ]);
            push_shape(
                out,
                make_box(
                    side.bounding_box(),
                    Some(side),
                    Some(shade_rgb(col, 0.76)),
                    None,
                    Some(border),
                    0.5,
                    ShapeStrokeDash::Solid,
                ),
            );
        }
        // Front face polygon.
        let mut front = BezPath::new();
        front.move_to(proj.pt(pts[0].0, pts[0].1, z0));
        for &(x, yt, _) in pts.iter().skip(1) {
            front.line_to(proj.pt(x, yt, z0));
        }
        for &(x, _, yb) in pts.iter().rev() {
            front.line_to(proj.pt(x, yb, z0));
        }
        front.close_path();
        push_shape(
            out,
            make_box(
                front.bounding_box(),
                Some(front),
                Some(col),
                None,
                Some(border),
                0.6,
                ShapeStrokeDash::Solid,
            ),
        );
        for (&(x, yt, _), &(pt_idx, raw, pct_opt)) in pts.iter().zip(lbls.iter()) {
            let cat_name = ser.categories.get(pt_idx).map(String::as_str).unwrap_or("");
            emit_data_label(
                ctx,
                &plot.d_lbls,
                &PointLabelInput {
                    ser,
                    pt_idx,
                    anchor: proj.pt(x, yt, z0),
                    outer_anchor: None,
                    category: cat_name,
                    val: raw,
                    pct: pct_opt,
                    default_pos: "t",
                    bounds: plot_rect,
                },
                out,
            );
        }
    }
}

/// Renders `pie3DChart` as tilted elliptical pie with extruded 3D front skirts.
pub(crate) fn render_pie_3d(
    ctx: &ChartCtx<'_>,
    plot: &ParsedPlot,
    view: View3DSpec,
    plot_rect: Rect,
    out: &mut Vec<DiagramShapeBox>,
) {
    let Some(ser) = plot.series.first() else {
        return;
    };
    let total: f64 = ser.values.iter().map(|v| v.abs()).sum();
    if total <= 1e-9 {
        return;
    }
    let tilt = f64::from(view.rot_x).abs().clamp(20.0, 80.0).to_radians().sin();
    let h_mult = (f64::from(view.h_percent) / 100.0).clamp(0.3, 2.0);
    let rx = (plot_rect.width() * 0.42).max(6.0);
    let max_ry = (plot_rect.height() * 0.34).max(4.0);
    let ry = (rx * tilt).min(max_ry).max(4.0);
    let thickness = (rx * 0.18 * h_mult).min(plot_rect.height() * 0.24).max(4.0);
    let c = Point::new(plot_rect.center().x, plot_rect.center().y - thickness * 0.35);

    struct Slice3D {
        pt_idx: usize,
        raw: f64,
        val: f64,
        a0: f64,
        a1: f64,
        col: RgbColor,
        mid_depth: f64,
        offset: Point,
    }

    let mut slices = Vec::new();
    let mut angle = -FRAC_PI_2 + plot.first_slice_ang_deg.to_radians();
    for (i, &raw) in ser.values.iter().enumerate() {
        let val = raw.abs();
        if val <= 0.0 {
            continue;
        }
        let sweep = (val / total) * TAU;
        let mid = angle + sweep * 0.5;
        let exp_frac = ser
            .point_explosions
            .get(&i)
            .copied()
            .unwrap_or(ser.explosion_pct)
            .clamp(0.0, 100.0)
            / 100.0;
        let offset = Point::new(rx * exp_frac * 0.5 * mid.cos(), ry * exp_frac * 0.5 * mid.sin());
        let col = ser
            .point_fills
            .get(&i)
            .copied()
            .or(ser.style.fill_color)
            .unwrap_or_else(|| theme_series_color(ctx.theme, i));
        slices.push(Slice3D {
            pt_idx: i,
            raw,
            val,
            a0: angle,
            a1: angle + sweep,
            col,
            mid_depth: mid.sin(),
            offset,
        });
        angle += sweep;
    }

    // Painter's sort back-to-front by sin(mid_angle), then draw front-facing extruded skirts.
    slices.sort_by(|a, b| a.mid_depth.total_cmp(&b.mid_depth));
    for sl in &slices {
        let sc = Point::new(c.x + sl.offset.x, c.y + sl.offset.y);
        let steps = (((sl.a1 - sl.a0) / 0.12).ceil() as usize).clamp(4, 48);
        let dark = shade_rgb(sl.col, 0.68);
        for s in 0..steps {
            let ta = sl.a0 + (sl.a1 - sl.a0) * (s as f64 / steps as f64);
            let tb = sl.a0 + (sl.a1 - sl.a0) * ((s + 1) as f64 / steps as f64);
            if ta.sin() > -0.05 || tb.sin() > -0.05 {
                let pa = Point::new(sc.x + rx * ta.cos(), sc.y + ry * ta.sin());
                let pb = Point::new(sc.x + rx * tb.cos(), sc.y + ry * tb.sin());
                let skirt = quad_path([
                    pa,
                    pb,
                    Point::new(pb.x, pb.y + thickness),
                    Point::new(pa.x, pa.y + thickness),
                ]);
                push_shape(
                    out,
                    make_box(
                        skirt.bounding_box(),
                        Some(skirt),
                        Some(dark),
                        None,
                        Some(dark),
                        0.3,
                        ShapeStrokeDash::Solid,
                    ),
                );
            }
        }
    }
    for sl in &slices {
        let sc = Point::new(c.x + sl.offset.x, c.y + sl.offset.y);
        let steps = (((sl.a1 - sl.a0) / 0.12).ceil() as usize).clamp(4, 48);
        let mut top = BezPath::new();
        top.move_to(sc);
        for s in 0..=steps {
            let a = sl.a0 + (sl.a1 - sl.a0) * (s as f64 / steps as f64);
            top.line_to(Point::new(sc.x + rx * a.cos(), sc.y + ry * a.sin()));
        }
        top.close_path();
        push_shape(
            out,
            make_box(
                top.bounding_box(),
                Some(top),
                Some(sl.col),
                None,
                Some(RgbColor::new(255, 255, 255)),
                0.8,
                ShapeStrokeDash::Solid,
            ),
        );
        let mid = 0.5 * (sl.a0 + sl.a1);
        let cat_name = ser.categories.get(sl.pt_idx).map(String::as_str).unwrap_or("");
        emit_data_label(
            ctx,
            &plot.d_lbls,
            &PointLabelInput {
                ser,
                pt_idx: sl.pt_idx,
                anchor: Point::new(sc.x + 0.62 * rx * mid.cos(), sc.y + 0.62 * ry * mid.sin()),
                outer_anchor: Some(Point::new(sc.x + rx * 1.15 * mid.cos(), sc.y + ry * 1.15 * mid.sin())),
                category: cat_name,
                val: sl.raw,
                pct: Some(sl.val / total),
                default_pos: "bestFit",
                bounds: plot_rect,
            },
            out,
        );
    }
}

fn contour_band_color(t: f64, band_colors: &[RgbColor]) -> RgbColor {
    const CONTOUR_RAMP: [RgbColor; 6] = [
        RgbColor::new(49, 130, 189),
        RgbColor::new(107, 174, 214),
        RgbColor::new(161, 217, 155),
        RgbColor::new(254, 224, 139),
        RgbColor::new(253, 174, 97),
        RgbColor::new(213, 62, 79),
    ];
    let ramp = if band_colors.is_empty() {
        &CONTOUR_RAMP[..]
    } else {
        band_colors
    };
    let idx = ((t.clamp(0.0, 0.9999)) * ramp.len() as f64).floor() as usize;
    ramp[idx.min(ramp.len() - 1)]
}

/// Renders `surfaceChart` (2D contour grid) and `surface3DChart` (isometric wireframe/contour mesh).
pub(crate) fn render_surface_chart(
    plot: &ParsedPlot,
    view: View3DSpec,
    y_scale: AxisScale,
    plot_rect: Rect,
    out: &mut Vec<DiagramShapeBox>,
) {
    let n_ser = plot.series.len();
    let n_pts = plot
        .series
        .iter()
        .map(|s| s.values.len())
        .max()
        .unwrap_or(0);
    if n_ser == 0 || n_pts == 0 {
        return;
    }
    let (v_lo, v_hi) = compute_value_domain(ChartKind::Surface, BarGrouping::Clustered, &plot.series, n_pts);
    let span = (v_hi - v_lo).max(1e-9);
    let is_3d = plot.kind == ChartKind::Surface3D;

    if !is_3d {
        let cell_w = plot_rect.width() / n_pts as f64;
        let cell_h = plot_rect.height() / n_ser as f64;
        for (r, ser) in plot.series.iter().enumerate() {
            for c in 0..n_pts {
                let z = ser.values.get(c).copied().unwrap_or(0.0);
                let t = ((z - v_lo) / span).clamp(0.0, 1.0);
                let fill = if plot.wireframe {
                    None
                } else {
                    Some(contour_band_color(t, &plot.band_colors))
                };
                let rect = Rect::new(
                    plot_rect.x0 + c as f64 * cell_w,
                    plot_rect.y1 - (r + 1) as f64 * cell_h,
                    plot_rect.x0 + (c + 1) as f64 * cell_w,
                    plot_rect.y1 - r as f64 * cell_h,
                );
                push_shape(
                    out,
                    make_box(
                        rect,
                        None,
                        fill,
                        None,
                        Some(RgbColor::new(160, 160, 160)),
                        0.4,
                        ShapeStrokeDash::Solid,
                    ),
                );
            }
        }
        return;
    }

    let proj = IsoProj::new(plot_rect, view, y_scale);
    emit_3d_walls(proj, out);
    let rows = n_ser.max(2);
    let cols = n_pts.max(2);
    let get_z = |r: usize, c: usize| -> f64 {
        plot.series
            .get(r.min(n_ser - 1))
            .and_then(|s| s.values.get(c.min(s.values.len().saturating_sub(1))))
            .copied()
            .unwrap_or(v_lo)
    };

    for r in (0..rows - 1).rev() {
        let z0 = r as f64 / (rows - 1) as f64;
        let z1 = (r + 1) as f64 / (rows - 1) as f64;
        for c in 0..(cols - 1) {
            let x0 = proj.front_rect.x0 + (c as f64 / (cols - 1) as f64) * proj.front_rect.width();
            let x1 =
                proj.front_rect.x0 + ((c + 1) as f64 / (cols - 1) as f64) * proj.front_rect.width();
            let v00 = get_z(r, c);
            let v10 = get_z(r, c + 1);
            let v11 = get_z(r + 1, c + 1);
            let v01 = get_z(r + 1, c);
            let avg = 0.25 * (v00 + v10 + v11 + v01);
            let t = ((avg - v_lo) / span).clamp(0.0, 1.0);
            let fill = if plot.wireframe {
                None
            } else {
                Some(contour_band_color(t, &plot.band_colors))
            };
            let quad = quad_path([
                proj.pt(x0, proj.map_y(v00), z0),
                proj.pt(x1, proj.map_y(v10), z0),
                proj.pt(x1, proj.map_y(v11), z1),
                proj.pt(x0, proj.map_y(v01), z1),
            ]);
            push_shape(
                out,
                make_box(
                    quad.bounding_box(),
                    Some(quad),
                    fill,
                    None,
                    Some(RgbColor::new(110, 110, 110)),
                    0.5,
                    ShapeStrokeDash::Solid,
                ),
            );
        }
    }
}

/// Solves a dense `n x n` linear system via Gaussian elimination with partial pivoting.
/// Returns `None` if singular or non-finite.
pub(crate) fn solve_linear_system(mut a: Vec<Vec<f64>>, mut b: Vec<f64>) -> Option<Vec<f64>> {
    let n = b.len();
    if n == 0 || a.len() != n {
        return None;
    }
    for col in 0..n {
        let mut best_row = col;
        let mut best_abs = a[col][col].abs();
        for (r, row) in a.iter().enumerate().skip(col + 1) {
            let val = row[col].abs();
            if val > best_abs {
                best_abs = val;
                best_row = r;
            }
        }
        if !best_abs.is_finite() || best_abs < 1e-12 {
            return None;
        }
        if best_row != col {
            a.swap(col, best_row);
            b.swap(col, best_row);
        }
        let pivot = a[col][col];
        for r in (col + 1)..n {
            let factor = a[r][col] / pivot;
            for c in col..n {
                a[r][c] -= factor * a[col][c];
            }
            b[r] -= factor * b[col];
        }
    }
    let mut x = vec![0.0_f64; n];
    for r in (0..n).rev() {
        let mut sum = b[r];
        for c in (r + 1)..n {
            sum -= a[r][c] * x[c];
        }
        let val = sum / a[r][r];
        if !val.is_finite() {
            return None;
        }
        x[r] = val;
    }
    Some(x)
}

fn fit_linear_ols(pts: &[(f64, f64)], intercept: Option<f64>) -> Option<(f64, f64)> {
    if pts.is_empty() {
        return None;
    }
    if let Some(b) = intercept {
        if !b.is_finite() {
            return None;
        }
        let num: f64 = pts.iter().map(|(x, y)| x * (y - b)).sum();
        let den: f64 = pts.iter().map(|(x, _)| x * x).sum();
        if !den.is_finite() || den.abs() < 1e-12 {
            return None;
        }
        let m = num / den;
        return m.is_finite().then_some((m, b));
    }
    if pts.len() < 2 {
        return None;
    }
    let n = pts.len() as f64;
    let mx = pts.iter().map(|(x, _)| x).sum::<f64>() / n;
    let my = pts.iter().map(|(_, y)| y).sum::<f64>() / n;
    let num: f64 = pts.iter().map(|(x, y)| (x - mx) * (y - my)).sum();
    let den: f64 = pts.iter().map(|(x, _)| (x - mx) * (x - mx)).sum();
    if !den.is_finite() || den.abs() < 1e-12 {
        return None;
    }
    let m = num / den;
    let b = my - m * mx;
    (m.is_finite() && b.is_finite()).then_some((m, b))
}

fn fit_polynomial(pts: &[(f64, f64)], order: usize, intercept: Option<f64>) -> Option<Vec<f64>> {
    let deg = order.clamp(2, 6);
    if pts.len() <= deg {
        return None;
    }
    if let Some(c0) = intercept {
        if !c0.is_finite() {
            return None;
        }
        let mut mat = vec![vec![0.0_f64; deg]; deg];
        let mut rhs = vec![0.0_f64; deg];
        for &(x, y) in pts {
            let mut xp = vec![0.0_f64; deg * 2 + 1];
            xp[0] = 1.0;
            for k in 1..xp.len() {
                xp[k] = xp[k - 1] * x;
            }
            for i in 0..deg {
                rhs[i] += xp[i + 1] * (y - c0);
                for j in 0..deg {
                    mat[i][j] += xp[i + j + 2];
                }
            }
        }
        let mut coeffs = vec![c0];
        coeffs.extend(solve_linear_system(mat, rhs)?);
        return Some(coeffs);
    }

    let dim = deg + 1;
    let mut mat = vec![vec![0.0_f64; dim]; dim];
    let mut rhs = vec![0.0_f64; dim];
    for &(x, y) in pts {
        let mut xp = vec![0.0_f64; dim * 2];
        xp[0] = 1.0;
        for k in 1..xp.len() {
            xp[k] = xp[k - 1] * x;
        }
        for i in 0..dim {
            rhs[i] += xp[i] * y;
            for j in 0..dim {
                mat[i][j] += xp[i + j];
            }
        }
    }
    solve_linear_system(mat, rhs)
}

#[derive(Clone, Copy)]
pub(crate) enum TrendKind {
    Linear,
    Exponential,
    Logarithmic,
    Polynomial(usize),
    Power,
    MovingAvg(usize),
}

pub(crate) fn evaluate_trendline_points(
    kind: TrendKind,
    pts: &[(f64, f64)],
    forward: f64,
    backward: f64,
    intercept: Option<f64>,
) -> Vec<(f64, f64)> {
    let valid: Vec<(f64, f64)> = pts
        .iter()
        .copied()
        .filter(|(x, y)| x.is_finite() && y.is_finite())
        .collect();
    if valid.len() < 2 {
        return Vec::new();
    }
    let mut x_min = f64::INFINITY;
    let mut x_max = f64::NEG_INFINITY;
    for &(x, _) in &valid {
        x_min = x_min.min(x);
        x_max = x_max.max(x);
    }
    let span = (x_max - x_min).max(1.0);
    let x_lo = x_min - backward.clamp(0.0, span * 4.0);
    let x_hi = x_max + forward.clamp(0.0, span * 4.0);

    if let TrendKind::MovingAvg(period) = kind {
        let p = period.clamp(2, valid.len());
        let mut out = Vec::new();
        for i in (p - 1)..valid.len() {
            let avg = valid[(i + 1 - p)..=i].iter().map(|(_, y)| y).sum::<f64>() / p as f64;
            if avg.is_finite() {
                out.push((valid[i].0, avg));
            }
        }
        return out;
    }

    let mut sampled = Vec::with_capacity(MAX_TRENDLINE_SAMPLES + 1);
    match kind {
        TrendKind::Linear => {
            let Some((m, b)) = fit_linear_ols(&valid, intercept) else {
                return Vec::new();
            };
            for s in 0..=MAX_TRENDLINE_SAMPLES {
                let x = x_lo + (x_hi - x_lo) * (s as f64 / MAX_TRENDLINE_SAMPLES as f64);
                let y = m * x + b;
                if y.is_finite() {
                    sampled.push((x, y));
                }
            }
        }
        TrendKind::Exponential => {
            let log_pts: Vec<(f64, f64)> = valid
                .iter()
                .filter(|(_, y)| *y > 0.0)
                .map(|&(x, y)| (x, y.ln()))
                .collect();
            let ln_ic = intercept.filter(|&v| v > 0.0).map(f64::ln);
            let Some((b, ln_a)) = fit_linear_ols(&log_pts, ln_ic) else {
                return Vec::new();
            };
            let a = ln_a.exp();
            for s in 0..=MAX_TRENDLINE_SAMPLES {
                let x = x_lo + (x_hi - x_lo) * (s as f64 / MAX_TRENDLINE_SAMPLES as f64);
                let y = a * (b * x).clamp(-50.0, 50.0).exp();
                if y.is_finite() {
                    sampled.push((x, y));
                }
            }
        }
        TrendKind::Logarithmic => {
            let ln_pts: Vec<(f64, f64)> = valid
                .iter()
                .filter(|(x, _)| *x > 0.0)
                .map(|&(x, y)| (x.ln(), y))
                .collect();
            let Some((a, b)) = fit_linear_ols(&ln_pts, None) else {
                return Vec::new();
            };
            let start_x = x_lo.max(1e-4);
            if x_hi <= start_x {
                return Vec::new();
            }
            for s in 0..=MAX_TRENDLINE_SAMPLES {
                let x = start_x + (x_hi - start_x) * (s as f64 / MAX_TRENDLINE_SAMPLES as f64);
                let y = a * x.ln() + b;
                if y.is_finite() {
                    sampled.push((x, y));
                }
            }
        }
        TrendKind::Power => {
            let p_pts: Vec<(f64, f64)> = valid
                .iter()
                .filter(|(x, y)| *x > 0.0 && *y > 0.0)
                .map(|&(x, y)| (x.ln(), y.ln()))
                .collect();
            let Some((b, ln_a)) = fit_linear_ols(&p_pts, None) else {
                return Vec::new();
            };
            let a = ln_a.exp();
            let start_x = x_lo.max(1e-4);
            if x_hi <= start_x {
                return Vec::new();
            }
            for s in 0..=MAX_TRENDLINE_SAMPLES {
                let x = start_x + (x_hi - start_x) * (s as f64 / MAX_TRENDLINE_SAMPLES as f64);
                let y = a * x.powf(b);
                if y.is_finite() {
                    sampled.push((x, y));
                }
            }
        }
        TrendKind::Polynomial(order) => {
            // Center & normalize x when intercept is None to keep Vandermonde well-conditioned.
            if intercept.is_some() {
                let Some(coeffs) = fit_polynomial(&valid, order, intercept) else {
                    return Vec::new();
                };
                for s in 0..=MAX_TRENDLINE_SAMPLES {
                    let x = x_lo + (x_hi - x_lo) * (s as f64 / MAX_TRENDLINE_SAMPLES as f64);
                    let mut y = 0.0;
                    let mut xp = 1.0;
                    for &c in &coeffs {
                        y += c * xp;
                        xp *= x;
                    }
                    if y.is_finite() {
                        sampled.push((x, y));
                    }
                }
            } else {
                let x_mid = 0.5 * (x_min + x_max);
                let x_scale = (0.5 * (x_max - x_min)).max(1.0);
                let norm_pts: Vec<(f64, f64)> = valid
                    .iter()
                    .map(|&(x, y)| ((x - x_mid) / x_scale, y))
                    .collect();
                let Some(coeffs) = fit_polynomial(&norm_pts, order, None) else {
                    return Vec::new();
                };
                for s in 0..=MAX_TRENDLINE_SAMPLES {
                    let x = x_lo + (x_hi - x_lo) * (s as f64 / MAX_TRENDLINE_SAMPLES as f64);
                    let u = (x - x_mid) / x_scale;
                    let mut y = 0.0;
                    let mut up = 1.0;
                    for &c in &coeffs {
                        y += c * up;
                        up *= u;
                    }
                    if y.is_finite() {
                        sampled.push((x, y));
                    }
                }
            }
        }
        TrendKind::MovingAvg(_) => {}
    }
    sampled
}

/// Renders trendlines for a series on a Cartesian/scatter/bubble plot.
fn interp_curve_y(curve: &[(f64, f64)], target_x: f64) -> Option<f64> {
    if curve.is_empty() {
        return None;
    }
    if target_x <= curve[0].0 {
        return Some(curve[0].1);
    }
    for w in curve.windows(2) {
        if target_x >= w[0].0 && target_x <= w[1].0 {
            let dx = (w[1].0 - w[0].0).abs();
            if dx < 1e-12 {
                return Some(w[0].1);
            }
            let t = (target_x - w[0].0) / (w[1].0 - w[0].0);
            return Some(w[0].1 + t * (w[1].1 - w[0].1));
        }
    }
    curve.last().map(|p| p.1)
}

fn compute_trend_r_squared(pts: &[(f64, f64)], curve: &[(f64, f64)]) -> Option<f64> {
    let valid: Vec<(f64, f64)> = pts
        .iter()
        .copied()
        .filter(|(x, y)| x.is_finite() && y.is_finite())
        .collect();
    if valid.len() < 2 || curve.len() < 2 {
        return None;
    }
    let mean_y = valid.iter().map(|(_, y)| y).sum::<f64>() / valid.len() as f64;
    let ss_tot: f64 = valid.iter().map(|(_, y)| (y - mean_y) * (y - mean_y)).sum();
    if ss_tot <= 1e-12 {
        return None;
    }
    let mut ss_res = 0.0;
    for &(x, y) in &valid {
        let yh = interp_curve_y(curve, x)?;
        ss_res += (y - yh) * (y - yh);
    }
    let r2 = 1.0 - (ss_res / ss_tot);
    r2.is_finite().then_some(r2)
}

fn format_trendline_annotation(
    tl: &TrendlineSpec,
    pts: &[(f64, f64)],
    curve: &[(f64, f64)],
) -> String {
    let mut parts = Vec::new();
    if tl.disp_eq {
        let eq = match tl.kind {
            TrendKind::Linear => {
                if let Some((m, b)) = fit_linear_ols(pts, tl.intercept) {
                    format!("y = {m:.2}x + {b:.2}")
                } else {
                    "y = mx + b".to_owned()
                }
            }
            TrendKind::Exponential => "y = a·e^(bx)".to_owned(),
            TrendKind::Logarithmic => "y = a·ln(x) + b".to_owned(),
            TrendKind::Polynomial(_) => "poly fit".to_owned(),
            TrendKind::Power => "y = a·x^b".to_owned(),
            TrendKind::MovingAvg(_) => "moving avg".to_owned(),
        };
        parts.push(eq);
    }
    if tl.disp_r_sqr
        && let Some(r2) = compute_trend_r_squared(pts, curve)
    {
        parts.push(format!("R² = {r2:.3}"));
    }
    parts.join("  ")
}

pub(crate) fn render_series_trendlines(
    ctx: &ChartCtx<'_>,
    ser: &ParsedSeries,
    pts: &[(f64, f64)],
    map_point: &dyn Fn(f64, f64) -> Point,
    plot_rect: Rect,
    out: &mut Vec<DiagramShapeBox>,
) {
    for tl in &ser.trendlines {
        let curve = evaluate_trendline_points(
            tl.kind,
            pts,
            tl.forward,
            tl.backward,
            tl.intercept,
        );
        if curve.len() < 2 {
            continue;
        }
        let mut path = BezPath::new();
        let mut last_pt = Point::ZERO;
        for (idx, &(x, y)) in curve.iter().enumerate() {
            let mapped = map_point(x, y);
            let clamped = Point::new(
                mapped.x.clamp(plot_rect.x0, plot_rect.x1),
                mapped.y.clamp(plot_rect.y0, plot_rect.y1),
            );
            if idx == 0 {
                path.move_to(clamped);
            } else {
                path.line_to(clamped);
            }
            last_pt = clamped;
        }
        let stroke_col = tl
            .stroke_color
            .or(ser.style.stroke_color)
            .or(ser.style.fill_color)
            .unwrap_or(RgbColor::new(89, 89, 89));
        push_shape(
            out,
            make_box(
                path.bounding_box(),
                Some(path),
                None,
                None,
                Some(stroke_col),
                tl.stroke_width_pt.max(1.0),
                tl.stroke_dash,
            ),
        );
        if tl.disp_eq || tl.disp_r_sqr {
            let label = format_trendline_annotation(tl, pts, &curve);
            let y_max0 = (plot_rect.y1 - 14.0).max(plot_rect.y0 + 2.0);
            let y0 = (last_pt.y - 14.0).clamp(plot_rect.y0 + 2.0, y_max0);
            let y1 = (y0 + 12.0).min(plot_rect.y1 - 2.0);
            let x1 = last_pt.x.clamp((plot_rect.x0 + 64.0).min(plot_rect.x1 - 2.0), plot_rect.x1 - 2.0);
            let x0 = (x1 - 108.0).max(plot_rect.x0 + 2.0);
            let lrect = Rect::new(x0, y0, x1, y1);
            if !label.is_empty() && lrect.width() >= 18.0 && lrect.height() >= 8.0 {
                push_text_shape(
                    out,
                    ctx,
                    &label,
                    lrect,
                    ChartTextStyle {
                        size_pt: 7.5,
                        bold: false,
                        color: stroke_col,
                        align: 'r',
                    },
                );
            }
        }
    }
}

/// Computes `(plus_delta, minus_delta)` arrays for `<c:errBars>`.
pub(crate) fn compute_error_deltas(
    ser: &ParsedSeries,
    err: &crate::chart::ErrorBarsSpec,
) -> Vec<(f64, f64)> {
    let vals = if err.err_dir_x {
        &ser.x_values
    } else {
        &ser.values
    };
    let n = vals.len();
    if n == 0 {
        return Vec::new();
    }
    let finite_vals: Vec<f64> = vals.iter().copied().filter(|v| v.is_finite()).collect();
    let mean = if finite_vals.is_empty() {
        0.0
    } else {
        finite_vals.iter().sum::<f64>() / finite_vals.len() as f64
    };
    let std_dev = if finite_vals.len() >= 2 {
        let var = finite_vals
            .iter()
            .map(|v| (v - mean) * (v - mean))
            .sum::<f64>()
            / (finite_vals.len() - 1) as f64;
        var.sqrt()
    } else {
        0.0
    };

    (0..n)
        .map(|i| {
            let v = vals[i];
            match err.val_type {
                crate::chart::ErrorValType::Fixed => {
                    let d = err.val.abs();
                    (d, d)
                }
                crate::chart::ErrorValType::Percentage => {
                    let d = (v * err.val / 100.0).abs();
                    (d, d)
                }
                crate::chart::ErrorValType::StdDev => {
                    let mult = if err.val > 0.0 { err.val } else { 1.0 };
                    let d = (std_dev * mult).abs();
                    (d, d)
                }
                crate::chart::ErrorValType::StdErr => {
                    let d = std_dev / (finite_vals.len().max(1) as f64).sqrt();
                    (d, d)
                }
                crate::chart::ErrorValType::Custom => (
                    err.plus.get(i).copied().unwrap_or(0.0).abs(),
                    err.minus.get(i).copied().unwrap_or(0.0).abs(),
                ),
            }
        })
        .collect()
}

/// Renders error bars (`<c:errBars>`) for one series at resolved screen anchor points.
pub(crate) fn render_series_error_bars(
    ser: &ParsedSeries,
    anchors: &[(f64, f64, Point)],
    map_xy: &dyn Fn(f64, f64) -> Point,
    plot_rect: Rect,
    out: &mut Vec<DiagramShapeBox>,
) {
    render_series_error_bars_scaled(ser, anchors, None, map_xy, plot_rect, out);
}

/// Renders error bars with optional per-point Y scale factors (for `percentStacked` charts).
pub(crate) fn render_series_error_bars_scaled(
    ser: &ParsedSeries,
    anchors: &[(f64, f64, Point)],
    y_scales: Option<&[f64]>,
    map_xy: &dyn Fn(f64, f64) -> Point,
    plot_rect: Rect,
    out: &mut Vec<DiagramShapeBox>,
) {
    for err in &ser.error_bars {
        let deltas = compute_error_deltas(ser, err);
        let col = err.stroke_color.unwrap_or(RgbColor::new(89, 89, 89));
        let sw = err.stroke_width_pt.max(0.75);
        for (i, &(xv, yv, center)) in anchors.iter().enumerate() {
            let Some(&(raw_plus, raw_minus)) = deltas.get(i) else {
                continue;
            };
            let s_factor = if err.err_dir_x {
                1.0
            } else {
                y_scales.and_then(|arr| arr.get(i).copied()).unwrap_or(1.0)
            };
            let plus_d = raw_plus * s_factor;
            let minus_d = raw_minus * s_factor;
            let (p_hi, p_lo) = if err.err_dir_x {
                let p_plus = if err.show_plus {
                    map_xy(xv + plus_d, yv)
                } else {
                    center
                };
                let p_minus = if err.show_minus {
                    map_xy(xv - minus_d, yv)
                } else {
                    center
                };
                (p_plus, p_minus)
            } else {
                let p_plus = if err.show_plus {
                    map_xy(xv, yv + plus_d)
                } else {
                    center
                };
                let p_minus = if err.show_minus {
                    map_xy(xv, yv - minus_d)
                } else {
                    center
                };
                (p_plus, p_minus)
            };
            let clamp_pt = |pt: Point| {
                Point::new(
                    pt.x.clamp(plot_rect.x0, plot_rect.x1),
                    pt.y.clamp(plot_rect.y0, plot_rect.y1),
                )
            };
            let a = clamp_pt(p_hi);
            let b = clamp_pt(p_lo);
            if a.distance(b) < 0.5 {
                continue;
            }
            let mut path = BezPath::new();
            path.move_to(a);
            path.line_to(b);
            if !err.no_end_cap {
                let cap = 3.0;
                if (a.x - b.x).abs() >= (a.y - b.y).abs() {
                    if err.show_plus {
                        path.move_to(Point::new(a.x, a.y - cap));
                        path.line_to(Point::new(a.x, a.y + cap));
                    }
                    if err.show_minus {
                        path.move_to(Point::new(b.x, b.y - cap));
                        path.line_to(Point::new(b.x, b.y + cap));
                    }
                } else {
                    if err.show_plus {
                        path.move_to(Point::new(a.x - cap, a.y));
                        path.line_to(Point::new(a.x + cap, a.y));
                    }
                    if err.show_minus {
                        path.move_to(Point::new(b.x - cap, b.y));
                        path.line_to(Point::new(b.x + cap, b.y));
                    }
                }
            }
            push_shape(
                out,
                make_box(
                    path.bounding_box(),
                    Some(path),
                    None,
                    None,
                    Some(col),
                    sw,
                    err.stroke_dash,
                ),
            );
        }
    }
}

pub(crate) struct PointLabelInput<'a> {
    pub ser: &'a ParsedSeries,
    pub pt_idx: usize,
    pub anchor: Point,
    pub outer_anchor: Option<Point>,
    pub category: &'a str,
    pub val: f64,
    pub pct: Option<f64>,
    pub default_pos: &'a str,
    pub bounds: Rect,
}

/// Formats and emits one `<c:dLbls>` / `<c:dLbl>` label with optional leader line.
pub(crate) fn emit_data_label(
    ctx: &ChartCtx<'_>,
    plot_dlbls: &crate::chart::DataLabelSpec,
    inp: &PointLabelInput<'_>,
    out: &mut Vec<DiagramShapeBox>,
) {
    let resolved = inp.ser.resolve_point_label_spec(plot_dlbls, inp.pt_idx);
    if resolved.deleted {
        return;
    }
    let mut parts = Vec::new();
    if resolved.show_ser_name && !inp.ser.name.is_empty() {
        parts.push(inp.ser.name.clone());
    }
    if resolved.show_cat_name && !inp.category.is_empty() {
        parts.push(inp.category.to_owned());
    }
    if resolved.show_val && inp.val.is_finite() {
        parts.push(format_tick_num(inp.val));
    }
    if resolved.show_percent
        && let Some(p) = inp.pct
        && p.is_finite()
    {
        parts.push(format!("{:.0}%", p * 100.0));
    }
    if parts.is_empty() {
        return;
    }
    let sep = resolved.separator.as_deref().unwrap_or(", ");
    let text = parts.join(sep);
    let pos = resolved.pos.as_deref().unwrap_or(inp.default_pos);
    let (dx, dy, align) = match pos {
        "b" | "inBase" => (0.0, 10.0, 'c'),
        "l" => (-22.0, 0.0, 'r'),
        "r" => (22.0, 0.0, 'l'),
        "outEnd" if inp.outer_anchor.is_none() && inp.default_pos == "r" => (22.0, 0.0, 'l'),
        "ctr" | "inEnd" => (0.0, 0.0, 'c'),
        _ => (0.0, -10.0, 'c'),
    };
    let center = inp.outer_anchor.unwrap_or(Point::new(inp.anchor.x + dx, inp.anchor.y + dy));
    let safe = inp.bounds.inset(2.0);
    let lrect = Rect::new(
        (center.x - 24.0).clamp(safe.x0, (safe.x1 - 12.0).max(safe.x0)),
        (center.y - 6.0).clamp(safe.y0, (safe.y1 - 8.0).max(safe.y0)),
        (center.x + 24.0).clamp((safe.x0 + 12.0).min(safe.x1), safe.x1),
        (center.y + 6.0).clamp((safe.y0 + 8.0).min(safe.y1), safe.y1),
    );
    if lrect.width() < 8.0 || lrect.height() < 6.0 {
        return;
    }
    if resolved.show_leader_lines
        && let Some(outer) = inp.outer_anchor
        && inp.anchor.distance(outer) > 3.0
    {
        let mut lp = BezPath::new();
        lp.move_to(inp.anchor);
        lp.line_to(outer);
        push_shape(
            out,
            make_box(
                lp.bounding_box(),
                Some(lp),
                None,
                None,
                Some(RgbColor::new(140, 140, 140)),
                0.65,
                ShapeStrokeDash::Solid,
            ),
        );
    }
    push_text_shape(
        out,
        ctx,
        &text,
        lrect,
        ChartTextStyle {
            size_pt: 7.5,
            bold: false,
            color: RgbColor::new(64, 64, 64),
            align,
        },
    );
}
