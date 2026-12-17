use super::{
    AxisScale, AxisStyle, BarGrouping, BezPath, ChartCtx, ChartKind, DiagramShapeBox, FRAC_PI_2,
    ParsedPlot, Point, PointLabelInput, Rect, RgbColor, Shape, ShapeStrokeDash, TAU,
    emit_data_label, emit_marker_shape, make_box, push_shape, render_series_error_bars_scaled,
    render_series_trendlines, theme_series_color,
};

pub(super) fn render_bars(
    ctx: &ChartCtx<'_>,
    plot: &ParsedPlot,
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
    let is_horz = plot.kind == ChartKind::BarHorz;
    let zero_v = if y_scale.log_base.is_some() {
        y_scale.lo
    } else {
        0.0_f64.clamp(y_scale.lo, y_scale.hi)
    };
    let n_ser = plot.series.len().max(1);
    let stacked = matches!(
        plot.grouping,
        BarGrouping::Stacked | BarGrouping::PercentStacked
    );
    let band = if is_horz {
        plot_rect.height() / n_pts as f64
    } else {
        plot_rect.width() / n_pts as f64
    };
    let mut series_anchors: Vec<Vec<(f64, f64, Point)>> = vec![Vec::new(); n_ser];
    let mut err_scales: Vec<Vec<f64>> = vec![Vec::new(); n_ser];

    for raw_i in 0..n_pts {
        let vis_i = if cat_ax.reversed {
            n_pts - 1 - raw_i
        } else {
            raw_i
        };
        let mut pos_acc = 0.0_f64;
        let mut neg_acc = 0.0_f64;
        let pct_total = if plot.grouping == BarGrouping::PercentStacked {
            plot.series
                .iter()
                .map(|s| s.values.get(raw_i).copied().unwrap_or(0.0).abs())
                .sum::<f64>()
                .max(1e-9)
        } else {
            1.0
        };

        for (s_idx, ser) in plot.series.iter().enumerate() {
            let raw = ser.values.get(raw_i).copied().unwrap_or(0.0);
            let (val, err_scale) = if plot.grouping == BarGrouping::PercentStacked {
                ((raw / pct_total) * 100.0, 100.0 / pct_total)
            } else {
                (raw, 1.0)
            };
            err_scales[s_idx].push(err_scale);
            let (v0, v1) = if stacked {
                if val >= 0.0 {
                    let prev = pos_acc;
                    pos_acc += val;
                    (prev, pos_acc)
                } else {
                    let prev = neg_acc;
                    neg_acc += val;
                    (neg_acc, prev)
                }
            } else {
                (zero_v.min(val), zero_v.max(val))
            };
            let tip_v = if stacked {
                if val >= 0.0 { v1 } else { v0 }
            } else {
                val
            };
            let p_a = if is_horz {
                y_scale.map_horizontal(v0, plot_rect)
            } else {
                y_scale.map_vertical(v0, plot_rect)
            };
            let p_b = if is_horz {
                y_scale.map_horizontal(v1, plot_rect)
            } else {
                y_scale.map_vertical(v1, plot_rect)
            };

            let rect = if stacked {
                let inset = band * 0.2;
                if is_horz {
                    Rect::new(
                        p_a.min(p_b),
                        plot_rect.y0 + vis_i as f64 * band + inset,
                        p_a.max(p_b),
                        plot_rect.y0 + (vis_i + 1) as f64 * band - inset,
                    )
                } else {
                    Rect::new(
                        plot_rect.x0 + vis_i as f64 * band + inset,
                        p_a.min(p_b),
                        plot_rect.x0 + (vis_i + 1) as f64 * band - inset,
                        p_a.max(p_b),
                    )
                }
            } else {
                let group_w = band * 0.72;
                let sub_w = (group_w / n_ser as f64).max(2.0);
                let start = (band - group_w) * 0.5;
                if is_horz {
                    let y0 = plot_rect.y0 + vis_i as f64 * band + start + s_idx as f64 * sub_w;
                    Rect::new(p_a.min(p_b), y0, p_a.max(p_b), y0 + sub_w)
                } else {
                    let x0 = plot_rect.x0 + vis_i as f64 * band + start + s_idx as f64 * sub_w;
                    Rect::new(x0, p_a.min(p_b), x0 + sub_w, p_a.max(p_b))
                }
            };
            let fill = ser
                .point_fills
                .get(&raw_i)
                .copied()
                .or(ser.style.fill_color);
            push_shape(
                out,
                make_box(
                    rect,
                    None,
                    fill,
                    ser.style.shape_fill.clone(),
                    ser.style.stroke_color,
                    ser.style.stroke_width_pt,
                    ser.style.stroke_dash,
                ),
            );

            let tip = if is_horz {
                Point::new(y_scale.map_horizontal(tip_v, plot_rect), rect.center().y)
            } else {
                Point::new(rect.center().x, y_scale.map_vertical(tip_v, plot_rect))
            };
            series_anchors[s_idx].push(((raw_i + 1) as f64, tip_v, tip));

            let cat_name = ser.categories.get(raw_i).map(String::as_str).unwrap_or("");
            emit_data_label(
                ctx,
                &plot.d_lbls,
                &PointLabelInput {
                    ser,
                    pt_idx: raw_i,
                    anchor: tip,
                    outer_anchor: None,
                    category: cat_name,
                    val: raw,
                    pct: (plot.grouping == BarGrouping::PercentStacked).then_some(raw / pct_total),
                    default_pos: if is_horz { "r" } else { "outEnd" },
                    bounds: plot_rect,
                },
                out,
            );
        }
    }

    for (s_idx, ser) in plot.series.iter().enumerate() {
        let anchors = &series_anchors[s_idx];
        let sub_off = if !stacked && n_ser > 1 {
            let group_w = band * 0.72;
            let sub_w = (group_w / n_ser as f64).max(2.0);
            (band - group_w) * 0.5 + (s_idx as f64 + 0.5) * sub_w
        } else {
            0.5 * band
        };
        let band_pos = |x: f64| {
            let idx = (x - 1.0).clamp(0.0, (n_pts.saturating_sub(1)) as f64);
            let vis = if cat_ax.reversed {
                (n_pts.saturating_sub(1)) as f64 - idx
            } else {
                idx
            };
            let origin = if is_horz { plot_rect.y0 } else { plot_rect.x0 };
            origin + vis * band + sub_off
        };
        let map_pt = |x: f64, y: f64| {
            if is_horz {
                Point::new(y_scale.map_horizontal(y, plot_rect), band_pos(x))
            } else {
                Point::new(band_pos(x), y_scale.map_vertical(y, plot_rect))
            }
        };
        render_series_error_bars_scaled(
            ser,
            anchors,
            Some(&err_scales[s_idx]),
            &map_pt,
            plot_rect,
            out,
        );
        let trend_pts: Vec<(f64, f64)> = anchors.iter().map(|&(x, y, _)| (x, y)).collect();
        render_series_trendlines(ctx, ser, &trend_pts, &map_pt, plot_rect, out);
    }
}

pub(super) fn render_lines(
    ctx: &ChartCtx<'_>,
    plot: &ParsedPlot,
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
    if n_pts == 0 {
        return;
    }
    let band = plot_rect.width() / n_pts as f64;
    let mut acc = vec![0.0_f64; n_pts];
    let is_stacked = matches!(
        plot.grouping,
        BarGrouping::Stacked | BarGrouping::PercentStacked
    );

    for (s_idx, ser) in plot.series.iter().enumerate() {
        if ser.values.is_empty() {
            continue;
        }
        let mut path = BezPath::new();
        let mut pts = Vec::with_capacity(ser.values.len());
        let mut anchors = Vec::with_capacity(ser.values.len());
        let mut err_scales = Vec::with_capacity(ser.values.len());

        for (i, &raw) in ser.values.iter().enumerate() {
            let vis_i = if cat_ax.reversed { n_pts - 1 - i } else { i };
            let (val, pct_opt, scale_f) = if plot.grouping == BarGrouping::PercentStacked {
                let sum: f64 = plot
                    .series
                    .iter()
                    .map(|s| s.values.get(i).copied().unwrap_or(0.0).abs())
                    .sum::<f64>()
                    .max(1e-9);
                ((raw / sum) * 100.0, Some(raw / sum), 100.0 / sum)
            } else {
                (raw, None, 1.0)
            };
            let y_val = if is_stacked {
                acc[i] += val;
                acc[i]
            } else {
                val
            };
            let pt = Point::new(
                plot_rect.x0 + (vis_i as f64 + 0.5) * band,
                y_scale.map_vertical(y_val, plot_rect),
            );
            if i == 0 {
                path.move_to(pt);
            } else {
                path.line_to(pt);
            }
            pts.push((i, raw, pct_opt, pt));
            anchors.push(((i + 1) as f64, y_val, pt));
            err_scales.push(scale_f);
        }

        let col = ser
            .style
            .stroke_color
            .or(ser.style.fill_color)
            .unwrap_or_else(|| theme_series_color(ctx.theme, s_idx));
        if !ser.explicit_no_line {
            push_shape(
                out,
                make_box(
                    path.bounding_box(),
                    Some(path),
                    None,
                    None,
                    Some(col),
                    ser.style.stroke_width_pt.max(1.25),
                    ser.style.stroke_dash,
                ),
            );
        }

        let map_pt = |x: f64, y: f64| {
            let idx = x - 1.0;
            let vis = if cat_ax.reversed {
                (n_pts.saturating_sub(1)) as f64 - idx
            } else {
                idx
            };
            Point::new(
                plot_rect.x0 + (vis + 0.5) * band,
                y_scale.map_vertical(y, plot_rect),
            )
        };
        render_series_error_bars_scaled(ser, &anchors, Some(&err_scales), &map_pt, plot_rect, out);
        let trend_pts: Vec<(f64, f64)> = anchors.iter().map(|&(x, y, _)| (x, y)).collect();
        render_series_trendlines(ctx, ser, &trend_pts, &map_pt, plot_rect, out);

        for &(i, raw, pct_opt, pt) in &pts {
            let sym = ser
                .point_markers
                .get(&i)
                .copied()
                .unwrap_or(ser.marker_symbol);
            let m_fill = ser
                .point_fills
                .get(&i)
                .copied()
                .or(ser.marker_fill)
                .unwrap_or(col);
            emit_marker_shape(
                pt,
                sym,
                ser.marker_size_pt * 0.5,
                m_fill,
                ser.marker_stroke,
                out,
            );
            let cat_name = ser.categories.get(i).map(String::as_str).unwrap_or("");
            emit_data_label(
                ctx,
                &plot.d_lbls,
                &PointLabelInput {
                    ser,
                    pt_idx: i,
                    anchor: pt,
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

pub(super) fn render_areas(
    ctx: &ChartCtx<'_>,
    plot: &ParsedPlot,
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
    if n_pts == 0 {
        return;
    }
    let zero_v = if y_scale.log_base.is_some() {
        y_scale.lo
    } else {
        0.0_f64.clamp(y_scale.lo, y_scale.hi)
    };
    let base_y = y_scale.map_vertical(zero_v, plot_rect);
    let mut prev_top = vec![0.0_f64; n_pts];
    let step_x = if n_pts > 1 {
        plot_rect.width() / (n_pts - 1) as f64
    } else {
        plot_rect.width()
    };
    let is_stacked = matches!(
        plot.grouping,
        BarGrouping::Stacked | BarGrouping::PercentStacked
    );

    for (s_idx, ser) in plot.series.iter().enumerate() {
        if ser.values.is_empty() {
            continue;
        }
        let mut top_pts = Vec::with_capacity(ser.values.len());
        let mut bot_pts = Vec::with_capacity(ser.values.len());
        let mut label_pts = Vec::with_capacity(ser.values.len());

        for (i, &raw) in ser.values.iter().enumerate() {
            let vis_i = if cat_ax.reversed { n_pts - 1 - i } else { i };
            let x = plot_rect.x0 + vis_i as f64 * step_x;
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
            let top_pt = if is_stacked {
                let b = prev_top[i];
                let t = b + val;
                prev_top[i] = t;
                bot_pts.push(Point::new(x, y_scale.map_vertical(b, plot_rect)));
                Point::new(x, y_scale.map_vertical(t, plot_rect))
            } else {
                bot_pts.push(Point::new(x, base_y));
                Point::new(x, y_scale.map_vertical(val, plot_rect))
            };
            top_pts.push(top_pt);
            label_pts.push((i, raw, pct_opt, top_pt));
        }

        let mut poly = BezPath::new();
        poly.move_to(top_pts[0]);
        for &pt in top_pts.iter().skip(1) {
            poly.line_to(pt);
        }
        for &pt in bot_pts.iter().rev() {
            poly.line_to(pt);
        }
        poly.close_path();
        let fill_c = ser
            .style
            .fill_color
            .or_else(|| Some(theme_series_color(ctx.theme, s_idx)));
        push_shape(
            out,
            make_box(
                poly.bounding_box(),
                Some(poly),
                fill_c,
                ser.style.shape_fill.clone(),
                ser.style.stroke_color,
                ser.style.stroke_width_pt,
                ser.style.stroke_dash,
            ),
        );

        for (i, raw, pct_opt, pt) in label_pts {
            let cat_name = ser.categories.get(i).map(String::as_str).unwrap_or("");
            emit_data_label(
                ctx,
                &plot.d_lbls,
                &PointLabelInput {
                    ser,
                    pt_idx: i,
                    anchor: pt,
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

pub(crate) fn annular_wedge_path(
    center: Point,
    r_in: f64,
    r_out: f64,
    angle: f64,
    sweep: f64,
) -> BezPath {
    let mut path = BezPath::new();
    let steps = ((sweep / 0.14).ceil() as usize).clamp(4, 64);
    if sweep >= TAU - 1e-4 {
        // Full 360-degree ring: outer CW + inner CCW so NonZero fill cuts out the true hole with no seam.
        for s in 0..=steps {
            let a = angle + TAU * (s as f64 / steps as f64);
            let pt = Point::new(center.x + r_out * a.cos(), center.y + r_out * a.sin());
            if s == 0 {
                path.move_to(pt);
            } else {
                path.line_to(pt);
            }
        }
        path.close_path();
        if r_in > 0.5 {
            for s in 0..=steps {
                let a = angle - TAU * (s as f64 / steps as f64);
                let pt = Point::new(center.x + r_in * a.cos(), center.y + r_in * a.sin());
                if s == 0 {
                    path.move_to(pt);
                } else {
                    path.line_to(pt);
                }
            }
            path.close_path();
        }
        return path;
    }

    if r_in <= 0.5 {
        path.move_to(center);
        for s in 0..=steps {
            let a = angle + sweep * (s as f64 / steps as f64);
            path.line_to(Point::new(
                center.x + r_out * a.cos(),
                center.y + r_out * a.sin(),
            ));
        }
        path.close_path();
        return path;
    }

    for s in 0..=steps {
        let a = angle + sweep * (s as f64 / steps as f64);
        let pt = Point::new(center.x + r_out * a.cos(), center.y + r_out * a.sin());
        if s == 0 {
            path.move_to(pt);
        } else {
            path.line_to(pt);
        }
    }
    for s in 0..=steps {
        let a = angle + sweep * (1.0 - s as f64 / steps as f64);
        path.line_to(Point::new(
            center.x + r_in * a.cos(),
            center.y + r_in * a.sin(),
        ));
    }
    path.close_path();
    path
}

pub(super) fn render_pie_chart(
    ctx: &ChartCtx<'_>,
    plot: &ParsedPlot,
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
    let r = (plot_rect.width().min(plot_rect.height()) * 0.42).max(4.0);
    let c = plot_rect.center();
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
        let sc = Point::new(
            c.x + r * exp_frac * 0.45 * mid.cos(),
            c.y + r * exp_frac * 0.45 * mid.sin(),
        );
        let wedge = annular_wedge_path(sc, 0.0, r, angle, sweep);
        let fill = ser
            .point_fills
            .get(&i)
            .copied()
            .or(ser.style.fill_color)
            .unwrap_or_else(|| theme_series_color(ctx.theme, i));
        push_shape(
            out,
            make_box(
                wedge.bounding_box(),
                Some(wedge),
                Some(fill),
                None,
                Some(RgbColor::new(255, 255, 255)),
                1.0,
                ShapeStrokeDash::Solid,
            ),
        );

        let edge_pt = Point::new(sc.x + r * mid.cos(), sc.y + r * mid.sin());
        let label_pt = Point::new(sc.x + (r + 12.0) * mid.cos(), sc.y + (r + 12.0) * mid.sin());
        let cat_name = ser.categories.get(i).map(String::as_str).unwrap_or("");
        let resolved = ser.resolve_point_label_spec(&plot.d_lbls, i);
        let is_outer = resolved.show_leader_lines
            || matches!(resolved.pos.as_deref(), Some("outEnd" | "bestFit"));
        emit_data_label(
            ctx,
            &plot.d_lbls,
            &PointLabelInput {
                ser,
                pt_idx: i,
                anchor: if is_outer {
                    edge_pt
                } else {
                    Point::new(sc.x + r * 0.62 * mid.cos(), sc.y + r * 0.62 * mid.sin())
                },
                outer_anchor: is_outer.then_some(label_pt),
                category: cat_name,
                val: raw,
                pct: Some(val / total),
                default_pos: "ctr",
                bounds: plot_rect,
            },
            out,
        );
        angle += sweep;
    }
}

pub(super) fn render_doughnut_chart(
    ctx: &ChartCtx<'_>,
    plot: &ParsedPlot,
    plot_rect: Rect,
    out: &mut Vec<DiagramShapeBox>,
) {
    if plot.series.is_empty() {
        return;
    }
    let r_max = (plot_rect.width().min(plot_rect.height()) * 0.42).max(6.0);
    let r_hole = (r_max * (plot.hole_size_pct / 100.0)).clamp(2.0, r_max * 0.9);
    let n_rings = plot.series.len().max(1);
    let ring_w = (r_max - r_hole) / n_rings as f64;
    let c = plot_rect.center();

    for (ring_idx, ser) in plot.series.iter().enumerate() {
        let total: f64 = ser.values.iter().map(|v| v.abs()).sum();
        if total <= 1e-9 {
            continue;
        }
        let r_in = r_hole + ring_idx as f64 * ring_w;
        let r_out = r_in + ring_w;
        let mut angle = -FRAC_PI_2 + plot.first_slice_ang_deg.to_radians();

        for (i, &raw) in ser.values.iter().enumerate() {
            let val = raw.abs();
            if val <= 0.0 {
                continue;
            }
            let sweep = (val / total) * TAU;
            let mid = angle + sweep * 0.5;
            let wedge = annular_wedge_path(c, r_in, r_out, angle, sweep);
            let fill = ser
                .point_fills
                .get(&i)
                .copied()
                .or(ser.style.fill_color)
                .unwrap_or_else(|| theme_series_color(ctx.theme, i));
            push_shape(
                out,
                make_box(
                    wedge.bounding_box(),
                    Some(wedge),
                    Some(fill),
                    None,
                    Some(RgbColor::new(255, 255, 255)),
                    1.0,
                    ShapeStrokeDash::Solid,
                ),
            );

            let r_mid = 0.5 * (r_in + r_out);
            let cat_name = ser.categories.get(i).map(String::as_str).unwrap_or("");
            emit_data_label(
                ctx,
                &plot.d_lbls,
                &PointLabelInput {
                    ser,
                    pt_idx: i,
                    anchor: Point::new(c.x + r_mid * mid.cos(), c.y + r_mid * mid.sin()),
                    outer_anchor: None,
                    category: cat_name,
                    val: raw,
                    pct: Some(val / total),
                    default_pos: "ctr",
                    bounds: plot_rect,
                },
                out,
            );
            angle += sweep;
        }
    }
}
