use super::{
    AxisKind, AxisScale, AxisStyle, BTreeMap, BTreeSet, BarGrouping, BubbleSpec, ChartCtx,
    ChartKind, ChartTextStyle, DEFAULT_PALETTE, DiagramShapeBox, MAX_CHART_SERIES,
    MAX_ERR_BARS_PER_SERIES, MAX_PLOT_GROUPS, MAX_TRENDLINES_PER_SERIES, MarkerSymbol, OfPieSpec,
    OfPieType, OoxmlElement, OoxmlNode, ParsedAxis, ParsedPlot, ParsedPlotArea, ParsedSeries,
    PlotSeriesContext, RadarStyle, Rect, RgbColor, SeriesStyle, ShapeStrokeDash, SplitType,
    ThemeCatalog, View3DSpec, c_attr, child_val, extract_element_plain_text, find_child_local,
    make_box, parse_axis_element, parse_bool_child, parse_data_label_spec, parse_error_bars,
    parse_num_cache_points, parse_str_cache_points, parse_title_text_from_container,
    parse_trendline, push_shape, push_text_shape, render_all_plots, render_legend_items,
    reserve_axis_margins, reserve_legend_rect, resolve_drawingml_color,
    resolve_fill_and_stroke_full, theme_series_color,
};

pub(super) fn parse_series_marker(
    ser: &OoxmlElement,
    pctx: &PlotSeriesContext<'_>,
) -> (MarkerSymbol, f64, Option<RgbColor>, Option<RgbColor>) {
    let mut marker_symbol = if pctx.default_markers {
        MarkerSymbol::Circle
    } else {
        MarkerSymbol::None
    };
    let mut marker_size_pt = 5.0_f64;
    let mut marker_fill = None;
    let mut marker_stroke = None;
    if let Some(m) = find_child_local(ser, "marker") {
        if let Some(sym) = child_val(m, "symbol") {
            marker_symbol = MarkerSymbol::from_ooxml(sym);
        } else {
            marker_symbol = MarkerSymbol::Circle;
        }
        if let Some(sz) = child_val(m, "size")
            .and_then(|s| s.parse::<f64>().ok())
            .filter(|v| v.is_finite())
        {
            marker_size_pt = sz.clamp(2.0, 72.0);
        }
        if let Some(sp) = find_child_local(m, "spPr") {
            let (fc, _, sc, _, _) = resolve_fill_and_stroke_full(sp, pctx.part_id, pctx.theme);
            marker_fill = fc;
            marker_stroke = sc;
        }
    }
    (marker_symbol, marker_size_pt, marker_fill, marker_stroke)
}

pub(super) fn parse_series(
    ser: &OoxmlElement,
    ser_idx: usize,
    pctx: &PlotSeriesContext<'_>,
) -> ParsedSeries {
    let idx = child_val(ser, "idx")
        .and_then(|s| s.parse::<usize>().ok())
        .unwrap_or(ser_idx);
    let name = find_child_local(ser, "tx")
        .and_then(|tx| {
            find_child_local(tx, "v")
                .map(extract_element_plain_text)
                .filter(|s| !s.is_empty())
                .or_else(|| parse_str_cache_points(tx).into_iter().next())
        })
        .unwrap_or_else(|| format!("Series {}", idx + 1));

    let categories = find_child_local(ser, "cat")
        .map(parse_str_cache_points)
        .unwrap_or_default();
    let x_values = find_child_local(ser, "xVal")
        .map(parse_num_cache_points)
        .unwrap_or_default();
    let values = find_child_local(ser, "val")
        .or_else(|| find_child_local(ser, "yVal"))
        .map(parse_num_cache_points)
        .unwrap_or_default();
    let bubble_sizes = find_child_local(ser, "bubbleSize")
        .map(parse_num_cache_points)
        .unwrap_or_default();

    let default_col = theme_series_color(pctx.theme, ser_idx);
    let is_line_like = matches!(
        pctx.kind,
        ChartKind::Line | ChartKind::Scatter | ChartKind::Radar
    );
    let is_pie_like = matches!(
        pctx.kind,
        ChartKind::Pie | ChartKind::Pie3D | ChartKind::Doughnut | ChartKind::OfPie
    );
    let mut style = SeriesStyle {
        fill_color: if is_line_like {
            None
        } else {
            Some(default_col)
        },
        shape_fill: None,
        stroke_color: if is_line_like {
            Some(default_col)
        } else if is_pie_like {
            Some(RgbColor::new(255, 255, 255))
        } else {
            None
        },
        stroke_width_pt: if matches!(pctx.kind, ChartKind::Line | ChartKind::Radar) {
            1.75
        } else if is_pie_like {
            1.0
        } else {
            0.0
        },
        stroke_dash: ShapeStrokeDash::Solid,
    };

    let mut explicit_no_line = !pctx.default_lines;
    if let Some(sp) = find_child_local(ser, "spPr") {
        let has_fill_el = find_child_local(sp, "noFill").is_some()
            || find_child_local(sp, "solidFill").is_some()
            || find_child_local(sp, "gradFill").is_some()
            || find_child_local(sp, "pattFill").is_some();
        let has_ln_el = find_child_local(sp, "ln").is_some();
        if has_ln_el {
            explicit_no_line = find_child_local(sp, "ln")
                .and_then(|ln| find_child_local(ln, "noFill"))
                .is_some();
        }
        let (fc, sf, sc, sw, sd) = resolve_fill_and_stroke_full(sp, pctx.part_id, pctx.theme);
        if has_fill_el {
            style.fill_color = fc;
            style.shape_fill = sf;
        }
        if has_ln_el {
            style.stroke_color = sc;
            style.stroke_width_pt = sw;
            style.stroke_dash = sd;
        }
    }

    let (marker_symbol, marker_size_pt, marker_fill, marker_stroke) =
        parse_series_marker(ser, pctx);
    let explosion_pct = child_val(ser, "explosion")
        .and_then(|s| s.parse::<f64>().ok())
        .filter(|v| v.is_finite())
        .unwrap_or(0.0);

    let mut point_fills = BTreeMap::new();
    let mut point_markers = BTreeMap::new();
    let mut point_explosions = BTreeMap::new();
    let mut point_dlbls = BTreeMap::new();
    let mut error_bars = Vec::new();
    let mut trendlines = Vec::new();
    let mut d_lbls = None;

    for node in &ser.children {
        let OoxmlNode::Element(ce) = node else {
            continue;
        };
        match ce.local_name.as_ref() {
            "dPt" => {
                if let Some(p_idx) = child_val(ce, "idx").and_then(|s| s.parse::<usize>().ok()) {
                    if let Some(sp) = find_child_local(ce, "spPr")
                        && let Some(sf) = find_child_local(sp, "solidFill")
                        && let Some(col) = resolve_drawingml_color(sf, pctx.theme)
                    {
                        point_fills.insert(p_idx, col);
                    }
                    if let Some(sym) =
                        find_child_local(ce, "marker").and_then(|m| child_val(m, "symbol"))
                    {
                        point_markers.insert(p_idx, MarkerSymbol::from_ooxml(sym));
                    }
                    if let Some(exp) = child_val(ce, "explosion")
                        .and_then(|s| s.parse::<f64>().ok())
                        .filter(|v| v.is_finite())
                    {
                        point_explosions.insert(p_idx, exp);
                    }
                }
            }
            "dLbls" => {
                d_lbls = Some(parse_data_label_spec(ce));
                for lc in &ce.children {
                    if let Some(dl) = lc.as_element().filter(|e| e.local_name.as_ref() == "dLbl")
                        && let Some(p_idx) =
                            child_val(dl, "idx").and_then(|s| s.parse::<usize>().ok())
                    {
                        point_dlbls.insert(p_idx, parse_data_label_spec(dl));
                    }
                }
            }
            "errBars" if error_bars.len() < MAX_ERR_BARS_PER_SERIES => {
                error_bars.push(parse_error_bars(ce, pctx.part_id, pctx.theme));
            }
            "trendline" if trendlines.len() < MAX_TRENDLINES_PER_SERIES => {
                trendlines.push(parse_trendline(ce, pctx.part_id, pctx.theme));
            }
            _ => {}
        }
    }

    ParsedSeries {
        name,
        categories,
        x_values,
        values,
        bubble_sizes,
        style,
        explicit_no_line,
        marker_symbol,
        marker_size_pt,
        marker_fill,
        marker_stroke,
        point_fills,
        point_markers,
        explosion_pct,
        point_explosions,
        d_lbls,
        point_dlbls,
        error_bars,
        trendlines,
    }
}

pub(crate) fn nice_axis_bounds(min_v: f64, max_v: f64) -> (f64, f64, f64) {
    let mut lo = if min_v > 0.0 { 0.0 } else { min_v };
    let mut hi = if max_v < 0.0 { 0.0 } else { max_v };
    if (hi - lo).abs() < 1e-9 {
        hi = lo + 1.0;
    }
    let raw_step = (hi - lo) / 5.0;
    let mag = 10.0_f64.powf(raw_step.abs().log10().floor());
    let norm = raw_step / mag;
    let nice_mult = if norm <= 1.0 {
        1.0
    } else if norm <= 2.0 {
        2.0
    } else if norm <= 5.0 {
        5.0
    } else {
        10.0
    };
    let step = (nice_mult * mag).max(1e-6);
    lo = (lo / step).floor() * step;
    hi = (hi / step).ceil() * step;
    (lo, hi, step)
}

pub(super) fn build_axis_scale(min_v: f64, max_v: f64, ax: &AxisStyle) -> AxisScale {
    if let Some(base) = ax.log_base {
        let safe_min = ax
            .explicit_min
            .filter(|&v| v > 0.0)
            .unwrap_or(if min_v > 0.0 { min_v } else { 1.0 });
        let safe_max = ax
            .explicit_max
            .filter(|&v| v > safe_min)
            .unwrap_or_else(|| max_v.max(safe_min * base));
        let exp_lo = safe_min.log(base).floor();
        let exp_hi = safe_max.log(base).ceil().max(exp_lo + 1.0);
        return AxisScale {
            lo: base.powf(exp_lo),
            hi: base.powf(exp_hi),
            step: base,
            log_base: Some(base),
            reversed: ax.reversed,
        };
    }
    let lo_in = ax.explicit_min.unwrap_or(min_v);
    let hi_in = ax.explicit_max.unwrap_or(max_v);
    let (mut lo, mut hi, mut step) = nice_axis_bounds(lo_in, hi_in);
    if let Some(exp_min) = ax.explicit_min {
        lo = exp_min;
    }
    if let Some(exp_max) = ax.explicit_max {
        hi = exp_max;
    }
    if let Some(u) = ax.major_unit
        && u > (hi - lo) * 0.02
    {
        step = u;
    }
    if hi <= lo {
        hi = lo + 1.0;
    }
    AxisScale {
        lo,
        hi,
        step,
        log_base: None,
        reversed: ax.reversed,
    }
}

pub(crate) fn format_tick_num(val: f64) -> String {
    if !val.is_finite() {
        return "0".to_owned();
    }
    if val.abs() < 1e-9 {
        return "0".to_owned();
    }
    if (val - val.round()).abs() < 1e-6 && val.abs() < 1e9 {
        format!("{}", val.round() as i64)
    } else {
        let s = format!("{val:.2}");
        s.trim_end_matches('0').trim_end_matches('.').to_owned()
    }
}

pub(super) fn parse_chart_title_text(
    chart_el: &OoxmlElement,
    first_ser_name: Option<&str>,
) -> Option<String> {
    if let Some(title) = find_child_local(chart_el, "title") {
        if let Some(txt) = parse_title_text_from_container(chart_el) {
            return Some(txt);
        }
        let _ = title;
        return first_ser_name
            .map(str::to_owned)
            .or_else(|| Some("Chart Title".to_owned()));
    }
    if !parse_bool_child(chart_el, "autoTitleDeleted", false) {
        return first_ser_name.map(str::to_owned);
    }
    None
}

pub(super) fn parse_view_3d(chart_el: &OoxmlElement) -> View3DSpec {
    let Some(v3) = find_child_local(chart_el, "view3D") else {
        return View3DSpec::default();
    };
    View3DSpec {
        rot_x: child_val(v3, "rotX")
            .and_then(|s| s.parse::<i32>().ok())
            .unwrap_or(15),
        rot_y: child_val(v3, "rotY")
            .and_then(|s| s.parse::<i32>().ok())
            .unwrap_or(20),
        depth_percent: child_val(v3, "depthPercent")
            .and_then(|s| s.parse::<i32>().ok())
            .unwrap_or(100),
        h_percent: child_val(v3, "hPercent")
            .and_then(|s| s.parse::<i32>().ok())
            .unwrap_or(100),
    }
}

pub(super) fn parse_single_plot(
    ce: &OoxmlElement,
    ctx: &ChartCtx<'_>,
    total_ser: &mut usize,
) -> Option<ParsedPlot> {
    let name = ce.local_name.as_ref();
    let mut grouping = BarGrouping::Clustered;
    let mut standard_3d_depth = false;
    let mut default_markers = false;
    let mut default_lines = true;

    let kind = match name {
        "barChart" | "bar3DChart" => {
            let is_3d = name == "bar3DChart";
            let is_bar = child_val(ce, "barDir") == Some("bar");
            match child_val(ce, "grouping") {
                Some("stacked") => grouping = BarGrouping::Stacked,
                Some("percentStacked") => grouping = BarGrouping::PercentStacked,
                Some("standard") => standard_3d_depth = is_3d,
                _ => grouping = BarGrouping::Clustered,
            }
            match (is_3d, is_bar) {
                (true, true) => ChartKind::Bar3DHorz,
                (true, false) => ChartKind::Bar3DCol,
                (false, true) => ChartKind::BarHorz,
                (false, false) => ChartKind::BarCol,
            }
        }
        "lineChart" | "line3DChart" | "stockChart" => {
            default_markers = parse_bool_child(ce, "marker", false);
            grouping = match child_val(ce, "grouping") {
                Some("stacked") => BarGrouping::Stacked,
                Some("percentStacked") => BarGrouping::PercentStacked,
                _ => BarGrouping::Clustered,
            };
            if name == "line3DChart" {
                ChartKind::Line3D
            } else {
                ChartKind::Line
            }
        }
        "areaChart" | "area3DChart" => {
            grouping = match child_val(ce, "grouping") {
                Some("stacked") => BarGrouping::Stacked,
                Some("percentStacked") => BarGrouping::PercentStacked,
                _ => BarGrouping::Clustered,
            };
            if name == "area3DChart" {
                ChartKind::Area3D
            } else {
                ChartKind::Area
            }
        }
        "pieChart" => ChartKind::Pie,
        "pie3DChart" => ChartKind::Pie3D,
        "doughnutChart" => ChartKind::Doughnut,
        "ofPieChart" => ChartKind::OfPie,
        "radarChart" => {
            default_markers = child_val(ce, "radarStyle") == Some("marker");
            ChartKind::Radar
        }
        "scatterChart" => {
            let ss = child_val(ce, "scatterStyle").unwrap_or("lineMarker");
            default_markers = ss != "line" && ss != "smooth";
            default_lines = ss != "marker";
            ChartKind::Scatter
        }
        "bubbleChart" => ChartKind::Bubble,
        "surfaceChart" => ChartKind::Surface,
        "surface3DChart" => ChartKind::Surface3D,
        _ => return None,
    };

    let radar_style = match child_val(ce, "radarStyle") {
        Some("marker") => RadarStyle::Marker,
        Some("filled") => RadarStyle::Filled,
        _ => RadarStyle::Standard,
    };
    let hole_size_pct = child_val(ce, "holeSize")
        .and_then(|s| s.parse::<f64>().ok())
        .filter(|v| v.is_finite())
        .unwrap_or(50.0)
        .clamp(10.0, 90.0);
    let first_slice_ang_deg = child_val(ce, "firstSliceAng")
        .and_then(|s| s.parse::<f64>().ok())
        .filter(|v| v.is_finite())
        .unwrap_or(0.0);

    let of_pie = parse_of_pie_spec(ce, ctx);
    let bubble = BubbleSpec {
        scale_pct: child_val(ce, "bubbleScale")
            .and_then(|s| s.parse::<f64>().ok())
            .filter(|v| v.is_finite())
            .unwrap_or(100.0)
            .clamp(5.0, 300.0),
        size_represents_width: child_val(ce, "sizeRepresents") == Some("w"),
        show_neg_bubbles: parse_bool_child(ce, "showNegBubbles", false),
    };
    let wireframe = parse_bool_child(ce, "wireframe", false);
    let band_colors = parse_band_fmts(ce, ctx.theme);
    let d_lbls = find_child_local(ce, "dLbls")
        .map(parse_data_label_spec)
        .unwrap_or_default();

    let pctx = PlotSeriesContext {
        kind,
        part_id: ctx.part_id,
        theme: ctx.theme,
        default_markers,
        default_lines,
    };

    let mut series = Vec::new();
    let mut ax_ids = Vec::new();
    for s_node in &ce.children {
        let OoxmlNode::Element(se) = s_node else {
            continue;
        };
        if se.local_name.as_ref() == "ser" {
            if *total_ser >= MAX_CHART_SERIES {
                break;
            }
            let ser_idx = *total_ser;
            *total_ser += 1;
            series.push(parse_series(se, ser_idx, &pctx));
        } else if se.local_name.as_ref() == "axId"
            && let Some(id) = c_attr(se, "val").and_then(|s| s.parse::<u64>().ok())
        {
            ax_ids.push(id);
        }
    }

    Some(ParsedPlot {
        kind,
        grouping,
        series,
        ax_ids,
        x_ax_idx: None,
        y_ax_idx: None,
        standard_3d_depth,
        hole_size_pct,
        first_slice_ang_deg,
        radar_style,
        of_pie,
        bubble,
        wireframe,
        band_colors,
        scatter_has_lines: default_lines,
        scatter_has_markers: default_markers,
        d_lbls,
    })
}

pub(super) fn parse_of_pie_spec(ce: &OoxmlElement, ctx: &ChartCtx<'_>) -> OfPieSpec {
    let kind = if child_val(ce, "ofPieType") == Some("bar") {
        OfPieType::Bar
    } else {
        OfPieType::Pie
    };
    let split_type = match child_val(ce, "splitType") {
        Some("cust") => SplitType::Cust,
        Some("percent") => SplitType::Percent,
        Some("pos") => SplitType::Pos,
        Some("val") => SplitType::Val,
        _ => SplitType::Auto,
    };
    let split_pos = child_val(ce, "splitPos")
        .and_then(|s| s.parse::<f64>().ok())
        .filter(|v| v.is_finite())
        .unwrap_or(2.0);
    let second_pie_size_pct = child_val(ce, "secondPieSize")
        .and_then(|s| s.parse::<f64>().ok())
        .filter(|v| v.is_finite())
        .unwrap_or(75.0)
        .clamp(10.0, 200.0);
    let mut cust_split = BTreeSet::new();
    if let Some(cs) = find_child_local(ce, "custSplit") {
        for c in &cs.children {
            if let Some(pt) = c
                .as_element()
                .filter(|e| e.local_name.as_ref() == "secondPiePt")
                && let Some(idx) = c_attr(pt, "val").and_then(|s| s.parse::<usize>().ok())
            {
                cust_split.insert(idx);
            }
        }
    }
    let mut show_ser_lines = true;
    let mut ser_line_color = RgbColor::new(140, 140, 140);
    if let Some(sl) = find_child_local(ce, "serLines")
        && let Some(sp) = find_child_local(sl, "spPr")
    {
        if find_child_local(sp, "ln")
            .and_then(|ln| find_child_local(ln, "noFill"))
            .is_some()
        {
            show_ser_lines = false;
        }
        let (_, _, sc, _, _) = resolve_fill_and_stroke_full(sp, ctx.part_id, ctx.theme);
        if let Some(c) = sc {
            ser_line_color = c;
        }
    }
    OfPieSpec {
        kind,
        split_type,
        split_pos,
        second_pie_size_pct,
        cust_split,
        show_ser_lines,
        ser_line_color,
    }
}

pub(super) fn parse_band_fmts(ce: &OoxmlElement, theme: &ThemeCatalog) -> Vec<RgbColor> {
    let mut out = Vec::new();
    let Some(bf) = find_child_local(ce, "bandFmts") else {
        return out;
    };
    for c in &bf.children {
        if let Some(fmt) = c
            .as_element()
            .filter(|e| e.local_name.as_ref() == "bandFmt")
            && let Some(sp) = find_child_local(fmt, "spPr")
            && let Some(sf) = find_child_local(sp, "solidFill")
            && let Some(col) = resolve_drawingml_color(sf, theme)
        {
            out.push(col);
        }
    }
    out
}

pub(super) fn parse_plot_area_all(
    ctx: &ChartCtx<'_>,
    plot_area: &OoxmlElement,
) -> Option<ParsedPlotArea> {
    let mut plots = Vec::new();
    let mut axes = Vec::new();
    let mut total_ser = 0usize;

    for node in &plot_area.children {
        let OoxmlNode::Element(ce) = node else {
            continue;
        };
        let name = ce.local_name.as_ref();
        if matches!(name, "catAx" | "dateAx" | "serAx" | "valAx") {
            axes.push(parse_axis_element(ce, ctx.part_id, ctx.theme));
        } else if plots.len() < MAX_PLOT_GROUPS
            && let Some(plot) = parse_single_plot(ce, ctx, &mut total_ser)
        {
            plots.push(plot);
        }
    }

    if plots.is_empty() {
        return None;
    }

    // Synthesize fallback axes if plotArea omitted them.
    if axes.is_empty() && plots.iter().any(|p| p.kind.uses_axes()) {
        let is_horz = plots[0].kind.is_horz_bar();
        axes.push(ParsedAxis {
            ax_id: 1,
            kind: AxisKind::Cat,
            ax_pos: if is_horz { 'l' } else { 'b' },
            style: AxisStyle::default(),
        });
        axes.push(ParsedAxis {
            ax_id: 2,
            kind: AxisKind::Val,
            ax_pos: if is_horz { 'b' } else { 'l' },
            style: AxisStyle {
                has_gridlines: true,
                ..AxisStyle::default()
            },
        });
    }

    // Link each plot onto its matching primary/secondary axes via `<c:axId>`.
    for plot in &mut plots {
        link_plot_axes(plot, &axes);
    }

    Some(ParsedPlotArea { plots, axes })
}

pub(super) fn link_plot_axes(plot: &mut ParsedPlot, axes: &[ParsedAxis]) {
    if !plot.kind.uses_axes() || axes.is_empty() {
        return;
    }
    let matched: Vec<usize> = plot
        .ax_ids
        .iter()
        .filter_map(|&id| axes.iter().position(|a| a.ax_id == id))
        .collect();

    if plot.kind.is_xy() {
        for &idx in &matched {
            match axes[idx].ax_pos {
                'b' | 't' if plot.x_ax_idx.is_none() => plot.x_ax_idx = Some(idx),
                'l' | 'r' if plot.y_ax_idx.is_none() => plot.y_ax_idx = Some(idx),
                _ => {}
            }
        }
        if plot.x_ax_idx.is_none() {
            plot.x_ax_idx = matched.first().copied().or(Some(0));
        }
        if plot.y_ax_idx.is_none() {
            plot.y_ax_idx = matched
                .get(1)
                .copied()
                .or_else(|| axes.iter().position(|a| a.kind == AxisKind::Val));
        }
        return;
    }

    for &idx in &matched {
        if axes[idx].kind == AxisKind::Val {
            if plot.y_ax_idx.is_none() {
                plot.y_ax_idx = Some(idx);
            }
        } else if plot.x_ax_idx.is_none() {
            plot.x_ax_idx = Some(idx);
        }
    }
    if plot.x_ax_idx.is_none() {
        plot.x_ax_idx = axes
            .iter()
            .position(|a| a.kind == AxisKind::Cat)
            .or(Some(0));
    }
    if plot.y_ax_idx.is_none() {
        plot.y_ax_idx = axes
            .iter()
            .position(|a| a.kind == AxisKind::Val)
            .or_else(|| (axes.len() > 1).then_some(1));
    }
}

pub(super) fn render_chart_space(
    ctx: &ChartCtx<'_>,
    root: &OoxmlElement,
    bounds: Rect,
    out: &mut Vec<DiagramShapeBox>,
) {
    emit_chart_space_bg(ctx, root, bounds, out);
    let Some(chart_el) = find_child_local(root, "chart") else {
        return;
    };
    let Some(plot_area) = find_child_local(chart_el, "plotArea") else {
        return;
    };
    let Some(pa) = parse_plot_area_all(ctx, plot_area) else {
        return;
    };
    let view_3d = parse_view_3d(chart_el);

    let all_series: Vec<&ParsedSeries> = pa.plots.iter().flat_map(|p| p.series.iter()).collect();
    let pad = 10.0;
    let title_text = parse_chart_title_text(
        chart_el,
        (all_series.len() == 1).then(|| all_series[0].name.as_str()),
    );
    let title_h = if title_text.is_some() { 24.0 } else { 0.0 };
    let legend_el = find_child_local(chart_el, "legend");
    let legend_pos = legend_el
        .and_then(|l| child_val(l, "legendPos"))
        .unwrap_or("b");
    let has_legend = legend_el.is_some() && !all_series.is_empty();

    let (mut px0, mut py0, mut px1, mut py1) = (
        bounds.x0 + pad,
        bounds.y0 + pad + title_h,
        bounds.x1 - pad,
        bounds.y1 - pad,
    );
    let legend_rect = if has_legend {
        Some(reserve_legend_rect(
            bounds, legend_pos, &mut px0, &mut py0, &mut px1, &mut py1,
        ))
    } else {
        None
    };

    if pa.plots.iter().any(|p| p.kind.uses_axes()) {
        reserve_axis_margins(&pa, &mut px0, &mut py0, &mut px1, &mut py1);
    }
    if px1 <= px0 + 16.0 || py1 <= py0 + 16.0 {
        return;
    }
    let plot_rect = Rect::new(px0, py0, px1, py1);

    if let Some(title) = title_text {
        let title_rect = Rect::new(
            bounds.x0 + pad,
            bounds.y0 + pad * 0.5,
            bounds.x1 - pad,
            bounds.y0 + pad * 0.5 + title_h,
        );
        push_text_shape(
            out,
            ctx,
            &title,
            title_rect,
            ChartTextStyle {
                size_pt: 13.0,
                bold: true,
                color: RgbColor::new(89, 89, 89),
                align: 'c',
            },
        );
    }

    let plot_sp = find_child_local(plot_area, "spPr")
        .map(|sp| resolve_fill_and_stroke_full(sp, ctx.part_id, ctx.theme));
    if let Some((p_fill, p_sfill, _, _, _)) = &plot_sp
        && (p_fill.is_some() || p_sfill.is_some())
    {
        push_shape(
            out,
            make_box(
                plot_rect,
                None,
                *p_fill,
                p_sfill.clone(),
                None,
                0.0,
                ShapeStrokeDash::Solid,
            ),
        );
    }

    render_all_plots(ctx, &pa, view_3d, plot_rect, out);

    if let Some((_, _, Some(p_stroke), p_sw, p_dash)) = plot_sp
        && p_sw > 0.0
    {
        push_shape(
            out,
            make_box(plot_rect, None, None, None, Some(p_stroke), p_sw, p_dash),
        );
    }

    if let Some((lrect, vertical)) = legend_rect {
        let items: Vec<(RgbColor, &str)> = all_series
            .iter()
            .enumerate()
            .map(|(i, s)| {
                let col = s
                    .style
                    .fill_color
                    .or(s.style.stroke_color)
                    .unwrap_or(DEFAULT_PALETTE[i % DEFAULT_PALETTE.len()]);
                (col, s.name.as_str())
            })
            .collect();
        render_legend_items(ctx, lrect, vertical, &items, out);
    }
}

pub(super) fn emit_chart_space_bg(
    ctx: &ChartCtx<'_>,
    root: &OoxmlElement,
    bounds: Rect,
    out: &mut Vec<DiagramShapeBox>,
) {
    let (cs_fill, cs_shape_fill, cs_stroke, cs_stroke_w, cs_dash) =
        if let Some(sp) = find_child_local(root, "spPr") {
            let has_fill = find_child_local(sp, "noFill").is_some()
                || find_child_local(sp, "solidFill").is_some()
                || find_child_local(sp, "gradFill").is_some()
                || find_child_local(sp, "pattFill").is_some();
            let has_ln = find_child_local(sp, "ln").is_some();
            let (mut fc, sf, mut sc, mut sw, sd) =
                resolve_fill_and_stroke_full(sp, ctx.part_id, ctx.theme);
            if !has_fill && sf.is_none() {
                fc = Some(RgbColor::new(255, 255, 255));
            }
            if !has_ln {
                sc = Some(RgbColor::new(217, 217, 217));
                sw = 0.75;
            }
            (fc, sf, sc, sw, sd)
        } else {
            (
                Some(RgbColor::new(255, 255, 255)),
                None,
                Some(RgbColor::new(217, 217, 217)),
                0.75,
                ShapeStrokeDash::Solid,
            )
        };
    push_shape(
        out,
        make_box(
            bounds,
            None,
            cs_fill,
            cs_shape_fill,
            cs_stroke,
            cs_stroke_w,
            cs_dash,
        ),
    );
}
