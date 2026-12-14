//! DrawingML chart (`word/charts/chart*.xml`) parsing and deterministic vector lowering
//! into [`DiagramShapeBox`] primitives for desktop painting and PDF export.

use std::collections::BTreeMap;
use std::f64::consts::TAU;
use std::sync::Arc;

use kurbo::{BezPath, Ellipse, Point, Rect, Shape};
use rocx_contracts::{NodeId, PartId, ShapeStrokeDash};
use rocx_fonts::TextMeasurer;
use rocx_store::{OoxmlElement, OoxmlNode, OoxmlPackage, XmlNamespace};

use crate::cascade::{UnderlineStyle, VerticalAlign};
use crate::drawing::{
    find_child_local, resolve_drawingml_color, resolve_fill_and_stroke_full, resolve_rel_target,
};
use crate::model::{
    GlyphPositionSlot, PositionedRun, PositionedRunExtras, PositionedRunKind, ShapeFill,
};
use crate::smartart::{DiagramShapeBox, shape_text_line};
use crate::text_effects::LegacyTextEffects;
use crate::theme::{RgbColor, ThemeCatalog};

const MAX_CHART_SERIES: usize = 64;
const MAX_CHART_POINTS: usize = 1024;
const MAX_CHART_SHAPES: usize = 2048;

const DEFAULT_PALETTE: [RgbColor; 6] = [
    RgbColor::new(68, 114, 196),
    RgbColor::new(237, 125, 49),
    RgbColor::new(165, 165, 165),
    RgbColor::new(255, 192, 0),
    RgbColor::new(91, 155, 213),
    RgbColor::new(112, 173, 71),
];

const ACCENT_TOKENS: [&str; 6] = [
    "accent1", "accent2", "accent3", "accent4", "accent5", "accent6",
];

#[derive(Clone, Copy, PartialEq, Eq)]
enum ChartKind {
    BarCol,
    BarHorz,
    Line,
    Area,
    Pie,
    Scatter,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum BarGrouping {
    Clustered,
    Stacked,
    PercentStacked,
}

#[derive(Clone)]
struct SeriesStyle {
    fill_color: Option<RgbColor>,
    shape_fill: Option<Box<ShapeFill>>,
    stroke_color: Option<RgbColor>,
    stroke_width_pt: f64,
    stroke_dash: ShapeStrokeDash,
}

#[derive(Clone)]
struct ParsedSeries {
    name: String,
    categories: Vec<String>,
    x_values: Vec<f64>,
    values: Vec<f64>,
    style: SeriesStyle,
    explicit_no_line: bool,
    marker_visible: bool,
    point_fills: BTreeMap<usize, RgbColor>,
}

#[derive(Clone)]
struct AxisStyle {
    deleted: bool,
    explicit_min: Option<f64>,
    explicit_max: Option<f64>,
    reversed: bool,
    line_color: Option<RgbColor>,
    line_width_pt: f64,
    line_dash: ShapeStrokeDash,
    has_gridlines: bool,
    grid_color: RgbColor,
    grid_width_pt: f64,
    grid_dash: ShapeStrokeDash,
}

impl Default for AxisStyle {
    fn default() -> Self {
        Self {
            deleted: false,
            explicit_min: None,
            explicit_max: None,
            reversed: false,
            line_color: Some(RgbColor::new(217, 217, 217)),
            line_width_pt: 0.75,
            line_dash: ShapeStrokeDash::Solid,
            has_gridlines: false,
            grid_color: RgbColor::new(217, 217, 217),
            grid_width_pt: 0.75,
            grid_dash: ShapeStrokeDash::Solid,
        }
    }
}

struct ChartCtx<'a> {
    part_id: &'a PartId,
    drawing_id: NodeId,
    theme: &'a ThemeCatalog,
    measurer: Option<&'a dyn TextMeasurer>,
}

/// Resolves `<c:chart r:id="..."/>` relative to `part_id` and lowers it into bounded vector shapes.
#[allow(clippy::too_many_arguments)]
pub(crate) fn resolve_chart_diagram_shapes(
    pkg: &OoxmlPackage,
    part_id: &PartId,
    drawing_id: NodeId,
    chart_el: &OoxmlElement,
    bounds: Rect,
    theme: &ThemeCatalog,
    measurer: Option<&dyn TextMeasurer>,
) -> Arc<[DiagramShapeBox]> {
    let Some(rel_id) = chart_el
        .attributes
        .iter()
        .find(|a| {
            a.local_name.as_ref() == "id"
                && (a.namespace == XmlNamespace::Rels || a.namespace == XmlNamespace::None)
        })
        .or_else(|| chart_el.attributes.iter().find(|a| a.local_name.as_ref() == "id"))
        .map(|a| a.value.as_ref())
    else {
        return Arc::from([]);
    };
    let Some(target_part_id) = resolve_rel_target(pkg, part_id, rel_id) else {
        return Arc::from([]);
    };
    let Some(chart_part) = pkg.part(target_part_id) else {
        return Arc::from([]);
    };
    let root = &chart_part.root;
    if root.local_name.as_ref() != "chartSpace" {
        return Arc::from([]);
    }
    if bounds.width() <= 4.0 || bounds.height() <= 4.0 {
        return Arc::from([]);
    }

    let mut out = Vec::new();
    let ctx = ChartCtx {
        part_id: target_part_id,
        drawing_id,
        theme,
        measurer,
    };
    render_chart_space(&ctx, root, bounds, &mut out);
    Arc::from(out)
}

fn c_attr<'a>(el: &'a OoxmlElement, local: &str) -> Option<&'a str> {
    el.attributes
        .iter()
        .find(|a| a.local_name.as_ref() == local)
        .map(|a| a.value.as_ref())
}

fn child_val<'a>(parent: &'a OoxmlElement, child_name: &str) -> Option<&'a str> {
    let ch = find_child_local(parent, child_name)?;
    c_attr(ch, "val")
}

fn parse_bool_child(parent: &OoxmlElement, child_name: &str, default: bool) -> bool {
    match find_child_local(parent, child_name) {
        None => default,
        Some(el) => !matches!(c_attr(el, "val"), Some("0" | "false" | "off")),
    }
}

fn theme_series_color(theme: &ThemeCatalog, idx: usize) -> RgbColor {
    let token = ACCENT_TOKENS[idx % ACCENT_TOKENS.len()];
    theme
        .resolve_color(token)
        .unwrap_or(DEFAULT_PALETTE[idx % DEFAULT_PALETTE.len()])
}

fn make_box(
    rect: Rect,
    vector_path: Option<BezPath>,
    fill_color: Option<RgbColor>,
    shape_fill: Option<Box<ShapeFill>>,
    stroke_color: Option<RgbColor>,
    stroke_width_pt: f64,
    stroke_dash: ShapeStrokeDash,
) -> DiagramShapeBox {
    DiagramShapeBox {
        rect,
        vector_path,
        fill_color,
        stroke_color,
        stroke_width_pt,
        stroke_dash,
        runs: Vec::new(),
        image: None,
        shape_fill,
        text_warp: None,
        style_extras: None,
    }
}

fn push_shape(out: &mut Vec<DiagramShapeBox>, shape: DiagramShapeBox) {
    if out.len() < MAX_CHART_SHAPES {
        out.push(shape);
    }
}

fn extract_rich_text(el: &OoxmlElement) -> String {
    let mut text = String::new();
    for node in &el.children {
        if let OoxmlNode::Element(ce) = node {
            if ce.local_name.as_ref() == "p" {
                if !text.is_empty() {
                    text.push(' ');
                }
                collect_t_text(ce, &mut text);
            } else {
                let inner = extract_rich_text(ce);
                if !inner.is_empty() {
                    if !text.is_empty() {
                        text.push(' ');
                    }
                    text.push_str(&inner);
                }
            }
        }
    }
    text.trim().to_owned()
}

fn collect_t_text(el: &OoxmlElement, buf: &mut String) {
    for node in &el.children {
        match node {
            OoxmlNode::Text(t) if el.local_name.as_ref() == "t" => buf.push_str(t.value.as_ref()),
            OoxmlNode::Element(ce) => collect_t_text(ce, buf),
            OoxmlNode::Text(_) => {}
        }
    }
}

fn extract_element_plain_text(el: &OoxmlElement) -> String {
    let mut s = String::new();
    for node in &el.children {
        match node {
            OoxmlNode::Text(t) => s.push_str(t.value.as_ref()),
            OoxmlNode::Element(ce) => s.push_str(&extract_element_plain_text(ce)),
        }
    }
    s.trim().to_owned()
}

fn parse_str_cache_points(container: &OoxmlElement) -> Vec<String> {
    let cache = find_child_local(container, "strRef")
        .and_then(|r| find_child_local(r, "strCache"))
        .or_else(|| find_child_local(container, "strLit"))
        .or_else(|| {
            find_child_local(container, "multiLvlStrRef")
                .and_then(|r| find_child_local(r, "multiLvlStrCache"))
                .and_then(|mc| find_child_local(mc, "lvl"))
        });
    let Some(cache_el) = cache else {
        return Vec::new();
    };
    let mut map: BTreeMap<usize, String> = BTreeMap::new();
    for node in &cache_el.children {
        let OoxmlNode::Element(pt) = node else {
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
            .unwrap_or_default();
        map.insert(idx, val);
    }
    let max_idx = map.keys().next_back().map_or(0, |&k| k + 1);
    let mut out = vec![String::new(); max_idx];
    for (idx, val) in map {
        if let Some(slot) = out.get_mut(idx) {
            *slot = val;
        }
    }
    out
}

fn parse_num_cache_points(container: &OoxmlElement) -> Vec<f64> {
    let cache = find_child_local(container, "numRef")
        .and_then(|r| find_child_local(r, "numCache"))
        .or_else(|| find_child_local(container, "numLit"));
    let Some(cache_el) = cache else {
        return Vec::new();
    };
    let mut map: BTreeMap<usize, f64> = BTreeMap::new();
    for node in &cache_el.children {
        let OoxmlNode::Element(pt) = node else {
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
            .and_then(|s| s.parse::<f64>().ok())
            .filter(|v| v.is_finite())
            .unwrap_or(0.0);
        map.insert(idx, val);
    }
    let max_idx = map.keys().next_back().map_or(0, |&k| k + 1);
    let mut out = vec![0.0_f64; max_idx];
    for (idx, val) in map {
        if let Some(slot) = out.get_mut(idx) {
            *slot = val;
        }
    }
    out
}

#[derive(Clone, Copy)]
struct ChartTextStyle {
    size_pt: f32,
    bold: bool,
    color: RgbColor,
    align: char,
}

fn shape_text_run(
    ctx: &ChartCtx<'_>,
    text: &str,
    rect: Rect,
    style: ChartTextStyle,
) -> Option<PositionedRun> {
    let measurer = ctx.measurer?;
    let clean = text.trim();
    if clean.is_empty() {
        return None;
    }
    let shaped = shape_text_line(measurer, clean, f64::from(style.size_pt), style.bold)?;
    let mut glyphs = Vec::with_capacity(shaped.glyphs.len());
    let mut pen_x = 0.0_f64;
    let width = shaped.width_pt;
    let x_pt = match style.align {
        'l' => rect.x0,
        'r' => rect.x1 - width,
        _ => rect.center().x - 0.5 * width,
    };
    let baseline_y_pt = rect.center().y + f64::from(style.size_pt) * 0.34;
    for g in &shaped.glyphs {
        glyphs.push(GlyphPositionSlot {
            glyph_id: g.glyph_id,
            cluster_utf16: 0,
            x_pt: (x_pt + pen_x + g.x_offset_pt) as f32,
            y_pt: (baseline_y_pt + g.y_offset_pt) as f32,
            advance_pt: g.x_advance_pt as f32,
            utf16_len: 0,
        });
        pen_x += g.x_advance_pt;
    }
    Some(PositionedRun {
        part_id: ctx.part_id.clone(),
        paragraph_id: ctx.drawing_id,
        utf16_start: 0,
        utf16_len: 0,
        is_rtl: false,
        x_pt,
        baseline_y_pt,
        width_pt: if glyphs.is_empty() { width } else { pen_x },
        ascent_pt: shaped.ascent_pt.max(0.7 * f64::from(style.size_pt)),
        descent_pt: shaped.descent_pt.max(0.18 * f64::from(style.size_pt)),
        font_key: shaped.font_key,
        font_size_pt: style.size_pt,
        synthesis: shaped.synthesis,
        color: style.color,
        underline: UnderlineStyle::None,
        underline_color: None,
        strike: false,
        double_strike: false,
        baseline_shift_pt: 0.0,
        vertical_align: VerticalAlign::Baseline,
        kind: PositionedRunKind::Text,
        revision_decoration: None,
        hyperlink_target: None,
        glyphs: Arc::from(glyphs),
        extras: PositionedRunExtras::pack(None, Some(Arc::new(clean.to_owned())), None),
        vertical_orientation: rocx_fonts::VerticalRunOrientation::Horizontal,
        emphasis_mark: rocx_contracts::EmphasisMark::None,
        legacy_effects: LegacyTextEffects::default(),
    })
}

fn push_text_shape(
    out: &mut Vec<DiagramShapeBox>,
    ctx: &ChartCtx<'_>,
    text: &str,
    rect: Rect,
    style: ChartTextStyle,
) {
    if let Some(run) = shape_text_run(ctx, text, rect, style) {
        let mut bx = make_box(
            rect,
            None,
            None,
            None,
            None,
            0.0,
            ShapeStrokeDash::Solid,
        );
        bx.runs.push(run);
        push_shape(out, bx);
    }
}

fn parse_axis_style(el: &OoxmlElement, part_id: &PartId, theme: &ThemeCatalog) -> AxisStyle {
    let mut ax = AxisStyle {
        deleted: parse_bool_child(el, "delete", false),
        ..AxisStyle::default()
    };
    if let Some(sc) = find_child_local(el, "scaling") {
        ax.explicit_min = child_val(sc, "min").and_then(|s| s.parse::<f64>().ok()).filter(|v| v.is_finite());
        ax.explicit_max = child_val(sc, "max").and_then(|s| s.parse::<f64>().ok()).filter(|v| v.is_finite());
        ax.reversed = child_val(sc, "orientation") == Some("maxMin");
    }
    if let Some(sp) = find_child_local(el, "spPr") {
        let (_, _, sc, sw, sd) = resolve_fill_and_stroke_full(sp, part_id, theme);
        ax.line_color = sc;
        ax.line_width_pt = sw;
        ax.line_dash = sd;
    }
    if let Some(mg) = find_child_local(el, "majorGridlines") {
        ax.has_gridlines = true;
        if let Some(sp) = find_child_local(mg, "spPr") {
            let (_, _, sc, sw, sd) = resolve_fill_and_stroke_full(sp, part_id, theme);
            if let Some(c) = sc {
                ax.grid_color = c;
            }
            if sw > 0.0 {
                ax.grid_width_pt = sw;
            }
            ax.grid_dash = sd;
        }
    }
    ax
}

fn parse_series(
    ser: &OoxmlElement,
    ser_idx: usize,
    kind: ChartKind,
    part_id: &PartId,
    theme: &ThemeCatalog,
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

    let default_col = theme_series_color(theme, idx);
    let mut style = SeriesStyle {
        fill_color: if matches!(kind, ChartKind::Line | ChartKind::Scatter) {
            None
        } else {
            Some(default_col)
        },
        shape_fill: None,
        stroke_color: if matches!(kind, ChartKind::Line | ChartKind::Scatter) {
            Some(default_col)
        } else if kind == ChartKind::Pie {
            Some(RgbColor::new(255, 255, 255))
        } else {
            None
        },
        stroke_width_pt: if matches!(kind, ChartKind::Line) {
            1.75
        } else if kind == ChartKind::Pie {
            1.0
        } else {
            0.0
        },
        stroke_dash: ShapeStrokeDash::Solid,
    };

    let mut explicit_no_line = false;
    if let Some(sp) = find_child_local(ser, "spPr") {
        let has_fill_el = find_child_local(sp, "noFill").is_some()
            || find_child_local(sp, "solidFill").is_some()
            || find_child_local(sp, "gradFill").is_some()
            || find_child_local(sp, "pattFill").is_some();
        let has_ln_el = find_child_local(sp, "ln").is_some();
        explicit_no_line = find_child_local(sp, "ln")
            .and_then(|ln| find_child_local(ln, "noFill"))
            .is_some();
        let (fc, sf, sc, sw, sd) = resolve_fill_and_stroke_full(sp, part_id, theme);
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

    let marker_visible = find_child_local(ser, "marker")
        .and_then(|m| child_val(m, "symbol"))
        .map_or(kind == ChartKind::Scatter, |sym| sym != "none");

    let mut point_fills = BTreeMap::new();
    for node in &ser.children {
        let OoxmlNode::Element(dpt) = node else {
            continue;
        };
        if dpt.local_name.as_ref() != "dPt" {
            continue;
        }
        let Some(p_idx) = child_val(dpt, "idx").and_then(|s| s.parse::<usize>().ok()) else {
            continue;
        };
        if let Some(sp) = find_child_local(dpt, "spPr")
            && let Some(sf) = find_child_local(sp, "solidFill")
            && let Some(col) = resolve_drawingml_color(sf, theme)
        {
            point_fills.insert(p_idx, col);
        }
    }

    ParsedSeries {
        name,
        categories,
        x_values,
        values,
        style,
        explicit_no_line,
        marker_visible,
        point_fills,
    }
}

fn nice_axis_bounds(min_v: f64, max_v: f64) -> (f64, f64, f64) {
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

fn format_tick_num(val: f64) -> String {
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

fn parse_chart_title_text(chart_el: &OoxmlElement, first_ser_name: Option<&str>) -> Option<String> {
    if let Some(title) = find_child_local(chart_el, "title") {
        if let Some(tx) = find_child_local(title, "tx") {
            let txt = if let Some(rich) = find_child_local(tx, "rich") {
                extract_rich_text(rich)
            } else {
                parse_str_cache_points(tx).into_iter().next().unwrap_or_default()
            };
            if !txt.is_empty() {
                return Some(txt);
            }
        }
        return first_ser_name.map(str::to_owned).or_else(|| Some("Chart Title".to_owned()));
    }
    if !parse_bool_child(chart_el, "autoTitleDeleted", false) {
        return first_ser_name.map(str::to_owned);
    }
    None
}

struct ParsedPlotData {
    kind: ChartKind,
    grouping: BarGrouping,
    series: Vec<ParsedSeries>,
    cat_ax: AxisStyle,
    val_ax: AxisStyle,
}

fn parse_plot_area_data(ctx: &ChartCtx<'_>, plot_area: &OoxmlElement) -> Option<ParsedPlotData> {
    let mut kind = None;
    let mut grouping = BarGrouping::Clustered;
    let mut series = Vec::new();
    let mut cat_axes = Vec::new();
    let mut val_axes = Vec::new();

    for node in &plot_area.children {
        let OoxmlNode::Element(ce) = node else {
            continue;
        };
        let detected = match ce.local_name.as_ref() {
            "barChart" | "bar3DChart" => {
                let is_bar = child_val(ce, "barDir") == Some("bar");
                grouping = match child_val(ce, "grouping") {
                    Some("stacked") => BarGrouping::Stacked,
                    Some("percentStacked") => BarGrouping::PercentStacked,
                    _ => BarGrouping::Clustered,
                };
                Some(if is_bar { ChartKind::BarHorz } else { ChartKind::BarCol })
            }
            "lineChart" | "line3DChart" | "stockChart" => Some(ChartKind::Line),
            "areaChart" | "area3DChart" => {
                grouping = match child_val(ce, "grouping") {
                    Some("stacked") => BarGrouping::Stacked,
                    Some("percentStacked") => BarGrouping::PercentStacked,
                    _ => BarGrouping::Clustered,
                };
                Some(ChartKind::Area)
            }
            "pieChart" | "pie3DChart" | "doughnutChart" => Some(ChartKind::Pie),
            "scatterChart" | "bubbleChart" => Some(ChartKind::Scatter),
            "catAx" | "dateAx" | "serAx" => {
                cat_axes.push(parse_axis_style(ce, ctx.part_id, ctx.theme));
                None
            }
            "valAx" => {
                val_axes.push(parse_axis_style(ce, ctx.part_id, ctx.theme));
                None
            }
            _ => None,
        };
        if let Some(k) = detected && kind.is_none() {
            kind = Some(k);
            for s_node in &ce.children {
                if series.len() >= MAX_CHART_SERIES {
                    break;
                }
                if let OoxmlNode::Element(se) = s_node
                    && se.local_name.as_ref() == "ser"
                {
                    let idx = series.len();
                    series.push(parse_series(se, idx, k, ctx.part_id, ctx.theme));
                }
            }
        }
    }

    let chart_kind = kind?;
    let cat_ax = cat_axes.into_iter().next().unwrap_or_default();
    let val_ax = val_axes.into_iter().next().unwrap_or(AxisStyle {
        has_gridlines: true,
        ..AxisStyle::default()
    });
    Some(ParsedPlotData {
        kind: chart_kind,
        grouping,
        series,
        cat_ax,
        val_ax,
    })
}

fn render_chart_space(
    ctx: &ChartCtx<'_>,
    root: &OoxmlElement,
    bounds: Rect,
    out: &mut Vec<DiagramShapeBox>,
) {
    // 1. ChartSpace background & outer border.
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
        make_box(bounds, None, cs_fill, cs_shape_fill, cs_stroke, cs_stroke_w, cs_dash),
    );

    let Some(chart_el) = find_child_local(root, "chart") else {
        return;
    };
    let Some(plot_area) = find_child_local(chart_el, "plotArea") else {
        return;
    };
    let Some(plot_data) = parse_plot_area_data(ctx, plot_area) else {
        return;
    };

    // 2. Layout title, legend, and inner plotArea rect.
    let pad = 10.0;
    let title_text = parse_chart_title_text(
        chart_el,
        (plot_data.series.len() == 1).then(|| plot_data.series[0].name.as_str()),
    );
    let title_h = if title_text.is_some() { 24.0 } else { 0.0 };
    let legend_el = find_child_local(chart_el, "legend");
    let legend_pos = legend_el.and_then(|l| child_val(l, "legendPos")).unwrap_or("b");
    let has_legend = legend_el.is_some() && !plot_data.series.is_empty();

    let (mut px0, mut py0, mut px1, mut py1) = (
        bounds.x0 + pad,
        bounds.y0 + pad + title_h,
        bounds.x1 - pad,
        bounds.y1 - pad,
    );
    let legend_rect = if has_legend {
        match legend_pos {
            "t" => {
                let r = Rect::new(px0, py0, px1, py0 + 18.0);
                py0 += 20.0;
                Some((r, false))
            }
            "l" => {
                let w = (bounds.width() * 0.22).clamp(54.0, 110.0);
                let r = Rect::new(px0, py0, px0 + w, py1);
                px0 += w + 6.0;
                Some((r, true))
            }
            "r" | "tr" => {
                let w = (bounds.width() * 0.22).clamp(54.0, 110.0);
                let r = Rect::new(px1 - w, py0, px1, py1);
                px1 -= w + 6.0;
                Some((r, true))
            }
            _ => {
                let r = Rect::new(px0, py1 - 18.0, px1, py1);
                py1 -= 22.0;
                Some((r, false))
            }
        }
    } else {
        None
    };

    if plot_data.kind != ChartKind::Pie {
        if !plot_data.val_ax.deleted {
            if plot_data.kind == ChartKind::BarHorz {
                py1 -= 16.0;
            } else {
                px0 += 30.0;
            }
        }
        if !plot_data.cat_ax.deleted {
            if plot_data.kind == ChartKind::BarHorz {
                px0 += 42.0;
            } else {
                py1 -= 16.0;
            }
        }
        px1 -= 6.0;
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
            make_box(plot_rect, None, *p_fill, p_sfill.clone(), None, 0.0, ShapeStrokeDash::Solid),
        );
    }

    render_chart_series_and_axes(ctx, &plot_data, plot_rect, out);

    if let Some((_, _, Some(p_stroke), p_sw, p_dash)) = plot_sp
        && p_sw > 0.0
    {
        push_shape(
            out,
            make_box(plot_rect, None, None, None, Some(p_stroke), p_sw, p_dash),
        );
    }

    if let Some((lrect, vertical)) = legend_rect {
        render_legend(ctx, lrect, vertical, &plot_data.series, out);
    }
}

fn render_chart_series_and_axes(
    ctx: &ChartCtx<'_>,
    data: &ParsedPlotData,
    plot_rect: Rect,
    out: &mut Vec<DiagramShapeBox>,
) {
    let ParsedPlotData {
        kind,
        grouping,
        series,
        cat_ax,
        val_ax,
    } = data;
    let kind = *kind;
    let grouping = *grouping;
    if kind == ChartKind::Pie {
        render_pie_chart(series, plot_rect, out);
        return;
    }

    let n_pts = series
        .iter()
        .map(|s| s.values.len().max(s.categories.len()))
        .max()
        .unwrap_or(0);
    if n_pts == 0 {
        return;
    }

    let categories: Vec<String> = (0..n_pts)
        .map(|i| {
            series
                .iter()
                .find_map(|s| s.categories.get(i).filter(|c| !c.is_empty()).cloned())
                .unwrap_or_else(|| format!("{}", i + 1))
        })
        .collect();

    let (min_v, max_v) = compute_value_domain(kind, grouping, series, n_pts);
    let lo_in = val_ax.explicit_min.unwrap_or(min_v);
    let hi_in = val_ax.explicit_max.unwrap_or(max_v);
    let (v_lo, v_hi, v_step) = nice_axis_bounds(lo_in, hi_in);
    let span = (v_hi - v_lo).max(1e-9);

    let map_val = |v: f64| -> f64 {
        let t = ((v - v_lo) / span).clamp(0.0, 1.0);
        if kind == ChartKind::BarHorz {
            plot_rect.x0 + t * plot_rect.width()
        } else {
            plot_rect.y1 - t * plot_rect.height()
        }
    };

    // Gridlines + value tick labels.
    if val_ax.has_gridlines || !val_ax.deleted {
        let mut tick = v_lo;
        for _ in 0..32 {
            if tick > v_hi + v_step * 0.01 {
                break;
            }
            let pos = map_val(tick);
            if val_ax.has_gridlines {
                let mut gp = BezPath::new();
                if kind == ChartKind::BarHorz {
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
                        Some(val_ax.grid_color),
                        val_ax.grid_width_pt,
                        val_ax.grid_dash,
                    ),
                );
            }
            if !val_ax.deleted {
                let label = format_tick_num(tick);
                let lrect = if kind == ChartKind::BarHorz {
                    Rect::new(pos - 18.0, plot_rect.y1 + 2.0, pos + 18.0, plot_rect.y1 + 14.0)
                } else {
                    Rect::new(plot_rect.x0 - 28.0, pos - 6.0, plot_rect.x0 - 3.0, pos + 6.0)
                };
                let align = if kind == ChartKind::BarHorz { 'c' } else { 'r' };
                push_text_shape(
                    out,
                    ctx,
                    &label,
                    lrect,
                    ChartTextStyle {
                        size_pt: 8.0,
                        bold: false,
                        color: RgbColor::new(89, 89, 89),
                        align,
                    },
                );
            }
            tick += v_step;
        }
    }

    // Category/X tick labels (or scatter X ticks).
    if !cat_ax.deleted {
        if kind == ChartKind::Scatter {
            let (x_lo, x_hi) = compute_scatter_x_domain(series);
            let (ax0, ax1, astep) = nice_axis_bounds(
                cat_ax.explicit_min.unwrap_or(x_lo),
                cat_ax.explicit_max.unwrap_or(x_hi),
            );
            let xspan = (ax1 - ax0).max(1e-9);
            let mut xt = ax0;
            for _ in 0..32 {
                if xt > ax1 + astep * 0.01 {
                    break;
                }
                let px = plot_rect.x0 + ((xt - ax0) / xspan) * plot_rect.width();
                push_text_shape(
                    out,
                    ctx,
                    &format_tick_num(xt),
                    Rect::new(px - 18.0, plot_rect.y1 + 2.0, px + 18.0, plot_rect.y1 + 14.0),
                    ChartTextStyle {
                        size_pt: 8.0,
                        bold: false,
                        color: RgbColor::new(89, 89, 89),
                        align: 'c',
                    },
                );
                xt += astep;
            }
        } else {
            let band = if kind == ChartKind::BarHorz {
                plot_rect.height() / n_pts as f64
            } else {
                plot_rect.width() / n_pts as f64
            };
            for (i, cat) in categories.iter().enumerate() {
                if kind == ChartKind::BarHorz {
                    let cy = plot_rect.y0 + (i as f64 + 0.5) * band;
                    push_text_shape(
                        out,
                        ctx,
                        cat,
                        Rect::new(plot_rect.x0 - 40.0, cy - 6.0, plot_rect.x0 - 3.0, cy + 6.0),
                        ChartTextStyle {
                            size_pt: 8.0,
                            bold: false,
                            color: RgbColor::new(89, 89, 89),
                            align: 'r',
                        },
                    );
                } else {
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
        }
    }

    // Axis lines.
    if !cat_ax.deleted && let Some(c) = cat_ax.line_color && cat_ax.line_width_pt > 0.0 {
        let mut ap = BezPath::new();
        if kind == ChartKind::BarHorz {
            ap.move_to(Point::new(plot_rect.x0, plot_rect.y0));
            ap.line_to(Point::new(plot_rect.x0, plot_rect.y1));
        } else {
            ap.move_to(Point::new(plot_rect.x0, plot_rect.y1));
            ap.line_to(Point::new(plot_rect.x1, plot_rect.y1));
        }
        push_shape(out, make_box(ap.bounding_box(), Some(ap), None, None, Some(c), cat_ax.line_width_pt, cat_ax.line_dash));
    }
    if !val_ax.deleted && let Some(c) = val_ax.line_color && val_ax.line_width_pt > 0.0 {
        let mut ap = BezPath::new();
        if kind == ChartKind::BarHorz {
            ap.move_to(Point::new(plot_rect.x0, plot_rect.y1));
            ap.line_to(Point::new(plot_rect.x1, plot_rect.y1));
        } else {
            ap.move_to(Point::new(plot_rect.x0, plot_rect.y0));
            ap.line_to(Point::new(plot_rect.x0, plot_rect.y1));
        }
        push_shape(out, make_box(ap.bounding_box(), Some(ap), None, None, Some(c), val_ax.line_width_pt, val_ax.line_dash));
    }

    // Series geometry.
    match kind {
        ChartKind::BarCol | ChartKind::BarHorz => {
            render_bars(kind, grouping, series, n_pts, &map_val, v_lo, v_hi, plot_rect, out);
        }
        ChartKind::Line => {
            render_lines(series, n_pts, &map_val, plot_rect, out);
        }
        ChartKind::Area => {
            render_areas(grouping, series, n_pts, &map_val, v_lo, v_hi, plot_rect, out);
        }
        ChartKind::Scatter => {
            render_scatter(series, cat_ax, &map_val, plot_rect, out);
        }
        ChartKind::Pie => {}
    }
}

fn compute_value_domain(
    kind: ChartKind,
    grouping: BarGrouping,
    series: &[ParsedSeries],
    n_pts: usize,
) -> (f64, f64) {
    if matches!(grouping, BarGrouping::PercentStacked) && matches!(kind, ChartKind::BarCol | ChartKind::BarHorz | ChartKind::Area) {
        return (0.0, 100.0);
    }
    let mut min_v = 0.0_f64;
    let mut max_v = 0.0_f64;
    if matches!(grouping, BarGrouping::Stacked) && matches!(kind, ChartKind::BarCol | ChartKind::BarHorz | ChartKind::Area) {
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
        for s in series {
            for &v in &s.values {
                min_v = min_v.min(v);
                max_v = max_v.max(v);
            }
        }
    }
    if (max_v - min_v).abs() < 1e-9 {
        (0.0, 10.0)
    } else {
        (min_v, max_v)
    }
}

fn compute_scatter_x_domain(series: &[ParsedSeries]) -> (f64, f64) {
    let mut min_x = f64::INFINITY;
    let mut max_x = f64::NEG_INFINITY;
    for s in series {
        for (i, &x) in s.x_values.iter().enumerate() {
            let _ = i;
            min_x = min_x.min(x);
            max_x = max_x.max(x);
        }
    }
    if !min_x.is_finite() || !max_x.is_finite() {
        (0.0, 10.0)
    } else {
        (min_x, max_x)
    }
}

#[allow(clippy::too_many_arguments)]
fn render_bars(
    kind: ChartKind,
    grouping: BarGrouping,
    series: &[ParsedSeries],
    n_pts: usize,
    map_val: &dyn Fn(f64) -> f64,
    v_lo: f64,
    v_hi: f64,
    plot_rect: Rect,
    out: &mut Vec<DiagramShapeBox>,
) {
    let n_ser = series.len().max(1);
    let zero_v = 0.0_f64.clamp(v_lo, v_hi);
    let base_pos = map_val(zero_v);
    let band = if kind == ChartKind::BarHorz {
        plot_rect.height() / n_pts as f64
    } else {
        plot_rect.width() / n_pts as f64
    };

    for i in 0..n_pts {
        let mut pos_acc = 0.0_f64;
        let mut neg_acc = 0.0_f64;
        let pct_total = if grouping == BarGrouping::PercentStacked {
            series
                .iter()
                .map(|s| s.values.get(i).copied().unwrap_or(0.0).abs())
                .sum::<f64>()
                .max(1e-9)
        } else {
            1.0
        };

        for (s_idx, ser) in series.iter().enumerate() {
            let raw = ser.values.get(i).copied().unwrap_or(0.0);
            let val = if grouping == BarGrouping::PercentStacked {
                (raw / pct_total) * 100.0
            } else {
                raw
            };
            let (v0, v1) = if matches!(grouping, BarGrouping::Stacked | BarGrouping::PercentStacked) {
                if val >= 0.0 {
                    let prev = pos_acc;
                    pos_acc += val;
                    (prev, pos_acc)
                } else {
                    let prev = neg_acc;
                    neg_acc += val;
                    (pos_acc.min(0.0) + neg_acc, prev)
                }
            } else {
                (zero_v.min(val), zero_v.max(val))
            };
            let p_a = map_val(v0);
            let p_b = map_val(v1);
            let _ = base_pos;

            let rect = if matches!(grouping, BarGrouping::Stacked | BarGrouping::PercentStacked) {
                let inset = band * 0.2;
                if kind == ChartKind::BarHorz {
                    let y0 = plot_rect.y0 + i as f64 * band + inset;
                    let y1 = plot_rect.y0 + (i + 1) as f64 * band - inset;
                    Rect::new(p_a.min(p_b), y0, p_a.max(p_b), y1)
                } else {
                    let x0 = plot_rect.x0 + i as f64 * band + inset;
                    let x1 = plot_rect.x0 + (i + 1) as f64 * band - inset;
                    Rect::new(x0, p_a.min(p_b), x1, p_a.max(p_b))
                }
            } else {
                let group_w = band * 0.72;
                let sub_w = (group_w / n_ser as f64).max(2.0);
                let start = (band - group_w) * 0.5;
                if kind == ChartKind::BarHorz {
                    let y0 = plot_rect.y0 + i as f64 * band + start + s_idx as f64 * sub_w;
                    Rect::new(p_a.min(p_b), y0, p_a.max(p_b), y0 + sub_w)
                } else {
                    let x0 = plot_rect.x0 + i as f64 * band + start + s_idx as f64 * sub_w;
                    Rect::new(x0, p_a.min(p_b), x0 + sub_w, p_a.max(p_b))
                }
            };
            let fill = ser.point_fills.get(&i).copied().or(ser.style.fill_color);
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
        }
    }
}

fn render_lines(
    series: &[ParsedSeries],
    n_pts: usize,
    map_val: &dyn Fn(f64) -> f64,
    plot_rect: Rect,
    out: &mut Vec<DiagramShapeBox>,
) {
    let band = plot_rect.width() / n_pts.max(1) as f64;
    for ser in series {
        if ser.values.is_empty() {
            continue;
        }
        let mut path = BezPath::new();
        let mut pts = Vec::with_capacity(ser.values.len());
        for (i, &v) in ser.values.iter().enumerate() {
            let pt = Point::new(plot_rect.x0 + (i as f64 + 0.5) * band, map_val(v));
            if i == 0 {
                path.move_to(pt);
            } else {
                path.line_to(pt);
            }
            pts.push(pt);
        }
        if !ser.explicit_no_line {
            push_shape(
                out,
                make_box(
                    path.bounding_box(),
                    Some(path),
                    None,
                    None,
                    ser.style.stroke_color,
                    ser.style.stroke_width_pt.max(1.25),
                    ser.style.stroke_dash,
                ),
            );
        }
        if ser.marker_visible {
            let m_col = ser.style.stroke_color.or(ser.style.fill_color).unwrap_or(DEFAULT_PALETTE[0]);
            for pt in pts {
                let marker = Ellipse::new(pt, (2.5, 2.5), 0.0).to_path(0.25);
                push_shape(
                    out,
                    make_box(
                        marker.bounding_box(),
                        Some(marker),
                        Some(m_col),
                        None,
                        None,
                        0.0,
                        ShapeStrokeDash::Solid,
                    ),
                );
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn render_areas(
    grouping: BarGrouping,
    series: &[ParsedSeries],
    n_pts: usize,
    map_val: &dyn Fn(f64) -> f64,
    v_lo: f64,
    v_hi: f64,
    plot_rect: Rect,
    out: &mut Vec<DiagramShapeBox>,
) {
    let base_y = map_val(0.0_f64.clamp(v_lo, v_hi));
    let mut prev_top = vec![0.0_f64; n_pts];
    let step_x = if n_pts > 1 {
        plot_rect.width() / (n_pts - 1) as f64
    } else {
        plot_rect.width()
    };

    for ser in series {
        if ser.values.is_empty() {
            continue;
        }
        let mut top_pts = Vec::with_capacity(ser.values.len());
        let mut bot_pts = Vec::with_capacity(ser.values.len());
        for (i, &v) in ser.values.iter().enumerate() {
            let x = plot_rect.x0 + i as f64 * step_x;
            if grouping == BarGrouping::Stacked {
                let b = prev_top[i];
                let t = b + v;
                prev_top[i] = t;
                bot_pts.push(Point::new(x, map_val(b)));
                top_pts.push(Point::new(x, map_val(t)));
            } else {
                bot_pts.push(Point::new(x, base_y));
                top_pts.push(Point::new(x, map_val(v)));
            }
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
        push_shape(
            out,
            make_box(
                poly.bounding_box(),
                Some(poly),
                ser.style.fill_color,
                ser.style.shape_fill.clone(),
                ser.style.stroke_color,
                ser.style.stroke_width_pt,
                ser.style.stroke_dash,
            ),
        );
    }
}

fn render_pie_chart(series: &[ParsedSeries], plot_rect: Rect, out: &mut Vec<DiagramShapeBox>) {
    let Some(ser) = series.first() else {
        return;
    };
    let total: f64 = ser.values.iter().map(|v| v.abs()).sum();
    if total <= 1e-9 {
        return;
    }
    let r = (plot_rect.width().min(plot_rect.height()) * 0.44).max(4.0);
    let c = plot_rect.center();
    let mut angle = -std::f64::consts::FRAC_PI_2;
    for (i, &raw) in ser.values.iter().enumerate() {
        let val = raw.abs();
        if val <= 0.0 {
            continue;
        }
        let sweep = (val / total) * TAU;
        let steps = ((sweep / 0.15).ceil() as usize).clamp(4, 48);
        let mut wedge = BezPath::new();
        wedge.move_to(c);
        for s in 0..=steps {
            let a = angle + sweep * (s as f64 / steps as f64);
            wedge.line_to(Point::new(c.x + r * a.cos(), c.y + r * a.sin()));
        }
        wedge.close_path();
        let fill = ser
            .point_fills
            .get(&i)
            .copied()
            .unwrap_or_else(|| DEFAULT_PALETTE[i % DEFAULT_PALETTE.len()]);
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
        angle += sweep;
    }
}

fn render_scatter(
    series: &[ParsedSeries],
    x_ax: &AxisStyle,
    map_y: &dyn Fn(f64) -> f64,
    plot_rect: Rect,
    out: &mut Vec<DiagramShapeBox>,
) {
    let (dx_lo, dx_hi) = compute_scatter_x_domain(series);
    let (ax0, ax1, _) = nice_axis_bounds(x_ax.explicit_min.unwrap_or(dx_lo), x_ax.explicit_max.unwrap_or(dx_hi));
    let xspan = (ax1 - ax0).max(1e-9);

    for (s_idx, ser) in series.iter().enumerate() {
        let len = ser.x_values.len().min(ser.values.len());
        if len == 0 {
            continue;
        }
        let m_col = ser
            .style
            .stroke_color
            .or(ser.style.fill_color)
            .unwrap_or(DEFAULT_PALETTE[s_idx % DEFAULT_PALETTE.len()]);
        let mut pts = Vec::with_capacity(len);
        let mut line = BezPath::new();
        for i in 0..len {
            let px = plot_rect.x0 + ((ser.x_values[i] - ax0) / xspan).clamp(0.0, 1.0) * plot_rect.width();
            let py = map_y(ser.values[i]);
            let pt = Point::new(px, py);
            if i == 0 {
                line.move_to(pt);
            } else {
                line.line_to(pt);
            }
            pts.push(pt);
        }
        if !ser.explicit_no_line && len >= 2 && ser.style.stroke_width_pt > 0.0 {
            push_shape(
                out,
                make_box(
                    line.bounding_box(),
                    Some(line),
                    None,
                    None,
                    Some(m_col),
                    ser.style.stroke_width_pt,
                    ser.style.stroke_dash,
                ),
            );
        }
        if ser.marker_visible {
            for pt in pts {
                let marker = Ellipse::new(pt, (2.75, 2.75), 0.0).to_path(0.25);
                push_shape(
                    out,
                    make_box(
                        marker.bounding_box(),
                        Some(marker),
                        Some(m_col),
                        None,
                        None,
                        0.0,
                        ShapeStrokeDash::Solid,
                    ),
                );
            }
        }
    }
}

fn render_legend(
    ctx: &ChartCtx<'_>,
    rect: Rect,
    vertical: bool,
    series: &[ParsedSeries],
    out: &mut Vec<DiagramShapeBox>,
) {
    let count = series.len().min(12);
    if count == 0 {
        return;
    }
    if vertical {
        let row_h = (rect.height() / count as f64).min(16.0);
        for (i, ser) in series.iter().take(count).enumerate() {
            let y = rect.y0 + i as f64 * row_h + 2.0;
            let col = ser
                .style
                .fill_color
                .or(ser.style.stroke_color)
                .unwrap_or(DEFAULT_PALETTE[i % DEFAULT_PALETTE.len()]);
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
                &ser.name,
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
        for (i, ser) in series.iter().take(count).enumerate() {
            let x = rect.x0 + i as f64 * slot_w + 4.0;
            let cy = rect.center().y;
            let col = ser
                .style
                .fill_color
                .or(ser.style.stroke_color)
                .unwrap_or(DEFAULT_PALETTE[i % DEFAULT_PALETTE.len()]);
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
                &ser.name,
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
