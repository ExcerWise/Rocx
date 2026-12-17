use super::{
    AxisScale, BTreeMap, BTreeSet, BezPath, ChartCtx, ChartExDataSet, ChartExLayout, ChartExSeries,
    ChartTextStyle, CxAxisInfo, DiagramShapeBox, HashSet, HierNode, MAX_CHART_POINTS,
    MAX_CHART_SERIES, MAX_CX_LEVELS, OoxmlElement, Point, Rect, RgbColor, Shape, ShapeStrokeDash,
    axis_margin_width, c_attr, child_val, extract_element_plain_text, extract_rich_text,
    find_child_local, format_tick_num, insert_hier_path, make_box, nice_axis_bounds,
    parse_bool_child, push_axis_title_shape, push_shape, push_text_shape, render_box_whisker,
    render_funnel, render_histogram, render_legend_items, render_sunburst, render_treemap,
    resolve_fill_and_stroke_full, theme_series_color,
};

/// Parses and lowers a `<cx:chartSpace>` ChartEx XML tree into bounded [`DiagramShapeBox`]es.
pub(crate) fn render_chart_ex_space(
    ctx: &ChartCtx<'_>,
    root: &OoxmlElement,
    bounds: Rect,
    out: &mut Vec<DiagramShapeBox>,
) {
    emit_chart_ex_frame(ctx, root, bounds, out);
    let data_map = parse_chart_ex_data_map(root);
    let Some(chart_el) = find_child_local(root, "chart") else {
        return;
    };
    let Some(plot_area) = find_child_local(chart_el, "plotArea") else {
        return;
    };

    let series_list = parse_chart_ex_series(ctx, plot_area, &data_map);
    if series_list.is_empty() {
        return;
    }
    let primary_layout = series_list[0].layout;
    let (cat_ax, val_ax) = parse_chart_ex_axes(plot_area);

    let title_text = parse_cx_title_text(chart_el);
    let title_h = if title_text.is_some() { 24.0 } else { 0.0 };
    let legend_el = find_child_local(chart_el, "legend");
    let legend_pos = legend_el.and_then(|l| c_attr(l, "pos")).unwrap_or("b");
    let pad = 10.0;
    let (mut px0, mut py0, mut px1, mut py1) = (
        bounds.x0 + pad,
        bounds.y0 + pad + title_h,
        bounds.x1 - pad,
        bounds.y1 - pad,
    );

    let legend_rect = if legend_el.is_some() && !series_list.is_empty() {
        Some(reserve_cx_legend(
            bounds, legend_pos, &mut px0, &mut py0, &mut px1, &mut py1,
        ))
    } else {
        None
    };

    if primary_layout.uses_cartesian_axes() {
        if !val_ax.deleted {
            px0 += axis_margin_width(false, val_ax.title.is_some());
        }
        if !cat_ax.deleted {
            py1 -= if cat_ax.title.is_some() { 28.0 } else { 16.0 };
        }
        px1 -= 6.0;
    }
    if px1 <= px0 + 16.0 || py1 <= py0 + 16.0 {
        return;
    }
    let plot_rect = Rect::new(px0, py0, px1, py1);

    if let Some(title) = title_text {
        let trect = Rect::new(
            bounds.x0 + pad,
            bounds.y0 + pad * 0.5,
            bounds.x1 - pad,
            bounds.y0 + pad * 0.5 + title_h,
        );
        push_text_shape(
            out,
            ctx,
            &title,
            trect,
            ChartTextStyle {
                size_pt: 13.0,
                bold: true,
                color: RgbColor::new(89, 89, 89),
                align: 'c',
            },
        );
    }

    match primary_layout {
        ChartExLayout::Waterfall => {
            render_waterfall(ctx, &series_list[0], &cat_ax, &val_ax, plot_rect, out)
        }
        ChartExLayout::Treemap => render_treemap(ctx, &series_list[0], plot_rect, out),
        ChartExLayout::Sunburst => render_sunburst(ctx, &series_list[0], plot_rect, out),
        ChartExLayout::Histogram => {
            render_histogram(ctx, &series_list[0], &cat_ax, &val_ax, plot_rect, out)
        }
        ChartExLayout::BoxWhisker => {
            render_box_whisker(ctx, &series_list, &cat_ax, &val_ax, plot_rect, out)
        }
        ChartExLayout::Funnel => render_funnel(ctx, &series_list[0], plot_rect, out),
    }

    if let Some((lrect, vertical)) = legend_rect {
        let items: Vec<(RgbColor, &str)> = series_list
            .iter()
            .enumerate()
            .map(|(i, s)| {
                let col = s
                    .fill_color
                    .unwrap_or_else(|| theme_series_color(ctx.theme, i));
                (col, s.name.as_str())
            })
            .collect();
        render_legend_items(ctx, lrect, vertical, &items, out);
    }
}

pub(super) fn emit_chart_ex_frame(
    ctx: &ChartCtx<'_>,
    root: &OoxmlElement,
    bounds: Rect,
    out: &mut Vec<DiagramShapeBox>,
) {
    let (mut fc, mut sf, mut sc, mut sw, sd) = if let Some(sp) = find_child_local(root, "spPr") {
        let has_fill = find_child_local(sp, "noFill").is_some()
            || find_child_local(sp, "solidFill").is_some()
            || find_child_local(sp, "gradFill").is_some();
        let has_ln = find_child_local(sp, "ln").is_some();
        let (mut f, sfill, mut c, mut w, d) =
            resolve_fill_and_stroke_full(sp, ctx.part_id, ctx.theme);
        if !has_fill && sfill.is_none() {
            f = Some(RgbColor::new(255, 255, 255));
        }
        if !has_ln {
            c = Some(RgbColor::new(217, 217, 217));
            w = 0.75;
        }
        (f, sfill, c, w, d)
    } else {
        (
            Some(RgbColor::new(255, 255, 255)),
            None,
            Some(RgbColor::new(217, 217, 217)),
            0.75,
            ShapeStrokeDash::Solid,
        )
    };
    if fc.is_none() && sf.is_none() {
        fc = Some(RgbColor::new(255, 255, 255));
    }
    if sc.is_none() {
        sc = Some(RgbColor::new(217, 217, 217));
        sw = 0.75;
    }
    push_shape(out, make_box(bounds, None, fc, sf.take(), sc, sw, sd));
}

pub(super) fn reserve_cx_legend(
    bounds: Rect,
    pos: &str,
    px0: &mut f64,
    py0: &mut f64,
    px1: &mut f64,
    py1: &mut f64,
) -> (Rect, bool) {
    match pos {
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

pub(super) fn parse_cx_title_text(parent: &OoxmlElement) -> Option<String> {
    let title = find_child_local(parent, "title")?;
    let tx = find_child_local(title, "tx")?;
    let txt = if let Some(rich) = find_child_local(tx, "rich") {
        extract_rich_text(rich)
    } else if let Some(td) = find_child_local(tx, "txData") {
        find_child_local(td, "v")
            .map(extract_element_plain_text)
            .unwrap_or_default()
    } else {
        extract_element_plain_text(tx)
    };
    (!txt.is_empty()).then_some(txt)
}

pub(super) fn parse_cx_str_level(lvl: &OoxmlElement) -> Vec<String> {
    let pt_count = c_attr(lvl, "ptCount")
        .and_then(|s| s.parse::<usize>().ok())
        .unwrap_or(0)
        .min(MAX_CHART_POINTS);
    let mut map: BTreeMap<usize, String> = BTreeMap::new();
    for c in &lvl.children {
        let Some(pt) = c.as_element() else {
            continue;
        };
        if pt.local_name.as_ref() != "pt" {
            continue;
        }
        let Some(idx) = c_attr(pt, "idx").and_then(|s| s.parse::<usize>().ok()) else {
            continue;
        };
        if idx >= MAX_CHART_POINTS {
            continue;
        }
        let val = find_child_local(pt, "v")
            .map(extract_element_plain_text)
            .unwrap_or_else(|| extract_element_plain_text(pt));
        map.insert(idx, val);
    }
    let len = map
        .keys()
        .next_back()
        .map_or(0, |k| k + 1)
        .max(pt_count)
        .min(MAX_CHART_POINTS);
    let mut out = vec![String::new(); len];
    for (idx, val) in map {
        if let Some(slot) = out.get_mut(idx) {
            *slot = val;
        }
    }
    out
}

pub(super) fn parse_cx_num_level(lvl: &OoxmlElement) -> Vec<f64> {
    let pt_count = c_attr(lvl, "ptCount")
        .and_then(|s| s.parse::<usize>().ok())
        .unwrap_or(0)
        .min(MAX_CHART_POINTS);
    let mut map: BTreeMap<usize, f64> = BTreeMap::new();
    for c in &lvl.children {
        let Some(pt) = c.as_element() else {
            continue;
        };
        if pt.local_name.as_ref() != "pt" {
            continue;
        }
        let Some(idx) = c_attr(pt, "idx").and_then(|s| s.parse::<usize>().ok()) else {
            continue;
        };
        if idx >= MAX_CHART_POINTS {
            continue;
        }
        let raw = find_child_local(pt, "v")
            .map(extract_element_plain_text)
            .unwrap_or_else(|| extract_element_plain_text(pt));
        if let Ok(v) = raw.parse::<f64>()
            && v.is_finite()
        {
            map.insert(idx, v);
        }
    }
    let len = map
        .keys()
        .next_back()
        .map_or(0, |k| k + 1)
        .max(pt_count)
        .min(MAX_CHART_POINTS);
    let mut out = vec![0.0_f64; len];
    for (idx, val) in map {
        if let Some(slot) = out.get_mut(idx) {
            *slot = val;
        }
    }
    out
}

pub(super) fn parse_cx_data_element(data_el: &OoxmlElement) -> ChartExDataSet {
    let mut cat_levels = Vec::new();
    let mut values = Vec::new();
    for c in &data_el.children {
        let Some(dim) = c.as_element() else {
            continue;
        };
        match dim.local_name.as_ref() {
            "strDim" => {
                for lc in &dim.children {
                    if cat_levels.len() >= MAX_CX_LEVELS {
                        break;
                    }
                    if let Some(lvl) = lc.as_element().filter(|e| e.local_name.as_ref() == "lvl") {
                        cat_levels.push(parse_cx_str_level(lvl));
                    }
                }
            }
            "numDim" if values.is_empty() => {
                if let Some(lvl) = find_child_local(dim, "lvl") {
                    values = parse_cx_num_level(lvl);
                }
            }
            _ => {}
        }
    }
    ChartExDataSet { cat_levels, values }
}

pub(super) fn parse_chart_ex_data_map(root: &OoxmlElement) -> BTreeMap<String, ChartExDataSet> {
    let mut map = BTreeMap::new();
    let Some(cd) = find_child_local(root, "chartData") else {
        return map;
    };
    for c in &cd.children {
        let Some(data_el) = c.as_element().filter(|e| e.local_name.as_ref() == "data") else {
            continue;
        };
        if let Some(id) = c_attr(data_el, "id") {
            map.insert(id.to_owned(), parse_cx_data_element(data_el));
        }
    }
    map
}

pub(super) fn parse_chart_ex_axes(plot_area: &OoxmlElement) -> (CxAxisInfo, CxAxisInfo) {
    let mut cat = CxAxisInfo {
        has_gridlines: false,
        ..CxAxisInfo::default()
    };
    let mut val = CxAxisInfo::default();
    for c in &plot_area.children {
        let Some(ax) = c.as_element().filter(|e| e.local_name.as_ref() == "axis") else {
            continue;
        };
        if let Some(vs) = find_child_local(ax, "valScaling") {
            val.min = c_attr(vs, "min")
                .and_then(|s| s.parse::<f64>().ok())
                .filter(|v| v.is_finite());
            val.max = c_attr(vs, "max")
                .and_then(|s| s.parse::<f64>().ok())
                .filter(|v| v.is_finite());
            val.deleted = parse_bool_child(ax, "delete", false);
            val.has_gridlines = true;
            val.title = parse_cx_title_text(ax);
        } else if find_child_local(ax, "catScaling").is_some() {
            cat.deleted = parse_bool_child(ax, "delete", false);
            cat.title = parse_cx_title_text(ax);
        }
    }
    (cat, val)
}

pub(super) fn parse_chart_ex_series(
    ctx: &ChartCtx<'_>,
    plot_area: &OoxmlElement,
    data_map: &BTreeMap<String, ChartExDataSet>,
) -> Vec<ChartExSeries> {
    let Some(region) = find_child_local(plot_area, "plotAreaRegion") else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for c in &region.children {
        if out.len() >= MAX_CHART_SERIES {
            break;
        }
        let Some(ser) = c.as_element().filter(|e| e.local_name.as_ref() == "series") else {
            continue;
        };
        let Some(layout_raw) = c_attr(ser, "layoutId") else {
            continue;
        };
        let Some(layout) = ChartExLayout::from_layout_id(layout_raw) else {
            continue;
        };
        let s_idx = out.len();
        let name = find_child_local(ser, "tx")
            .and_then(|tx| {
                find_child_local(tx, "txData")
                    .and_then(|td| find_child_local(td, "v"))
                    .map(extract_element_plain_text)
                    .or_else(|| find_child_local(tx, "rich").map(extract_rich_text))
            })
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| format!("Series {}", s_idx + 1));

        let data = child_val(ser, "dataId")
            .and_then(|id| data_map.get(id))
            .cloned()
            .or_else(|| find_child_local(ser, "data").map(parse_cx_data_element))
            .unwrap_or_default();

        let (fill_color, stroke_color) = if let Some(sp) = find_child_local(ser, "spPr") {
            let (fc, _, sc, _, _) = resolve_fill_and_stroke_full(sp, ctx.part_id, ctx.theme);
            (fc, sc)
        } else {
            (None, None)
        };

        let mut parsed = ChartExSeries {
            layout,
            name,
            data,
            fill_color,
            stroke_color,
            subtotals: BTreeSet::new(),
            bin_size: None,
            bin_count: None,
            interval_closed_left: false,
            underflow: None,
            overflow: None,
            quartile_inclusive: false,
            show_mean_line: false,
            show_mean_marker: true,
            show_outliers: true,
            show_inner_points: false,
            show_data_labels: find_child_local(ser, "dataLabels").is_some(),
        };
        if let Some(lpr) = find_child_local(ser, "layoutPr") {
            parse_layout_pr(lpr, &mut parsed);
        }
        out.push(parsed);
    }
    out
}

pub(super) fn cx_child_text_or_val(parent: &OoxmlElement, child_name: &str) -> Option<String> {
    if let Some(v) = child_val(parent, child_name) {
        return Some(v.trim().to_owned());
    }
    let child = find_child_local(parent, child_name)?;
    let txt = extract_element_plain_text(child);
    let trimmed = txt.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_owned())
}

pub(super) fn parse_layout_pr(lpr: &OoxmlElement, out: &mut ChartExSeries) {
    if let Some(subs) = find_child_local(lpr, "subtotals") {
        for c in &subs.children {
            if let Some(idx_el) = c.as_element().filter(|e| e.local_name.as_ref() == "idx")
                && let Some(idx) = c_attr(idx_el, "val")
                    .map(str::to_owned)
                    .or_else(|| {
                        let t = extract_element_plain_text(idx_el);
                        let tr = t.trim();
                        (!tr.is_empty()).then(|| tr.to_owned())
                    })
                    .and_then(|s| s.parse::<usize>().ok())
            {
                out.subtotals.insert(idx);
            }
        }
    }
    if let Some(bin) = find_child_local(lpr, "binning") {
        out.interval_closed_left = c_attr(bin, "intervalClosed") == Some("l");
        out.bin_size = cx_child_text_or_val(bin, "binSize")
            .and_then(|s| s.parse::<f64>().ok())
            .filter(|v| v.is_finite() && *v > 0.0);
        out.bin_count = cx_child_text_or_val(bin, "binCount")
            .and_then(|s| s.parse::<usize>().ok())
            .map(|c| c.clamp(1, 64));
        out.underflow = cx_child_text_or_val(bin, "underflow")
            .and_then(|s| s.parse::<f64>().ok())
            .filter(|v| v.is_finite());
        out.overflow = cx_child_text_or_val(bin, "overflow")
            .and_then(|s| s.parse::<f64>().ok())
            .filter(|v| v.is_finite());
    }
    if let Some(stat) = find_child_local(lpr, "statistics") {
        out.quartile_inclusive = c_attr(stat, "quartileMethod") == Some("inclusive");
    }
    if let Some(vis) = find_child_local(lpr, "visibility") {
        out.show_mean_line = c_attr(vis, "showMeanLine") == Some("1");
        out.show_mean_marker = c_attr(vis, "showMeanMarker") != Some("0");
        out.show_outliers = c_attr(vis, "showOutliers") != Some("0");
        out.show_inner_points = c_attr(vis, "showInnerPoints") == Some("1");
    }
}

pub(super) fn draw_cartesian_frame(
    ctx: &ChartCtx<'_>,
    y_scale: AxisScale,
    val_ax: &CxAxisInfo,
    cat_ax: &CxAxisInfo,
    categories: &[String],
    plot_rect: Rect,
    out: &mut Vec<DiagramShapeBox>,
) {
    let mut tick = y_scale.lo;
    for _ in 0..32 {
        if tick > y_scale.hi + y_scale.step * 0.01 {
            break;
        }
        let y = y_scale.map_vertical(tick, plot_rect);
        if val_ax.has_gridlines {
            let mut gp = BezPath::new();
            gp.move_to(Point::new(plot_rect.x0, y));
            gp.line_to(Point::new(plot_rect.x1, y));
            push_shape(
                out,
                make_box(
                    gp.bounding_box(),
                    Some(gp),
                    None,
                    None,
                    Some(RgbColor::new(217, 217, 217)),
                    0.75,
                    ShapeStrokeDash::Solid,
                ),
            );
        }
        if !val_ax.deleted {
            push_text_shape(
                out,
                ctx,
                &format_tick_num(tick),
                Rect::new(plot_rect.x0 - 30.0, y - 6.0, plot_rect.x0 - 3.0, y + 6.0),
                ChartTextStyle {
                    size_pt: 8.0,
                    bold: false,
                    color: RgbColor::new(89, 89, 89),
                    align: 'r',
                },
            );
        }
        tick += y_scale.step;
    }

    if !cat_ax.deleted && !categories.is_empty() {
        let band = plot_rect.width() / categories.len() as f64;
        for (i, cat) in categories.iter().enumerate() {
            let cx = plot_rect.x0 + (i as f64 + 0.5) * band;
            push_text_shape(
                out,
                ctx,
                cat,
                Rect::new(
                    cx - band * 0.5,
                    plot_rect.y1 + 2.0,
                    cx + band * 0.5,
                    plot_rect.y1 + 14.0,
                ),
                ChartTextStyle {
                    size_pt: 8.0,
                    bold: false,
                    color: RgbColor::new(89, 89, 89),
                    align: 'c',
                },
            );
        }
    }

    let mut axes_p = BezPath::new();
    axes_p.move_to(Point::new(plot_rect.x0, plot_rect.y0));
    axes_p.line_to(Point::new(plot_rect.x0, plot_rect.y1));
    axes_p.line_to(Point::new(plot_rect.x1, plot_rect.y1));
    push_shape(
        out,
        make_box(
            axes_p.bounding_box(),
            Some(axes_p),
            None,
            None,
            Some(RgbColor::new(190, 190, 190)),
            0.75,
            ShapeStrokeDash::Solid,
        ),
    );
    if let Some(title) = &cat_ax.title {
        push_axis_title_shape(out, ctx, 'b', false, title, plot_rect);
    }
    if let Some(title) = &val_ax.title {
        push_axis_title_shape(out, ctx, 'l', false, title, plot_rect);
    }
}

pub(super) fn render_waterfall(
    ctx: &ChartCtx<'_>,
    ser: &ChartExSeries,
    cat_ax: &CxAxisInfo,
    val_ax: &CxAxisInfo,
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
    let mut running = 0.0_f64;
    let mut spans = Vec::with_capacity(n);
    let mut min_v = 0.0_f64;
    let mut max_v = 0.0_f64;
    for i in 0..n {
        let v = ser.data.values.get(i).copied().unwrap_or(0.0);
        let is_sub = ser.subtotals.contains(&i);
        let (s, e) = if is_sub {
            let end_v = if v.abs() > 1e-12 { v } else { running };
            running = end_v;
            (0.0, end_v)
        } else {
            let start_v = running;
            running += v;
            (start_v, running)
        };
        min_v = min_v.min(s).min(e);
        max_v = max_v.max(s).max(e);
        spans.push((s, e, v, is_sub));
    }
    let (lo, hi, step) = nice_axis_bounds(val_ax.min.unwrap_or(min_v), val_ax.max.unwrap_or(max_v));
    let scale = AxisScale {
        lo,
        hi,
        step,
        log_base: None,
        reversed: false,
    };
    let labels: Vec<String> = (0..n)
        .map(|i| {
            cats.get(i)
                .filter(|c| !c.is_empty())
                .cloned()
                .unwrap_or_else(|| format!("{}", i + 1))
        })
        .collect();
    draw_cartesian_frame(ctx, scale, val_ax, cat_ax, &labels, plot_rect, out);

    let pos_col = ser
        .fill_color
        .unwrap_or_else(|| theme_series_color(ctx.theme, 0));
    let neg_col = theme_series_color(ctx.theme, 1);
    let sub_col = theme_series_color(ctx.theme, 2);
    let band = plot_rect.width() / n as f64;
    let inset = band * 0.2;

    for (i, &(s, e, raw_v, is_sub)) in spans.iter().enumerate() {
        let x0 = plot_rect.x0 + i as f64 * band + inset;
        let x1 = plot_rect.x0 + (i + 1) as f64 * band - inset;
        let y_s = scale.map_vertical(s, plot_rect);
        let y_e = scale.map_vertical(e, plot_rect);
        let rect = Rect::new(x0, y_s.min(y_e), x1, y_s.max(y_e));
        let col = if is_sub {
            sub_col
        } else if raw_v >= 0.0 {
            pos_col
        } else {
            neg_col
        };
        push_shape(
            out,
            make_box(
                rect,
                None,
                Some(col),
                None,
                ser.stroke_color,
                if ser.stroke_color.is_some() {
                    0.75
                } else {
                    0.0
                },
                ShapeStrokeDash::Solid,
            ),
        );
        if i + 1 < n {
            let next_x0 = plot_rect.x0 + (i + 1) as f64 * band + inset;
            let mut conn = BezPath::new();
            conn.move_to(Point::new(x1, y_e));
            conn.line_to(Point::new(next_x0, y_e));
            push_shape(
                out,
                make_box(
                    conn.bounding_box(),
                    Some(conn),
                    None,
                    None,
                    Some(RgbColor::new(140, 140, 140)),
                    0.75,
                    ShapeStrokeDash::Dash,
                ),
            );
        }
        if ser.show_data_labels {
            let disp = if is_sub { e } else { raw_v };
            push_text_shape(
                out,
                ctx,
                &format_tick_num(disp),
                Rect::new(x0 - 6.0, rect.y0 - 12.0, x1 + 6.0, rect.y0),
                ChartTextStyle {
                    size_pt: 7.5,
                    bold: false,
                    color: RgbColor::new(64, 64, 64),
                    align: 'c',
                },
            );
        }
    }
}

pub(super) fn orient_category_levels(raw_levels: &[Vec<String>], n: usize) -> Vec<Vec<String>> {
    if raw_levels.is_empty() || n == 0 {
        return Vec::new();
    }
    let mut filled: Vec<Vec<String>> = raw_levels
        .iter()
        .map(|lvl| {
            let mut out = vec![String::new(); n];
            let mut last = String::new();
            for (i, slot) in out.iter_mut().enumerate() {
                if let Some(s) = lvl.get(i).filter(|v| !v.trim().is_empty()) {
                    last = s.trim().to_owned();
                }
                *slot = last.clone();
            }
            out
        })
        .collect();
    if filled.len() >= 2 {
        let first_unique: HashSet<&str> = filled[0].iter().map(String::as_str).collect();
        let last_unique: HashSet<&str> = filled[filled.len() - 1]
            .iter()
            .map(String::as_str)
            .collect();
        if first_unique.len() > last_unique.len() {
            filled.reverse();
        }
    }
    filled
}

pub(super) fn build_hierarchy(data: &ChartExDataSet) -> Vec<HierNode> {
    let n = data
        .values
        .len()
        .max(data.cat_levels.first().map_or(0, Vec::len));
    if n == 0 {
        return Vec::new();
    }
    let levels = orient_category_levels(&data.cat_levels, n);
    let mut roots: Vec<HierNode> = Vec::new();
    for i in 0..n {
        let val = data.values.get(i).copied().unwrap_or(0.0);
        if !val.is_finite() || val <= 0.0 {
            continue;
        }
        let mut path: Vec<String> = levels
            .iter()
            .filter_map(|l| l.get(i).filter(|s| !s.is_empty()).cloned())
            .collect();
        if path.is_empty() {
            path.push(format!("Item {}", i + 1));
        }
        insert_hier_path(&mut roots, &path, val, 0);
    }
    roots
}
