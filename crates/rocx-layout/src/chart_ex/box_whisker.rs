use super::{
    AxisScale, BTreeMap, BezPath, BoxStats, ChartCtx, ChartExSeries, ChartTextStyle, CxAxisInfo,
    DiagramShapeBox, Ellipse, FRAC_PI_2, HierNode, MAX_CX_TREE_DEPTH, Point, Rect, RgbColor, Shape,
    ShapeStrokeDash, SunburstSector, TAU, annular_wedge_path, build_hierarchy,
    draw_cartesian_frame, format_tick_num, make_box, nice_axis_bounds, push_shape, push_text_shape,
    shade_rgb, theme_series_color,
};

pub(super) fn insert_hier_path(nodes: &mut Vec<HierNode>, path: &[String], val: f64, depth: usize) {
    if path.is_empty() || depth >= MAX_CX_TREE_DEPTH {
        return;
    }
    let label = &path[0];
    let pos = nodes.iter().position(|n| n.label == *label);
    let idx = match pos {
        Some(idx) => idx,
        None => {
            nodes.push(HierNode {
                label: label.clone(),
                value: 0.0,
                children: Vec::new(),
            });
            nodes.len() - 1
        }
    };
    nodes[idx].value += val;
    if path.len() > 1 {
        insert_hier_path(&mut nodes[idx].children, &path[1..], val, depth + 1);
    }
}

pub(super) fn squarify_rects(items: &[f64], bounds: Rect) -> Vec<Rect> {
    let total: f64 = items.iter().sum();
    if items.is_empty() || total <= 1e-9 || bounds.width() <= 0.5 || bounds.height() <= 0.5 {
        return Vec::new();
    }
    let mut indexed: Vec<(usize, f64)> = items
        .iter()
        .enumerate()
        .map(|(i, &v)| (i, v.max(0.0)))
        .collect();
    indexed.sort_by(|a, b| b.1.total_cmp(&a.1));

    let area_scale = (bounds.width() * bounds.height()) / total;
    let mut out = vec![Rect::ZERO; items.len()];
    let mut rem_rect = bounds;
    let mut idx = 0usize;

    while idx < indexed.len() {
        let short_side = rem_rect.width().min(rem_rect.height()).max(1e-6);
        let mut row_end = idx + 1;
        let mut row_area = indexed[idx].1 * area_scale;
        let mut best_worst = worst_aspect(
            indexed[idx..row_end].iter().map(|x| x.1 * area_scale),
            row_area,
            short_side,
        );

        while row_end < indexed.len() {
            let next_a = indexed[row_end].1 * area_scale;
            let cand_area = row_area + next_a;
            let cand_worst = worst_aspect(
                indexed[idx..=row_end].iter().map(|x| x.1 * area_scale),
                cand_area,
                short_side,
            );
            if cand_worst <= best_worst {
                best_worst = cand_worst;
                row_area = cand_area;
                row_end += 1;
            } else {
                break;
            }
        }

        let horizontal_strip = rem_rect.width() >= rem_rect.height();
        if horizontal_strip {
            let strip_w = (row_area / rem_rect.height().max(1e-6)).min(rem_rect.width());
            let mut y = rem_rect.y0;
            for &(orig_i, val) in &indexed[idx..row_end] {
                let h = if row_area > 1e-9 {
                    rem_rect.height() * ((val * area_scale) / row_area)
                } else {
                    0.0
                };
                out[orig_i] = Rect::new(rem_rect.x0, y, rem_rect.x0 + strip_w, y + h);
                y += h;
            }
            rem_rect = Rect::new(rem_rect.x0 + strip_w, rem_rect.y0, rem_rect.x1, rem_rect.y1);
        } else {
            let strip_h = (row_area / rem_rect.width().max(1e-6)).min(rem_rect.height());
            let mut x = rem_rect.x0;
            for &(orig_i, val) in &indexed[idx..row_end] {
                let w = if row_area > 1e-9 {
                    rem_rect.width() * ((val * area_scale) / row_area)
                } else {
                    0.0
                };
                out[orig_i] = Rect::new(x, rem_rect.y0, x + w, rem_rect.y0 + strip_h);
                x += w;
            }
            rem_rect = Rect::new(rem_rect.x0, rem_rect.y0 + strip_h, rem_rect.x1, rem_rect.y1);
        }
        idx = row_end;
    }
    out
}

pub(super) fn worst_aspect<I: Iterator<Item = f64>>(
    areas: I,
    sum_area: f64,
    short_side: f64,
) -> f64 {
    let s2 = short_side * short_side;
    let a2 = sum_area * sum_area;
    let mut worst = 0.0_f64;
    for a in areas {
        if a <= 1e-9 {
            continue;
        }
        let r1 = (s2 * a) / a2.max(1e-9);
        let r2 = a2 / (s2 * a).max(1e-9);
        worst = worst.max(r1.max(r2));
    }
    worst
}

pub(super) fn render_treemap(
    ctx: &ChartCtx<'_>,
    ser: &ChartExSeries,
    plot_rect: Rect,
    out: &mut Vec<DiagramShapeBox>,
) {
    let roots = build_hierarchy(&ser.data);
    if roots.is_empty() {
        return;
    }
    render_treemap_level(ctx, &roots, plot_rect, None, 0, out);
}

pub(super) fn render_treemap_level(
    ctx: &ChartCtx<'_>,
    nodes: &[HierNode],
    bounds: Rect,
    branch_color: Option<RgbColor>,
    depth: usize,
    out: &mut Vec<DiagramShapeBox>,
) {
    if depth >= MAX_CX_TREE_DEPTH || nodes.is_empty() {
        return;
    }
    let vals: Vec<f64> = nodes.iter().map(|n| n.value).collect();
    let rects = squarify_rects(&vals, bounds);
    for (i, (node, rect)) in nodes.iter().zip(rects).enumerate() {
        if rect.width() < 1.0 || rect.height() < 1.0 {
            continue;
        }
        let base_col = branch_color.unwrap_or_else(|| theme_series_color(ctx.theme, i));
        let factor = if branch_color.is_some() {
            (0.92 + (i % 4) as f64 * 0.07).min(1.22)
        } else {
            1.0
        };
        let fill = shade_rgb(base_col, factor);
        if node.children.is_empty() {
            push_shape(
                out,
                make_box(
                    rect,
                    None,
                    Some(fill),
                    None,
                    Some(RgbColor::new(255, 255, 255)),
                    1.0,
                    ShapeStrokeDash::Solid,
                ),
            );
            if rect.width() >= 22.0 && rect.height() >= 12.0 {
                push_text_shape(
                    out,
                    ctx,
                    &node.label,
                    rect.inset(2.0),
                    ChartTextStyle {
                        size_pt: 8.0,
                        bold: false,
                        color: RgbColor::new(255, 255, 255),
                        align: 'l',
                    },
                );
            }
        } else {
            push_shape(
                out,
                make_box(
                    rect,
                    None,
                    Some(shade_rgb(base_col, 0.88)),
                    None,
                    Some(RgbColor::new(255, 255, 255)),
                    1.2,
                    ShapeStrokeDash::Solid,
                ),
            );
            let mut inner = rect.inset(1.5);
            if rect.height() >= 24.0 && rect.width() >= 28.0 {
                let banner = Rect::new(inner.x0, inner.y0, inner.x1, inner.y0 + 13.0);
                push_text_shape(
                    out,
                    ctx,
                    &node.label,
                    banner,
                    ChartTextStyle {
                        size_pt: 8.0,
                        bold: true,
                        color: RgbColor::new(255, 255, 255),
                        align: 'l',
                    },
                );
                inner = Rect::new(inner.x0, banner.y1 + 1.0, inner.x1, inner.y1);
            }
            render_treemap_level(ctx, &node.children, inner, Some(base_col), depth + 1, out);
        }
    }
}

pub(super) fn hierarchy_depth(nodes: &[HierNode], depth: usize) -> usize {
    if nodes.is_empty() || depth >= MAX_CX_TREE_DEPTH {
        return 0;
    }
    let mut best = 1usize;
    for n in nodes {
        if !n.children.is_empty() {
            best = best.max(1 + hierarchy_depth(&n.children, depth + 1));
        }
    }
    best
}

pub(super) fn render_sunburst(
    ctx: &ChartCtx<'_>,
    ser: &ChartExSeries,
    plot_rect: Rect,
    out: &mut Vec<DiagramShapeBox>,
) {
    let roots = build_hierarchy(&ser.data);
    let total: f64 = roots.iter().map(|n| n.value).sum();
    if roots.is_empty() || total <= 1e-9 {
        return;
    }
    let max_depth = hierarchy_depth(&roots, 0).max(1);
    let r_max = (plot_rect.width().min(plot_rect.height()) * 0.44).max(8.0);
    let r_hole = r_max * 0.20;
    let dr = (r_max - r_hole) / max_depth as f64;
    let center = plot_rect.center();

    let mut angle = -FRAC_PI_2;
    for (i, root) in roots.iter().enumerate() {
        let sweep = (root.value / total) * TAU;
        let col = theme_series_color(ctx.theme, i);
        render_sunburst_node(
            ctx,
            root,
            SunburstSector {
                center,
                r_hole,
                dr,
                a0: angle,
                sweep,
                depth: 0,
                color: col,
            },
            out,
        );
        angle += sweep;
    }
}

pub(super) fn render_sunburst_node(
    ctx: &ChartCtx<'_>,
    node: &HierNode,
    sec: SunburstSector,
    out: &mut Vec<DiagramShapeBox>,
) {
    if sec.depth >= MAX_CX_TREE_DEPTH || sec.sweep <= 1e-4 {
        return;
    }
    let r_in = sec.r_hole + sec.depth as f64 * sec.dr;
    let r_out = r_in + sec.dr;
    let wedge = annular_wedge_path(sec.center, r_in, r_out, sec.a0, sec.sweep);
    let fill = shade_rgb(sec.color, (1.0 + sec.depth as f64 * 0.12).min(1.36));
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
    if r_mid * sec.sweep >= 16.0 && sec.dr >= 11.0 {
        let a_mid = sec.a0 + sec.sweep * 0.5;
        let pt = Point::new(
            sec.center.x + r_mid * a_mid.cos(),
            sec.center.y + r_mid * a_mid.sin(),
        );
        push_text_shape(
            out,
            ctx,
            &node.label,
            Rect::new(pt.x - 18.0, pt.y - 6.0, pt.x + 18.0, pt.y + 6.0),
            ChartTextStyle {
                size_pt: 7.5,
                bold: false,
                color: RgbColor::new(255, 255, 255),
                align: 'c',
            },
        );
    }
    let child_sum: f64 = node.children.iter().map(|c| c.value).sum();
    if child_sum <= 1e-9 {
        return;
    }
    let mut ca = sec.a0;
    for child in &node.children {
        let cs = (child.value / child_sum) * sec.sweep;
        render_sunburst_node(
            ctx,
            child,
            SunburstSector {
                center: sec.center,
                r_hole: sec.r_hole,
                dr: sec.dr,
                a0: ca,
                sweep: cs,
                depth: sec.depth + 1,
                color: sec.color,
            },
            out,
        );
        ca += cs;
    }
}

pub(super) fn render_histogram(
    ctx: &ChartCtx<'_>,
    ser: &ChartExSeries,
    cat_ax: &CxAxisInfo,
    val_ax: &CxAxisInfo,
    plot_rect: Rect,
    out: &mut Vec<DiagramShapeBox>,
) {
    let vals: Vec<f64> = ser
        .data
        .values
        .iter()
        .copied()
        .filter(|v| v.is_finite())
        .collect();
    if vals.is_empty() {
        return;
    }
    let min_v = vals.iter().copied().fold(f64::INFINITY, f64::min);
    let max_v = vals.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    let start_v = ser.underflow.unwrap_or(min_v);
    let end_v = ser.overflow.unwrap_or(max_v);
    let span = (end_v - start_v).max(1.0);
    let (bin_count, bin_w) = match ser.bin_size {
        Some(bs) if bs.is_finite() && bs > 0.0 => {
            let raw_cnt = (span / bs).ceil();
            if !raw_cnt.is_finite() || raw_cnt > 64.0 {
                (64, span / 64.0)
            } else {
                ((raw_cnt as usize).max(1), bs)
            }
        }
        _ => {
            let count = ser
                .bin_count
                .unwrap_or_else(|| ((vals.len() as f64).log2().ceil() as usize + 1).clamp(1, 20))
                .clamp(1, 64);
            (count, span / count as f64)
        }
    };

    let has_under = ser.underflow.is_some();
    let has_over = ser.overflow.is_some();
    let total_bins = bin_count + usize::from(has_under) + usize::from(has_over);
    let mut counts = vec![0usize; total_bins];
    let mut labels = Vec::with_capacity(total_bins);
    if let Some(uf) = ser.underflow {
        labels.push(format!("<= {}", format_tick_num(uf)));
    }
    for b in 0..bin_count {
        let lo = start_v + b as f64 * bin_w;
        let hi = lo + bin_w;
        let open = if b == 0 || ser.interval_closed_left {
            "["
        } else {
            "("
        };
        let close = if ser.interval_closed_left && b + 1 < bin_count {
            ")"
        } else {
            "]"
        };
        labels.push(format!(
            "{open}{}, {}{close}",
            format_tick_num(lo),
            format_tick_num(hi)
        ));
    }
    if let Some(of) = ser.overflow {
        labels.push(format!("> {}", format_tick_num(of)));
    }

    for &v in &vals {
        if let Some(uf) = ser.underflow
            && v <= uf
        {
            counts[0] += 1;
            continue;
        }
        if let Some(of) = ser.overflow
            && v > of
        {
            counts[total_bins - 1] += 1;
            continue;
        }
        let raw_idx = ((v - start_v) / bin_w).floor() as isize;
        let mut b_idx = raw_idx.clamp(0, (bin_count - 1) as isize) as usize;
        if !ser.interval_closed_left && b_idx > 0 {
            let edge = start_v + b_idx as f64 * bin_w;
            if (v - edge).abs() < 1e-12 {
                b_idx -= 1;
            }
        }
        counts[usize::from(has_under) + b_idx] += 1;
    }

    let max_c = counts.iter().copied().max().unwrap_or(1) as f64;
    let (lo, hi, step) = nice_axis_bounds(val_ax.min.unwrap_or(0.0), val_ax.max.unwrap_or(max_c));
    let scale = AxisScale {
        lo,
        hi,
        step,
        log_base: None,
        reversed: false,
    };
    draw_cartesian_frame(ctx, scale, val_ax, cat_ax, &labels, plot_rect, out);

    let col = ser
        .fill_color
        .unwrap_or_else(|| theme_series_color(ctx.theme, 0));
    let bar_w = plot_rect.width() / total_bins as f64;
    let y0 = scale.map_vertical(0.0_f64.clamp(lo, hi), plot_rect);
    for (i, &cnt) in counts.iter().enumerate() {
        let y1 = scale.map_vertical(cnt as f64, plot_rect);
        let rect = Rect::new(
            plot_rect.x0 + i as f64 * bar_w,
            y0.min(y1),
            plot_rect.x0 + (i + 1) as f64 * bar_w,
            y0.max(y1),
        );
        push_shape(
            out,
            make_box(
                rect,
                None,
                Some(col),
                None,
                Some(RgbColor::new(255, 255, 255)),
                0.75,
                ShapeStrokeDash::Solid,
            ),
        );
    }
}

pub(super) fn percentile_sorted(sorted: &[f64], p: f64, inclusive: bool) -> f64 {
    let n = sorted.len();
    if n == 0 {
        return 0.0;
    }
    if n == 1 {
        return sorted[0];
    }
    let pos = if inclusive {
        p * (n - 1) as f64
    } else {
        let raw = p * (n + 1) as f64 - 1.0;
        raw.clamp(0.0, (n - 1) as f64)
    };
    let lo = pos.floor() as usize;
    let hi = pos.ceil() as usize;
    let frac = pos - lo as f64;
    sorted[lo] + frac * (sorted[hi] - sorted[lo])
}

pub(super) fn compute_box_stats(
    raw: &[f64],
    inclusive: bool,
    show_outliers: bool,
) -> Option<BoxStats> {
    let mut vals: Vec<f64> = raw.iter().copied().filter(|v| v.is_finite()).collect();
    if vals.is_empty() {
        return None;
    }
    vals.sort_by(f64::total_cmp);
    let q1 = percentile_sorted(&vals, 0.25, inclusive);
    let median = percentile_sorted(&vals, 0.50, inclusive);
    let q3 = percentile_sorted(&vals, 0.75, inclusive);
    let mean = vals.iter().sum::<f64>() / vals.len() as f64;
    let iqr = (q3 - q1).max(0.0);
    let lo_fence = q1 - 1.5 * iqr;
    let hi_fence = q3 + 1.5 * iqr;

    let mut outliers = Vec::new();
    let mut inner = Vec::new();
    let mut min_w = f64::INFINITY;
    let mut max_w = f64::NEG_INFINITY;
    for &v in &vals {
        if show_outliers && (v < lo_fence || v > hi_fence) {
            outliers.push(v);
        } else {
            min_w = min_w.min(v);
            max_w = max_w.max(v);
            inner.push(v);
        }
    }
    if !min_w.is_finite() || !max_w.is_finite() {
        min_w = vals[0];
        max_w = vals[vals.len() - 1];
    }
    Some(BoxStats {
        min_w,
        q1,
        median,
        q3,
        max_w,
        mean,
        outliers,
        inner,
    })
}

pub(super) fn render_box_whisker(
    ctx: &ChartCtx<'_>,
    series: &[ChartExSeries],
    cat_ax: &CxAxisInfo,
    val_ax: &CxAxisInfo,
    plot_rect: Rect,
    out: &mut Vec<DiagramShapeBox>,
) {
    let mut groups: Vec<(String, usize, BoxStats)> = Vec::new();
    let mut min_v = f64::INFINITY;
    let mut max_v = f64::NEG_INFINITY;

    for (s_idx, ser) in series.iter().enumerate() {
        let cats = ser
            .data
            .cat_levels
            .first()
            .map(Vec::as_slice)
            .unwrap_or(&[]);
        let mut by_cat: BTreeMap<usize, (String, Vec<f64>)> = BTreeMap::new();
        let mut name_order: BTreeMap<String, usize> = BTreeMap::new();
        for (i, &v) in ser.data.values.iter().enumerate() {
            if !v.is_finite() {
                continue;
            }
            let key = cats
                .get(i)
                .filter(|c| !c.is_empty())
                .cloned()
                .unwrap_or_else(|| ser.name.clone());
            let ord = *name_order.entry(key.clone()).or_insert_with(|| {
                let next = by_cat.len();
                by_cat.insert(next, (key, Vec::new()));
                next
            });
            if let Some((_, list)) = by_cat.get_mut(&ord) {
                list.push(v);
            }
            min_v = min_v.min(v);
            max_v = max_v.max(v);
        }
        for (_, (gname, vals)) in by_cat {
            if let Some(st) = compute_box_stats(&vals, ser.quartile_inclusive, ser.show_outliers) {
                groups.push((gname, s_idx, st));
            }
        }
    }
    if groups.is_empty() || !min_v.is_finite() || !max_v.is_finite() {
        return;
    }

    let (lo, hi, step) = nice_axis_bounds(val_ax.min.unwrap_or(min_v), val_ax.max.unwrap_or(max_v));
    let scale = AxisScale {
        lo,
        hi,
        step,
        log_base: None,
        reversed: false,
    };
    let cat_labels: Vec<String> = groups.iter().map(|(n, _, _)| n.clone()).collect();
    draw_cartesian_frame(ctx, scale, val_ax, cat_ax, &cat_labels, plot_rect, out);

    let band = plot_rect.width() / groups.len() as f64;
    let box_half = (band * 0.28).clamp(4.0, 28.0);
    let mut mean_line = BezPath::new();
    let show_mean_line = series.first().is_some_and(|s| s.show_mean_line);

    for (i, (_, s_idx, st)) in groups.iter().enumerate() {
        let ser = &series[*s_idx];
        let cx = plot_rect.x0 + (i as f64 + 0.5) * band;
        let col = ser
            .fill_color
            .unwrap_or_else(|| theme_series_color(ctx.theme, *s_idx));
        let stroke = ser.stroke_color.unwrap_or_else(|| shade_rgb(col, 0.72));

        let y_min = scale.map_vertical(st.min_w, plot_rect);
        let y_q1 = scale.map_vertical(st.q1, plot_rect);
        let y_med = scale.map_vertical(st.median, plot_rect);
        let y_q3 = scale.map_vertical(st.q3, plot_rect);
        let y_max = scale.map_vertical(st.max_w, plot_rect);
        let y_mean = scale.map_vertical(st.mean, plot_rect);

        // Whiskers + caps.
        let mut w_path = BezPath::new();
        w_path.move_to(Point::new(cx, y_max));
        w_path.line_to(Point::new(cx, y_q3));
        w_path.move_to(Point::new(cx - box_half * 0.5, y_max));
        w_path.line_to(Point::new(cx + box_half * 0.5, y_max));
        w_path.move_to(Point::new(cx, y_q1));
        w_path.line_to(Point::new(cx, y_min));
        w_path.move_to(Point::new(cx - box_half * 0.5, y_min));
        w_path.line_to(Point::new(cx + box_half * 0.5, y_min));
        push_shape(
            out,
            make_box(
                w_path.bounding_box(),
                Some(w_path),
                None,
                None,
                Some(stroke),
                1.0,
                ShapeStrokeDash::Solid,
            ),
        );

        // IQR Box.
        let box_rect = Rect::new(cx - box_half, y_q3.min(y_q1), cx + box_half, y_q3.max(y_q1));
        push_shape(
            out,
            make_box(
                box_rect,
                None,
                Some(col),
                None,
                Some(stroke),
                1.0,
                ShapeStrokeDash::Solid,
            ),
        );

        // Median line.
        let mut med_p = BezPath::new();
        med_p.move_to(Point::new(cx - box_half, y_med));
        med_p.line_to(Point::new(cx + box_half, y_med));
        push_shape(
            out,
            make_box(
                med_p.bounding_box(),
                Some(med_p),
                None,
                None,
                Some(RgbColor::new(255, 255, 255)),
                1.4,
                ShapeStrokeDash::Solid,
            ),
        );

        if ser.show_mean_marker {
            let r = 3.0;
            let mut xp = BezPath::new();
            xp.move_to(Point::new(cx - r, y_mean - r));
            xp.line_to(Point::new(cx + r, y_mean + r));
            xp.move_to(Point::new(cx - r, y_mean + r));
            xp.line_to(Point::new(cx + r, y_mean - r));
            push_shape(
                out,
                make_box(
                    xp.bounding_box(),
                    Some(xp),
                    None,
                    None,
                    Some(RgbColor::new(40, 40, 40)),
                    1.2,
                    ShapeStrokeDash::Solid,
                ),
            );
        }
        if show_mean_line {
            let pt = Point::new(cx, y_mean);
            if i == 0 {
                mean_line.move_to(pt);
            } else {
                mean_line.line_to(pt);
            }
        }
        if ser.show_inner_points {
            for &iv in &st.inner {
                let dot = Ellipse::new(
                    Point::new(cx, scale.map_vertical(iv, plot_rect)),
                    (2.0, 2.0),
                    0.0,
                )
                .to_path(0.25);
                push_shape(
                    out,
                    make_box(
                        dot.bounding_box(),
                        Some(dot),
                        Some(stroke),
                        None,
                        None,
                        0.0,
                        ShapeStrokeDash::Solid,
                    ),
                );
            }
        }
        for &ov in &st.outliers {
            let dot = Ellipse::new(
                Point::new(cx, scale.map_vertical(ov, plot_rect)),
                (2.5, 2.5),
                0.0,
            )
            .to_path(0.25);
            push_shape(
                out,
                make_box(
                    dot.bounding_box(),
                    Some(dot),
                    Some(col),
                    None,
                    Some(stroke),
                    0.75,
                    ShapeStrokeDash::Solid,
                ),
            );
        }
    }

    if show_mean_line && groups.len() >= 2 {
        push_shape(
            out,
            make_box(
                mean_line.bounding_box(),
                Some(mean_line),
                None,
                None,
                Some(RgbColor::new(64, 64, 64)),
                1.0,
                ShapeStrokeDash::Dash,
            ),
        );
    }
}

pub(super) fn render_funnel(
    ctx: &ChartCtx<'_>,
    ser: &ChartExSeries,
    plot_rect: Rect,
    out: &mut Vec<DiagramShapeBox>,
) {
    let cats = ser
        .data
        .cat_levels
        .first()
        .map(Vec::as_slice)
        .unwrap_or(&[]);
    let n = ser.data.values.len().max(cats.len());
    if n == 0 {
        return;
    }
    let vals: Vec<f64> = (0..n)
        .map(|i| ser.data.values.get(i).copied().unwrap_or(0.0).max(0.0))
        .collect();
    let max_v = vals.iter().copied().fold(0.0_f64, f64::max);
    if max_v <= 1e-9 {
        return;
    }

    let label_col_w = (plot_rect.width() * 0.28).clamp(42.0, 96.0);
    let stage_x0 = plot_rect.x0 + label_col_w + 6.0;
    let stage_x1 = plot_rect.x1 - 4.0;
    let max_w = (stage_x1 - stage_x0).max(20.0);
    let cx = 0.5 * (stage_x0 + stage_x1);
    let row_h = plot_rect.height() / n as f64;
    let gap = (row_h * 0.1).clamp(1.0, 3.0);
    let base_col = ser
        .fill_color
        .unwrap_or_else(|| theme_series_color(ctx.theme, 0));

    for i in 0..n {
        let y0 = plot_rect.y0 + i as f64 * row_h + gap * 0.5;
        let y1 = plot_rect.y0 + (i + 1) as f64 * row_h - gap * 0.5;
        let w_top = (max_w * (vals[i] / max_v)).max(4.0);
        let w_bot = if i + 1 < n {
            (max_w * (vals[i + 1] / max_v)).max(4.0)
        } else {
            (w_top * 0.72).max(4.0)
        };
        let mut trap = BezPath::new();
        trap.move_to(Point::new(cx - 0.5 * w_top, y0));
        trap.line_to(Point::new(cx + 0.5 * w_top, y0));
        trap.line_to(Point::new(cx + 0.5 * w_bot, y1));
        trap.line_to(Point::new(cx - 0.5 * w_bot, y1));
        trap.close_path();

        let shade = (1.0 - (i as f64 / n.max(2) as f64) * 0.22).max(0.68);
        let col = shade_rgb(base_col, shade);
        push_shape(
            out,
            make_box(
                trap.bounding_box(),
                Some(trap),
                Some(col),
                None,
                Some(RgbColor::new(255, 255, 255)),
                0.75,
                ShapeStrokeDash::Solid,
            ),
        );

        let cat = cats
            .get(i)
            .filter(|c| !c.is_empty())
            .cloned()
            .unwrap_or_else(|| format!("Stage {}", i + 1));
        push_text_shape(
            out,
            ctx,
            &cat,
            Rect::new(plot_rect.x0, y0, stage_x0 - 4.0, y1),
            ChartTextStyle {
                size_pt: 8.0,
                bold: false,
                color: RgbColor::new(64, 64, 64),
                align: 'r',
            },
        );
        push_text_shape(
            out,
            ctx,
            &format_tick_num(vals[i]),
            Rect::new(stage_x0, y0, stage_x1, y1),
            ChartTextStyle {
                size_pt: 8.5,
                bold: true,
                color: RgbColor::new(255, 255, 255),
                align: 'c',
            },
        );
    }
}
