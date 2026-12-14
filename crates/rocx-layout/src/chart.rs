//! DrawingML chart (`word/charts/chart*.xml`) & ChartEx (`word/charts/chartEx*.xml`)
//! parsing and deterministic vector lowering into [`DiagramShapeBox`] primitives.

use std::collections::{BTreeMap, BTreeSet};
use std::f64::consts::{FRAC_PI_2, TAU};
use std::sync::Arc;

use kurbo::{BezPath, Ellipse, Point, Rect, Shape};
use rocx_contracts::{NodeId, PartId, ShapeStrokeDash};
use rocx_fonts::{TextMeasurer, VerticalRunOrientation};
use rocx_store::{CX_NS, OoxmlElement, OoxmlNode, OoxmlPackage, XmlNamespace};

use crate::cascade::{UnderlineStyle, VerticalAlign};
use crate::chart_3d::{
    PointLabelInput, TrendKind, emit_data_label, render_area_3d, render_bar_3d, render_line_3d,
    render_pie_3d, render_series_error_bars, render_series_error_bars_scaled,
    render_series_trendlines, render_surface_chart,
};
use crate::chart_ex::render_chart_ex_space;
use crate::drawing::{
    find_child_local, resolve_drawingml_color, resolve_fill_and_stroke_full, resolve_rel_target,
};
use crate::model::{
    DrawingStyleExtras, GlyphPositionSlot, PositionedRun, PositionedRunExtras, PositionedRunKind,
    ShapeFill,
};
use crate::smartart::{DiagramShapeBox, shape_text_line};
use crate::text_effects::LegacyTextEffects;
use crate::theme::{RgbColor, ThemeCatalog};

pub(crate) const MAX_CHART_SERIES: usize = 64;
pub(crate) const MAX_CHART_POINTS: usize = 1024;
pub(crate) const MAX_CHART_SHAPES: usize = 2048;
const MAX_PLOT_GROUPS: usize = 16;
const MAX_TRENDLINES_PER_SERIES: usize = 8;
const MAX_ERR_BARS_PER_SERIES: usize = 4;

pub(crate) const DEFAULT_PALETTE: [RgbColor; 6] = [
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
pub(crate) enum ChartKind {
    BarCol,
    BarHorz,
    Bar3DCol,
    Bar3DHorz,
    Line,
    Line3D,
    Area,
    Area3D,
    Pie,
    Pie3D,
    Doughnut,
    OfPie,
    Radar,
    Scatter,
    Bubble,
    Surface,
    Surface3D,
}

impl ChartKind {
    const fn uses_axes(self) -> bool {
        !matches!(
            self,
            Self::Pie | Self::Pie3D | Self::Doughnut | Self::OfPie | Self::Radar
        )
    }

    const fn is_horz_bar(self) -> bool {
        matches!(self, Self::BarHorz | Self::Bar3DHorz)
    }

    const fn is_3d(self) -> bool {
        matches!(
            self,
            Self::Bar3DCol | Self::Bar3DHorz | Self::Line3D | Self::Area3D | Self::Pie3D | Self::Surface3D
        )
    }

    const fn is_xy(self) -> bool {
        matches!(self, Self::Scatter | Self::Bubble)
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum BarGrouping {
    Clustered,
    Stacked,
    PercentStacked,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum MarkerSymbol {
    Circle,
    Dash,
    Diamond,
    Dot,
    None,
    Plus,
    Square,
    Star,
    Triangle,
    X,
}

impl MarkerSymbol {
    fn from_ooxml(raw: &str) -> Self {
        match raw {
            "none" => Self::None,
            "diamond" => Self::Diamond,
            "square" => Self::Square,
            "triangle" => Self::Triangle,
            "x" => Self::X,
            "star" => Self::Star,
            "plus" => Self::Plus,
            "dash" => Self::Dash,
            "dot" => Self::Dot,
            _ => Self::Circle,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum RadarStyle {
    Standard,
    Marker,
    Filled,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum OfPieType {
    Pie,
    Bar,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum SplitType {
    Auto,
    Cust,
    Percent,
    Pos,
    Val,
}

#[derive(Clone)]
struct OfPieSpec {
    kind: OfPieType,
    split_type: SplitType,
    split_pos: f64,
    second_pie_size_pct: f64,
    cust_split: BTreeSet<usize>,
    show_ser_lines: bool,
    ser_line_color: RgbColor,
}

#[derive(Clone, Copy)]
struct BubbleSpec {
    scale_pct: f64,
    size_represents_width: bool,
    show_neg_bubbles: bool,
}

#[derive(Clone, Copy)]
pub(crate) struct View3DSpec {
    pub rot_x: i32,
    pub rot_y: i32,
    pub depth_percent: i32,
    pub h_percent: i32,
}

impl Default for View3DSpec {
    fn default() -> Self {
        Self {
            rot_x: 15,
            rot_y: 20,
            depth_percent: 100,
            h_percent: 100,
        }
    }
}

#[derive(Clone, Default)]
pub(crate) struct DataLabelSpec {
    pub show_val: bool,
    pub show_percent: bool,
    pub show_cat_name: bool,
    pub show_ser_name: bool,
    pub show_leader_lines: bool,
    pub deleted: bool,
    pub pos: Option<String>,
    pub separator: Option<String>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum ErrorValType {
    Fixed,
    Percentage,
    StdDev,
    StdErr,
    Custom,
}

#[derive(Clone)]
pub(crate) struct ErrorBarsSpec {
    pub err_dir_x: bool,
    pub show_plus: bool,
    pub show_minus: bool,
    pub val_type: ErrorValType,
    pub no_end_cap: bool,
    pub val: f64,
    pub plus: Vec<f64>,
    pub minus: Vec<f64>,
    pub stroke_color: Option<RgbColor>,
    pub stroke_width_pt: f64,
    pub stroke_dash: ShapeStrokeDash,
}

#[derive(Clone)]
pub(crate) struct TrendlineSpec {
    pub kind: TrendKind,
    pub forward: f64,
    pub backward: f64,
    pub intercept: Option<f64>,
    pub disp_r_sqr: bool,
    pub disp_eq: bool,
    pub stroke_color: Option<RgbColor>,
    pub stroke_width_pt: f64,
    pub stroke_dash: ShapeStrokeDash,
}

#[derive(Clone)]
pub(crate) struct SeriesStyle {
    pub fill_color: Option<RgbColor>,
    pub shape_fill: Option<Box<ShapeFill>>,
    pub stroke_color: Option<RgbColor>,
    pub stroke_width_pt: f64,
    pub stroke_dash: ShapeStrokeDash,
}

#[derive(Clone)]
pub(crate) struct ParsedSeries {
    pub name: String,
    pub categories: Vec<String>,
    pub x_values: Vec<f64>,
    pub values: Vec<f64>,
    pub bubble_sizes: Vec<f64>,
    pub style: SeriesStyle,
    pub explicit_no_line: bool,
    pub marker_symbol: MarkerSymbol,
    pub marker_size_pt: f64,
    pub marker_fill: Option<RgbColor>,
    pub marker_stroke: Option<RgbColor>,
    pub point_fills: BTreeMap<usize, RgbColor>,
    pub point_markers: BTreeMap<usize, MarkerSymbol>,
    pub explosion_pct: f64,
    pub point_explosions: BTreeMap<usize, f64>,
    pub d_lbls: Option<DataLabelSpec>,
    pub point_dlbls: BTreeMap<usize, DataLabelSpec>,
    pub error_bars: Vec<ErrorBarsSpec>,
    pub trendlines: Vec<TrendlineSpec>,
}

impl ParsedSeries {
    pub(crate) fn resolve_point_label_spec(
        &self,
        plot_dlbls: &DataLabelSpec,
        pt_idx: usize,
    ) -> DataLabelSpec {
        let mut base = self.d_lbls.as_ref().unwrap_or(plot_dlbls).clone();
        if let Some(pt) = self.point_dlbls.get(&pt_idx) {
            base = pt.clone();
        }
        base
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum AxisKind {
    Cat,
    Val,
}

#[derive(Clone)]
pub(crate) struct AxisStyle {
    pub deleted: bool,
    pub explicit_min: Option<f64>,
    pub explicit_max: Option<f64>,
    pub reversed: bool,
    pub log_base: Option<f64>,
    pub major_unit: Option<f64>,
    pub minor_unit: Option<f64>,
    pub title: Option<String>,
    pub line_color: Option<RgbColor>,
    pub line_width_pt: f64,
    pub line_dash: ShapeStrokeDash,
    pub has_gridlines: bool,
    pub grid_color: RgbColor,
    pub grid_width_pt: f64,
    pub grid_dash: ShapeStrokeDash,
    pub has_minor_gridlines: bool,
    pub minor_grid_color: RgbColor,
    pub minor_grid_width_pt: f64,
    pub minor_grid_dash: ShapeStrokeDash,
}

impl Default for AxisStyle {
    fn default() -> Self {
        Self {
            deleted: false,
            explicit_min: None,
            explicit_max: None,
            reversed: false,
            log_base: None,
            major_unit: None,
            minor_unit: None,
            title: None,
            line_color: Some(RgbColor::new(217, 217, 217)),
            line_width_pt: 0.75,
            line_dash: ShapeStrokeDash::Solid,
            has_gridlines: false,
            grid_color: RgbColor::new(217, 217, 217),
            grid_width_pt: 0.75,
            grid_dash: ShapeStrokeDash::Solid,
            has_minor_gridlines: false,
            minor_grid_color: RgbColor::new(238, 238, 238),
            minor_grid_width_pt: 0.5,
            minor_grid_dash: ShapeStrokeDash::Solid,
        }
    }
}

#[derive(Clone)]
struct ParsedAxis {
    ax_id: u64,
    kind: AxisKind,
    ax_pos: char,
    style: AxisStyle,
}

#[derive(Clone, Copy)]
pub(crate) struct AxisScale {
    pub lo: f64,
    pub hi: f64,
    pub step: f64,
    pub log_base: Option<f64>,
    pub reversed: bool,
}

impl AxisScale {
    pub(crate) fn norm(self, val: f64) -> f64 {
        let t = if !val.is_finite() {
            0.0
        } else if let Some(base) = self.log_base {
            let log_lo = self.lo.max(1e-12).log(base);
            let log_hi = self.hi.max(self.lo * base).log(base);
            let span = (log_hi - log_lo).max(1e-9);
            if val <= 0.0 {
                0.0
            } else {
                ((val.log(base) - log_lo) / span).clamp(0.0, 1.0)
            }
        } else {
            let span = (self.hi - self.lo).max(1e-9);
            ((val - self.lo) / span).clamp(0.0, 1.0)
        };
        if self.reversed { 1.0 - t } else { t }
    }

    pub(crate) fn map_vertical(self, val: f64, rect: Rect) -> f64 {
        rect.y1 - self.norm(val) * rect.height()
    }

    pub(crate) fn map_horizontal(self, val: f64, rect: Rect) -> f64 {
        rect.x0 + self.norm(val) * rect.width()
    }
}

pub(crate) struct ParsedPlot {
    pub kind: ChartKind,
    pub grouping: BarGrouping,
    pub series: Vec<ParsedSeries>,
    pub ax_ids: Vec<u64>,
    pub x_ax_idx: Option<usize>,
    pub y_ax_idx: Option<usize>,
    pub standard_3d_depth: bool,
    pub hole_size_pct: f64,
    pub first_slice_ang_deg: f64,
    radar_style: RadarStyle,
    of_pie: OfPieSpec,
    bubble: BubbleSpec,
    pub wireframe: bool,
    pub band_colors: Vec<RgbColor>,
    scatter_has_lines: bool,
    scatter_has_markers: bool,
    pub(crate) d_lbls: DataLabelSpec,
}

pub(crate) struct ChartCtx<'a> {
    pub part_id: &'a PartId,
    pub drawing_id: NodeId,
    pub theme: &'a ThemeCatalog,
    pub measurer: Option<&'a dyn TextMeasurer>,
}

/// Resolves `<c:chart r:id="..."/>`, `<cx:chart r:id="..."/>`, or `<c16r2:chart r:id="..."/>`
/// relative to `part_id` and lowers it into bounded vector shapes.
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
    if root.namespace.as_str() == CX_NS || root.namespace.as_str().contains("chartex") {
        render_chart_ex_space(&ctx, root, bounds, &mut out);
    } else {
        render_chart_space(&ctx, root, bounds, &mut out);
    }
    Arc::from(out)
}

pub(crate) fn c_attr<'a>(el: &'a OoxmlElement, local: &str) -> Option<&'a str> {
    el.attributes
        .iter()
        .find(|a| a.local_name.as_ref() == local)
        .map(|a| a.value.as_ref())
}

pub(crate) fn child_val<'a>(parent: &'a OoxmlElement, child_name: &str) -> Option<&'a str> {
    let ch = find_child_local(parent, child_name)?;
    c_attr(ch, "val")
}

pub(crate) fn parse_bool_child(parent: &OoxmlElement, child_name: &str, default: bool) -> bool {
    match find_child_local(parent, child_name) {
        None => default,
        Some(el) => !matches!(c_attr(el, "val"), Some("0" | "false" | "off")),
    }
}

pub(crate) fn theme_series_color(theme: &ThemeCatalog, idx: usize) -> RgbColor {
    let token = ACCENT_TOKENS[idx % ACCENT_TOKENS.len()];
    theme
        .resolve_color(token)
        .unwrap_or(DEFAULT_PALETTE[idx % DEFAULT_PALETTE.len()])
}

pub(crate) fn shade_rgb(c: RgbColor, factor: f64) -> RgbColor {
    let clamp_ch = |v: f64| v.round().clamp(0.0, 255.0) as u8;
    if factor <= 1.0 {
        RgbColor::new(
            clamp_ch(f64::from(c.r) * factor),
            clamp_ch(f64::from(c.g) * factor),
            clamp_ch(f64::from(c.b) * factor),
        )
    } else {
        let t = (factor - 1.0).min(0.85);
        RgbColor::new(
            clamp_ch(f64::from(c.r) + (255.0 - f64::from(c.r)) * t),
            clamp_ch(f64::from(c.g) + (255.0 - f64::from(c.g)) * t),
            clamp_ch(f64::from(c.b) + (255.0 - f64::from(c.b)) * t),
        )
    }
}

pub(crate) fn make_box(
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

pub(crate) fn push_shape(out: &mut Vec<DiagramShapeBox>, shape: DiagramShapeBox) {
    if out.len() < MAX_CHART_SHAPES {
        out.push(shape);
    }
}

pub(crate) fn extract_rich_text(el: &OoxmlElement) -> String {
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

pub(crate) fn extract_element_plain_text(el: &OoxmlElement) -> String {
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
pub(crate) struct ChartTextStyle {
    pub size_pt: f32,
    pub bold: bool,
    pub color: RgbColor,
    pub align: char,
}

fn shape_text_run_oriented(
    ctx: &ChartCtx<'_>,
    text: &str,
    rect: Rect,
    style: ChartTextStyle,
    orientation: VerticalRunOrientation,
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
    let (x_pt, baseline_y_pt) = match orientation {
        VerticalRunOrientation::RotatedCcw90 => (
            rect.center().x + f64::from(style.size_pt) * 0.34,
            rect.center().y + 0.5 * width,
        ),
        VerticalRunOrientation::RotatedCw90 => (
            rect.center().x - f64::from(style.size_pt) * 0.34,
            rect.center().y - 0.5 * width,
        ),
        _ => (
            match style.align {
                'l' => rect.x0,
                'r' => rect.x1 - width,
                _ => rect.center().x - 0.5 * width,
            },
            rect.center().y + f64::from(style.size_pt) * 0.34,
        ),
    };
    for g in &shaped.glyphs {
        let (gx, gy) = match orientation {
            VerticalRunOrientation::RotatedCcw90 => (
                (x_pt + g.y_offset_pt) as f32,
                (baseline_y_pt - (pen_x + g.x_offset_pt)) as f32,
            ),
            VerticalRunOrientation::RotatedCw90 => (
                (x_pt - g.y_offset_pt) as f32,
                (baseline_y_pt + (pen_x + g.x_offset_pt)) as f32,
            ),
            _ => (
                (x_pt + pen_x + g.x_offset_pt) as f32,
                (baseline_y_pt + g.y_offset_pt) as f32,
            ),
        };
        glyphs.push(GlyphPositionSlot {
            glyph_id: g.glyph_id,
            cluster_utf16: 0,
            x_pt: gx,
            y_pt: gy,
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
        vertical_orientation: orientation,
        emphasis_mark: rocx_contracts::EmphasisMark::None,
        legacy_effects: LegacyTextEffects::default(),
    })
}

pub(crate) fn push_text_shape(
    out: &mut Vec<DiagramShapeBox>,
    ctx: &ChartCtx<'_>,
    text: &str,
    rect: Rect,
    style: ChartTextStyle,
) {
    if let Some(run) =
        shape_text_run_oriented(ctx, text, rect, style, VerticalRunOrientation::Horizontal)
    {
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

pub(crate) fn axis_tick_clearance(is_cat_ticks: bool) -> f64 {
    if is_cat_ticks { 42.0 } else { 32.0 }
}

pub(crate) fn axis_margin_width(is_cat_ticks: bool, has_title: bool) -> f64 {
    axis_tick_clearance(is_cat_ticks) + if has_title { 16.0 } else { 0.0 }
}

pub(crate) fn push_axis_title_shape(
    out: &mut Vec<DiagramShapeBox>,
    ctx: &ChartCtx<'_>,
    ax_pos: char,
    is_cat_ticks: bool,
    title: &str,
    plot_rect: Rect,
) {
    let tick_clear = axis_tick_clearance(is_cat_ticks);
    let (trect, orientation) = match ax_pos {
        'b' => (
            Rect::new(plot_rect.x0, plot_rect.y1 + 14.0, plot_rect.x1, plot_rect.y1 + 27.0),
            VerticalRunOrientation::Horizontal,
        ),
        't' => (
            Rect::new(plot_rect.x0, plot_rect.y0 - 27.0, plot_rect.x1, plot_rect.y0 - 14.0),
            VerticalRunOrientation::Horizontal,
        ),
        'r' => (
            Rect::new(
                plot_rect.x1 + tick_clear + 1.0,
                plot_rect.y0,
                plot_rect.x1 + tick_clear + 15.0,
                plot_rect.y1,
            ),
            VerticalRunOrientation::RotatedCw90,
        ),
        _ => (
            Rect::new(
                plot_rect.x0 - tick_clear - 15.0,
                plot_rect.y0,
                plot_rect.x0 - tick_clear - 1.0,
                plot_rect.y1,
            ),
            VerticalRunOrientation::RotatedCcw90,
        ),
    };
    let style = ChartTextStyle {
        size_pt: 8.5,
        bold: true,
        color: RgbColor::new(89, 89, 89),
        align: 'c',
    };
    if let Some(run) = shape_text_run_oriented(ctx, title, trect, style, orientation) {
        let mut bx = make_box(
            trect,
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

fn parse_title_text_from_container(parent: &OoxmlElement) -> Option<String> {
    let title = find_child_local(parent, "title")?;
    let tx = find_child_local(title, "tx")?;
    let txt = if let Some(rich) = find_child_local(tx, "rich") {
        extract_rich_text(rich)
    } else {
        parse_str_cache_points(tx).into_iter().next().unwrap_or_default()
    };
    (!txt.is_empty()).then_some(txt)
}

fn parse_axis_element(
    el: &OoxmlElement,
    part_id: &PartId,
    theme: &ThemeCatalog,
) -> ParsedAxis {
    let kind = if el.local_name.as_ref() == "valAx" {
        AxisKind::Val
    } else {
        AxisKind::Cat
    };
    let ax_id = child_val(el, "axId")
        .and_then(|s| s.parse::<u64>().ok())
        .unwrap_or(0);
    let ax_pos = match child_val(el, "axPos") {
        Some("l") => 'l',
        Some("r") => 'r',
        Some("t") => 't',
        Some("b") => 'b',
        _ if kind == AxisKind::Val => 'l',
        _ => 'b',
    };

    let mut style = AxisStyle {
        deleted: parse_bool_child(el, "delete", false),
        title: parse_title_text_from_container(el),
        major_unit: child_val(el, "majorUnit")
            .and_then(|s| s.parse::<f64>().ok())
            .filter(|v| v.is_finite() && *v > 0.0),
        minor_unit: child_val(el, "minorUnit")
            .and_then(|s| s.parse::<f64>().ok())
            .filter(|v| v.is_finite() && *v > 0.0),
        ..AxisStyle::default()
    };
    if let Some(sc) = find_child_local(el, "scaling") {
        style.explicit_min = child_val(sc, "min")
            .and_then(|s| s.parse::<f64>().ok())
            .filter(|v| v.is_finite());
        style.explicit_max = child_val(sc, "max")
            .and_then(|s| s.parse::<f64>().ok())
            .filter(|v| v.is_finite());
        style.reversed = child_val(sc, "orientation") == Some("maxMin");
        style.log_base = child_val(sc, "logBase")
            .and_then(|s| s.parse::<f64>().ok())
            .filter(|v| v.is_finite() && (2.0..=1000.0).contains(v));
    }
    if let Some(sp) = find_child_local(el, "spPr") {
        let (_, _, sc, sw, sd) = resolve_fill_and_stroke_full(sp, part_id, theme);
        style.line_color = sc;
        style.line_width_pt = sw;
        style.line_dash = sd;
    }
    if let Some(mg) = find_child_local(el, "majorGridlines") {
        style.has_gridlines = true;
        if let Some(sp) = find_child_local(mg, "spPr") {
            let (_, _, sc, sw, sd) = resolve_fill_and_stroke_full(sp, part_id, theme);
            if let Some(c) = sc {
                style.grid_color = c;
            }
            if sw > 0.0 {
                style.grid_width_pt = sw;
            }
            style.grid_dash = sd;
        }
    }
    if let Some(mg) = find_child_local(el, "minorGridlines") {
        style.has_minor_gridlines = true;
        if let Some(sp) = find_child_local(mg, "spPr") {
            let (_, _, sc, sw, sd) = resolve_fill_and_stroke_full(sp, part_id, theme);
            if let Some(c) = sc {
                style.minor_grid_color = c;
            }
            if sw > 0.0 {
                style.minor_grid_width_pt = sw;
            }
            style.minor_grid_dash = sd;
        }
    }
    ParsedAxis {
        ax_id,
        kind,
        ax_pos,
        style,
    }
}

fn parse_data_label_spec(el: &OoxmlElement) -> DataLabelSpec {
    let deleted = parse_bool_child(el, "delete", false);
    let separator = find_child_local(el, "separator").map(extract_element_plain_text);
    DataLabelSpec {
        show_val: parse_bool_child(el, "showVal", false),
        show_percent: parse_bool_child(el, "showPercent", false),
        show_cat_name: parse_bool_child(el, "showCatName", false),
        show_ser_name: parse_bool_child(el, "showSerName", false),
        show_leader_lines: parse_bool_child(el, "showLeaderLines", false),
        deleted,
        pos: child_val(el, "dLblPos").map(str::to_owned),
        separator,
    }
}

fn parse_error_bars(el: &OoxmlElement, part_id: &PartId, theme: &ThemeCatalog) -> ErrorBarsSpec {
    let err_dir_x = child_val(el, "errDir") == Some("x");
    let bar_type = child_val(el, "errBarType").unwrap_or("both");
    let show_plus = bar_type != "minus";
    let show_minus = bar_type != "plus";
    let val_type = match child_val(el, "errValType") {
        Some("percentage") => ErrorValType::Percentage,
        Some("stdDev") => ErrorValType::StdDev,
        Some("stdErr") => ErrorValType::StdErr,
        Some("cust") => ErrorValType::Custom,
        _ => ErrorValType::Fixed,
    };
    let no_end_cap = parse_bool_child(el, "noEndCap", false);
    let val = child_val(el, "val")
        .and_then(|s| s.parse::<f64>().ok())
        .filter(|v| v.is_finite())
        .unwrap_or(1.0);
    let plus = find_child_local(el, "plus")
        .map(parse_num_cache_points)
        .unwrap_or_default();
    let minus = find_child_local(el, "minus")
        .map(parse_num_cache_points)
        .unwrap_or_default();
    let (stroke_color, stroke_width_pt, stroke_dash) = if let Some(sp) = find_child_local(el, "spPr") {
        let (_, _, sc, sw, sd) = resolve_fill_and_stroke_full(sp, part_id, theme);
        (sc, sw, sd)
    } else {
        (None, 0.75, ShapeStrokeDash::Solid)
    };
    ErrorBarsSpec {
        err_dir_x,
        show_plus,
        show_minus,
        val_type,
        no_end_cap,
        val,
        plus,
        minus,
        stroke_color,
        stroke_width_pt,
        stroke_dash,
    }
}

fn parse_trendline(el: &OoxmlElement, part_id: &PartId, theme: &ThemeCatalog) -> TrendlineSpec {
    let kind = match child_val(el, "trendlineType") {
        Some("exp") => TrendKind::Exponential,
        Some("log") => TrendKind::Logarithmic,
        Some("poly") => {
            let ord = child_val(el, "order")
                .and_then(|s| s.parse::<usize>().ok())
                .unwrap_or(2)
                .clamp(2, 6);
            TrendKind::Polynomial(ord)
        }
        Some("power") => TrendKind::Power,
        Some("movingAvg") => {
            let period = child_val(el, "period")
                .and_then(|s| s.parse::<usize>().ok())
                .unwrap_or(2)
                .clamp(2, 64);
            TrendKind::MovingAvg(period)
        }
        _ => TrendKind::Linear,
    };
    let forward = child_val(el, "forward")
        .and_then(|s| s.parse::<f64>().ok())
        .filter(|v| v.is_finite() && *v >= 0.0)
        .unwrap_or(0.0);
    let backward = child_val(el, "backward")
        .and_then(|s| s.parse::<f64>().ok())
        .filter(|v| v.is_finite() && *v >= 0.0)
        .unwrap_or(0.0);
    let intercept = child_val(el, "intercept")
        .and_then(|s| s.parse::<f64>().ok())
        .filter(|v| v.is_finite());
    let (stroke_color, stroke_width_pt, stroke_dash) = if let Some(sp) = find_child_local(el, "spPr") {
        let (_, _, sc, sw, sd) = resolve_fill_and_stroke_full(sp, part_id, theme);
        (sc, sw, sd)
    } else {
        (None, 1.25, ShapeStrokeDash::Dash)
    };
    TrendlineSpec {
        kind,
        forward,
        backward,
        intercept,
        disp_r_sqr: parse_bool_child(el, "dispRSqr", false),
        disp_eq: parse_bool_child(el, "dispEq", false),
        stroke_color,
        stroke_width_pt,
        stroke_dash,
    }
}

struct PlotSeriesContext<'a> {
    kind: ChartKind,
    part_id: &'a PartId,
    theme: &'a ThemeCatalog,
    default_markers: bool,
    default_lines: bool,
}

fn parse_series_marker(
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

fn parse_series(ser: &OoxmlElement, ser_idx: usize, pctx: &PlotSeriesContext<'_>) -> ParsedSeries {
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
    let is_line_like = matches!(pctx.kind, ChartKind::Line | ChartKind::Scatter | ChartKind::Radar);
    let is_pie_like = matches!(
        pctx.kind,
        ChartKind::Pie | ChartKind::Pie3D | ChartKind::Doughnut | ChartKind::OfPie
    );
    let mut style = SeriesStyle {
        fill_color: if is_line_like { None } else { Some(default_col) },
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
                    if let Some(sym) = find_child_local(ce, "marker").and_then(|m| child_val(m, "symbol")) {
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
                        && let Some(p_idx) = child_val(dl, "idx").and_then(|s| s.parse::<usize>().ok())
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

fn build_axis_scale(min_v: f64, max_v: f64, ax: &AxisStyle) -> AxisScale {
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

fn parse_chart_title_text(chart_el: &OoxmlElement, first_ser_name: Option<&str>) -> Option<String> {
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

fn parse_view_3d(chart_el: &OoxmlElement) -> View3DSpec {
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

fn parse_single_plot(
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

fn parse_of_pie_spec(ce: &OoxmlElement, ctx: &ChartCtx<'_>) -> OfPieSpec {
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
            if let Some(pt) = c.as_element().filter(|e| e.local_name.as_ref() == "secondPiePt")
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

fn parse_band_fmts(ce: &OoxmlElement, theme: &ThemeCatalog) -> Vec<RgbColor> {
    let mut out = Vec::new();
    let Some(bf) = find_child_local(ce, "bandFmts") else {
        return out;
    };
    for c in &bf.children {
        if let Some(fmt) = c.as_element().filter(|e| e.local_name.as_ref() == "bandFmt")
            && let Some(sp) = find_child_local(fmt, "spPr")
            && let Some(sf) = find_child_local(sp, "solidFill")
            && let Some(col) = resolve_drawingml_color(sf, theme)
        {
            out.push(col);
        }
    }
    out
}

struct ParsedPlotArea {
    plots: Vec<ParsedPlot>,
    axes: Vec<ParsedAxis>,
}

fn parse_plot_area_all(ctx: &ChartCtx<'_>, plot_area: &OoxmlElement) -> Option<ParsedPlotArea> {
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

fn link_plot_axes(plot: &mut ParsedPlot, axes: &[ParsedAxis]) {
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
        plot.x_ax_idx = axes.iter().position(|a| a.kind == AxisKind::Cat).or(Some(0));
    }
    if plot.y_ax_idx.is_none() {
        plot.y_ax_idx = axes
            .iter()
            .position(|a| a.kind == AxisKind::Val)
            .or_else(|| (axes.len() > 1).then_some(1));
    }
}

fn render_chart_space(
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
    let legend_pos = legend_el.and_then(|l| child_val(l, "legendPos")).unwrap_or("b");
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
            make_box(
                plot_rect,
                None,
                None,
                None,
                Some(p_stroke),
                p_sw,
                p_dash,
            ),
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

fn emit_chart_space_bg(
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
        make_box(bounds, None, cs_fill, cs_shape_fill, cs_stroke, cs_stroke_w, cs_dash),
    );
}

fn reserve_legend_rect(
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

fn reserve_axis_margins(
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

fn compute_axis_scales(pa: &ParsedPlotArea) -> Vec<AxisScale> {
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

fn render_all_plots(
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
        let cat_ax = plot
            .x_ax_idx
            .and_then(|i| pa.axes.get(i))
            .map(|a| &a.style);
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
            ChartKind::Line3D => render_line_3d(ctx, plot, view_3d, y_scale, cat_style, plot_rect, out),
            ChartKind::Area => render_areas(ctx, plot, y_scale, cat_style, plot_rect, out),
            ChartKind::Area3D => render_area_3d(ctx, plot, view_3d, y_scale, cat_style, plot_rect, out),
            ChartKind::Scatter => render_scatter(ctx, plot, x_scale, y_scale, plot_rect, out),
            ChartKind::Bubble => render_bubble(ctx, plot, x_scale, y_scale, plot_rect, out),
            ChartKind::Surface | ChartKind::Surface3D => {
                render_surface_chart(plot, view_3d, y_scale, plot_rect, out);
            }
        }
    }
}

fn render_axes_and_gridlines(
    ctx: &ChartCtx<'_>,
    pa: &ParsedPlotArea,
    scales: &[AxisScale],
    suppress_gridlines: bool,
    plot_rect: Rect,
    out: &mut Vec<DiagramShapeBox>,
) {
    // Determine shared category labels from the first category-based plot.
    let cat_plot = pa.plots.iter().find(|p| !p.kind.is_xy() && p.kind.uses_axes());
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
            || pa.plots.iter().any(|p| p.kind.is_xy() && p.x_ax_idx == Some(ax_idx));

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

fn emit_numeric_axis_ticks_and_grids(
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
                    Rect::new(pos - 18.0, plot_rect.y1 + 2.0, pos + 18.0, plot_rect.y1 + 14.0),
                    'c',
                ),
                't' => (
                    Rect::new(pos - 18.0, plot_rect.y0 - 14.0, pos + 18.0, plot_rect.y0 - 2.0),
                    'c',
                ),
                'r' => (
                    Rect::new(plot_rect.x1 + 3.0, pos - 6.0, plot_rect.x1 + 30.0, pos + 6.0),
                    'l',
                ),
                _ => (
                    Rect::new(plot_rect.x0 - 30.0, pos - 6.0, plot_rect.x0 - 3.0, pos + 6.0),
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

fn emit_minor_gridlines(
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

fn emit_category_axis_ticks(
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
        let vis_i = if ax.style.reversed { n - 1 - raw_i } else { raw_i };
        let (lrect, align) = match ax.ax_pos {
            't' => {
                let cx = plot_rect.x0 + (vis_i as f64 + 0.5) * band;
                (
                    Rect::new(cx - band * 0.5, plot_rect.y0 - 14.0, cx + band * 0.5, plot_rect.y0 - 2.0),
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
                    Rect::new(cx - band * 0.5, plot_rect.y1 + 2.0, cx + band * 0.5, plot_rect.y1 + 14.0),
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

fn emit_axis_line_and_title(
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

fn render_bars(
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
    let stacked = matches!(plot.grouping, BarGrouping::Stacked | BarGrouping::PercentStacked);
    let band = if is_horz {
        plot_rect.height() / n_pts as f64
    } else {
        plot_rect.width() / n_pts as f64
    };
    let mut series_anchors: Vec<Vec<(f64, f64, Point)>> = vec![Vec::new(); n_ser];
    let mut err_scales: Vec<Vec<f64>> = vec![Vec::new(); n_ser];

    for raw_i in 0..n_pts {
        let vis_i = if cat_ax.reversed { n_pts - 1 - raw_i } else { raw_i };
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
            let fill = ser.point_fills.get(&raw_i).copied().or(ser.style.fill_color);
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

fn render_lines(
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
    let is_stacked = matches!(plot.grouping, BarGrouping::Stacked | BarGrouping::PercentStacked);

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
            let sym = ser.point_markers.get(&i).copied().unwrap_or(ser.marker_symbol);
            let m_fill = ser.point_fills.get(&i).copied().or(ser.marker_fill).unwrap_or(col);
            emit_marker_shape(pt, sym, ser.marker_size_pt * 0.5, m_fill, ser.marker_stroke, out);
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

fn render_areas(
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
    let is_stacked = matches!(plot.grouping, BarGrouping::Stacked | BarGrouping::PercentStacked);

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
            path.line_to(Point::new(center.x + r_out * a.cos(), center.y + r_out * a.sin()));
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
        path.line_to(Point::new(center.x + r_in * a.cos(), center.y + r_in * a.sin()));
    }
    path.close_path();
    path
}

fn render_pie_chart(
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
        let sc = Point::new(c.x + r * exp_frac * 0.45 * mid.cos(), c.y + r * exp_frac * 0.45 * mid.sin());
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

fn render_doughnut_chart(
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

fn partition_of_pie_indices(values: &[f64], spec: &OfPieSpec) -> (Vec<usize>, Vec<usize>) {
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

fn render_of_pie_chart(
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
    let c1 = Point::new(plot_rect.x0 + plot_rect.width() * 0.31, plot_rect.center().y);
    let c2 = Point::new(plot_rect.x0 + plot_rect.width() * 0.76, plot_rect.center().y);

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
                        anchor: Point::new(c2.x + r2 * 0.58 * mid.cos(), c2.y + r2 * 0.58 * mid.sin()),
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

fn render_radar_chart(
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
            let sym = if plot.radar_style == RadarStyle::Marker && ser.marker_symbol == MarkerSymbol::None {
                MarkerSymbol::Circle
            } else {
                ser.point_markers.get(&i).copied().unwrap_or(ser.marker_symbol)
            };
            let m_fill = ser.point_fills.get(&i).copied().or(ser.marker_fill).unwrap_or(col);
            emit_marker_shape(pt, sym, ser.marker_size_pt * 0.5, m_fill, ser.marker_stroke, out);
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

fn render_scatter(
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
                ser.point_markers.get(&i).copied().unwrap_or(ser.marker_symbol)
            };
            let m_fill = ser.point_fills.get(&i).copied().or(ser.marker_fill).unwrap_or(col);
            emit_marker_shape(pt, sym, ser.marker_size_pt * 0.55, m_fill, ser.marker_stroke, out);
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

fn render_bubble(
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
    let max_r = (plot_rect.width().min(plot_rect.height()) * 0.14 * (plot.bubble.scale_pct / 100.0))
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
