use super::{
    Arc, AxisScale, AxisStyle, BezPath, ChartCtx, ChartTextStyle, DiagramShapeBox,
    DrawingStyleExtras, Ellipse, FRAC_PI_2, MarkerSymbol, OfPieSpec, OfPieType, ParsedPlot, Point,
    PointLabelInput, RadarStyle, Rect, RgbColor, Shape, ShapeStrokeDash, SplitType, TAU,
    annular_wedge_path, emit_data_label, emit_marker_shape, make_box, push_shape, push_text_shape,
    render_pie_chart, render_series_error_bars, render_series_trendlines, shade_rgb,
    theme_series_color,
};

pub(super) fn partition_of_pie_indices(
    values: &[f64],
    spec: &OfPieSpec,
) -> (Vec<usize>, Vec<usize>) {
    let n = values.len();
    if n < 2 {
        return ((0..n).collect(), Vec::new());
    }
    let total: f64 = values.iter().map(|v| v.abs()).sum::<f64>().max(1e-9);
    let mut primary = Vec::new();
    let mut secondary = Vec::new();

    match spec.split_type {
        SplitType::Cust => {
            for i in 0..n {
                if spec.cust_split.contains(&i) {
                    secondary.push(i);
                } else {
                    primary.push(i);
                }
            }
        }
        SplitType::Val => {
            for (i, &v) in values.iter().enumerate() {
                if v.abs() < spec.split_pos {
                    secondary.push(i);
                } else {
                    primary.push(i);
                }
            }
        }
        SplitType::Percent => {
            for (i, &v) in values.iter().enumerate() {
                if (v.abs() / total) * 100.0 < spec.split_pos {
                    secondary.push(i);
                } else {
                    primary.push(i);
                }
            }
        }
        SplitType::Pos => {
            let sec_count = (spec.split_pos.round() as usize).clamp(1, n - 1);
            let split_at = n - sec_count;
            primary.extend(0..split_at);
            secondary.extend(split_at..n);
        }
        SplitType::Auto => {
            let sec_count = (n / 3).clamp(1, n - 1);
            let split_at = n - sec_count;
            primary.extend(0..split_at);
            secondary.extend(split_at..n);
        }
    }

    if secondary.is_empty() && n >= 2 {
        if let Some(last) = primary.pop() {
            secondary.push(last);
        }
    } else if primary.is_empty() && n >= 2 {
        let first = secondary.remove(0);
        primary.push(first);
    }
    (primary, secondary)
}

pub(super) fn render_of_pie_chart(
    ctx: &ChartCtx<'_>,
    plot: &ParsedPlot,
    plot_rect: Rect,
    out: &mut Vec<DiagramShapeBox>,
) {
    let Some(ser) = plot.series.first() else {
        return;
    };
    let total: f64 = ser.values.iter().map(|v| v.abs()).sum();
    if total <= 1e-9 || ser.values.is_empty() {
        return;
    }
    let (primary, secondary) = partition_of_pie_indices(&ser.values, &plot.of_pie);
    if secondary.is_empty() {
        render_pie_chart(ctx, plot, plot_rect, out);
        return;
    }

    let r1 = (plot_rect.width() * 0.24)
        .min(plot_rect.height() * 0.40)
        .max(8.0);
    let r2 = (r1 * (plot.of_pie.second_pie_size_pct / 100.0))
        .min(plot_rect.width() * 0.17)
        .min(plot_rect.height() * 0.34)
        .max(5.0);
    let c1 = Point::new(
        plot_rect.x0 + plot_rect.width() * 0.31,
        plot_rect.center().y,
    );
    let c2 = Point::new(
        plot_rect.x0 + plot_rect.width() * 0.76,
        plot_rect.center().y,
    );

    let sec_sum: f64 = secondary.iter().map(|&i| ser.values[i].abs()).sum();
    let other_sweep = (sec_sum / total) * TAU;
    // Center the composite "Other" wedge at angle = 0 (3 o'clock, facing the secondary plot).
    let other_a0 = -0.5 * other_sweep;
    let other_a1 = 0.5 * other_sweep;

    let mut angle = other_a1;
    for &i in &primary {
        let raw = ser.values[i];
        let val = raw.abs();
        if val <= 0.0 {
            continue;
        }
        let sweep = (val / total) * TAU;
        let mid = angle + sweep * 0.5;
        let wedge = annular_wedge_path(c1, 0.0, r1, angle, sweep);
        let col = ser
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
                Some(col),
                None,
                Some(RgbColor::new(255, 255, 255)),
                1.0,
                ShapeStrokeDash::Solid,
            ),
        );
        let cat_name = ser.categories.get(i).map(String::as_str).unwrap_or("");
        emit_data_label(
            ctx,
            &plot.d_lbls,
            &PointLabelInput {
                ser,
                pt_idx: i,
                anchor: Point::new(c1.x + r1 * 0.62 * mid.cos(), c1.y + r1 * 0.62 * mid.sin()),
                outer_anchor: None,
                category: cat_name,
                val: raw,
                pct: Some(val / total),
                default_pos: "bestFit",
                bounds: plot_rect,
            },
            out,
        );
        angle += sweep;
    }

    // Composite "Other" wedge in primary pie.
    let other_wedge = annular_wedge_path(c1, 0.0, r1, other_a0, other_sweep);
    push_shape(
        out,
        make_box(
            other_wedge.bounding_box(),
            Some(other_wedge),
            Some(RgbColor::new(140, 140, 140)),
            None,
            Some(RgbColor::new(255, 255, 255)),
            1.0,
            ShapeStrokeDash::Solid,
        ),
    );

    // Connecting serLines from composite wedge corners to top/bottom of secondary chart.
    let p_top_src = Point::new(c1.x + r1 * other_a0.cos(), c1.y + r1 * other_a0.sin());
    let p_bot_src = Point::new(c1.x + r1 * other_a1.cos(), c1.y + r1 * other_a1.sin());
    let (p_top_dst, p_bot_dst) = match plot.of_pie.kind {
        OfPieType::Pie => (Point::new(c2.x, c2.y - r2), Point::new(c2.x, c2.y + r2)),
        OfPieType::Bar => {
            let bw = (r2 * 0.9).max(14.0);
            (
                Point::new(c2.x - 0.5 * bw, c2.y - r2),
                Point::new(c2.x - 0.5 * bw, c2.y + r2),
            )
        }
    };
    if plot.of_pie.show_ser_lines {
        for (src, dst) in [(p_top_src, p_top_dst), (p_bot_src, p_bot_dst)] {
            let mut lp = BezPath::new();
            lp.move_to(src);
            lp.line_to(dst);
            push_shape(
                out,
                make_box(
                    lp.bounding_box(),
                    Some(lp),
                    None,
                    None,
                    Some(plot.of_pie.ser_line_color),
                    0.85,
                    ShapeStrokeDash::Solid,
                ),
            );
        }
    }

    if sec_sum <= 1e-9 {
        return;
    }
    match plot.of_pie.kind {
        OfPieType::Pie => {
            let mut sec_a = -FRAC_PI_2;
            for &i in &secondary {
                let raw = ser.values[i];
                let val = raw.abs();
                if val <= 0.0 {
                    continue;
                }
                let sweep = (val / sec_sum) * TAU;
                let mid = sec_a + sweep * 0.5;
                let wedge = annular_wedge_path(c2, 0.0, r2, sec_a, sweep);
                let col = ser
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
                        Some(col),
                        None,
                        Some(RgbColor::new(255, 255, 255)),
                        1.0,
                        ShapeStrokeDash::Solid,
                    ),
                );
                let cat_name = ser.categories.get(i).map(String::as_str).unwrap_or("");
                emit_data_label(
                    ctx,
                    &plot.d_lbls,
                    &PointLabelInput {
                        ser,
                        pt_idx: i,
                        anchor: Point::new(
                            c2.x + r2 * 0.58 * mid.cos(),
                            c2.y + r2 * 0.58 * mid.sin(),
                        ),
                        outer_anchor: None,
                        category: cat_name,
                        val: raw,
                        pct: Some(val / total),
                        default_pos: "ctr",
                        bounds: plot_rect,
                    },
                    out,
                );
                sec_a += sweep;
            }
        }
        OfPieType::Bar => {
            let bw = (r2 * 0.9).max(14.0);
            let bar_x0 = c2.x - 0.5 * bw;
            let bar_x1 = c2.x + 0.5 * bw;
            let total_h = 2.0 * r2;
            let mut y = c2.y - r2;
            for &i in &secondary {
                let raw = ser.values[i];
                let val = raw.abs();
                if val <= 0.0 {
                    continue;
                }
                let seg_h = total_h * (val / sec_sum);
                let col = ser
                    .point_fills
                    .get(&i)
                    .copied()
                    .or(ser.style.fill_color)
                    .unwrap_or_else(|| theme_series_color(ctx.theme, i));
                let seg_rect = Rect::new(bar_x0, y, bar_x1, y + seg_h);
                push_shape(
                    out,
                    make_box(
                        seg_rect,
                        None,
                        Some(col),
                        None,
                        Some(RgbColor::new(255, 255, 255)),
                        0.85,
                        ShapeStrokeDash::Solid,
                    ),
                );
                let cat_name = ser.categories.get(i).map(String::as_str).unwrap_or("");
                emit_data_label(
                    ctx,
                    &plot.d_lbls,
                    &PointLabelInput {
                        ser,
                        pt_idx: i,
                        anchor: seg_rect.center(),
                        outer_anchor: None,
                        category: cat_name,
                        val: raw,
                        pct: Some(val / total),
                        default_pos: "ctr",
                        bounds: plot_rect,
                    },
                    out,
                );
                y += seg_h;
            }
        }
    }
}

pub(super) fn render_radar_chart(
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
    let c = plot_rect.center();
    let r = (plot_rect.width().min(plot_rect.height()) * 0.36).max(6.0);
    let angle_for = |i: usize| -> f64 {
        let vis = if cat_ax.reversed { n_pts - 1 - i } else { i };
        -FRAC_PI_2 + (vis as f64 / n_pts as f64) * TAU
    };

    // Concentric polygonal grid rings at each major value tick.
    let mut tick = y_scale.lo;
    for _ in 0..16 {
        if tick > y_scale.hi + y_scale.step * 0.01 {
            break;
        }
        let frac = y_scale.norm(tick);
        let ring_r = r * frac;
        if ring_r > 0.5 && n_pts >= 3 {
            let mut ring = BezPath::new();
            for i in 0..n_pts {
                let a = angle_for(i);
                let pt = Point::new(c.x + ring_r * a.cos(), c.y + ring_r * a.sin());
                if i == 0 {
                    ring.move_to(pt);
                } else {
                    ring.line_to(pt);
                }
            }
            ring.close_path();
            push_shape(
                out,
                make_box(
                    ring.bounding_box(),
                    Some(ring),
                    None,
                    None,
                    Some(RgbColor::new(217, 217, 217)),
                    0.75,
                    ShapeStrokeDash::Solid,
                ),
            );
        }
        if let Some(base) = y_scale.log_base {
            tick *= base;
        } else {
            tick += y_scale.step;
        }
    }

    // Radial spokes + perimeter category labels.
    for i in 0..n_pts {
        let a = angle_for(i);
        let outer = Point::new(c.x + r * a.cos(), c.y + r * a.sin());
        let mut spoke = BezPath::new();
        spoke.move_to(c);
        spoke.line_to(outer);
        push_shape(
            out,
            make_box(
                spoke.bounding_box(),
                Some(spoke),
                None,
                None,
                Some(RgbColor::new(217, 217, 217)),
                0.75,
                ShapeStrokeDash::Solid,
            ),
        );

        let cat = plot
            .series
            .iter()
            .find_map(|s| s.categories.get(i).filter(|v| !v.is_empty()).cloned())
            .unwrap_or_else(|| format!("{}", i + 1));
        let lx = c.x + (r + 12.0) * a.cos();
        let ly = c.y + (r + 12.0) * a.sin();
        let align = if a.cos() > 0.25 {
            'l'
        } else if a.cos() < -0.25 {
            'r'
        } else {
            'c'
        };
        let lrect = match align {
            'l' => Rect::new(lx, ly - 6.0, lx + 42.0, ly + 6.0),
            'r' => Rect::new(lx - 42.0, ly - 6.0, lx, ly + 6.0),
            _ => Rect::new(lx - 24.0, ly - 6.0, lx + 24.0, ly + 6.0),
        };
        push_text_shape(
            out,
            ctx,
            &cat,
            lrect,
            ChartTextStyle {
                size_pt: 8.0,
                bold: false,
                color: RgbColor::new(89, 89, 89),
                align,
            },
        );
    }

    // Radar series polygons.
    for (s_idx, ser) in plot.series.iter().enumerate() {
        let mut poly = BezPath::new();
        let mut pts = Vec::with_capacity(n_pts);
        for i in 0..n_pts {
            let val = ser.values.get(i).copied().unwrap_or(y_scale.lo);
            let rr = r * y_scale.norm(val);
            let a = angle_for(i);
            let pt = Point::new(c.x + rr * a.cos(), c.y + rr * a.sin());
            if i == 0 {
                poly.move_to(pt);
            } else {
                poly.line_to(pt);
            }
            pts.push((i, val, pt));
        }
        if n_pts >= 3 {
            poly.close_path();
        }
        let col = ser
            .style
            .stroke_color
            .or(ser.style.fill_color)
            .unwrap_or_else(|| theme_series_color(ctx.theme, s_idx));

        let mut bx = if plot.radar_style == RadarStyle::Filled {
            let mut b = make_box(
                poly.bounding_box(),
                Some(poly),
                Some(ser.style.fill_color.unwrap_or(col)),
                ser.style.shape_fill.clone(),
                Some(col),
                ser.style.stroke_width_pt.max(1.25),
                ser.style.stroke_dash,
            );
            b.style_extras = Some(Arc::new(DrawingStyleExtras {
                fill_alpha: 0.65,
                ..DrawingStyleExtras::default()
            }));
            b
        } else {
            make_box(
                poly.bounding_box(),
                Some(poly),
                None,
                None,
                Some(col),
                ser.style.stroke_width_pt.max(1.75),
                ser.style.stroke_dash,
            )
        };
        if !ser.explicit_no_line || plot.radar_style == RadarStyle::Filled {
            let _ = &mut bx;
            push_shape(out, bx);
        }

        for &(i, val, pt) in &pts {
            let sym = if plot.radar_style == RadarStyle::Marker
                && ser.marker_symbol == MarkerSymbol::None
            {
                MarkerSymbol::Circle
            } else {
                ser.point_markers
                    .get(&i)
                    .copied()
                    .unwrap_or(ser.marker_symbol)
            };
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

pub(super) fn render_scatter(
    ctx: &ChartCtx<'_>,
    plot: &ParsedPlot,
    x_scale: AxisScale,
    y_scale: AxisScale,
    plot_rect: Rect,
    out: &mut Vec<DiagramShapeBox>,
) {
    let map_xy = |xv: f64, yv: f64| {
        Point::new(
            x_scale.map_horizontal(xv, plot_rect),
            y_scale.map_vertical(yv, plot_rect),
        )
    };
    for (s_idx, ser) in plot.series.iter().enumerate() {
        let len = ser.x_values.len().min(ser.values.len());
        if len == 0 {
            continue;
        }
        let col = ser
            .style
            .stroke_color
            .or(ser.style.fill_color)
            .unwrap_or_else(|| theme_series_color(ctx.theme, s_idx));
        let mut line = BezPath::new();
        let mut anchors = Vec::with_capacity(len);
        let mut trend_pts = Vec::with_capacity(len);

        for i in 0..len {
            let xv = ser.x_values[i];
            let yv = ser.values[i];
            let pt = map_xy(xv, yv);
            if i == 0 {
                line.move_to(pt);
            } else {
                line.line_to(pt);
            }
            anchors.push((xv, yv, pt));
            trend_pts.push((xv, yv));
        }
        if plot.scatter_has_lines && !ser.explicit_no_line && len >= 2 {
            push_shape(
                out,
                make_box(
                    line.bounding_box(),
                    Some(line),
                    None,
                    None,
                    Some(col),
                    ser.style.stroke_width_pt.max(1.25),
                    ser.style.stroke_dash,
                ),
            );
        }

        render_series_error_bars(ser, &anchors, &map_xy, plot_rect, out);
        render_series_trendlines(ctx, ser, &trend_pts, &map_xy, plot_rect, out);

        for (i, &(xv, yv, pt)) in anchors.iter().enumerate() {
            let sym = if plot.scatter_has_markers && ser.marker_symbol == MarkerSymbol::None {
                MarkerSymbol::Circle
            } else {
                ser.point_markers
                    .get(&i)
                    .copied()
                    .unwrap_or(ser.marker_symbol)
            };
            let m_fill = ser
                .point_fills
                .get(&i)
                .copied()
                .or(ser.marker_fill)
                .unwrap_or(col);
            emit_marker_shape(
                pt,
                sym,
                ser.marker_size_pt * 0.55,
                m_fill,
                ser.marker_stroke,
                out,
            );
            let _ = xv;
            emit_data_label(
                ctx,
                &plot.d_lbls,
                &PointLabelInput {
                    ser,
                    pt_idx: i,
                    anchor: pt,
                    outer_anchor: None,
                    category: "",
                    val: yv,
                    pct: None,
                    default_pos: "t",
                    bounds: plot_rect,
                },
                out,
            );
        }
    }
}

pub(super) fn render_bubble(
    ctx: &ChartCtx<'_>,
    plot: &ParsedPlot,
    x_scale: AxisScale,
    y_scale: AxisScale,
    plot_rect: Rect,
    out: &mut Vec<DiagramShapeBox>,
) {
    let mut max_b = 0.0_f64;
    for ser in &plot.series {
        for &b in &ser.bubble_sizes {
            if b.is_finite() && (b > 0.0 || (b < 0.0 && plot.bubble.show_neg_bubbles)) {
                max_b = max_b.max(b.abs());
            }
        }
    }
    if max_b <= 1e-12 {
        max_b = 1.0;
    }
    let max_r =
        (plot_rect.width().min(plot_rect.height()) * 0.14 * (plot.bubble.scale_pct / 100.0))
            .clamp(2.5, plot_rect.width().min(plot_rect.height()) * 0.42);
    let map_xy = |xv: f64, yv: f64| {
        Point::new(
            x_scale.map_horizontal(xv, plot_rect),
            y_scale.map_vertical(yv, plot_rect),
        )
    };

    for (s_idx, ser) in plot.series.iter().enumerate() {
        let len = ser.x_values.len().min(ser.values.len());
        if len == 0 {
            continue;
        }
        let col = ser
            .style
            .fill_color
            .or(ser.style.stroke_color)
            .unwrap_or_else(|| theme_series_color(ctx.theme, s_idx));
        let mut anchors = Vec::with_capacity(len);
        let mut trend_pts = Vec::with_capacity(len);

        for i in 0..len {
            let xv = ser.x_values[i];
            let yv = ser.values[i];
            let pt = map_xy(xv, yv);
            anchors.push((xv, yv, pt));
            trend_pts.push((xv, yv));

            let b = ser.bubble_sizes.get(i).copied().unwrap_or(1.0);
            if !b.is_finite() || b == 0.0 || (b < 0.0 && !plot.bubble.show_neg_bubbles) {
                continue;
            }
            let ratio = (b.abs() / max_b).clamp(0.0, 1.0);
            let radius = if plot.bubble.size_represents_width {
                (max_r * ratio).max(1.5)
            } else {
                (max_r * ratio.sqrt()).max(1.5)
            };
            let circ = Ellipse::new(pt, (radius, radius), 0.0).to_path(0.25);
            let p_col = ser.point_fills.get(&i).copied().unwrap_or(col);
            let (fill, stroke) = if b < 0.0 {
                (RgbColor::new(255, 255, 255), p_col)
            } else {
                (p_col, shade_rgb(p_col, 0.72))
            };
            let mut bx = make_box(
                circ.bounding_box(),
                Some(circ),
                Some(fill),
                None,
                Some(stroke),
                1.0,
                ShapeStrokeDash::Solid,
            );
            bx.style_extras = Some(Arc::new(DrawingStyleExtras {
                fill_alpha: 0.78,
                ..DrawingStyleExtras::default()
            }));
            push_shape(out, bx);

            emit_data_label(
                ctx,
                &plot.d_lbls,
                &PointLabelInput {
                    ser,
                    pt_idx: i,
                    anchor: pt,
                    outer_anchor: None,
                    category: "",
                    val: yv,
                    pct: None,
                    default_pos: "ctr",
                    bounds: plot_rect,
                },
                out,
            );
        }
        render_series_error_bars(ser, &anchors, &map_xy, plot_rect, out);
        render_series_trendlines(ctx, ser, &trend_pts, &map_xy, plot_rect, out);
    }
}

pub(crate) fn render_legend_items(
    ctx: &ChartCtx<'_>,
    rect: Rect,
    vertical: bool,
    items: &[(RgbColor, &str)],
    out: &mut Vec<DiagramShapeBox>,
) {
    let count = items.len().min(12);
    if count == 0 {
        return;
    }
    if vertical {
        let row_h = (rect.height() / count as f64).min(16.0);
        for (i, &(col, name)) in items.iter().take(count).enumerate() {
            let y = rect.y0 + i as f64 * row_h + 2.0;
            push_shape(
                out,
                make_box(
                    Rect::new(rect.x0 + 2.0, y + 2.0, rect.x0 + 9.0, y + 9.0),
                    None,
                    Some(col),
                    None,
                    None,
                    0.0,
                    ShapeStrokeDash::Solid,
                ),
            );
            push_text_shape(
                out,
                ctx,
                name,
                Rect::new(rect.x0 + 13.0, y, rect.x1, y + row_h),
                ChartTextStyle {
                    size_pt: 8.5,
                    bold: false,
                    color: RgbColor::new(89, 89, 89),
                    align: 'l',
                },
            );
        }
    } else {
        let slot_w = rect.width() / count as f64;
        for (i, &(col, name)) in items.iter().take(count).enumerate() {
            let x = rect.x0 + i as f64 * slot_w + 4.0;
            let cy = rect.center().y;
            push_shape(
                out,
                make_box(
                    Rect::new(x, cy - 3.5, x + 7.0, cy + 3.5),
                    None,
                    Some(col),
                    None,
                    None,
                    0.0,
                    ShapeStrokeDash::Solid,
                ),
            );
            push_text_shape(
                out,
                ctx,
                name,
                Rect::new(x + 11.0, rect.y0, x + slot_w - 4.0, rect.y1),
                ChartTextStyle {
                    size_pt: 8.5,
                    bold: false,
                    color: RgbColor::new(89, 89, 89),
                    align: 'l',
                },
            );
        }
    }
}
