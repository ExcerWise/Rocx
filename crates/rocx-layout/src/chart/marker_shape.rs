use super::{
    AxisKind, AxisScale, AxisStyle, BarGrouping, BezPath, ChartCtx, ChartKind, ChartTextStyle,
    DiagramShapeBox, Ellipse, MarkerSymbol, ParsedAxis, ParsedPlotArea, ParsedSeries, Point, Rect,
    RgbColor, Shape, ShapeStrokeDash, View3DSpec, axis_margin_width, build_axis_scale,
    format_tick_num, make_box, push_axis_title_shape, push_shape, push_text_shape, render_area_3d,
    render_areas, render_bar_3d, render_bars, render_bubble, render_doughnut_chart, render_line_3d,
    render_lines, render_of_pie_chart, render_pie_3d, render_pie_chart, render_radar_chart,
    render_scatter, render_surface_chart,
};

pub(super) fn reserve_legend_rect(
    bounds: Rect,
    legend_pos: &str,
    px0: &mut f64,
    py0: &mut f64,
    px1: &mut f64,
    py1: &mut f64,
) -> (Rect, bool) {
    match legend_pos {
        "t" => {
            let r = Rect::new(*px0, *py0, *px1, *py0 + 18.0);
            *py0 += 20.0;
            (r, false)
        }
        "l" => {
            let w = (bounds.width() * 0.22).clamp(54.0, 110.0);
            let r = Rect::new(*px0, *py0, *px0 + w, *py1);
            *px0 += w + 6.0;
            (r, true)
        }
        "r" | "tr" => {
            let w = (bounds.width() * 0.22).clamp(54.0, 110.0);
            let r = Rect::new(*px1 - w, *py0, *px1, *py1);
            *px1 -= w + 6.0;
            (r, true)
        }
        _ => {
            let r = Rect::new(*px0, *py1 - 18.0, *px1, *py1);
            *py1 -= 22.0;
            (r, false)
        }
    }
}

pub(super) fn reserve_axis_margins(
    pa: &ParsedPlotArea,
    px0: &mut f64,
    py0: &mut f64,
    px1: &mut f64,
    py1: &mut f64,
) {
    let mut left_pad = 0.0_f64;
    let mut right_pad = 6.0_f64;
    let mut bot_pad = 0.0_f64;
    let mut top_pad = 0.0_f64;

    for ax in &pa.axes {
        if ax.style.deleted {
            continue;
        }
        let has_title = ax.style.title.is_some();
        let is_cat = ax.kind == AxisKind::Cat;
        match ax.ax_pos {
            'l' => left_pad = left_pad.max(axis_margin_width(is_cat, has_title)),
            'r' => right_pad = right_pad.max(axis_margin_width(is_cat, has_title)),
            'b' => bot_pad = bot_pad.max(16.0 + if has_title { 14.0 } else { 0.0 }),
            't' => top_pad = top_pad.max(16.0 + if has_title { 14.0 } else { 0.0 }),
            _ => {}
        }
    }
    *px0 += left_pad;
    *px1 -= right_pad;
    *py0 += top_pad;
    *py1 -= bot_pad;
}

pub(super) fn compute_axis_scales(pa: &ParsedPlotArea) -> Vec<AxisScale> {
    pa.axes
        .iter()
        .enumerate()
        .map(|(ax_idx, ax)| {
            let mut min_v = f64::INFINITY;
            let mut max_v = f64::NEG_INFINITY;
            let mut has_data = false;

            for plot in &pa.plots {
                if plot.y_ax_idx == Some(ax_idx) {
                    let n_pts = plot
                        .series
                        .iter()
                        .map(|s| s.values.len().max(s.categories.len()))
                        .max()
                        .unwrap_or(0);
                    if n_pts > 0 {
                        let (lo, hi) =
                            compute_value_domain(plot.kind, plot.grouping, &plot.series, n_pts);
                        min_v = min_v.min(lo);
                        max_v = max_v.max(hi);
                        has_data = true;
                    }
                } else if plot.x_ax_idx == Some(ax_idx) && plot.kind.is_xy() {
                    let (lo, hi) = compute_scatter_x_domain(&plot.series);
                    min_v = min_v.min(lo);
                    max_v = max_v.max(hi);
                    has_data = true;
                }
            }
            if !has_data || !min_v.is_finite() || !max_v.is_finite() {
                min_v = 0.0;
                max_v = 10.0;
            }
            build_axis_scale(min_v, max_v, &ax.style)
        })
        .collect()
}

pub(super) fn render_all_plots(
    ctx: &ChartCtx<'_>,
    pa: &ParsedPlotArea,
    view_3d: View3DSpec,
    plot_rect: Rect,
    out: &mut Vec<DiagramShapeBox>,
) {
    let scales = compute_axis_scales(pa);
    let any_3d = pa.plots.iter().any(|p| p.kind.is_3d());

    // Emit axes, gridlines, tick labels, and axis titles first (behind 2D plots).
    if pa.plots.iter().any(|p| p.kind.uses_axes()) {
        render_axes_and_gridlines(ctx, pa, &scales, any_3d, plot_rect, out);
    }

    for plot in &pa.plots {
        let y_scale = plot
            .y_ax_idx
            .and_then(|i| scales.get(i).copied())
            .unwrap_or(AxisScale {
                lo: 0.0,
                hi: 10.0,
                step: 2.0,
                log_base: None,
                reversed: false,
            });
        let x_scale = plot
            .x_ax_idx
            .and_then(|i| scales.get(i).copied())
            .unwrap_or(AxisScale {
                lo: 0.0,
                hi: 10.0,
                step: 2.0,
                log_base: None,
                reversed: false,
            });
        let cat_ax = plot.x_ax_idx.and_then(|i| pa.axes.get(i)).map(|a| &a.style);
        let default_cat = AxisStyle::default();
        let cat_style = cat_ax.unwrap_or(&default_cat);

        match plot.kind {
            ChartKind::Pie => render_pie_chart(ctx, plot, plot_rect, out),
            ChartKind::Pie3D => render_pie_3d(ctx, plot, view_3d, plot_rect, out),
            ChartKind::Doughnut => render_doughnut_chart(ctx, plot, plot_rect, out),
            ChartKind::OfPie => render_of_pie_chart(ctx, plot, plot_rect, out),
            ChartKind::Radar => render_radar_chart(ctx, plot, y_scale, cat_style, plot_rect, out),
            ChartKind::BarCol | ChartKind::BarHorz => {
                render_bars(ctx, plot, y_scale, cat_style, plot_rect, out);
            }
            ChartKind::Bar3DCol | ChartKind::Bar3DHorz => {
                render_bar_3d(ctx, plot, view_3d, y_scale, cat_style, plot_rect, out);
            }
            ChartKind::Line => render_lines(ctx, plot, y_scale, cat_style, plot_rect, out),
            ChartKind::Line3D => {
                render_line_3d(ctx, plot, view_3d, y_scale, cat_style, plot_rect, out)
            }
            ChartKind::Area => render_areas(ctx, plot, y_scale, cat_style, plot_rect, out),
            ChartKind::Area3D => {
                render_area_3d(ctx, plot, view_3d, y_scale, cat_style, plot_rect, out)
            }
            ChartKind::Scatter => render_scatter(ctx, plot, x_scale, y_scale, plot_rect, out),
            ChartKind::Bubble => render_bubble(ctx, plot, x_scale, y_scale, plot_rect, out),
            ChartKind::Surface | ChartKind::Surface3D => {
                render_surface_chart(plot, view_3d, y_scale, plot_rect, out);
            }
        }
    }
}

pub(super) fn render_axes_and_gridlines(
    ctx: &ChartCtx<'_>,
    pa: &ParsedPlotArea,
    scales: &[AxisScale],
    suppress_gridlines: bool,
    plot_rect: Rect,
    out: &mut Vec<DiagramShapeBox>,
) {
    // Determine shared category labels from the first category-based plot.
    let cat_plot = pa
        .plots
        .iter()
        .find(|p| !p.kind.is_xy() && p.kind.uses_axes());
    let n_pts = cat_plot
        .map(|p| {
            p.series
                .iter()
                .map(|s| s.values.len().max(s.categories.len()))
                .max()
                .unwrap_or(0)
        })
        .unwrap_or(0);
    let categories: Vec<String> = if let Some(p) = cat_plot {
        (0..n_pts)
            .map(|i| {
                p.series
                    .iter()
                    .find_map(|s| s.categories.get(i).filter(|c| !c.is_empty()).cloned())
                    .unwrap_or_else(|| format!("{}", i + 1))
            })
            .collect()
    } else {
        Vec::new()
    };

    for (ax_idx, ax) in pa.axes.iter().enumerate() {
        let scale = scales[ax_idx];
        let is_horz = matches!(ax.ax_pos, 'b' | 't');
        let is_numeric_axis = ax.kind == AxisKind::Val
            || pa
                .plots
                .iter()
                .any(|p| p.kind.is_xy() && p.x_ax_idx == Some(ax_idx));

        if is_numeric_axis {
            emit_numeric_axis_ticks_and_grids(
                ctx,
                ax,
                scale,
                is_horz,
                suppress_gridlines,
                plot_rect,
                out,
            );
        } else if !ax.style.deleted && !categories.is_empty() {
            emit_category_axis_ticks(ctx, ax, &categories, is_horz, plot_rect, out);
        }

        if !ax.style.deleted {
            emit_axis_line_and_title(ctx, ax, plot_rect, out);
        }
    }
}

pub(super) fn emit_numeric_axis_ticks_and_grids(
    ctx: &ChartCtx<'_>,
    ax: &ParsedAxis,
    scale: AxisScale,
    is_horz: bool,
    suppress_gridlines: bool,
    plot_rect: Rect,
    out: &mut Vec<DiagramShapeBox>,
) {
    let mut ticks = Vec::new();
    if let Some(base) = scale.log_base {
        let mut t = scale.lo;
        for _ in 0..24 {
            if t > scale.hi * 1.01 {
                break;
            }
            ticks.push(t);
            t *= base;
        }
    } else {
        let mut t = scale.lo;
        for _ in 0..32 {
            if t > scale.hi + scale.step * 0.01 {
                break;
            }
            ticks.push(t);
            t += scale.step;
        }
    }

    if !suppress_gridlines && ax.style.has_minor_gridlines {
        emit_minor_gridlines(ax, scale, &ticks, is_horz, plot_rect, out);
    }

    for &tick in &ticks {
        let pos = if is_horz {
            scale.map_horizontal(tick, plot_rect)
        } else {
            scale.map_vertical(tick, plot_rect)
        };
        if !suppress_gridlines && ax.style.has_gridlines {
            let mut gp = BezPath::new();
            if is_horz {
                gp.move_to(Point::new(pos, plot_rect.y0));
                gp.line_to(Point::new(pos, plot_rect.y1));
            } else {
                gp.move_to(Point::new(plot_rect.x0, pos));
                gp.line_to(Point::new(plot_rect.x1, pos));
            }
            push_shape(
                out,
                make_box(
                    gp.bounding_box(),
                    Some(gp),
                    None,
                    None,
                    Some(ax.style.grid_color),
                    ax.style.grid_width_pt,
                    ax.style.grid_dash,
                ),
            );
        }
        if !ax.style.deleted {
            let (lrect, align) = match ax.ax_pos {
                'b' => (
                    Rect::new(
                        pos - 18.0,
                        plot_rect.y1 + 2.0,
                        pos + 18.0,
                        plot_rect.y1 + 14.0,
                    ),
                    'c',
                ),
                't' => (
                    Rect::new(
                        pos - 18.0,
                        plot_rect.y0 - 14.0,
                        pos + 18.0,
                        plot_rect.y0 - 2.0,
                    ),
                    'c',
                ),
                'r' => (
                    Rect::new(
                        plot_rect.x1 + 3.0,
                        pos - 6.0,
                        plot_rect.x1 + 30.0,
                        pos + 6.0,
                    ),
                    'l',
                ),
                _ => (
                    Rect::new(
                        plot_rect.x0 - 30.0,
                        pos - 6.0,
                        plot_rect.x0 - 3.0,
                        pos + 6.0,
                    ),
                    'r',
                ),
            };
            push_text_shape(
                out,
                ctx,
                &format_tick_num(tick),
                lrect,
                ChartTextStyle {
                    size_pt: 8.0,
                    bold: false,
                    color: RgbColor::new(89, 89, 89),
                    align,
                },
            );
        }
    }
}

pub(super) fn emit_minor_gridlines(
    ax: &ParsedAxis,
    scale: AxisScale,
    major_ticks: &[f64],
    is_horz: bool,
    plot_rect: Rect,
    out: &mut Vec<DiagramShapeBox>,
) {
    let mut minor_vals = Vec::new();
    if let Some(base) = scale.log_base {
        let subdivs = (base.round() as usize).clamp(2, 10);
        for &t in major_ticks {
            for k in 2..subdivs {
                let v = t * k as f64;
                if v < scale.hi {
                    minor_vals.push(v);
                }
            }
        }
    } else {
        let divs = ax
            .style
            .minor_unit
            .map(|mu| (scale.step / mu).round() as usize)
            .unwrap_or(5)
            .clamp(2, 10);
        for w in major_ticks.windows(2) {
            let sub = (w[1] - w[0]) / divs as f64;
            for k in 1..divs {
                minor_vals.push(w[0] + sub * k as f64);
            }
        }
    }
    for v in minor_vals {
        let pos = if is_horz {
            scale.map_horizontal(v, plot_rect)
        } else {
            scale.map_vertical(v, plot_rect)
        };
        let mut gp = BezPath::new();
        if is_horz {
            gp.move_to(Point::new(pos, plot_rect.y0));
            gp.line_to(Point::new(pos, plot_rect.y1));
        } else {
            gp.move_to(Point::new(plot_rect.x0, pos));
            gp.line_to(Point::new(plot_rect.x1, pos));
        }
        push_shape(
            out,
            make_box(
                gp.bounding_box(),
                Some(gp),
                None,
                None,
                Some(ax.style.minor_grid_color),
                ax.style.minor_grid_width_pt,
                ax.style.minor_grid_dash,
            ),
        );
    }
}

pub(super) fn emit_category_axis_ticks(
    ctx: &ChartCtx<'_>,
    ax: &ParsedAxis,
    categories: &[String],
    is_horz: bool,
    plot_rect: Rect,
    out: &mut Vec<DiagramShapeBox>,
) {
    let n = categories.len().max(1);
    let band = if is_horz {
        plot_rect.width() / n as f64
    } else {
        plot_rect.height() / n as f64
    };
    for (raw_i, cat) in categories.iter().enumerate() {
        let vis_i = if ax.style.reversed {
            n - 1 - raw_i
        } else {
            raw_i
        };
        let (lrect, align) = match ax.ax_pos {
            't' => {
                let cx = plot_rect.x0 + (vis_i as f64 + 0.5) * band;
                (
                    Rect::new(
                        cx - band * 0.5,
                        plot_rect.y0 - 14.0,
                        cx + band * 0.5,
                        plot_rect.y0 - 2.0,
                    ),
                    'c',
                )
            }
            'l' => {
                let cy = plot_rect.y0 + (vis_i as f64 + 0.5) * band;
                (
                    Rect::new(plot_rect.x0 - 40.0, cy - 6.0, plot_rect.x0 - 3.0, cy + 6.0),
                    'r',
                )
            }
            'r' => {
                let cy = plot_rect.y0 + (vis_i as f64 + 0.5) * band;
                (
                    Rect::new(plot_rect.x1 + 3.0, cy - 6.0, plot_rect.x1 + 40.0, cy + 6.0),
                    'l',
                )
            }
            _ => {
                let cx = plot_rect.x0 + (vis_i as f64 + 0.5) * band;
                (
                    Rect::new(
                        cx - band * 0.5,
                        plot_rect.y1 + 2.0,
                        cx + band * 0.5,
                        plot_rect.y1 + 14.0,
                    ),
                    'c',
                )
            }
        };
        push_text_shape(
            out,
            ctx,
            cat,
            lrect,
            ChartTextStyle {
                size_pt: 8.0,
                bold: false,
                color: RgbColor::new(89, 89, 89),
                align,
            },
        );
    }
}

pub(super) fn emit_axis_line_and_title(
    ctx: &ChartCtx<'_>,
    ax: &ParsedAxis,
    plot_rect: Rect,
    out: &mut Vec<DiagramShapeBox>,
) {
    if let Some(c) = ax.style.line_color
        && ax.style.line_width_pt > 0.0
    {
        let mut ap = BezPath::new();
        match ax.ax_pos {
            'r' => {
                ap.move_to(Point::new(plot_rect.x1, plot_rect.y0));
                ap.line_to(Point::new(plot_rect.x1, plot_rect.y1));
            }
            't' => {
                ap.move_to(Point::new(plot_rect.x0, plot_rect.y0));
                ap.line_to(Point::new(plot_rect.x1, plot_rect.y0));
            }
            'b' => {
                ap.move_to(Point::new(plot_rect.x0, plot_rect.y1));
                ap.line_to(Point::new(plot_rect.x1, plot_rect.y1));
            }
            _ => {
                ap.move_to(Point::new(plot_rect.x0, plot_rect.y0));
                ap.line_to(Point::new(plot_rect.x0, plot_rect.y1));
            }
        }
        push_shape(
            out,
            make_box(
                ap.bounding_box(),
                Some(ap),
                None,
                None,
                Some(c),
                ax.style.line_width_pt,
                ax.style.line_dash,
            ),
        );
    }
    if let Some(title) = &ax.style.title {
        push_axis_title_shape(
            out,
            ctx,
            ax.ax_pos,
            ax.kind == AxisKind::Cat,
            title,
            plot_rect,
        );
    }
}

pub(crate) fn compute_value_domain(
    kind: ChartKind,
    grouping: BarGrouping,
    series: &[ParsedSeries],
    n_pts: usize,
) -> (f64, f64) {
    if matches!(grouping, BarGrouping::PercentStacked)
        && matches!(
            kind,
            ChartKind::BarCol
                | ChartKind::BarHorz
                | ChartKind::Bar3DCol
                | ChartKind::Bar3DHorz
                | ChartKind::Area
                | ChartKind::Area3D
                | ChartKind::Line
                | ChartKind::Line3D
        )
    {
        return (0.0, 100.0);
    }
    let mut min_v = 0.0_f64;
    let mut max_v = 0.0_f64;
    if matches!(grouping, BarGrouping::Stacked)
        && matches!(
            kind,
            ChartKind::BarCol
                | ChartKind::BarHorz
                | ChartKind::Bar3DCol
                | ChartKind::Bar3DHorz
                | ChartKind::Area
                | ChartKind::Area3D
                | ChartKind::Line
                | ChartKind::Line3D
        )
    {
        for i in 0..n_pts {
            let mut pos_sum = 0.0;
            let mut neg_sum = 0.0;
            for s in series {
                let v = s.values.get(i).copied().unwrap_or(0.0);
                if v >= 0.0 {
                    pos_sum += v;
                } else {
                    neg_sum += v;
                }
            }
            max_v = max_v.max(pos_sum);
            min_v = min_v.min(neg_sum);
        }
    } else {
        min_v = f64::INFINITY;
        max_v = f64::NEG_INFINITY;
        for s in series {
            for &v in &s.values {
                if v.is_finite() {
                    min_v = min_v.min(v);
                    max_v = max_v.max(v);
                }
            }
        }
        if !min_v.is_finite() || !max_v.is_finite() {
            return (0.0, 10.0);
        }
    }
    if (max_v - min_v).abs() < 1e-9 {
        (0.0_f64.min(min_v), max_v.max(10.0))
    } else {
        (min_v, max_v)
    }
}

pub(crate) fn compute_scatter_x_domain(series: &[ParsedSeries]) -> (f64, f64) {
    let mut min_x = f64::INFINITY;
    let mut max_x = f64::NEG_INFINITY;
    for s in series {
        for &x in &s.x_values {
            if x.is_finite() {
                min_x = min_x.min(x);
                max_x = max_x.max(x);
            }
        }
    }
    if !min_x.is_finite() || !max_x.is_finite() {
        (0.0, 10.0)
    } else {
        (min_x, max_x)
    }
}

pub(crate) fn emit_marker_shape(
    pt: Point,
    sym: MarkerSymbol,
    radius: f64,
    fill: RgbColor,
    stroke: Option<RgbColor>,
    out: &mut Vec<DiagramShapeBox>,
) {
    if sym == MarkerSymbol::None {
        return;
    }
    let r = radius.clamp(1.5, 12.0);
    let mut path = BezPath::new();
    let mut stroked_only = false;
    match sym {
        MarkerSymbol::Circle => {
            path = Ellipse::new(pt, (r, r), 0.0).to_path(0.25);
        }
        MarkerSymbol::Dot => {
            let dr = (r * 0.62).max(1.25);
            path = Ellipse::new(pt, (dr, dr), 0.0).to_path(0.25);
        }
        MarkerSymbol::Square => {
            path.move_to(Point::new(pt.x - r, pt.y - r));
            path.line_to(Point::new(pt.x + r, pt.y - r));
            path.line_to(Point::new(pt.x + r, pt.y + r));
            path.line_to(Point::new(pt.x - r, pt.y + r));
            path.close_path();
        }
        MarkerSymbol::Diamond => {
            path.move_to(Point::new(pt.x, pt.y - r * 1.1));
            path.line_to(Point::new(pt.x + r * 1.1, pt.y));
            path.line_to(Point::new(pt.x, pt.y + r * 1.1));
            path.line_to(Point::new(pt.x - r * 1.1, pt.y));
            path.close_path();
        }
        MarkerSymbol::Triangle => {
            path.move_to(Point::new(pt.x, pt.y - r * 1.1));
            path.line_to(Point::new(pt.x + r, pt.y + r * 0.85));
            path.line_to(Point::new(pt.x - r, pt.y + r * 0.85));
            path.close_path();
        }
        MarkerSymbol::Dash => {
            let h = (r * 0.32).max(0.8);
            path.move_to(Point::new(pt.x - r * 1.1, pt.y - h));
            path.line_to(Point::new(pt.x + r * 1.1, pt.y - h));
            path.line_to(Point::new(pt.x + r * 1.1, pt.y + h));
            path.line_to(Point::new(pt.x - r * 1.1, pt.y + h));
            path.close_path();
        }
        MarkerSymbol::X => {
            stroked_only = true;
            path.move_to(Point::new(pt.x - r, pt.y - r));
            path.line_to(Point::new(pt.x + r, pt.y + r));
            path.move_to(Point::new(pt.x - r, pt.y + r));
            path.line_to(Point::new(pt.x + r, pt.y - r));
        }
        MarkerSymbol::Plus => {
            stroked_only = true;
            path.move_to(Point::new(pt.x - r, pt.y));
            path.line_to(Point::new(pt.x + r, pt.y));
            path.move_to(Point::new(pt.x, pt.y - r));
            path.line_to(Point::new(pt.x, pt.y + r));
        }
        MarkerSymbol::Star => {
            stroked_only = true;
            path.move_to(Point::new(pt.x, pt.y - r));
            path.line_to(Point::new(pt.x, pt.y + r));
            let dx = r * 0.866;
            let dy = r * 0.5;
            path.move_to(Point::new(pt.x - dx, pt.y - dy));
            path.line_to(Point::new(pt.x + dx, pt.y + dy));
            path.move_to(Point::new(pt.x - dx, pt.y + dy));
            path.line_to(Point::new(pt.x + dx, pt.y - dy));
        }
        MarkerSymbol::None => return,
    }
    let bbox = path.bounding_box();
    if stroked_only {
        push_shape(
            out,
            make_box(
                bbox,
                Some(path),
                None,
                None,
                Some(stroke.unwrap_or(fill)),
                1.35,
                ShapeStrokeDash::Solid,
            ),
        );
    } else {
        push_shape(
            out,
            make_box(
                bbox,
                Some(path),
                Some(fill),
                None,
                stroke,
                if stroke.is_some() { 0.75 } else { 0.0 },
                ShapeStrokeDash::Solid,
            ),
        );
    }
}
