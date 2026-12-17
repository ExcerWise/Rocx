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
            Self::Bar3DCol
                | Self::Bar3DHorz
                | Self::Line3D
                | Self::Area3D
                | Self::Pie3D
                | Self::Surface3D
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

mod shape_text_oriented;
pub(crate) use self::shape_text_oriented::{
    axis_margin_width, c_attr, child_val, extract_element_plain_text, extract_rich_text, make_box,
    parse_bool_child, push_axis_title_shape, push_shape, push_text_shape,
    resolve_chart_diagram_shapes, shade_rgb, theme_series_color,
};
use self::shape_text_oriented::{
    parse_axis_element, parse_data_label_spec, parse_error_bars, parse_num_cache_points,
    parse_str_cache_points, parse_title_text_from_container, parse_trendline,
};

mod series;
use self::series::{build_axis_scale, render_chart_space};
pub(crate) use self::series::{format_tick_num, nice_axis_bounds};

mod marker_shape;
pub(crate) use self::marker_shape::{compute_value_domain, emit_marker_shape};
use self::marker_shape::{render_all_plots, reserve_axis_margins, reserve_legend_rect};

mod bars;
pub(crate) use self::bars::annular_wedge_path;
use self::bars::{
    render_areas, render_bars, render_doughnut_chart, render_lines, render_pie_chart,
};

mod pie_chart;
pub(crate) use self::pie_chart::render_legend_items;
use self::pie_chart::{render_bubble, render_of_pie_chart, render_radar_chart, render_scatter};

#[derive(Clone, Copy)]
pub(crate) struct ChartTextStyle {
    pub size_pt: f32,
    pub bold: bool,
    pub color: RgbColor,
    pub align: char,
}

struct PlotSeriesContext<'a> {
    kind: ChartKind,
    part_id: &'a PartId,
    theme: &'a ThemeCatalog,
    default_markers: bool,
    default_lines: bool,
}

struct ParsedPlotArea {
    plots: Vec<ParsedPlot>,
    axes: Vec<ParsedAxis>,
}
