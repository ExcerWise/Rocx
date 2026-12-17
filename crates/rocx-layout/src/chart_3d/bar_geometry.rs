use super::{
    AxisScale, AxisStyle, Bar3DGeom, BarGrouping, BezPath, ChartCtx, ChartKind, DiagramShapeBox,
    FRAC_PI_2, IsoProj, ParsedPlot, ParsedSeries, Point, PointLabelInput, PrismParams, Rect,
    RgbColor, Shape, ShapeStrokeDash, TAU, View3DSpec, emit_data_label, make_box, push_shape,
    shade_rgb, theme_series_color,
};

pub(super) fn quad_path(pts: [Point; 4]) -> BezPath {
    let mut p = BezPath::new();
    p.move_to(pts[0]);
    p.line_to(pts[1]);
    p.line_to(pts[2]);
    p.line_to(pts[3]);
    p.close_path();
    p
}

pub(super) fn emit_3d_walls(proj: IsoProj, out: &mut Vec<DiagramShapeBox>) {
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

pub(super) fn emit_3d_prism(proj: IsoProj, p: &PrismParams, out: &mut Vec<DiagramShapeBox>) {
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

pub(super) fn bar3d_series_color(
    ctx: &ChartCtx<'_>,
    ser: &ParsedSeries,
    raw_i: usize,
    s_idx: usize,
) -> RgbColor {
    ser.point_fills
        .get(&raw_i)
        .copied()
        .or(ser.style.fill_color)
        .unwrap_or_else(|| theme_series_color(ctx.theme, s_idx))
}

pub(super) fn bar3d_bar_bounds(
    g: &Bar3DGeom<'_>,
    vis_i: usize,
    inset: f64,
    v0: f64,
    v1: f64,
) -> (f64, f64, f64, f64) {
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

pub(super) fn bar3d_clustered_bounds(
    g: &Bar3DGeom<'_>,
    vis_i: usize,
    s_idx: usize,
    val: f64,
) -> (f64, f64, f64, f64) {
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

pub(super) fn render_bar_3d_stacked(
    g: &Bar3DGeom<'_>,
    cat_order: &[usize],
    out: &mut Vec<DiagramShapeBox>,
) {
    let is_pct = g.plot.grouping == BarGrouping::PercentStacked;
    for &raw_i in cat_order {
        let vis_i = if g.cat_reversed {
            g.n_pts - 1 - raw_i
        } else {
            raw_i
        };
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
            let val = if is_pct {
                (raw / pct_total) * 100.0
            } else {
                raw
            };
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
                g.proj
                    .pt(if val >= 0.0 { x1 } else { x0 }, 0.5 * (y0 + y1), 0.15)
            } else {
                g.proj
                    .pt(0.5 * (x0 + x1), if val >= 0.0 { y1 } else { y0 }, 0.15)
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

pub(super) fn render_bar_3d_clustered(
    g: &Bar3DGeom<'_>,
    cat_order: &[usize],
    out: &mut Vec<DiagramShapeBox>,
) {
    let n_ser = g.plot.series.len().max(1);
    for s_idx in (0..n_ser).rev() {
        let ser = &g.plot.series[s_idx];
        let (z0, z1) = if g.plot.standard_3d_depth {
            let slice = 1.0 / n_ser as f64;
            (
                s_idx as f64 * slice + 0.05 * slice,
                (s_idx + 1) as f64 * slice - 0.05 * slice,
            )
        } else {
            (0.15, 0.85)
        };
        for &raw_i in cat_order {
            let vis_i = if g.cat_reversed {
                g.n_pts - 1 - raw_i
            } else {
                raw_i
            };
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
    if matches!(
        plot.grouping,
        BarGrouping::Stacked | BarGrouping::PercentStacked
    ) {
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
    let is_stacked = matches!(
        plot.grouping,
        BarGrouping::Stacked | BarGrouping::PercentStacked
    );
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
            (
                (s_idx as f64 + 0.1) / n_ser as f64,
                (s_idx as f64 + 0.9) / n_ser as f64,
            )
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
    let tilt = f64::from(view.rot_x)
        .abs()
        .clamp(20.0, 80.0)
        .to_radians()
        .sin();
    let h_mult = (f64::from(view.h_percent) / 100.0).clamp(0.3, 2.0);
    let rx = (plot_rect.width() * 0.42).max(6.0);
    let max_ry = (plot_rect.height() * 0.34).max(4.0);
    let ry = (rx * tilt).min(max_ry).max(4.0);
    let thickness = (rx * 0.18 * h_mult).min(plot_rect.height() * 0.24).max(4.0);
    let c = Point::new(
        plot_rect.center().x,
        plot_rect.center().y - thickness * 0.35,
    );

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
        let offset = Point::new(
            rx * exp_frac * 0.5 * mid.cos(),
            ry * exp_frac * 0.5 * mid.sin(),
        );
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
        let cat_name = ser
            .categories
            .get(sl.pt_idx)
            .map(String::as_str)
            .unwrap_or("");
        emit_data_label(
            ctx,
            &plot.d_lbls,
            &PointLabelInput {
                ser,
                pt_idx: sl.pt_idx,
                anchor: Point::new(sc.x + 0.62 * rx * mid.cos(), sc.y + 0.62 * ry * mid.sin()),
                outer_anchor: Some(Point::new(
                    sc.x + rx * 1.15 * mid.cos(),
                    sc.y + ry * 1.15 * mid.sin(),
                )),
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
