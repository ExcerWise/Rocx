//! Structured undoable DrawingML chart (`word/charts/chart*.xml`) inspection and editing ops.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use rocx_contracts::{NodeId, PartId};
use serde::{Deserialize, Serialize};

use crate::errors::StoreRejection;
use crate::mce::{MAX_MCE_DEPTH, MceContext, MceScope};
use crate::namespaces::{CHART_NS, CX_NS, PrefixTag, XmlNamespace};
use crate::opc::TargetMode;
use crate::opc_names::{part_name_key, rels_part_for, resolve_internal_target};
use crate::ops::drawing::{a_elem, map_store_err, push_unique_part, unprefixed_attr};
use crate::ops::{
    AppliedOpSummary, ImpactClass, TreeDocOp, ancestor_sdt_lock, ensure_ns_bindings_if_absent,
    find_element_indexed, has_revision_ancestor, subtree_has_revision_markup,
    validate_non_empty_xml,
};
use crate::package::OoxmlPackage;
use crate::package_edit::{ensure_part, remove_empty_rels_part, remove_part, remove_relationship};
use crate::tree::{
    ElementMeta, NodeIdAllocator, NodeKind, OoxmlAttribute, OoxmlElement, OoxmlNode, OoxmlPart,
    OoxmlText, PartIndex,
};
use crate::xml_util::is_valid_xml_text;

const MAX_CHART_SERIES: usize = 64;
const MAX_CHART_POINTS: usize = 1024;
const MAX_CHART_SCAN_DEPTH: usize = 64;

/// Supported DrawingML chart plot kinds for `SetChartType` and chart inspection.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ChartPlotKind {
    /// Horizontal bar chart (`<c:barChart><c:barDir val="bar"/>`).
    Bar,
    /// Vertical column chart (`<c:barChart><c:barDir val="col"/>`).
    Col,
    /// Line chart (`<c:lineChart>`).
    Line,
    /// Area chart (`<c:areaChart>`).
    Area,
    /// Pie chart (`<c:pieChart>`).
    Pie,
    /// Doughnut chart (`<c:doughnutChart>`).
    Doughnut,
    /// Radar chart (`<c:radarChart>`).
    Radar,
    /// XY scatter chart (`<c:scatterChart>`).
    Scatter,
    /// Bubble chart (`<c:bubbleChart>`).
    Bubble,
    /// Pie-of-pie / bar-of-pie chart (`<c:ofPieChart>`).
    OfPie,
}

impl ChartPlotKind {
    /// Parses a chart plot kind identifier string (`"bar"`, `"col"`, `"line"`, ...).
    #[must_use]
    pub fn from_id_str(raw: &str) -> Option<Self> {
        match raw {
            "bar" => Some(Self::Bar),
            "col" | "column" => Some(Self::Col),
            "line" => Some(Self::Line),
            "area" => Some(Self::Area),
            "pie" => Some(Self::Pie),
            "doughnut" => Some(Self::Doughnut),
            "radar" => Some(Self::Radar),
            "scatter" => Some(Self::Scatter),
            "bubble" => Some(Self::Bubble),
            "ofPie" | "ofpie" => Some(Self::OfPie),
            _ => None,
        }
    }

    /// Returns the canonical identifier string for this plot kind.
    #[must_use]
    pub const fn as_id_str(self) -> &'static str {
        match self {
            Self::Bar => "bar",
            Self::Col => "col",
            Self::Line => "line",
            Self::Area => "area",
            Self::Pie => "pie",
            Self::Doughnut => "doughnut",
            Self::Radar => "radar",
            Self::Scatter => "scatter",
            Self::Bubble => "bubble",
            Self::OfPie => "ofPie",
        }
    }

    const fn uses_axes(self) -> bool {
        !matches!(self, Self::Pie | Self::Doughnut | Self::OfPie)
    }

    const fn uses_xy_values(self) -> bool {
        matches!(self, Self::Scatter | Self::Bubble)
    }

    const fn xml_local_name(self) -> &'static str {
        match self {
            Self::Bar | Self::Col => "barChart",
            Self::Line => "lineChart",
            Self::Area => "areaChart",
            Self::Pie => "pieChart",
            Self::Doughnut => "doughnutChart",
            Self::Radar => "radarChart",
            Self::Scatter => "scatterChart",
            Self::Bubble => "bubbleChart",
            Self::OfPie => "ofPieChart",
        }
    }
}

/// OOXML `<c:legendPos>` position token.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ChartLegendPos {
    /// Bottom (`"b"`).
    Bottom,
    /// Top (`"t"`).
    Top,
    /// Left (`"l"`).
    Left,
    /// Right (`"r"`).
    Right,
    /// Top-right (`"tr"`).
    TopRight,
}

impl ChartLegendPos {
    /// Parses an OOXML legend position token (`"b"`, `"t"`, `"l"`, `"r"`, `"tr"`).
    #[must_use]
    pub fn from_id_str(raw: &str) -> Option<Self> {
        match raw {
            "b" | "bottom" => Some(Self::Bottom),
            "t" | "top" => Some(Self::Top),
            "l" | "left" => Some(Self::Left),
            "r" | "right" => Some(Self::Right),
            "tr" | "topRight" => Some(Self::TopRight),
            _ => None,
        }
    }

    /// Returns the OOXML `c:legendPos/@val` string.
    #[must_use]
    pub const fn as_c_str(self) -> &'static str {
        match self {
            Self::Bottom => "b",
            Self::Top => "t",
            Self::Left => "l",
            Self::Right => "r",
            Self::TopRight => "tr",
        }
    }
}

/// Target axis selector for `SetChartAxisBounds`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ChartAxisTarget {
    /// Primary value axis (`valAx`, or Y axis on scatter/bubble).
    PrimaryValue,
    /// Secondary value axis (second `valAx`, or right-hand `valAx`).
    SecondaryValue,
    /// Primary category/date/X axis.
    PrimaryCategory,
    /// Secondary category/date/X axis.
    SecondaryCategory,
    /// Explicit axis matching `<c:axId val="..."/>`.
    ByAxId(u64),
}

/// Partial update payload for `TreeDocOp::UpdateChartSeries`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ChartSeriesUpdate {
    /// Zero-based index of the target `<c:ser>` across `<c:plotArea>` plots.
    pub series_index: usize,
    /// Optional replacement series display name (`<c:tx>`).
    pub name: Option<String>,
    /// Optional replacement category labels (`<c:cat>`).
    pub categories: Option<Vec<String>>,
    /// Optional replacement Y/value points (`<c:val>` or `<c:yVal>`).
    pub values: Option<Vec<f64>>,
    /// Optional replacement X numeric points (`<c:xVal>`).
    pub x_values: Option<Vec<f64>>,
    /// Optional replacement bubble size points (`<c:bubbleSize>`).
    pub bubble_sizes: Option<Vec<f64>>,
}

/// Partial update payload for `TreeDocOp::SetChartAxisBounds`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ChartAxisBoundsUpdate {
    /// Target axis inside `<c:plotArea>`.
    pub target: ChartAxisTarget,
    /// `None` preserves `min`; `Some(None)` clears (auto); `Some(Some(v))` sets `<c:min val="v"/>`.
    pub min: Option<Option<f64>>,
    /// `None` preserves `max`; `Some(None)` clears (auto); `Some(Some(v))` sets `<c:max val="v"/>`.
    pub max: Option<Option<f64>>,
    /// `None` preserves orientation; `Some(true)` sets `"maxMin"`; `Some(false)` sets `"minMax"`.
    pub reversed: Option<bool>,
    /// `None` preserves `logBase`; `Some(None)` clears; `Some(Some(b))` sets `<c:logBase val="b"/>` (`2..=1000`).
    pub log_base: Option<Option<f64>>,
    /// `None` preserves axis `<c:title>`; `Some(None)` clears; `Some(Some(t))` sets `<c:title>`.
    pub title: Option<Option<String>>,
}

/// Snapshot of one series extracted from a chart part.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ChartSeriesSummary {
    /// Series display name.
    pub name: String,
    /// Category string points (when present).
    pub categories: Vec<String>,
    /// Numeric value / Y points.
    pub values: Vec<f64>,
    /// Numeric X points (for scatter/bubble).
    pub x_values: Vec<f64>,
    /// Bubble size points (for bubble charts).
    pub bubble_sizes: Vec<f64>,
}

/// Snapshot of one axis extracted from a chart part.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ChartAxisSummary {
    /// Axis identifier (`<c:axId>`).
    pub ax_id: u64,
    /// Axis XML element local name (`catAx`, `valAx`, `dateAx`, `serAx`).
    pub kind: String,
    /// Optional `<c:axPos val="..."/>`.
    pub pos: Option<String>,
    /// Optional explicit minimum (`<c:scaling><c:min>`).
    pub min: Option<f64>,
    /// Optional explicit maximum (`<c:scaling><c:max>`).
    pub max: Option<f64>,
    /// Whether `<c:orientation val="maxMin"/>` is set.
    pub reversed: bool,
    /// Optional logarithmic base (`<c:logBase>`).
    pub log_base: Option<f64>,
    /// Optional axis title plain text.
    pub title: Option<String>,
}

/// Read-only structured summary returned by `read_chart_summary` and `chart.inspect`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ChartSummary {
    /// Resolved OPC chart part (`word/charts/chart*.xml` or `word/charts/chartEx*.xml`).
    pub chart_part_id: PartId,
    /// `true` when the chart uses Office 2014+ ChartEx (`cx:chartSpace`).
    pub is_chart_ex: bool,
    /// Primary plot kind (for DrawingML `c:chartSpace`).
    pub plot_kind: Option<ChartPlotKind>,
    /// Chart title plain text, if present.
    pub title: Option<String>,
    /// Whether `<c:legend>` (or `<cx:legend>`) is present.
    pub legend_visible: bool,
    /// Legend position, if visible.
    pub legend_pos: Option<ChartLegendPos>,
    /// Whether `<c:externalData>` is currently attached.
    pub has_external_data: bool,
    /// Parsed series summaries.
    pub series: Vec<ChartSeriesSummary>,
    /// Parsed axis summaries.
    pub axes: Vec<ChartAxisSummary>,
}

struct ChartXmlBuilder {
    prefix: Option<Arc<str>>,
    chart_ns: XmlNamespace,
}

impl ChartXmlBuilder {
    fn for_root(root: &OoxmlElement) -> Self {
        let bindings = root.namespace_bindings();
        let prefix = if let Some(b) = bindings.iter().find(|b| b.namespace.as_str() == CHART_NS) {
            if b.prefix.is_empty() {
                None
            } else {
                Some(Arc::from(b.prefix.as_str()))
            }
        } else {
            Some(Arc::from("c"))
        };
        Self {
            prefix,
            chart_ns: XmlNamespace::from_uri(CHART_NS),
        }
    }

    fn elem(
        &self,
        alloc: &mut NodeIdAllocator,
        local_name: &str,
        attributes: Vec<OoxmlAttribute>,
        children: Vec<OoxmlNode>,
    ) -> Arc<OoxmlElement> {
        let (prefix_tag, custom_prefix) = match &self.prefix {
            Some(p) => (PrefixTag::Custom, Some(Arc::clone(p))),
            None => (PrefixTag::None, None),
        };
        Arc::new(OoxmlElement {
            id: alloc.alloc(),
            kind: NodeKind::Generic,
            prefix_tag,
            namespace: self.chart_ns.clone(),
            local_name: Arc::from(local_name),
            meta: ElementMeta::from_parts(custom_prefix, Arc::from([])),
            attributes: attributes.into_boxed_slice(),
            children: children.into_boxed_slice(),
        })
    }

    fn val_elem(&self, alloc: &mut NodeIdAllocator, local: &str, val: &str) -> Arc<OoxmlElement> {
        self.elem(alloc, local, vec![unprefixed_attr("val", val)], Vec::new())
    }

    fn text_elem(&self, alloc: &mut NodeIdAllocator, local: &str, text: &str) -> Arc<OoxmlElement> {
        let leaf = Arc::new(OoxmlText {
            id: alloc.alloc(),
            value: text.into(),
        });
        self.elem(alloc, local, Vec::new(), vec![OoxmlNode::Text(leaf)])
    }
}

mod chart_op;
pub(crate) use self::chart_op::apply_chart_op;
pub use self::chart_op::read_chart_summary;
use self::chart_op::{
    attr_local, build_str_cache_children, child_val_str, find_child_local, format_chart_num,
    is_plot_element_name, read_num_points, read_str_points, update_num_data_container,
    update_str_data_container, validate_num_vec, validate_series_update,
};

mod convert_series_target;
use self::convert_series_target::{
    apply_set_chart_legend, apply_set_chart_title, apply_set_chart_type, apply_update_chart_series,
    axis_id_of, build_default_axis, build_title_element, detach_external_data_rel,
    is_axis_element_name, remove_children_named, replace_or_insert_child, upsert_ser_child,
};

mod axis;
use self::axis::{apply_set_chart_axis_bounds, splice_plot_and_axes, sync_axes_for_target_kind};

struct ExtractedFirstPlot {
    converted_series: Vec<OoxmlNode>,
    first_ax_ids: Vec<u64>,
    other_plot_ax_ids: BTreeSet<u64>,
    other_nodes: Vec<OoxmlNode>,
}

#[cfg(test)]
mod tests;
