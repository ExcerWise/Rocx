//! Office 2014+ ChartEx (`cx:chartSpace`, `word/charts/chartEx*.xml`) parsing and
//! deterministic vector lowering for waterfall, treemap, sunburst, histogram,
//! boxWhisker, and funnel charts.

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::f64::consts::{FRAC_PI_2, TAU};

use kurbo::{BezPath, Ellipse, Point, Rect, Shape};
use rocx_contracts::ShapeStrokeDash;
use rocx_store::OoxmlElement;

use crate::chart::{
    AxisScale, ChartCtx, ChartTextStyle, MAX_CHART_POINTS, MAX_CHART_SERIES, annular_wedge_path,
    axis_margin_width, c_attr, child_val, extract_element_plain_text, extract_rich_text,
    format_tick_num, make_box, nice_axis_bounds, parse_bool_child, push_axis_title_shape,
    push_shape, push_text_shape, render_legend_items, shade_rgb, theme_series_color,
};
use crate::drawing::{find_child_local, resolve_fill_and_stroke_full};
use crate::smartart::DiagramShapeBox;
use crate::theme::RgbColor;

const MAX_CX_LEVELS: usize = 8;
const MAX_CX_TREE_DEPTH: usize = 16;

#[derive(Clone, Copy, PartialEq, Eq)]
enum ChartExLayout {
    Waterfall,
    Treemap,
    Sunburst,
    Histogram,
    BoxWhisker,
    Funnel,
}

impl ChartExLayout {
    fn from_layout_id(raw: &str) -> Option<Self> {
        match raw {
            "waterfall" => Some(Self::Waterfall),
            "treemap" => Some(Self::Treemap),
            "sunburst" => Some(Self::Sunburst),
            "histogram" | "paretoLine" => Some(Self::Histogram),
            "boxWhisker" => Some(Self::BoxWhisker),
            "funnel" => Some(Self::Funnel),
            _ => None,
        }
    }

    const fn uses_cartesian_axes(self) -> bool {
        matches!(self, Self::Waterfall | Self::Histogram | Self::BoxWhisker)
    }
}

#[derive(Clone, Default)]
struct ChartExDataSet {
    cat_levels: Vec<Vec<String>>,
    values: Vec<f64>,
}

#[derive(Clone)]
struct ChartExSeries {
    layout: ChartExLayout,
    name: String,
    data: ChartExDataSet,
    fill_color: Option<RgbColor>,
    stroke_color: Option<RgbColor>,
    subtotals: BTreeSet<usize>,
    bin_size: Option<f64>,
    bin_count: Option<usize>,
    interval_closed_left: bool,
    underflow: Option<f64>,
    overflow: Option<f64>,
    quartile_inclusive: bool,
    show_mean_line: bool,
    show_mean_marker: bool,
    show_outliers: bool,
    show_inner_points: bool,
    show_data_labels: bool,
}

#[derive(Clone)]
struct CxAxisInfo {
    deleted: bool,
    min: Option<f64>,
    max: Option<f64>,
    has_gridlines: bool,
    title: Option<String>,
}

impl Default for CxAxisInfo {
    fn default() -> Self {
        Self {
            deleted: false,
            min: None,
            max: None,
            has_gridlines: true,
            title: None,
        }
    }
}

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
        ChartExLayout::Waterfall => render_waterfall(ctx, &series_list[0], &cat_ax, &val_ax, plot_rect, out),
        ChartExLayout::Treemap => render_treemap(ctx, &series_list[0], plot_rect, out),
        ChartExLayout::Sunburst => render_sunburst(ctx, &series_list[0], plot_rect, out),
        ChartExLayout::Histogram => render_histogram(ctx, &series_list[0], &cat_ax, &val_ax, plot_rect, out),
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

fn emit_chart_ex_frame(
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

fn reserve_cx_legend(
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

fn parse_cx_title_text(parent: &OoxmlElement) -> Option<String> {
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

fn parse_cx_str_level(lvl: &OoxmlElement) -> Vec<String> {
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

fn parse_cx_num_level(lvl: &OoxmlElement) -> Vec<f64> {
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

fn parse_cx_data_element(data_el: &OoxmlElement) -> ChartExDataSet {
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

fn parse_chart_ex_data_map(root: &OoxmlElement) -> BTreeMap<String, ChartExDataSet> {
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

fn parse_chart_ex_axes(plot_area: &OoxmlElement) -> (CxAxisInfo, CxAxisInfo) {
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
            val.min = c_attr(vs, "min").and_then(|s| s.parse::<f64>().ok()).filter(|v| v.is_finite());
            val.max = c_attr(vs, "max").and_then(|s| s.parse::<f64>().ok()).filter(|v| v.is_finite());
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

fn parse_chart_ex_series(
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
                    .or_else(|| {
                        find_child_local(tx, "rich").map(extract_rich_text)
                    })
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

fn cx_child_text_or_val(parent: &OoxmlElement, child_name: &str) -> Option<String> {
    if let Some(v) = child_val(parent, child_name) {
        return Some(v.trim().to_owned());
    }
    let child = find_child_local(parent, child_name)?;
    let txt = extract_element_plain_text(child);
    let trimmed = txt.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_owned())
}

fn parse_layout_pr(lpr: &OoxmlElement, out: &mut ChartExSeries) {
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

fn draw_cartesian_frame(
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
                Rect::new(cx - band * 0.5, plot_rect.y1 + 2.0, cx + band * 0.5, plot_rect.y1 + 14.0),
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

fn render_waterfall(
    ctx: &ChartCtx<'_>,
    ser: &ChartExSeries,
    cat_ax: &CxAxisInfo,
    val_ax: &CxAxisInfo,
    plot_rect: Rect,
    out: &mut Vec<DiagramShapeBox>,
) {
    let cats = ser.data.cat_levels.first().map(Vec::as_slice).unwrap_or(&[]);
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
                if ser.stroke_color.is_some() { 0.75 } else { 0.0 },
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

struct HierNode {
    label: String,
    value: f64,
    children: Vec<HierNode>,
}

fn orient_category_levels(raw_levels: &[Vec<String>], n: usize) -> Vec<Vec<String>> {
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

fn build_hierarchy(data: &ChartExDataSet) -> Vec<HierNode> {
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

fn insert_hier_path(nodes: &mut Vec<HierNode>, path: &[String], val: f64, depth: usize) {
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

fn squarify_rects(items: &[f64], bounds: Rect) -> Vec<Rect> {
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
        let mut best_worst = worst_aspect(indexed[idx..row_end].iter().map(|x| x.1 * area_scale), row_area, short_side);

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

fn worst_aspect<I: Iterator<Item = f64>>(areas: I, sum_area: f64, short_side: f64) -> f64 {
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

fn render_treemap(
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

fn render_treemap_level(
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

fn hierarchy_depth(nodes: &[HierNode], depth: usize) -> usize {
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

fn render_sunburst(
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

struct SunburstSector {
    center: Point,
    r_hole: f64,
    dr: f64,
    a0: f64,
    sweep: f64,
    depth: usize,
    color: RgbColor,
}

fn render_sunburst_node(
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
        let pt = Point::new(sec.center.x + r_mid * a_mid.cos(), sec.center.y + r_mid * a_mid.sin());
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

fn render_histogram(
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
        let open = if b == 0 || ser.interval_closed_left { "[" } else { "(" };
        let close = if ser.interval_closed_left && b + 1 < bin_count { ")" } else { "]" };
        labels.push(format!("{open}{}, {}{close}", format_tick_num(lo), format_tick_num(hi)));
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

struct BoxStats {
    min_w: f64,
    q1: f64,
    median: f64,
    q3: f64,
    max_w: f64,
    mean: f64,
    outliers: Vec<f64>,
    inner: Vec<f64>,
}

fn percentile_sorted(sorted: &[f64], p: f64, inclusive: bool) -> f64 {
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

fn compute_box_stats(raw: &[f64], inclusive: bool, show_outliers: bool) -> Option<BoxStats> {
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

fn render_box_whisker(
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
        let cats = ser.data.cat_levels.first().map(Vec::as_slice).unwrap_or(&[]);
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
                let dot = Ellipse::new(Point::new(cx, scale.map_vertical(iv, plot_rect)), (2.0, 2.0), 0.0)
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
            let dot = Ellipse::new(Point::new(cx, scale.map_vertical(ov, plot_rect)), (2.5, 2.5), 0.0)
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

fn render_funnel(
    ctx: &ChartCtx<'_>,
    ser: &ChartExSeries,
    plot_rect: Rect,
    out: &mut Vec<DiagramShapeBox>,
) {
    let cats = ser.data.cat_levels.first().map(Vec::as_slice).unwrap_or(&[]);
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
