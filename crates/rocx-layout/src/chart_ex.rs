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

mod waterfall;
pub(crate) use self::waterfall::render_chart_ex_space;
use self::waterfall::{build_hierarchy, draw_cartesian_frame};

mod box_whisker;
use self::box_whisker::{
    insert_hier_path, render_box_whisker, render_funnel, render_histogram, render_sunburst,
    render_treemap,
};

struct HierNode {
    label: String,
    value: f64,
    children: Vec<HierNode>,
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
