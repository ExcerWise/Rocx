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
use crate::ops::drawing::{
    a_elem, map_store_err, push_unique_part, unprefixed_attr,
};
use crate::ops::{
    AppliedOpSummary, ImpactClass, TreeDocOp, ancestor_sdt_lock, ensure_ns_bindings_if_absent,
    find_element_indexed, has_revision_ancestor, subtree_has_revision_markup, validate_non_empty_xml,
};
use crate::package::OoxmlPackage;
use crate::package_edit::{
    ensure_part, remove_empty_rels_part, remove_part, remove_relationship,
};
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

    fn text_elem(
        &self,
        alloc: &mut NodeIdAllocator,
        local: &str,
        text: &str,
    ) -> Arc<OoxmlElement> {
        let leaf = Arc::new(OoxmlText {
            id: alloc.alloc(),
            value: text.into(),
        });
        self.elem(alloc, local, Vec::new(), vec![OoxmlNode::Text(leaf)])
    }
}

fn find_child_local<'a>(el: &'a OoxmlElement, local: &str) -> Option<&'a Arc<OoxmlElement>> {
    el.children
        .iter()
        .find_map(|c| c.as_element().filter(|e| e.local_name.as_ref() == local))
}

fn attr_local<'a>(el: &'a OoxmlElement, local: &str) -> Option<&'a str> {
    el.attributes
        .iter()
        .find(|a| a.local_name.as_ref() == local)
        .map(|a| a.value.as_ref())
}

fn child_val_str<'a>(parent: &'a OoxmlElement, child_name: &str) -> Option<&'a str> {
    find_child_local(parent, child_name).and_then(|c| attr_local(c, "val"))
}

fn extract_plain_text(el: &OoxmlElement) -> String {
    let mut buf = String::new();
    collect_text_bounded(el, 0, &mut buf);
    buf.trim().to_owned()
}

fn collect_text_bounded(el: &OoxmlElement, depth: usize, buf: &mut String) {
    if depth >= MAX_CHART_SCAN_DEPTH {
        return;
    }
    for c in &el.children {
        match c {
            OoxmlNode::Text(t) => buf.push_str(t.value.as_ref()),
            OoxmlNode::Element(ce) => collect_text_bounded(ce, depth + 1, buf),
        }
    }
}

fn extract_rich_title(el: &OoxmlElement) -> String {
    let mut parts = Vec::new();
    collect_rich_paragraphs(el, 0, &mut parts);
    parts.join(" ").trim().to_owned()
}

fn collect_rich_paragraphs(el: &OoxmlElement, depth: usize, out: &mut Vec<String>) {
    if depth >= MAX_CHART_SCAN_DEPTH {
        return;
    }
    if el.local_name.as_ref() == "p" {
        let mut t = String::new();
        collect_dml_t(el, 0, &mut t);
        let trimmed = t.trim();
        if !trimmed.is_empty() {
            out.push(trimmed.to_owned());
        }
        return;
    }
    for c in &el.children {
        if let Some(ce) = c.as_element() {
            collect_rich_paragraphs(ce, depth + 1, out);
        }
    }
}

fn collect_dml_t(el: &OoxmlElement, depth: usize, buf: &mut String) {
    if depth >= MAX_CHART_SCAN_DEPTH {
        return;
    }
    for c in &el.children {
        match c {
            OoxmlNode::Text(t) if el.local_name.as_ref() == "t" => buf.push_str(t.value.as_ref()),
            OoxmlNode::Element(ce) => collect_dml_t(ce, depth + 1, buf),
            OoxmlNode::Text(_) => {}
        }
    }
}

/// Finds the active `<c:chart>`, `<cx:chart>`, or `<c16r2:chart>` element inside `drawing`
/// while evaluating `<mc:AlternateContent>` with [`MceContext::standard`].
#[must_use]
pub(crate) fn find_chart_element_in_drawing<'a>(
    part: &'a OoxmlPart,
    drawing: &'a OoxmlElement,
) -> Option<&'a OoxmlElement> {
    let mce = MceContext::standard();
    let scope = MceScope::from_part_and_container(Some(part), drawing);
    let mut stack: Vec<(&OoxmlElement, MceScope, usize)> = vec![(drawing, scope, 0)];
    let mut visited = 0usize;
    while let Some((elem, cur_scope, depth)) = stack.pop() {
        visited += 1;
        if visited > 4096 || depth > MAX_CHART_SCAN_DEPTH {
            break;
        }
        if elem.local_name.as_ref() == "chart" {
            return Some(elem);
        }
        let logical = mce.logical_children(&elem.children, &cur_scope, depth, MAX_MCE_DEPTH);
        let mut children = Vec::new();
        for item in logical.iter(&cur_scope) {
            if let Some(ce) = item.node.as_element() {
                let next_scope = item.scope.push_element(ce).into_owned();
                children.push((ce.as_ref(), next_scope, depth + 1));
            }
        }
        for child in children.into_iter().rev() {
            stack.push(child);
        }
    }
    None
}

fn chart_rel_id(chart_el: &OoxmlElement) -> Option<&str> {
    chart_el
        .attributes
        .iter()
        .find(|a| {
            a.local_name.as_ref() == "id"
                && (a.namespace == XmlNamespace::Rels || a.namespace == XmlNamespace::None)
        })
        .or_else(|| chart_el.attributes.iter().find(|a| a.local_name.as_ref() == "id"))
        .map(|a| a.value.as_ref())
}

fn resolve_chart_part_id(
    pkg: &OoxmlPackage,
    story_part: &OoxmlPart,
    drawing: &OoxmlElement,
) -> Result<PartId, StoreRejection> {
    let chart_el = find_chart_element_in_drawing(story_part, drawing).ok_or_else(|| {
        StoreRejection::InvalidOperation("selected drawing does not contain a chart".to_owned())
    })?;
    let rel_id = chart_rel_id(chart_el).ok_or_else(|| {
        StoreRejection::InvalidOperation("chart element is missing relationship r:id".to_owned())
    })?;
    let rel = pkg
        .relationships()
        .find_by_id(Some(&story_part.part_id), rel_id)
        .ok_or_else(|| {
            StoreRejection::InvalidOperation(format!(
                "missing chart relationship `{rel_id}` on `{}`",
                story_part.part_id.as_str()
            ))
        })?;
    if rel.target_mode != TargetMode::Internal {
        return Err(StoreRejection::InvalidOperation(
            "chart relationship must target an internal part".to_owned(),
        ));
    }
    let target = rel
        .resolved_target
        .clone()
        .or_else(|| resolve_internal_target(Some(&story_part.part_id), &rel.raw_target).ok())
        .ok_or_else(|| {
            StoreRejection::InvalidOperation("unresolved chart part target".to_owned())
        })?;
    if pkg.part(&target).is_none() {
        return Err(StoreRejection::InvalidOperation(format!(
            "chart part `{}` is missing from package",
            target.as_str()
        )));
    }
    Ok(target)
}

fn is_chart_ex_root(root: &OoxmlElement) -> bool {
    root.namespace.as_str() == CX_NS || root.namespace.as_str().contains("chartex")
}

fn is_plot_element_name(name: &str) -> bool {
    matches!(
        name,
        "barChart"
            | "bar3DChart"
            | "lineChart"
            | "line3DChart"
            | "areaChart"
            | "area3DChart"
            | "pieChart"
            | "pie3DChart"
            | "doughnutChart"
            | "ofPieChart"
            | "radarChart"
            | "scatterChart"
            | "bubbleChart"
            | "surfaceChart"
            | "surface3DChart"
            | "stockChart"
    )
}

fn detect_plot_kind(plot_el: &OoxmlElement) -> Option<ChartPlotKind> {
    match plot_el.local_name.as_ref() {
        "barChart" | "bar3DChart" => {
            if child_val_str(plot_el, "barDir") == Some("bar") {
                Some(ChartPlotKind::Bar)
            } else {
                Some(ChartPlotKind::Col)
            }
        }
        "lineChart" | "line3DChart" | "stockChart" => Some(ChartPlotKind::Line),
        "areaChart" | "area3DChart" => Some(ChartPlotKind::Area),
        "pieChart" | "pie3DChart" => Some(ChartPlotKind::Pie),
        "doughnutChart" => Some(ChartPlotKind::Doughnut),
        "radarChart" => Some(ChartPlotKind::Radar),
        "scatterChart" => Some(ChartPlotKind::Scatter),
        "bubbleChart" => Some(ChartPlotKind::Bubble),
        "ofPieChart" => Some(ChartPlotKind::OfPie),
        _ => None,
    }
}

fn read_str_points(container: &OoxmlElement) -> Vec<String> {
    let cache = find_child_local(container, "strRef")
        .and_then(|r| find_child_local(r, "strCache"))
        .or_else(|| find_child_local(container, "strLit"));
    let Some(cache_el) = cache else {
        return Vec::new();
    };
    let mut map = BTreeMap::new();
    for c in &cache_el.children {
        let Some(pt) = c.as_element() else {
            continue;
        };
        if pt.local_name.as_ref() != "pt" {
            continue;
        }
        let Some(idx) = attr_local(pt, "idx").and_then(|s| s.parse::<usize>().ok()) else {
            continue;
        };
        if idx >= MAX_CHART_POINTS {
            continue;
        }
        let val = find_child_local(pt, "v")
            .map(|v| extract_plain_text(v))
            .unwrap_or_default();
        map.insert(idx, val);
    }
    let len = map.keys().next_back().map_or(0, |k| k + 1);
    let mut out = vec![String::new(); len];
    for (idx, val) in map {
        if let Some(slot) = out.get_mut(idx) {
            *slot = val;
        }
    }
    out
}

fn read_num_points(container: &OoxmlElement) -> Vec<f64> {
    let cache = find_child_local(container, "numRef")
        .and_then(|r| find_child_local(r, "numCache"))
        .or_else(|| find_child_local(container, "numLit"));
    let Some(cache_el) = cache else {
        return Vec::new();
    };
    let mut map = BTreeMap::new();
    for c in &cache_el.children {
        let Some(pt) = c.as_element() else {
            continue;
        };
        if pt.local_name.as_ref() != "pt" {
            continue;
        }
        let Some(idx) = attr_local(pt, "idx").and_then(|s| s.parse::<usize>().ok()) else {
            continue;
        };
        if idx >= MAX_CHART_POINTS {
            continue;
        }
        let val = find_child_local(pt, "v")
            .map(|v| extract_plain_text(v))
            .and_then(|s| s.parse::<f64>().ok())
            .filter(|v| v.is_finite())
            .unwrap_or(0.0);
        map.insert(idx, val);
    }
    let len = map.keys().next_back().map_or(0, |k| k + 1);
    let mut out = vec![0.0_f64; len];
    for (idx, val) in map {
        if let Some(slot) = out.get_mut(idx) {
            *slot = val;
        }
    }
    out
}

fn read_title_text(container: &OoxmlElement) -> Option<String> {
    let title = find_child_local(container, "title")?;
    let tx = find_child_local(title, "tx")?;
    let txt = if let Some(rich) = find_child_local(tx, "rich") {
        extract_rich_title(rich)
    } else if let Some(tx_data) = find_child_local(tx, "txData") {
        find_child_local(tx_data, "v")
            .map(|v| extract_plain_text(v))
            .unwrap_or_default()
    } else if let Some(v) = find_child_local(tx, "v") {
        extract_plain_text(v)
    } else {
        read_str_points(tx).into_iter().next().unwrap_or_default()
    };
    (!txt.is_empty()).then_some(txt)
}

/// Inspects a `<w:drawing>` chart element and returns its structured [`ChartSummary`].
#[must_use]
pub fn read_chart_summary(
    pkg: &OoxmlPackage,
    part_id: &PartId,
    drawing_id: NodeId,
) -> Option<ChartSummary> {
    let story_part = pkg.part(part_id)?;
    let drawing = crate::ops::find_element_in_part(story_part, drawing_id)?;
    let chart_part_id = resolve_chart_part_id(pkg, story_part, drawing).ok()?;
    let chart_part = pkg.part(&chart_part_id)?;
    let root = &chart_part.root;
    if root.local_name.as_ref() != "chartSpace" {
        return None;
    }
    if is_chart_ex_root(root) {
        return Some(summarize_chart_ex(chart_part_id, root));
    }
    let chart_el = find_child_local(root, "chart")?;
    let plot_area = find_child_local(chart_el, "plotArea")?;
    let mut plot_kind = None;
    let mut series = Vec::new();
    let mut axes = Vec::new();

    for child in &plot_area.children {
        let Some(ce) = child.as_element() else {
            continue;
        };
        let name = ce.local_name.as_ref();
        if is_plot_element_name(name) {
            if plot_kind.is_none() {
                plot_kind = detect_plot_kind(ce);
            }
            for sc in &ce.children {
                if series.len() >= MAX_CHART_SERIES {
                    break;
                }
                if let Some(ser) = sc.as_element().filter(|e| e.local_name.as_ref() == "ser") {
                    series.push(summarize_series(ser, series.len()));
                }
            }
        } else if matches!(name, "catAx" | "valAx" | "dateAx" | "serAx") {
            axes.push(summarize_axis(ce));
        }
    }

    let legend_el = find_child_local(chart_el, "legend");
    let legend_pos = legend_el
        .and_then(|l| child_val_str(l, "legendPos"))
        .and_then(ChartLegendPos::from_id_str)
        .or_else(|| legend_el.map(|_| ChartLegendPos::Bottom));

    Some(ChartSummary {
        chart_part_id,
        is_chart_ex: false,
        plot_kind,
        title: read_title_text(chart_el),
        legend_visible: legend_el.is_some(),
        legend_pos,
        has_external_data: find_child_local(root, "externalData").is_some(),
        series,
        axes,
    })
}

fn summarize_series(ser: &OoxmlElement, idx: usize) -> ChartSeriesSummary {
    let name = find_child_local(ser, "tx")
        .and_then(|tx| {
            find_child_local(tx, "v")
                .map(|v| extract_plain_text(v))
                .filter(|s| !s.is_empty())
                .or_else(|| read_str_points(tx).into_iter().next())
        })
        .unwrap_or_else(|| format!("Series {}", idx + 1));
    let categories = find_child_local(ser, "cat")
        .map(|c| read_str_points(c))
        .unwrap_or_default();
    let x_values = find_child_local(ser, "xVal")
        .map(|c| read_num_points(c))
        .unwrap_or_default();
    let values = find_child_local(ser, "val")
        .or_else(|| find_child_local(ser, "yVal"))
        .map(|c| read_num_points(c))
        .unwrap_or_default();
    let bubble_sizes = find_child_local(ser, "bubbleSize")
        .map(|c| read_num_points(c))
        .unwrap_or_default();
    ChartSeriesSummary {
        name,
        categories,
        values,
        x_values,
        bubble_sizes,
    }
}

fn summarize_axis(ax: &OoxmlElement) -> ChartAxisSummary {
    let ax_id = child_val_str(ax, "axId")
        .and_then(|s| s.parse::<u64>().ok())
        .unwrap_or(0);
    let scaling = find_child_local(ax, "scaling");
    let min = scaling
        .and_then(|s| child_val_str(s, "min"))
        .and_then(|s| s.parse::<f64>().ok())
        .filter(|v| v.is_finite());
    let max = scaling
        .and_then(|s| child_val_str(s, "max"))
        .and_then(|s| s.parse::<f64>().ok())
        .filter(|v| v.is_finite());
    let reversed = scaling.and_then(|s| child_val_str(s, "orientation")) == Some("maxMin");
    let log_base = scaling
        .and_then(|s| child_val_str(s, "logBase"))
        .and_then(|s| s.parse::<f64>().ok())
        .filter(|v| v.is_finite() && *v > 1.0);
    ChartAxisSummary {
        ax_id,
        kind: ax.local_name.as_ref().to_owned(),
        pos: child_val_str(ax, "axPos").map(str::to_owned),
        min,
        max,
        reversed,
        log_base,
        title: read_title_text(ax),
    }
}

fn summarize_chart_ex(chart_part_id: PartId, root: &OoxmlElement) -> ChartSummary {
    let chart_el = find_child_local(root, "chart");
    let title = chart_el.and_then(|c| read_title_text(c));
    let legend_el = chart_el.and_then(|c| find_child_local(c, "legend"));
    let legend_pos = legend_el
        .and_then(|l| attr_local(l, "pos"))
        .and_then(ChartLegendPos::from_id_str)
        .or_else(|| legend_el.map(|_| ChartLegendPos::Bottom));
    let has_external_data = find_child_local(root, "chartData")
        .and_then(|cd| find_child_local(cd, "externalData"))
        .is_some();
    ChartSummary {
        chart_part_id,
        is_chart_ex: true,
        plot_kind: None,
        title,
        legend_visible: legend_el.is_some(),
        legend_pos,
        has_external_data,
        series: Vec::new(),
        axes: Vec::new(),
    }
}

/// Dispatches chart editing operations (`UpdateChartSeries`, `SetChartTitle`, `SetChartType`,
/// `SetChartLegend`, `SetChartAxisBounds`) against the chart part linked by `drawing_id`.
pub(crate) fn apply_chart_op(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target_part: &PartId,
    op: &TreeDocOp,
) -> Result<AppliedOpSummary, StoreRejection> {
    let drawing_id = match op {
        TreeDocOp::UpdateChartSeries { drawing_id, .. }
        | TreeDocOp::SetChartTitle { drawing_id, .. }
        | TreeDocOp::SetChartType { drawing_id, .. }
        | TreeDocOp::SetChartLegend { drawing_id, .. }
        | TreeDocOp::SetChartAxisBounds { drawing_id, .. } => *drawing_id,
        _ => {
            return Err(StoreRejection::InvalidOperation(
                "unexpected non-chart op in apply_chart_op".to_owned(),
            ));
        }
    };

    let story_part = pkg
        .part(target_part)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    let drawing = require_editable_chart_drawing(&story_part, index, drawing_id)?;
    let chart_part_id = resolve_chart_part_id(pkg, &story_part, &drawing)?;
    let chart_part = pkg
        .part(&chart_part_id)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    if chart_part.root.local_name.as_ref() != "chartSpace" || is_chart_ex_root(&chart_part.root) {
        return Err(StoreRejection::InvalidOperation(
            "chart editing is only supported on DrawingML c:chartSpace parts".to_owned(),
        ));
    }

    let mut alloc = NodeIdAllocator::from_part(&chart_part);
    let builder = ChartXmlBuilder::for_root(&chart_part.root);
    let mut touched_parts = vec![chart_part_id.clone()];

    let next_root = match op {
        TreeDocOp::UpdateChartSeries { update, .. } => {
            let (updated_root, ext_rid) =
                apply_update_chart_series(&chart_part.root, update, &builder, &mut alloc)?;
            if let Some(rid) = ext_rid {
                detach_external_data_rel(pkg, &chart_part_id, &rid, &mut touched_parts)?;
            }
            updated_root
        }
        TreeDocOp::SetChartTitle { title, .. } => {
            apply_set_chart_title(&chart_part.root, title.as_deref(), &builder, &mut alloc)?
        }
        TreeDocOp::SetChartType { kind, .. } => {
            apply_set_chart_type(&chart_part.root, *kind, &builder, &mut alloc)?
        }
        TreeDocOp::SetChartLegend { visible, pos, .. } => {
            apply_set_chart_legend(&chart_part.root, *visible, *pos, &builder, &mut alloc)?
        }
        TreeDocOp::SetChartAxisBounds { update, .. } => {
            apply_set_chart_axis_bounds(&chart_part.root, update, &builder, &mut alloc)?
        }
        _ => unreachable!(),
    };

    let bound_root = ensure_ns_bindings_if_absent(
        &chart_part,
        next_root,
        &[
            ("a", XmlNamespace::DrawingMl),
            ("r", XmlNamespace::Rels),
        ],
    );
    let updated_part = OoxmlPart {
        part_id: chart_part.part_id.clone(),
        content_type: chart_part.content_type.clone(),
        root: bound_root,
    };
    ensure_part(pkg, updated_part).map_err(map_store_err)?;

    Ok(AppliedOpSummary {
        impact: ImpactClass::Global,
        dirty_nodes: vec![drawing_id],
        created_nodes: Vec::new(),
        deleted_nodes: Vec::new(),
        touched_parts,
    })
}

fn require_editable_chart_drawing(
    part: &OoxmlPart,
    index: &PartIndex,
    drawing_id: NodeId,
) -> Result<Arc<OoxmlElement>, StoreRejection> {
    let elem = find_element_indexed(part, index, drawing_id)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    if elem.kind != NodeKind::Drawing && !elem.is_wml("drawing") {
        return Err(StoreRejection::InvalidOperation(
            "target node must be a <w:drawing>".to_owned(),
        ));
    }
    if has_revision_ancestor(part, index, drawing_id) || subtree_has_revision_markup(&elem) {
        return Err(StoreRejection::TrackedChangesUnsupported);
    }
    let lock = ancestor_sdt_lock(part, index, drawing_id);
    if lock.content_locked || lock.data_bound {
        return Err(StoreRejection::ContentControlLocked);
    }
    Ok(elem)
}

fn validate_series_update(update: &ChartSeriesUpdate) -> Result<(), StoreRejection> {
    if update.name.is_none()
        && update.categories.is_none()
        && update.values.is_none()
        && update.x_values.is_none()
        && update.bubble_sizes.is_none()
    {
        return Err(StoreRejection::InvalidArgs(
            "chart series update must specify at least one field".to_owned(),
        ));
    }
    if let Some(name) = &update.name {
        validate_non_empty_xml("series name", name)?;
    }
    if let Some(cats) = &update.categories {
        if cats.len() > MAX_CHART_POINTS {
            return Err(StoreRejection::InvalidArgs(format!(
                "category count {} exceeds maximum {MAX_CHART_POINTS}",
                cats.len()
            )));
        }
        for c in cats {
            if !is_valid_xml_text(c) {
                return Err(StoreRejection::InvalidArgs(
                    "category contains invalid XML characters".to_owned(),
                ));
            }
        }
    }
    for (label, vals) in [
        ("values", update.values.as_ref()),
        ("x_values", update.x_values.as_ref()),
        ("bubble_sizes", update.bubble_sizes.as_ref()),
    ] {
        if let Some(v) = vals {
            validate_num_vec(label, v)?;
        }
    }
    Ok(())
}

fn validate_num_vec(label: &str, values: &[f64]) -> Result<(), StoreRejection> {
    if values.len() > MAX_CHART_POINTS {
        return Err(StoreRejection::InvalidArgs(format!(
            "{label} count {} exceeds maximum {MAX_CHART_POINTS}",
            values.len()
        )));
    }
    if values.iter().any(|v| !v.is_finite()) {
        return Err(StoreRejection::InvalidArgs(format!(
            "{label} must contain only finite numbers"
        )));
    }
    Ok(())
}

fn format_chart_num(v: f64) -> String {
    if v == 0.0 {
        return "0".to_owned();
    }
    if (v - v.round()).abs() < 1e-9 && v.abs() < 1e12 {
        format!("{}", v.round() as i64)
    } else {
        format!("{v}")
    }
}

fn build_str_cache_children(
    existing_cache: Option<&OoxmlElement>,
    items: &[String],
    cache_tag: &str,
    builder: &ChartXmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Arc<OoxmlElement> {
    let _ = existing_cache;
    let count_str = items.len().to_string();
    let mut children = Vec::with_capacity(items.len() + 1);
    children.push(OoxmlNode::Element(builder.val_elem(alloc, "ptCount", &count_str)));
    for (i, item) in items.iter().enumerate() {
        let v_node = OoxmlNode::Element(builder.text_elem(alloc, "v", item));
        let pt = builder.elem(
            alloc,
            "pt",
            vec![unprefixed_attr("idx", i.to_string())],
            vec![v_node],
        );
        children.push(OoxmlNode::Element(pt));
    }
    builder.elem(alloc, cache_tag, Vec::new(), children)
}

fn build_num_cache_children(
    existing_cache: Option<&OoxmlElement>,
    values: &[f64],
    cache_tag: &str,
    builder: &ChartXmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Arc<OoxmlElement> {
    let mut children = Vec::with_capacity(values.len() + 2);
    if let Some(prev) = existing_cache
        && let Some(fmt) = find_child_local(prev, "formatCode")
    {
        children.push(OoxmlNode::Element(Arc::clone(fmt)));
    }
    let count_str = values.len().to_string();
    children.push(OoxmlNode::Element(builder.val_elem(alloc, "ptCount", &count_str)));
    for (i, &val) in values.iter().enumerate() {
        let formatted = format_chart_num(val);
        let v_node = OoxmlNode::Element(builder.text_elem(alloc, "v", &formatted));
        let pt = builder.elem(
            alloc,
            "pt",
            vec![unprefixed_attr("idx", i.to_string())],
            vec![v_node],
        );
        children.push(OoxmlNode::Element(pt));
    }
    builder.elem(alloc, cache_tag, Vec::new(), children)
}

fn update_str_data_container(
    existing: Option<&OoxmlElement>,
    tag_name: &str,
    items: &[String],
    builder: &ChartXmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Arc<OoxmlElement> {
    if let Some(cont) = existing {
        if let Some(str_ref) = find_child_local(cont, "strRef") {
            let old_cache = find_child_local(str_ref, "strCache").map(Arc::as_ref);
            let new_cache = build_str_cache_children(old_cache, items, "strCache", builder, alloc);
            let mut ref_children = Vec::new();
            for c in &str_ref.children {
                if let Some(ce) = c.as_element()
                    && ce.local_name.as_ref() == "strCache"
                {
                    continue;
                }
                ref_children.push(c.clone());
            }
            ref_children.push(OoxmlNode::Element(new_cache));
            let new_ref = str_ref.with_children(ref_children);
            return replace_or_insert_child(cont, "strRef", new_ref);
        }
        if let Some(lit) = find_child_local(cont, "strLit") {
            let new_lit = build_str_cache_children(Some(lit), items, "strLit", builder, alloc);
            return replace_or_insert_child(cont, "strLit", new_lit);
        }
    }
    let new_lit = build_str_cache_children(None, items, "strLit", builder, alloc);
    builder.elem(alloc, tag_name, Vec::new(), vec![OoxmlNode::Element(new_lit)])
}

fn update_num_data_container(
    existing: Option<&OoxmlElement>,
    tag_name: &str,
    values: &[f64],
    builder: &ChartXmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Arc<OoxmlElement> {
    if let Some(cont) = existing {
        if let Some(num_ref) = find_child_local(cont, "numRef") {
            let old_cache = find_child_local(num_ref, "numCache").map(Arc::as_ref);
            let new_cache = build_num_cache_children(old_cache, values, "numCache", builder, alloc);
            let mut ref_children = Vec::new();
            for c in &num_ref.children {
                if let Some(ce) = c.as_element()
                    && ce.local_name.as_ref() == "numCache"
                {
                    continue;
                }
                ref_children.push(c.clone());
            }
            ref_children.push(OoxmlNode::Element(new_cache));
            let new_ref = num_ref.with_children(ref_children);
            return replace_or_insert_child(cont, "numRef", new_ref);
        }
        if let Some(lit) = find_child_local(cont, "numLit") {
            let new_lit = build_num_cache_children(Some(lit), values, "numLit", builder, alloc);
            return replace_or_insert_child(cont, "numLit", new_lit);
        }
    }
    let new_lit = build_num_cache_children(None, values, "numLit", builder, alloc);
    builder.elem(alloc, tag_name, Vec::new(), vec![OoxmlNode::Element(new_lit)])
}

fn replace_or_insert_child(
    parent: &OoxmlElement,
    local: &str,
    replacement: Arc<OoxmlElement>,
) -> Arc<OoxmlElement> {
    let mut replaced = false;
    let mut next_children = Vec::with_capacity(parent.children.len() + 1);
    for c in &parent.children {
        if !replaced
            && let Some(ce) = c.as_element()
            && ce.local_name.as_ref() == local
        {
            next_children.push(OoxmlNode::Element(Arc::clone(&replacement)));
            replaced = true;
        } else {
            next_children.push(c.clone());
        }
    }
    if !replaced {
        next_children.push(OoxmlNode::Element(replacement));
    }
    parent.with_children(next_children)
}

fn remove_children_named(parent: &OoxmlElement, local: &str) -> Vec<OoxmlNode> {
    parent
        .children
        .iter()
        .filter(|c| c.as_element().is_none_or(|e| e.local_name.as_ref() != local))
        .cloned()
        .collect()
}

fn update_series_tx(
    ser: &OoxmlElement,
    name: &str,
    builder: &ChartXmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Arc<OoxmlElement> {
    if let Some(tx) = find_child_local(ser, "tx")
        && let Some(str_ref) = find_child_local(tx, "strRef")
    {
        let old_cache = find_child_local(str_ref, "strCache").map(Arc::as_ref);
        let new_cache = build_str_cache_children(
            old_cache,
            &[name.to_owned()],
            "strCache",
            builder,
            alloc,
        );
        let mut ref_children = remove_children_named(str_ref, "strCache");
        ref_children.push(OoxmlNode::Element(new_cache));
        return replace_or_insert_child(tx, "strRef", str_ref.with_children(ref_children));
    }
    let v_el = OoxmlNode::Element(builder.text_elem(alloc, "v", name));
    builder.elem(alloc, "tx", Vec::new(), vec![v_el])
}

fn apply_update_to_ser(
    ser: &OoxmlElement,
    is_xy: bool,
    update: &ChartSeriesUpdate,
    builder: &ChartXmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Result<Arc<OoxmlElement>, StoreRejection> {
    let mut updated = ser.clone();
    if let Some(name) = &update.name {
        let tx = update_series_tx(&updated, name, builder, alloc);
        updated = (*upsert_ser_child(&updated, "tx", tx, &["idx", "order"])).clone();
    }
    if let Some(cats) = &update.categories {
        if is_xy {
            let parsed_nums: Vec<f64> = cats
                .iter()
                .map(|c| c.trim().parse::<f64>())
                .collect::<Result<Vec<_>, _>>()
                .map_err(|_| {
                    StoreRejection::InvalidArgs(
                        "XY scatter/bubble charts require numeric xValues or numeric category values"
                            .to_owned(),
                    )
                })?;
            validate_num_vec("categories", &parsed_nums)?;
            let existing = find_child_local(&updated, "xVal").map(Arc::as_ref);
            let xval = update_num_data_container(existing, "xVal", &parsed_nums, builder, alloc);
            updated = (*upsert_ser_child(
                &updated,
                "xVal",
                xval,
                &["idx", "order", "tx", "spPr", "marker", "dPt", "dLbls", "trendline", "errBars"],
            ))
            .clone();
        } else {
            let existing = find_child_local(&updated, "cat").map(Arc::as_ref);
            let cat = update_str_data_container(existing, "cat", cats, builder, alloc);
            updated = (*upsert_ser_child(
                &updated,
                "cat",
                cat,
                &["idx", "order", "tx", "spPr", "marker", "dPt", "dLbls", "trendline", "errBars"],
            ))
            .clone();
        }
    }
    if let Some(x_vals) = &update.x_values {
        let existing = find_child_local(&updated, "xVal").map(Arc::as_ref);
        let xval = update_num_data_container(existing, "xVal", x_vals, builder, alloc);
        updated = (*upsert_ser_child(
            &updated,
            "xVal",
            xval,
            &["idx", "order", "tx", "spPr", "marker", "dPt", "dLbls", "trendline", "errBars"],
        ))
        .clone();
    }
    if let Some(vals) = &update.values {
        let val_tag = if is_xy { "yVal" } else { "val" };
        let existing = find_child_local(&updated, val_tag)
            .or_else(|| find_child_local(&updated, "val"))
            .or_else(|| find_child_local(&updated, "yVal"))
            .map(Arc::as_ref);
        let val_el = update_num_data_container(existing, val_tag, vals, builder, alloc);
        updated = (*upsert_ser_child(
            &updated,
            val_tag,
            val_el,
            &[
                "idx", "order", "tx", "spPr", "marker", "dPt", "dLbls", "trendline", "errBars",
                "cat", "xVal",
            ],
        ))
        .clone();
    }
    if let Some(bsizes) = &update.bubble_sizes {
        let existing = find_child_local(&updated, "bubbleSize").map(Arc::as_ref);
        let bs_el = update_num_data_container(existing, "bubbleSize", bsizes, builder, alloc);
        updated = (*upsert_ser_child(
            &updated,
            "bubbleSize",
            bs_el,
            &[
                "idx", "order", "tx", "spPr", "marker", "dPt", "dLbls", "trendline", "errBars",
                "cat", "xVal", "val", "yVal",
            ],
        ))
        .clone();
    }
    Ok(Arc::new(updated))
}

fn upsert_ser_child(
    parent: &OoxmlElement,
    local: &str,
    node: Arc<OoxmlElement>,
    insert_after_names: &[&str],
) -> Arc<OoxmlElement> {
    if find_child_local(parent, local).is_some() {
        return replace_or_insert_child(parent, local, node);
    }
    let mut insert_at = 0usize;
    for (i, c) in parent.children.iter().enumerate() {
        if let Some(ce) = c.as_element()
            && insert_after_names.contains(&ce.local_name.as_ref())
        {
            insert_at = i + 1;
        }
    }
    let mut children = parent.children.to_vec();
    children.insert(insert_at, OoxmlNode::Element(node));
    parent.with_children(children)
}

fn apply_update_chart_series(
    root: &OoxmlElement,
    update: &ChartSeriesUpdate,
    builder: &ChartXmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Result<(Arc<OoxmlElement>, Option<String>), StoreRejection> {
    validate_series_update(update)?;
    let chart_el = find_child_local(root, "chart")
        .ok_or_else(|| StoreRejection::InvalidOperation("missing <c:chart>".to_owned()))?;
    let plot_area = find_child_local(chart_el, "plotArea")
        .ok_or_else(|| StoreRejection::InvalidOperation("missing <c:plotArea>".to_owned()))?;

    let mut cur_ser_idx = 0usize;
    let mut found = false;
    let mut next_pa_children = Vec::with_capacity(plot_area.children.len());

    for child in &plot_area.children {
        let Some(plot_el) = child.as_element() else {
            next_pa_children.push(child.clone());
            continue;
        };
        if !is_plot_element_name(plot_el.local_name.as_ref()) {
            next_pa_children.push(child.clone());
            continue;
        }
        let is_xy = matches!(
            plot_el.local_name.as_ref(),
            "scatterChart" | "bubbleChart"
        );
        let mut next_plot_children = Vec::with_capacity(plot_el.children.len());
        for sc in &plot_el.children {
            let Some(ser) = sc.as_element().filter(|e| e.local_name.as_ref() == "ser") else {
                next_plot_children.push(sc.clone());
                continue;
            };
            if cur_ser_idx == update.series_index {
                let updated_ser = apply_update_to_ser(ser, is_xy, update, builder, alloc)?;
                next_plot_children.push(OoxmlNode::Element(updated_ser));
                found = true;
            } else {
                next_plot_children.push(sc.clone());
            }
            cur_ser_idx += 1;
        }
        next_pa_children.push(OoxmlNode::Element(plot_el.with_children(next_plot_children)));
    }

    if !found {
        return Err(StoreRejection::InvalidArgs(format!(
            "series index {} out of range (chart has {cur_ser_idx} series)",
            update.series_index
        )));
    }

    let next_pa = plot_area.with_children(next_pa_children);
    let next_chart = replace_or_insert_child(chart_el, "plotArea", next_pa);
    let ext_rid = find_child_local(root, "externalData").and_then(|ed| {
        ed.attr(&XmlNamespace::Rels, "id")
            .or_else(|| attr_local(ed, "id"))
            .map(str::to_owned)
    });
    let mut next_root_children = remove_children_named(root, "externalData");
    for c in &mut next_root_children {
        if let Some(ce) = c.as_element()
            && ce.local_name.as_ref() == "chart"
        {
            *c = OoxmlNode::Element(Arc::clone(&next_chart));
        }
    }
    Ok((root.with_children(next_root_children), ext_rid))
}

fn detach_external_data_rel(
    pkg: &mut OoxmlPackage,
    chart_part_id: &PartId,
    ext_rid: &str,
    touched_parts: &mut Vec<PartId>,
) -> Result<(), StoreRejection> {
    let rel_opt = pkg
        .relationships()
        .find_by_id(Some(chart_part_id), ext_rid)
        .cloned();
    if remove_relationship(pkg, Some(chart_part_id), ext_rid)
        .map_err(map_store_err)?
        .is_some()
        && let Ok(rels_part) = rels_part_for(Some(chart_part_id))
    {
        remove_empty_rels_part(pkg, Some(chart_part_id)).map_err(map_store_err)?;
        push_unique_part(touched_parts, rels_part);
    }
    if let Some(rel) = rel_opt
        && rel.target_mode == TargetMode::Internal
        && let Some(target_id) = rel.resolved_target
        && (target_id.as_str().starts_with("word/embeddings/")
            || target_id.as_str().to_ascii_lowercase().ends_with(".xlsx"))
    {
        let target_key = part_name_key(target_id.as_str());
        let still_referenced = pkg.relationships().all().any(|r| {
            r.target_mode == TargetMode::Internal
                && r.resolved_target
                    .as_ref()
                    .is_some_and(|t| part_name_key(t.as_str()) == target_key)
        });
        if !still_referenced && remove_part(pkg, &target_id).map_err(map_store_err)? {
            push_unique_part(touched_parts, target_id);
        }
    }
    Ok(())
}

fn build_title_element(
    text: &str,
    existing_title: Option<&OoxmlElement>,
    builder: &ChartXmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Arc<OoxmlElement> {
    let t_leaf = OoxmlNode::Text(Arc::new(OoxmlText {
        id: alloc.alloc(),
        value: text.into(),
    }));
    let a_t = a_elem(alloc, NodeKind::Generic, "t", Vec::new(), vec![t_leaf]);
    let a_r = a_elem(
        alloc,
        NodeKind::Generic,
        "r",
        Vec::new(),
        vec![OoxmlNode::Element(a_t)],
    );
    let a_p = a_elem(
        alloc,
        NodeKind::Generic,
        "p",
        Vec::new(),
        vec![OoxmlNode::Element(a_r)],
    );
    let body_pr = OoxmlNode::Element(a_elem(alloc, NodeKind::Generic, "bodyPr", Vec::new(), Vec::new()));
    let lst_style = OoxmlNode::Element(a_elem(
        alloc,
        NodeKind::Generic,
        "lstStyle",
        Vec::new(),
        Vec::new(),
    ));
    let rich = builder.elem(
        alloc,
        "rich",
        Vec::new(),
        vec![body_pr, lst_style, OoxmlNode::Element(a_p)],
    );
    let tx = builder.elem(alloc, "tx", Vec::new(), vec![OoxmlNode::Element(rich)]);
    if let Some(prev) = existing_title {
        let mut next = replace_or_insert_child(prev, "tx", tx);
        if find_child_local(&next, "overlay").is_none() {
            let mut ch = next.children.to_vec();
            ch.push(OoxmlNode::Element(builder.val_elem(alloc, "overlay", "0")));
            next = next.with_children(ch);
        }
        return next;
    }
    let overlay = OoxmlNode::Element(builder.val_elem(alloc, "overlay", "0"));
    builder.elem(alloc, "title", Vec::new(), vec![OoxmlNode::Element(tx), overlay])
}

fn apply_set_chart_title(
    root: &OoxmlElement,
    title: Option<&str>,
    builder: &ChartXmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Result<Arc<OoxmlElement>, StoreRejection> {
    if let Some(t) = title {
        validate_non_empty_xml("chart title", t)?;
    }
    let chart_el = find_child_local(root, "chart")
        .ok_or_else(|| StoreRejection::InvalidOperation("missing <c:chart>".to_owned()))?;
    let mut children = remove_children_named(chart_el, "title");
    children.retain(|c| {
        c.as_element()
            .is_none_or(|e| e.local_name.as_ref() != "autoTitleDeleted")
    });
    if let Some(t) = title {
        let existing_title = find_child_local(chart_el, "title").map(Arc::as_ref);
        let title_el = build_title_element(t, existing_title, builder, alloc);
        let auto_del = builder.val_elem(alloc, "autoTitleDeleted", "0");
        children.insert(0, OoxmlNode::Element(auto_del));
        children.insert(0, OoxmlNode::Element(title_el));
    } else {
        let auto_del = builder.val_elem(alloc, "autoTitleDeleted", "1");
        children.insert(0, OoxmlNode::Element(auto_del));
    }
    let next_chart = chart_el.with_children(children);
    Ok(replace_or_insert_child(root, "chart", next_chart))
}

fn apply_set_chart_legend(
    root: &OoxmlElement,
    visible: bool,
    pos: Option<ChartLegendPos>,
    builder: &ChartXmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Result<Arc<OoxmlElement>, StoreRejection> {
    let chart_el = find_child_local(root, "chart")
        .ok_or_else(|| StoreRejection::InvalidOperation("missing <c:chart>".to_owned()))?;
    let next_chart = if !visible {
        chart_el.with_children(remove_children_named(chart_el, "legend"))
    } else {
        let existing = find_child_local(chart_el, "legend");
        let resolved_pos = pos.unwrap_or_else(|| {
            existing
                .and_then(|l| child_val_str(l, "legendPos"))
                .and_then(ChartLegendPos::from_id_str)
                .unwrap_or(ChartLegendPos::Bottom)
        });
        let legend_el = if let Some(prev) = existing {
            let mut next = replace_or_insert_child(
                prev,
                "legendPos",
                builder.val_elem(alloc, "legendPos", resolved_pos.as_c_str()),
            );
            if find_child_local(&next, "overlay").is_none() {
                let mut ch = next.children.to_vec();
                ch.push(OoxmlNode::Element(builder.val_elem(alloc, "overlay", "0")));
                next = next.with_children(ch);
            }
            next
        } else {
            let lpos = OoxmlNode::Element(builder.val_elem(
                alloc,
                "legendPos",
                resolved_pos.as_c_str(),
            ));
            let overlay = OoxmlNode::Element(builder.val_elem(alloc, "overlay", "0"));
            builder.elem(alloc, "legend", Vec::new(), vec![lpos, overlay])
        };
        if existing.is_some() {
            replace_or_insert_child(chart_el, "legend", legend_el)
        } else {
            upsert_ser_child(
                chart_el,
                "legend",
                legend_el,
                &[
                    "title",
                    "autoTitleDeleted",
                    "pivotFmts",
                    "view3D",
                    "floor",
                    "sideWall",
                    "backWall",
                    "plotArea",
                ],
            )
        }
    };
    Ok(replace_or_insert_child(root, "chart", next_chart))
}

fn convert_series_for_target_kind(
    ser: &OoxmlElement,
    target: ChartPlotKind,
    builder: &ChartXmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Arc<OoxmlElement> {
    let mut kept_children = Vec::new();
    let mut cat_el: Option<Arc<OoxmlElement>> = None;
    let mut val_el: Option<Arc<OoxmlElement>> = None;
    let mut xval_el: Option<Arc<OoxmlElement>> = None;
    let mut yval_el: Option<Arc<OoxmlElement>> = None;
    let mut bubble_el: Option<Arc<OoxmlElement>> = None;

    for c in &ser.children {
        let Some(ce) = c.as_element() else {
            continue;
        };
        match ce.local_name.as_ref() {
            "cat" => cat_el = Some(Arc::clone(ce)),
            "val" => val_el = Some(Arc::clone(ce)),
            "xVal" => xval_el = Some(Arc::clone(ce)),
            "yVal" => yval_el = Some(Arc::clone(ce)),
            "bubbleSize" => bubble_el = Some(Arc::clone(ce)),
            "invertIfNegative" | "smooth" | "bubble3D" | "explosion" => {}
            _ => kept_children.push(c.clone()),
        }
    }

    if target.uses_xy_values() {
        let xval = if let Some(xv) = xval_el {
            xv
        } else if let Some(cat) = cat_el.as_deref() {
            let cats = read_str_points(cat);
            let nums: Vec<f64> = cats
                .iter()
                .enumerate()
                .map(|(i, s)| {
                    s.trim()
                        .parse::<f64>()
                        .ok()
                        .filter(|v| v.is_finite())
                        .unwrap_or((i + 1) as f64)
                })
                .collect();
            update_num_data_container(None, "xVal", &nums, builder, alloc)
        } else {
            let count = val_el
                .as_deref()
                .or(yval_el.as_deref())
                .map_or(0, |v| read_num_points(v).len());
            let nums: Vec<f64> = (1..=count).map(|i| i as f64).collect();
            update_num_data_container(None, "xVal", &nums, builder, alloc)
        };
        let yval = if let Some(yv) = yval_el {
            yv
        } else if let Some(v) = val_el {
            builder.elem(alloc, "yVal", v.attributes.to_vec(), v.children.to_vec())
        } else {
            update_num_data_container(None, "yVal", &[], builder, alloc)
        };
        kept_children.push(OoxmlNode::Element(xval));
        kept_children.push(OoxmlNode::Element(Arc::clone(&yval)));
        if target == ChartPlotKind::Bubble {
            let bs = bubble_el.unwrap_or_else(|| {
                let count = read_num_points(&yval).len();
                let ones = vec![1.0_f64; count];
                update_num_data_container(None, "bubbleSize", &ones, builder, alloc)
            });
            kept_children.push(OoxmlNode::Element(bs));
        }
    } else {
        let cat = if let Some(c) = cat_el {
            Some(c)
        } else if let Some(xv) = xval_el.as_deref() {
            let strs: Vec<String> = read_num_points(xv)
                .into_iter()
                .map(format_chart_num)
                .collect();
            Some(update_str_data_container(None, "cat", &strs, builder, alloc))
        } else {
            None
        };
        if let Some(c) = cat {
            kept_children.push(OoxmlNode::Element(c));
        }
        let val = if let Some(v) = val_el {
            v
        } else if let Some(yv) = yval_el {
            builder.elem(alloc, "val", yv.attributes.to_vec(), yv.children.to_vec())
        } else {
            update_num_data_container(None, "val", &[], builder, alloc)
        };
        kept_children.push(OoxmlNode::Element(val));
    }

    ser.with_children(kept_children)
}

fn build_default_axis(
    kind: &str,
    ax_id: u64,
    pos: &str,
    cross_ax: u64,
    gridlines: bool,
    builder: &ChartXmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Arc<OoxmlElement> {
    let orient = OoxmlNode::Element(builder.val_elem(alloc, "orientation", "minMax"));
    let mut children = vec![
        OoxmlNode::Element(builder.val_elem(alloc, "axId", &ax_id.to_string())),
        OoxmlNode::Element(builder.elem(alloc, "scaling", Vec::new(), vec![orient])),
        OoxmlNode::Element(builder.val_elem(alloc, "delete", "0")),
        OoxmlNode::Element(builder.val_elem(alloc, "axPos", pos)),
    ];
    if gridlines {
        children.push(OoxmlNode::Element(builder.elem(
            alloc,
            "majorGridlines",
            Vec::new(),
            Vec::new(),
        )));
    }
    children.push(OoxmlNode::Element(
        builder.val_elem(alloc, "crossAx", &cross_ax.to_string()),
    ));
    builder.elem(alloc, kind, Vec::new(), children)
}

struct ExtractedFirstPlot {
    converted_series: Vec<OoxmlNode>,
    first_ax_ids: Vec<u64>,
    other_plot_ax_ids: BTreeSet<u64>,
    other_nodes: Vec<OoxmlNode>,
}

fn is_axis_element_name(name: &str) -> bool {
    matches!(name, "catAx" | "valAx" | "dateAx" | "serAx")
}

fn axis_id_of(ax: &OoxmlElement) -> Option<u64> {
    child_val_str(ax, "axId")
        .and_then(|s| s.parse::<u64>().ok())
        .filter(|&id| id > 0)
}

fn collect_plot_ax_id_refs(plot_el: &OoxmlElement) -> Vec<u64> {
    plot_el
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .filter(|e| e.local_name.as_ref() == "axId")
        .filter_map(|e| attr_local(e, "val").and_then(|s| s.parse::<u64>().ok()))
        .filter(|&id| id > 0)
        .collect()
}

fn extract_first_plot_info(
    plot_area: &OoxmlElement,
    target: ChartPlotKind,
    builder: &ChartXmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Result<ExtractedFirstPlot, StoreRejection> {
    let mut converted_series = Vec::new();
    let mut first_ax_ids = Vec::new();
    let mut other_plot_ax_ids = BTreeSet::new();
    let mut other_nodes = Vec::new();
    let mut replaced_first_plot = false;
    for c in &plot_area.children {
        let Some(ce) = c.as_element() else {
            other_nodes.push(c.clone());
            continue;
        };
        let name = ce.local_name.as_ref();
        if is_plot_element_name(name) && !replaced_first_plot {
            replaced_first_plot = true;
            first_ax_ids = collect_plot_ax_id_refs(ce);
            for sc in &ce.children {
                if let Some(ser) = sc.as_element().filter(|e| e.local_name.as_ref() == "ser") {
                    converted_series.push(OoxmlNode::Element(
                        convert_series_for_target_kind(ser, target, builder, alloc),
                    ));
                }
            }
        } else {
            if is_plot_element_name(name) {
                for id in collect_plot_ax_id_refs(ce) {
                    other_plot_ax_ids.insert(id);
                }
            }
            other_nodes.push(c.clone());
        }
    }
    if !replaced_first_plot {
        return Err(StoreRejection::InvalidOperation(
            "chart plotArea does not contain a plot element".to_owned(),
        ));
    }
    Ok(ExtractedFirstPlot {
        converted_series,
        first_ax_ids,
        other_plot_ax_ids,
        other_nodes,
    })
}

fn apply_set_chart_type(
    root: &OoxmlElement,
    target: ChartPlotKind,
    builder: &ChartXmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Result<Arc<OoxmlElement>, StoreRejection> {
    let chart_el = find_child_local(root, "chart")
        .ok_or_else(|| StoreRejection::InvalidOperation("missing <c:chart>".to_owned()))?;
    let plot_area = find_child_local(chart_el, "plotArea")
        .ok_or_else(|| StoreRejection::InvalidOperation("missing <c:plotArea>".to_owned()))?;

    let mut extracted = extract_first_plot_info(plot_area, target, builder, alloc)?;
    let mut plot_children = build_plot_header_children(target, builder, alloc);
    plot_children.append(&mut extracted.converted_series);
    append_plot_footer_children(target, &mut plot_children, builder, alloc);

    let (adjusted_other, final_axes) = sync_axes_for_target_kind(
        extracted,
        target,
        &mut plot_children,
        builder,
        alloc,
    );
    let new_plot = builder.elem(alloc, target.xml_local_name(), Vec::new(), plot_children);
    let pa_children = splice_plot_and_axes(adjusted_other, new_plot, final_axes);

    let next_pa = plot_area.with_children(pa_children);
    let next_chart = replace_or_insert_child(chart_el, "plotArea", next_pa);
    Ok(replace_or_insert_child(root, "chart", next_chart))
}

fn build_plot_header_children(
    target: ChartPlotKind,
    builder: &ChartXmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Vec<OoxmlNode> {
    let mut out = Vec::new();
    match target {
        ChartPlotKind::Bar => {
            out.push(OoxmlNode::Element(builder.val_elem(alloc, "barDir", "bar")));
            out.push(OoxmlNode::Element(
                builder.val_elem(alloc, "grouping", "clustered"),
            ));
        }
        ChartPlotKind::Col => {
            out.push(OoxmlNode::Element(builder.val_elem(alloc, "barDir", "col")));
            out.push(OoxmlNode::Element(
                builder.val_elem(alloc, "grouping", "clustered"),
            ));
        }
        ChartPlotKind::Line | ChartPlotKind::Area => {
            out.push(OoxmlNode::Element(
                builder.val_elem(alloc, "grouping", "standard"),
            ));
        }
        ChartPlotKind::Pie | ChartPlotKind::Doughnut => {
            out.push(OoxmlNode::Element(builder.val_elem(alloc, "varyColors", "1")));
        }
        ChartPlotKind::OfPie => {
            out.push(OoxmlNode::Element(builder.val_elem(alloc, "ofPieType", "pie")));
            out.push(OoxmlNode::Element(builder.val_elem(alloc, "varyColors", "1")));
        }
        ChartPlotKind::Radar => {
            out.push(OoxmlNode::Element(
                builder.val_elem(alloc, "radarStyle", "standard"),
            ));
        }
        ChartPlotKind::Scatter => {
            out.push(OoxmlNode::Element(
                builder.val_elem(alloc, "scatterStyle", "lineMarker"),
            ));
        }
        ChartPlotKind::Bubble => {
            out.push(OoxmlNode::Element(builder.val_elem(alloc, "varyColors", "0")));
        }
    }
    out
}

fn append_plot_footer_children(
    target: ChartPlotKind,
    plot_children: &mut Vec<OoxmlNode>,
    builder: &ChartXmlBuilder,
    alloc: &mut NodeIdAllocator,
) {
    match target {
        ChartPlotKind::Doughnut => {
            plot_children.push(OoxmlNode::Element(builder.val_elem(alloc, "holeSize", "50")));
        }
        ChartPlotKind::OfPie => {
            plot_children.push(OoxmlNode::Element(
                builder.val_elem(alloc, "secondPieSize", "75"),
            ));
        }
        ChartPlotKind::Bubble => {
            plot_children.push(OoxmlNode::Element(
                builder.val_elem(alloc, "bubbleScale", "100"),
            ));
            plot_children.push(OoxmlNode::Element(
                builder.val_elem(alloc, "sizeRepresents", "area"),
            ));
        }
        _ => {}
    }
}

fn target_axis_spec(target: ChartPlotKind) -> ((&'static str, &'static str), (&'static str, &'static str)) {
    if target.uses_xy_values() {
        (("valAx", "b"), ("valAx", "l"))
    } else if target == ChartPlotKind::Bar {
        (("catAx", "l"), ("valAx", "b"))
    } else {
        (("catAx", "b"), ("valAx", "l"))
    }
}

fn rewrite_axis_element(
    ax: &OoxmlElement,
    tag: &str,
    ax_pos: &str,
    cross_id: u64,
    builder: &ChartXmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Arc<OoxmlElement> {
    let with_pos = replace_or_insert_child(ax, "axPos", builder.val_elem(alloc, "axPos", ax_pos));
    let with_cross = replace_or_insert_child(
        &with_pos,
        "crossAx",
        builder.val_elem(alloc, "crossAx", &cross_id.to_string()),
    );
    builder.elem(alloc, tag, with_cross.attributes.to_vec(), with_cross.children.to_vec())
}

fn pick_first_plot_xy_axis_ids(
    extracted: &ExtractedFirstPlot,
    owned_ids: &BTreeSet<u64>,
) -> (Option<u64>, Option<u64>) {
    let mut candidates: Vec<(u64, &str, Option<&str>)> = Vec::new();
    for node in &extracted.other_nodes {
        let Some(ax) = node.as_element().filter(|e| is_axis_element_name(e.local_name.as_ref()))
        else {
            continue;
        };
        let Some(id) = axis_id_of(ax) else {
            continue;
        };
        if owned_ids.contains(&id) {
            candidates.push((id, ax.local_name.as_ref(), child_val_str(ax, "axPos")));
        }
    }
    let y_id = candidates
        .iter()
        .find(|(_, kind, pos)| *kind == "valAx" && matches!(pos, Some("l" | "r")))
        .or_else(|| candidates.iter().find(|(_, kind, _)| *kind == "valAx"))
        .or_else(|| candidates.iter().find(|(_, _, pos)| matches!(pos, Some("l" | "r"))))
        .map(|(id, _, _)| *id);
    let x_id = candidates
        .iter()
        .find(|(id, kind, _)| Some(*id) != y_id && *kind != "valAx")
        .or_else(|| {
            candidates
                .iter()
                .find(|(id, _, pos)| Some(*id) != y_id && matches!(pos, Some("b" | "t")))
        })
        .or_else(|| candidates.iter().find(|(id, _, _)| Some(*id) != y_id))
        .map(|(id, _, _)| *id);
    (x_id, y_id)
}

fn sync_axes_for_target_kind(
    extracted: ExtractedFirstPlot,
    target: ChartPlotKind,
    plot_children: &mut Vec<OoxmlNode>,
    builder: &ChartXmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> (Vec<OoxmlNode>, Vec<OoxmlNode>) {
    let mut owned_ids = BTreeSet::new();
    for &id in &extracted.first_ax_ids {
        owned_ids.insert(id);
    }
    if owned_ids.is_empty() {
        for node in &extracted.other_nodes {
            if let Some(ax) = node.as_element().filter(|e| is_axis_element_name(e.local_name.as_ref()))
                && let Some(id) = axis_id_of(ax)
                && !extracted.other_plot_ax_ids.contains(&id)
            {
                owned_ids.insert(id);
                if owned_ids.len() >= 2 {
                    break;
                }
            }
        }
    }

    if !target.uses_axes() {
        let kept = extracted
            .other_nodes
            .into_iter()
            .filter(|node| {
                let Some(ax) = node.as_element().filter(|e| is_axis_element_name(e.local_name.as_ref()))
                else {
                    return true;
                };
                axis_id_of(ax).is_none_or(|id| {
                    !owned_ids.contains(&id) || extracted.other_plot_ax_ids.contains(&id)
                })
            })
            .collect();
        return (kept, Vec::new());
    }

    let max_existing = extracted
        .other_nodes
        .iter()
        .filter_map(OoxmlNode::as_element)
        .filter(|e| is_axis_element_name(e.local_name.as_ref()))
        .filter_map(|e| axis_id_of(e))
        .chain(extracted.first_ax_ids.iter().copied())
        .chain(extracted.other_plot_ax_ids.iter().copied())
        .max()
        .unwrap_or(0);

    let (x_cand, y_cand) = pick_first_plot_xy_axis_ids(&extracted, &owned_ids);
    let mut next_id = max_existing + 1;
    let x_shared = x_cand.is_some_and(|id| extracted.other_plot_ax_ids.contains(&id));
    let y_shared = y_cand.is_some_and(|id| extracted.other_plot_ax_ids.contains(&id));

    let ((x_tag, x_pos), (y_tag, y_pos)) = target_axis_spec(target);
    let keep_shared_x = x_shared && !target.uses_xy_values() && target != ChartPlotKind::Bar;
    let x_id = match x_cand {
        Some(id) if !x_shared || keep_shared_x => id,
        _ => {
            let id = next_id;
            next_id += 1;
            id
        }
    };
    let y_id = match y_cand {
        Some(id) if !y_shared => id,
        _ => {
            let id = next_id;
            let _ = next_id;
            id
        }
    };

    let mut found_x = false;
    let mut found_y = false;
    let adjusted_other: Vec<OoxmlNode> = extracted
        .other_nodes
        .into_iter()
        .map(|node| {
            let Some(ax) = node.as_element().filter(|e| is_axis_element_name(e.local_name.as_ref()))
            else {
                return node;
            };
            let Some(id) = axis_id_of(ax) else {
                return node;
            };
            if id == x_id && !x_shared {
                found_x = true;
                OoxmlNode::Element(rewrite_axis_element(ax, x_tag, x_pos, y_id, builder, alloc))
            } else if id == x_id && x_shared {
                found_x = true;
                node
            } else if id == y_id && !y_shared {
                found_y = true;
                OoxmlNode::Element(rewrite_axis_element(ax, y_tag, y_pos, x_id, builder, alloc))
            } else {
                node
            }
        })
        .collect();

    let mut final_axes = Vec::new();
    if !found_x {
        final_axes.push(OoxmlNode::Element(build_default_axis(
            x_tag, x_id, x_pos, y_id, false, builder, alloc,
        )));
    }
    if !found_y {
        final_axes.push(OoxmlNode::Element(build_default_axis(
            y_tag, y_id, y_pos, x_id, true, builder, alloc,
        )));
    }
    for id in [x_id, y_id] {
        plot_children.push(OoxmlNode::Element(
            builder.val_elem(alloc, "axId", &id.to_string()),
        ));
    }
    (adjusted_other, final_axes)
}

fn splice_plot_and_axes(
    existing_other: Vec<OoxmlNode>,
    new_plot: Arc<OoxmlElement>,
    final_axes: Vec<OoxmlNode>,
) -> Vec<OoxmlNode> {
    let mut pa_children = Vec::new();
    let mut inserted_plot = false;
    for node in existing_other {
        let is_post_first_plot = node.as_element().is_some_and(|e| {
            let name = e.local_name.as_ref();
            is_plot_element_name(name)
                || matches!(
                    name,
                    "valAx" | "catAx" | "dateAx" | "serAx" | "dTable" | "spPr" | "extLst"
                )
        });
        if !inserted_plot && is_post_first_plot {
            pa_children.push(OoxmlNode::Element(Arc::clone(&new_plot)));
            inserted_plot = true;
        }
        pa_children.push(node);
    }
    if !inserted_plot {
        pa_children.push(OoxmlNode::Element(new_plot));
    }
    pa_children.extend(final_axes);
    pa_children
}

fn validate_axis_bounds(update: &ChartAxisBoundsUpdate) -> Result<(), StoreRejection> {
    if let Some(Some(min_v)) = update.min
        && !min_v.is_finite()
    {
        return Err(StoreRejection::InvalidArgs(
            "axis min must be finite".to_owned(),
        ));
    }
    if let Some(Some(max_v)) = update.max
        && !max_v.is_finite()
    {
        return Err(StoreRejection::InvalidArgs(
            "axis max must be finite".to_owned(),
        ));
    }
    if let (Some(Some(lo)), Some(Some(hi))) = (update.min, update.max)
        && lo >= hi
    {
        return Err(StoreRejection::InvalidArgs(
            "axis min must be strictly less than max".to_owned(),
        ));
    }
    if let Some(Some(base)) = update.log_base
        && (!base.is_finite() || !(2.0..=1000.0).contains(&base))
    {
        return Err(StoreRejection::InvalidArgs(
            "axis logBase must be finite and within 2..=1000".to_owned(),
        ));
    }
    if let Some(Some(title)) = &update.title {
        validate_non_empty_xml("axis title", title)?;
    }
    Ok(())
}

fn is_horizontal_xy_val_axis(ax: &OoxmlElement, ax_idx: usize) -> bool {
    match child_val_str(ax, "axPos") {
        Some("b" | "t") => true,
        Some("l" | "r") => false,
        _ => ax_idx == 0,
    }
}

fn axis_matches_target(
    ax: &OoxmlElement,
    cat_seen: usize,
    val_seen: usize,
    all_val_axes: bool,
    ax_idx: usize,
    target: ChartAxisTarget,
) -> bool {
    let is_val_role = if all_val_axes {
        !is_horizontal_xy_val_axis(ax, ax_idx)
    } else {
        ax.local_name.as_ref() == "valAx"
    };
    match target {
        ChartAxisTarget::PrimaryValue => is_val_role && val_seen == 0,
        ChartAxisTarget::SecondaryValue => is_val_role && val_seen == 1,
        ChartAxisTarget::PrimaryCategory => !is_val_role && cat_seen == 0,
        ChartAxisTarget::SecondaryCategory => !is_val_role && cat_seen == 1,
        ChartAxisTarget::ByAxId(id) => axis_id_of(ax) == Some(id),
    }
}

fn update_axis_element(
    ax: &OoxmlElement,
    update: &ChartAxisBoundsUpdate,
    builder: &ChartXmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Result<Arc<OoxmlElement>, StoreRejection> {
    let old_scaling = find_child_local(ax, "scaling").map(Arc::as_ref);
    let mut log_base = old_scaling
        .and_then(|s| child_val_str(s, "logBase"))
        .and_then(|s| s.parse::<f64>().ok())
        .filter(|v| v.is_finite() && (2.0..=1000.0).contains(v));
    let mut orientation = old_scaling
        .and_then(|s| child_val_str(s, "orientation"))
        .unwrap_or("minMax")
        .to_owned();
    let mut max_v = old_scaling
        .and_then(|s| child_val_str(s, "max"))
        .and_then(|s| s.parse::<f64>().ok())
        .filter(|v| v.is_finite());
    let mut min_v = old_scaling
        .and_then(|s| child_val_str(s, "min"))
        .and_then(|s| s.parse::<f64>().ok())
        .filter(|v| v.is_finite());

    if let Some(opt) = update.log_base {
        log_base = opt;
    }
    if let Some(rev) = update.reversed {
        orientation = if rev { "maxMin" } else { "minMax" }.to_owned();
    }
    if let Some(opt) = update.max {
        max_v = opt;
    }
    if let Some(opt) = update.min {
        min_v = opt;
    }
    if let (Some(lo), Some(hi)) = (min_v, max_v)
        && lo >= hi
    {
        return Err(StoreRejection::InvalidArgs(
            "axis min must be strictly less than max".to_owned(),
        ));
    }
    if let Some(base) = log_base
        && (min_v.is_some_and(|v| v <= 0.0) || max_v.is_some_and(|v| v <= 0.0))
    {
        let _ = base;
        return Err(StoreRejection::InvalidArgs(
            "logarithmic axis bounds must be strictly positive".to_owned(),
        ));
    }

    let mut sc_children = Vec::new();
    if let Some(b) = log_base {
        sc_children.push(OoxmlNode::Element(builder.val_elem(
            alloc,
            "logBase",
            &format_chart_num(b),
        )));
    }
    sc_children.push(OoxmlNode::Element(builder.val_elem(
        alloc,
        "orientation",
        &orientation,
    )));
    if let Some(hi) = max_v {
        sc_children.push(OoxmlNode::Element(builder.val_elem(
            alloc,
            "max",
            &format_chart_num(hi),
        )));
    }
    if let Some(lo) = min_v {
        sc_children.push(OoxmlNode::Element(builder.val_elem(
            alloc,
            "min",
            &format_chart_num(lo),
        )));
    }
    if let Some(sc) = old_scaling
        && let Some(ext) = find_child_local(sc, "extLst")
    {
        sc_children.push(OoxmlNode::Element(Arc::clone(ext)));
    }
    let next_scaling = builder.elem(alloc, "scaling", Vec::new(), sc_children);
    let mut updated_ax = upsert_ser_child(ax, "scaling", next_scaling, &["axId"]);

    if let Some(title_opt) = &update.title {
        match title_opt {
            None => {
                updated_ax = updated_ax.with_children(remove_children_named(&updated_ax, "title"));
            }
            Some(t) => {
                let existing_title = find_child_local(&updated_ax, "title").map(Arc::as_ref);
                let title_el = build_title_element(t, existing_title, builder, alloc);
                updated_ax = upsert_ser_child(
                    &updated_ax,
                    "title",
                    title_el,
                    &[
                        "axId",
                        "scaling",
                        "delete",
                        "axPos",
                        "majorGridlines",
                        "minorGridlines",
                    ],
                );
            }
        }
    }

    Ok(updated_ax)
}

fn apply_set_chart_axis_bounds(
    root: &OoxmlElement,
    update: &ChartAxisBoundsUpdate,
    builder: &ChartXmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Result<Arc<OoxmlElement>, StoreRejection> {
    validate_axis_bounds(update)?;
    let chart_el = find_child_local(root, "chart")
        .ok_or_else(|| StoreRejection::InvalidOperation("missing <c:chart>".to_owned()))?;
    let plot_area = find_child_local(chart_el, "plotArea")
        .ok_or_else(|| StoreRejection::InvalidOperation("missing <c:plotArea>".to_owned()))?;

    let all_val_axes = !plot_area
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .filter(|e| is_axis_element_name(e.local_name.as_ref()))
        .any(|e| e.local_name.as_ref() != "valAx");

    let mut ax_idx = 0usize;
    let mut cat_seen = 0usize;
    let mut val_seen = 0usize;
    let mut matched = false;
    let mut next_children = Vec::with_capacity(plot_area.children.len());

    for c in &plot_area.children {
        let Some(ax) = c.as_element() else {
            next_children.push(c.clone());
            continue;
        };
        let name = ax.local_name.as_ref();
        if !is_axis_element_name(name) {
            next_children.push(c.clone());
            continue;
        }
        if !matched
            && axis_matches_target(ax, cat_seen, val_seen, all_val_axes, ax_idx, update.target)
        {
            matched = true;
            next_children.push(OoxmlNode::Element(update_axis_element(
                ax, update, builder, alloc,
            )?));
        } else {
            next_children.push(c.clone());
        }
        let is_val_role = if all_val_axes {
            !is_horizontal_xy_val_axis(ax, ax_idx)
        } else {
            name == "valAx"
        };
        if is_val_role {
            val_seen += 1;
        } else {
            cat_seen += 1;
        }
        ax_idx += 1;
    }

    if !matched {
        return Err(StoreRejection::InvalidArgs(
            "matching axis not found in chart plotArea".to_owned(),
        ));
    }

    let next_pa = plot_area.with_children(next_children);
    let next_chart = replace_or_insert_child(chart_el, "plotArea", next_pa);
    Ok(replace_or_insert_child(root, "chart", next_chart))
}

#[cfg(test)]
mod tests {
    use rocx_contracts::{NodeId, PartId, ResourceLimits};

    use super::{
        ChartAxisBoundsUpdate, ChartAxisTarget, ChartLegendPos, ChartPlotKind, ChartSeriesUpdate,
        read_chart_summary,
    };
    use crate::namespaces::{
        CHART_NS, CX_NS, DRAWINGML_NS, MC_NS, OPC_CONTENT_TYPES_NS, OPC_RELS_NS, RELS_NS, WML_NS,
        WP_NS,
    };
    use crate::opc::{
        CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_RELS, CONTENT_TYPE_SETTINGS, CONTENT_TYPE_STYLES,
        REL_TYPE_CHART, REL_TYPE_CHART_EX, REL_TYPE_OFFICE_DOCUMENT, REL_TYPE_PACKAGE,
        REL_TYPE_SETTINGS, REL_TYPE_STYLES, write_zip_deterministic,
    };
    use crate::ops::{TreeDocOp, find_element_in_part};
    use crate::package::OoxmlPackage;
    use crate::store::{StoryScope, TransactionOptions, TreePackageStore};
    use crate::tree::NodeKind;

    const CHART_CT: &str = "application/vnd.openxmlformats-officedocument.drawingml.chart+xml";
    const CHART_EX_CT: &str = "application/vnd.ms-office.chartex+xml";
    const XLSX_CT: &str = "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet";

    fn build_chart_test_pkg(chart_xml: &str, with_external_xlsx: bool) -> (OoxmlPackage, NodeId) {
        let styles_xml = format!(
            r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style></w:styles>"#
        );
        let settings_xml = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
        let doc_xml = format!(
            r#"<w:document xmlns:w="{WML_NS}" xmlns:r="{RELS_NS}" xmlns:wp="{WP_NS}" xmlns:a="{DRAWINGML_NS}" xmlns:c="{CHART_NS}">
  <w:body>
    <w:p>
      <w:r>
        <w:drawing>
          <wp:inline>
            <wp:extent cx="4572000" cy="3048000"/>
            <wp:docPr id="1" name="Chart 1"/>
            <a:graphic>
              <a:graphicData uri="{CHART_NS}">
                <c:chart r:id="rIdChart"/>
              </a:graphicData>
            </a:graphic>
          </wp:inline>
        </w:drawing>
      </w:r>
    </w:p>
    <w:sectPr><w:pgSz w:w="12240" w:h="15840"/></w:sectPr>
  </w:body>
</w:document>"#
        );
        let xlsx_ct_el = if with_external_xlsx {
            format!(r#"<Default Extension="xlsx" ContentType="{XLSX_CT}"/>"#)
        } else {
            String::new()
        };
        let ct = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Types xmlns="{OPC_CONTENT_TYPES_NS}">
  <Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/>
  <Default Extension="xml" ContentType="application/xml"/>
  {xlsx_ct_el}
  <Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/>
  <Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/>
  <Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/>
  <Override PartName="/word/charts/chart1.xml" ContentType="{CHART_CT}"/>
</Types>"#
        );
        let root_rels = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Relationships xmlns="{OPC_RELS_NS}">
  <Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/>
</Relationships>"#
        );
        let doc_rels = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Relationships xmlns="{OPC_RELS_NS}">
  <Relationship Id="rIdStyles" Type="{REL_TYPE_STYLES}" Target="styles.xml"/>
  <Relationship Id="rIdSettings" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/>
  <Relationship Id="rIdChart" Type="{REL_TYPE_CHART}" Target="charts/chart1.xml"/>
</Relationships>"#
        );
        let mut entries: Vec<(String, Vec<u8>)> = vec![
            ("[Content_Types].xml".to_owned(), ct.into_bytes()),
            ("_rels/.rels".to_owned(), root_rels.into_bytes()),
            ("word/_rels/document.xml.rels".to_owned(), doc_rels.into_bytes()),
            ("word/document.xml".to_owned(), doc_xml.into_bytes()),
            ("word/styles.xml".to_owned(), styles_xml.into_bytes()),
            ("word/settings.xml".to_owned(), settings_xml.into_bytes()),
            ("word/charts/chart1.xml".to_owned(), chart_xml.as_bytes().to_vec()),
        ];
        if with_external_xlsx {
            let chart_rels = format!(
                r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Relationships xmlns="{OPC_RELS_NS}">
  <Relationship Id="rIdExt1" Type="{REL_TYPE_PACKAGE}" Target="../embeddings/chart1.xlsx"/>
</Relationships>"#
            );
            entries.push((
                "word/charts/_rels/chart1.xml.rels".to_owned(),
                chart_rels.into_bytes(),
            ));
            entries.push((
                "word/embeddings/chart1.xlsx".to_owned(),
                b"PK\x03\x04dummy-xlsx".to_vec(),
            ));
        }
        let refs: Vec<(String, &[u8])> = entries.iter().map(|(k, v)| (k.clone(), v.as_slice())).collect();
        let bytes = write_zip_deterministic(&refs).expect("zip");
        let (pkg, _) = OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT).expect("open");
        let drawing_id = find_first_drawing_id(&pkg);
        (pkg, drawing_id)
    }

    fn find_first_drawing_id(pkg: &OoxmlPackage) -> NodeId {
        fn walk(el: &crate::tree::OoxmlElement) -> Option<NodeId> {
            if el.kind == NodeKind::Drawing || el.is_wml("drawing") {
                return Some(el.id);
            }
            for c in &el.children {
                if let Some(ce) = c.as_element()
                    && let Some(id) = walk(ce)
                {
                    return Some(id);
                }
            }
            None
        }
        walk(&pkg.main_part().root).expect("drawing id")
    }

    fn sample_bar_chart_xml(with_external: bool) -> String {
        let ext = if with_external {
            r#"<c:externalData r:id="rIdExt1"><c:autoUpdate val="0"/></c:externalData>"#
        } else {
            ""
        };
        format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<c:chartSpace xmlns:c="{CHART_NS}" xmlns:a="{DRAWINGML_NS}" xmlns:r="{RELS_NS}">
  <c:chart>
    <c:title><c:tx><c:rich><a:bodyPr/><a:lstStyle/><a:p><a:r><a:t>Initial Title</a:t></a:r></a:p></c:rich></c:tx></c:title>
    <c:plotArea>
      <c:barChart>
        <c:barDir val="col"/>
        <c:grouping val="clustered"/>
        <c:ser>
          <c:idx val="0"/><c:order val="0"/>
          <c:tx><c:strRef><c:f>Sheet1!$B$1</c:f><c:strCache><c:ptCount val="1"/><c:pt idx="0"><c:v>Sales</c:v></c:pt></c:strCache></c:strRef></c:tx>
          <c:cat><c:strRef><c:f>Sheet1!$A$2:$A$4</c:f><c:strCache><c:ptCount val="3"/><c:pt idx="0"><c:v>Q1</c:v></c:pt><c:pt idx="1"><c:v>Q2</c:v></c:pt><c:pt idx="2"><c:v>Q3</c:v></c:pt></c:strCache></c:strRef></c:cat>
          <c:val><c:numRef><c:f>Sheet1!$B$2:$B$4</c:f><c:numCache><c:formatCode>General</c:formatCode><c:ptCount val="3"/><c:pt idx="0"><c:v>10</c:v></c:pt><c:pt idx="1"><c:v>20</c:v></c:pt><c:pt idx="2"><c:v>30</c:v></c:pt></c:numCache></c:numRef></c:val>
        </c:ser>
        <c:axId val="1"/><c:axId val="2"/>
      </c:barChart>
      <c:catAx><c:axId val="1"/><c:scaling><c:orientation val="minMax"/></c:scaling><c:delete val="0"/><c:axPos val="b"/><c:crossAx val="2"/></c:catAx>
      <c:valAx><c:axId val="2"/><c:scaling><c:orientation val="minMax"/></c:scaling><c:delete val="0"/><c:axPos val="l"/><c:majorGridlines/><c:crossAx val="1"/></c:valAx>
    </c:plotArea>
    <c:legend><c:legendPos val="b"/></c:legend>
  </c:chart>
  {ext}
</c:chartSpace>"#
        )
    }

    #[test]
    fn chart_series_update_syncs_cache_detaches_external_xlsx_and_roundtrips_undo_redo() {
        let (pkg, drawing_id) = build_chart_test_pkg(&sample_bar_chart_xml(true), true);
        let main_id = pkg.main_part_id().clone();
        let chart_id = PartId::new("word/charts/chart1.xml").unwrap();
        let xlsx_id = PartId::new("word/embeddings/chart1.xlsx").unwrap();

        let initial_sum = read_chart_summary(&pkg, &main_id, drawing_id).expect("summary");
        assert!(initial_sum.has_external_data);
        assert_eq!(initial_sum.series[0].values, vec![10.0, 20.0, 30.0]);
        assert!(pkg.raw_part(&xlsx_id).is_some());

        let mut store = TreePackageStore::new(pkg);
        store
            .transact_story(
                StoryScope::Body,
                [TreeDocOp::UpdateChartSeries {
                    drawing_id,
                    update: ChartSeriesUpdate {
                        series_index: 0,
                        name: Some("Revenue".to_owned()),
                        categories: Some(vec!["Jan".into(), "Feb".into(), "Mar".into(), "Apr".into()]),
                        values: Some(vec![12.5, 25.0, 37.5, 50.0]),
                        x_values: None,
                        bubble_sizes: None,
                    },
                }],
                TransactionOptions::interactive(),
            )
            .expect("update series");

        let edited_pkg = store.package();
        edited_pkg.validate_invariants().expect("valid pkg");
        let edited_sum = read_chart_summary(edited_pkg, &main_id, drawing_id).expect("edited");
        assert!(!edited_sum.has_external_data);
        assert_eq!(edited_sum.series[0].name, "Revenue");
        assert_eq!(edited_sum.series[0].categories, vec!["Jan", "Feb", "Mar", "Apr"]);
        assert_eq!(edited_sum.series[0].values, vec![12.5, 25.0, 37.5, 50.0]);
        assert!(edited_pkg.raw_part(&xlsx_id).is_none());
        assert!(edited_pkg.relationships().find_by_id(Some(&chart_id), "rIdExt1").is_none());
        let chart_rels_id = PartId::new("word/charts/_rels/chart1.xml.rels").unwrap();
        assert!(edited_pkg.part(&chart_rels_id).is_none());

        // Undo restores externalData, .rels entry, .xlsx raw part, and old series cache.
        store.undo().expect("undo");
        let undone_pkg = store.package();
        undone_pkg.validate_invariants().expect("valid undone");
        let undone_sum = read_chart_summary(undone_pkg, &main_id, drawing_id).expect("undone");
        assert!(undone_sum.has_external_data);
        assert_eq!(undone_sum.series[0].name, "Sales");
        assert_eq!(undone_sum.series[0].values, vec![10.0, 20.0, 30.0]);
        assert!(undone_pkg.raw_part(&xlsx_id).is_some());
        assert!(undone_pkg.relationships().find_by_id(Some(&chart_id), "rIdExt1").is_some());
        assert!(undone_pkg.part(&chart_rels_id).is_some());

        // Redo reapplies cleanly.
        store.redo().expect("redo");
        let redone_pkg = store.package();
        let redone_sum = read_chart_summary(redone_pkg, &main_id, drawing_id).expect("redone");
        assert!(!redone_sum.has_external_data);
        assert_eq!(redone_sum.series[0].values, vec![12.5, 25.0, 37.5, 50.0]);
    }

    #[test]
    fn chart_title_legend_type_and_axis_ops_mutate_and_serialize_cleanly() {
        let (pkg, drawing_id) = build_chart_test_pkg(&sample_bar_chart_xml(false), false);
        let main_id = pkg.main_part_id().clone();
        let mut store = TreePackageStore::new(pkg);

        store
            .transact_story(
                StoryScope::Body,
                [
                    TreeDocOp::SetChartTitle {
                        drawing_id,
                        title: Some("Updated Chart Title".to_owned()),
                    },
                    TreeDocOp::SetChartLegend {
                        drawing_id,
                        visible: true,
                        pos: Some(ChartLegendPos::Right),
                    },
                    TreeDocOp::SetChartAxisBounds {
                        drawing_id,
                        update: ChartAxisBoundsUpdate {
                            target: ChartAxisTarget::PrimaryValue,
                            min: Some(Some(1.0)),
                            max: Some(Some(1000.0)),
                            reversed: Some(true),
                            log_base: Some(Some(10.0)),
                            title: Some(Some("Log Units".to_owned())),
                        },
                    },
                    TreeDocOp::SetChartType {
                        drawing_id,
                        kind: ChartPlotKind::Scatter,
                    },
                ],
                TransactionOptions::interactive(),
            )
            .expect("multi chart edits");

        let s = read_chart_summary(store.package(), &main_id, drawing_id).expect("summary");
        assert_eq!(s.title.as_deref(), Some("Updated Chart Title"));
        assert!(s.legend_visible);
        assert_eq!(s.legend_pos, Some(ChartLegendPos::Right));
        assert_eq!(s.plot_kind, Some(ChartPlotKind::Scatter));
        assert_eq!(s.series[0].x_values, vec![1.0, 2.0, 3.0]);
        assert_eq!(s.series[0].values, vec![10.0, 20.0, 30.0]);
        let val_ax = s.axes.iter().find(|a| a.kind == "valAx" && a.ax_id == 2).expect("valAx");
        assert_eq!(val_ax.min, Some(1.0));
        assert_eq!(val_ax.max, Some(1000.0));
        assert!(val_ax.reversed);
        assert_eq!(val_ax.log_base, Some(10.0));
        assert_eq!(val_ax.title.as_deref(), Some("Log Units"));

        // Convert to doughnut (drops axes) then back to bar (re-synthesizes axes), then clear title/legend.
        store
            .transact_story(
                StoryScope::Body,
                [
                    TreeDocOp::SetChartType {
                        drawing_id,
                        kind: ChartPlotKind::Doughnut,
                    },
                    TreeDocOp::SetChartType {
                        drawing_id,
                        kind: ChartPlotKind::Bar,
                    },
                    TreeDocOp::SetChartTitle {
                        drawing_id,
                        title: None,
                    },
                    TreeDocOp::SetChartLegend {
                        drawing_id,
                        visible: false,
                        pos: None,
                    },
                ],
                TransactionOptions::interactive(),
            )
            .expect("convert & clear");

        let saved = store.package().to_bytes().expect("save");
        let (reopened, _) = OoxmlPackage::from_bytes(&saved, &ResourceLimits::DEFAULT).expect("reopen");
        let rid = find_first_drawing_id(&reopened);
        let rs = read_chart_summary(&reopened, reopened.main_part_id(), rid).expect("reopened");
        assert_eq!(rs.plot_kind, Some(ChartPlotKind::Bar));
        assert_eq!(rs.title, None);
        assert!(!rs.legend_visible);
        assert_eq!(rs.axes.len(), 2);
    }

    #[test]
    fn chart_ops_reject_invalid_inputs_and_chart_ex() {
        let (pkg, drawing_id) = build_chart_test_pkg(&sample_bar_chart_xml(false), false);
        let mut store = TreePackageStore::new(pkg);

        assert!(
            store
                .transact_story(
                    StoryScope::Body,
                    [TreeDocOp::UpdateChartSeries {
                        drawing_id,
                        update: ChartSeriesUpdate {
                            series_index: 99,
                            name: None,
                            categories: None,
                            values: Some(vec![1.0]),
                            x_values: None,
                            bubble_sizes: None,
                        },
                    }],
                    TransactionOptions::interactive(),
                )
                .is_err()
        );

        assert!(
            store
                .transact_story(
                    StoryScope::Body,
                    [TreeDocOp::UpdateChartSeries {
                        drawing_id,
                        update: ChartSeriesUpdate {
                            series_index: 0,
                            name: None,
                            categories: None,
                            values: Some(vec![f64::NAN]),
                            x_values: None,
                            bubble_sizes: None,
                        },
                    }],
                    TransactionOptions::interactive(),
                )
                .is_err()
        );

        assert!(
            store
                .transact_story(
                    StoryScope::Body,
                    [TreeDocOp::SetChartAxisBounds {
                        drawing_id,
                        update: ChartAxisBoundsUpdate {
                            target: ChartAxisTarget::PrimaryValue,
                            min: Some(Some(50.0)),
                            max: Some(Some(10.0)),
                            reversed: None,
                            log_base: None,
                            title: None,
                        },
                    }],
                    TransactionOptions::interactive(),
                )
                .is_err()
        );

        assert!(
            store
                .transact_story(
                    StoryScope::Body,
                    [TreeDocOp::SetChartAxisBounds {
                        drawing_id,
                        update: ChartAxisBoundsUpdate {
                            target: ChartAxisTarget::PrimaryValue,
                            min: None,
                            max: None,
                            reversed: None,
                            log_base: Some(Some(1.0)),
                            title: None,
                        },
                    }],
                    TransactionOptions::interactive(),
                )
                .is_err()
        );

        // ChartEx package with mc:AlternateContent Requires="cx1" inspects cleanly & rejects edits.
        let styles_xml = format!(r#"<w:styles xmlns:w="{WML_NS}"/>"#);
        let settings_xml = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
        let doc_xml = format!(
            r#"<w:document xmlns:w="{WML_NS}" xmlns:r="{RELS_NS}" xmlns:wp="{WP_NS}" xmlns:a="{DRAWINGML_NS}" xmlns:mc="{MC_NS}" xmlns:cx="{CX_NS}" xmlns:cx1="http://schemas.microsoft.com/office/drawing/2015/9/8/chartex">
  <w:body>
    <w:p><w:r>
      <mc:AlternateContent>
        <mc:Choice Requires="cx1">
          <w:drawing><wp:inline><wp:extent cx="4572000" cy="3048000"/><wp:docPr id="1" name="Ex"/><a:graphic><a:graphicData uri="{CX_NS}"><cx:chart r:id="rIdEx"/></a:graphicData></a:graphic></wp:inline></w:drawing>
        </mc:Choice>
        <mc:Fallback><w:t>Fallback</w:t></mc:Fallback>
      </mc:AlternateContent>
    </w:r></w:p>
    <w:sectPr><w:pgSz w:w="12240" w:h="15840"/></w:sectPr>
  </w:body>
</w:document>"#
        );
        let chart_ex_xml = format!(
            r#"<cx:chartSpace xmlns:cx="{CX_NS}" xmlns:a="{DRAWINGML_NS}"><cx:chartData><cx:data id="0"/></cx:chartData><cx:chart><cx:title><cx:tx><cx:txData><cx:v>Waterfall</cx:v></cx:txData></cx:tx></cx:title><cx:plotArea><cx:plotAreaRegion/></cx:plotArea></cx:chart></cx:chartSpace>"#
        );
        let ct = format!(
            r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/><Override PartName="/word/charts/chartEx1.xml" ContentType="{CHART_EX_CT}"/></Types>"#
        );
        let root_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
        );
        let doc_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rIdStyles" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="rIdSettings" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/><Relationship Id="rIdEx" Type="{REL_TYPE_CHART_EX}" Target="charts/chartEx1.xml"/></Relationships>"#
        );
        let bytes = write_zip_deterministic(&[
            ("[Content_Types].xml".into(), ct.as_bytes()),
            ("_rels/.rels".into(), root_rels.as_bytes()),
            ("word/_rels/document.xml.rels".into(), doc_rels.as_bytes()),
            ("word/document.xml".into(), doc_xml.as_bytes()),
            ("word/styles.xml".into(), styles_xml.as_bytes()),
            ("word/settings.xml".into(), settings_xml.as_bytes()),
            ("word/charts/chartEx1.xml".into(), chart_ex_xml.as_bytes()),
        ])
        .unwrap();
        let (ex_pkg, _) = OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT).unwrap();
        let ex_did = find_first_drawing_id(&ex_pkg);
        let ex_sum = read_chart_summary(&ex_pkg, ex_pkg.main_part_id(), ex_did).expect("ex summary");
        assert!(ex_sum.is_chart_ex);
        assert_eq!(ex_sum.title.as_deref(), Some("Waterfall"));

        let _ = find_element_in_part;
        let mut ex_store = TreePackageStore::new(ex_pkg);
        assert!(
            ex_store
                .transact_story(
                    StoryScope::Body,
                    [TreeDocOp::SetChartTitle {
                        drawing_id: ex_did,
                        title: Some("Nope".to_owned()),
                    }],
                    TransactionOptions::interactive(),
                )
                .is_err()
        );
    }

    #[test]
    fn set_chart_type_preserves_combo_axes_and_fixes_horz_bar_to_scatter_and_xy_bounds() {
        let chart_xml = format!(
            r#"<c:chartSpace xmlns:c="{CHART_NS}" xmlns:a="{DRAWINGML_NS}">
  <c:chart>
    <c:plotArea>
      <c:barChart>
        <c:barDir val="bar"/><c:grouping val="clustered"/>
        <c:ser><c:idx val="0"/><c:order val="0"/>
          <c:tx><c:v>Horz</c:v></c:tx>
          <c:cat><c:strLit><c:ptCount val="2"/><c:pt idx="0"><c:v>A</c:v></c:pt><c:pt idx="1"><c:v>B</c:v></c:pt></c:strLit></c:cat>
          <c:val><c:numLit><c:ptCount val="2"/><c:pt idx="0"><c:v>10</c:v></c:pt><c:pt idx="1"><c:v>20</c:v></c:pt></c:numLit></c:val>
        </c:ser>
        <c:axId val="1"/><c:axId val="2"/>
      </c:barChart>
      <c:lineChart>
        <c:ser><c:idx val="1"/><c:order val="1"/>
          <c:tx><c:v>SecLine</c:v></c:tx>
          <c:val><c:numLit><c:ptCount val="2"/><c:pt idx="0"><c:v>5</c:v></c:pt><c:pt idx="1"><c:v>15</c:v></c:pt></c:numLit></c:val>
        </c:ser>
        <c:axId val="1"/><c:axId val="3"/>
      </c:lineChart>
      <c:catAx><c:axId val="1"/><c:scaling/><c:axPos val="l"/></c:catAx>
      <c:valAx><c:axId val="2"/><c:scaling><c:min val="0"/><c:max val="50"/></c:scaling><c:axPos val="b"/></c:valAx>
      <c:valAx><c:axId val="3"/><c:scaling><c:min val="0"/><c:max val="30"/></c:scaling><c:axPos val="r"/></c:valAx>
    </c:plotArea>
  </c:chart>
</c:chartSpace>"#
        );
        let (pkg, _) = build_chart_test_pkg(&chart_xml, false);
        let did = find_first_drawing_id(&pkg);
        let mut store = TreePackageStore::new(pkg);

        // Converting first plot (BarHorz) in combo to Pie must keep shared axId=1 and secondary axId=3 untouched!
        store
            .transact_story(
                StoryScope::Body,
                [TreeDocOp::SetChartType {
                    drawing_id: did,
                    kind: ChartPlotKind::Pie,
                }],
                TransactionOptions::interactive(),
            )
            .expect("combo horz -> pie");
        let pie_sum = read_chart_summary(store.package(), store.package().main_part_id(), did).unwrap();
        assert_eq!(pie_sum.plot_kind, Some(ChartPlotKind::Pie));
        assert!(pie_sum.axes.iter().any(|a| a.ax_id == 1));
        assert!(pie_sum.axes.iter().any(|a| a.ax_id == 3 && a.pos.as_deref() == Some("r")));
        assert!(!pie_sum.axes.iter().any(|a| a.ax_id == 2));

        store.undo().expect("undo to bar horz");

        // Single-plot BarHorz -> Scatter converts catAx("l") -> valAx("b") and valAx("b") -> valAx("l")
        let single_horz = format!(
            r#"<c:chartSpace xmlns:c="{CHART_NS}" xmlns:a="{DRAWINGML_NS}">
  <c:chart><c:plotArea>
    <c:barChart><c:barDir val="bar"/>
      <c:ser><c:idx val="0"/><c:order val="0"/>
        <c:cat><c:strLit><c:ptCount val="2"/><c:pt idx="0"><c:v>1</c:v></c:pt><c:pt idx="1"><c:v>2</c:v></c:pt></c:strLit></c:cat>
        <c:val><c:numLit><c:ptCount val="2"/><c:pt idx="0"><c:v>10</c:v></c:pt><c:pt idx="1"><c:v>20</c:v></c:pt></c:numLit></c:val>
      </c:ser>
      <c:axId val="10"/><c:axId val="20"/>
    </c:barChart>
    <c:catAx><c:axId val="10"/><c:scaling/><c:axPos val="l"/></c:catAx>
    <c:valAx><c:axId val="20"/><c:scaling><c:min val="5"/><c:max val="25"/></c:scaling><c:axPos val="b"/></c:valAx>
  </c:plotArea></c:chart>
</c:chartSpace>"#
        );
        let (pkg2, _) = build_chart_test_pkg(&single_horz, false);
        let did2 = find_first_drawing_id(&pkg2);
        let mut s2 = TreePackageStore::new(pkg2);
        s2.transact_story(
            StoryScope::Body,
            [TreeDocOp::SetChartType {
                drawing_id: did2,
                kind: ChartPlotKind::Scatter,
            }],
            TransactionOptions::interactive(),
        )
        .expect("horz -> scatter");
        let sc_sum = read_chart_summary(s2.package(), s2.package().main_part_id(), did2).unwrap();
        assert_eq!(sc_sum.plot_kind, Some(ChartPlotKind::Scatter));
        let ax10 = sc_sum.axes.iter().find(|a| a.ax_id == 10).unwrap();
        let ax20 = sc_sum.axes.iter().find(|a| a.ax_id == 20).unwrap();
        assert_eq!(ax10.kind, "valAx");
        assert_eq!(ax10.pos.as_deref(), Some("b"));
        assert_eq!(ax20.kind, "valAx");
        assert_eq!(ax20.pos.as_deref(), Some("l"));
        assert_eq!(ax20.min, Some(5.0));

        // PrimaryValue targets Y axis (20, "l") and PrimaryCategory targets X axis (10, "b") on Scatter.
        s2.transact_story(
            StoryScope::Body,
            [
                TreeDocOp::SetChartAxisBounds {
                    drawing_id: did2,
                    update: ChartAxisBoundsUpdate {
                        target: ChartAxisTarget::PrimaryValue,
                        min: Some(Some(0.0)),
                        max: Some(Some(100.0)),
                        reversed: None,
                        log_base: None,
                        title: None,
                    },
                },
                TreeDocOp::SetChartAxisBounds {
                    drawing_id: did2,
                    update: ChartAxisBoundsUpdate {
                        target: ChartAxisTarget::PrimaryCategory,
                        min: Some(Some(1.0)),
                        max: Some(Some(10.0)),
                        reversed: None,
                        log_base: None,
                        title: None,
                    },
                },
            ],
            TransactionOptions::interactive(),
        )
        .expect("xy scatter axis targeting");
        let sc_after = read_chart_summary(s2.package(), s2.package().main_part_id(), did2).unwrap();
        assert_eq!(sc_after.axes.iter().find(|a| a.ax_id == 20).unwrap().max, Some(100.0));
        assert_eq!(sc_after.axes.iter().find(|a| a.ax_id == 10).unwrap().min, Some(1.0));
    }

    #[test]
    fn scatter_to_bubble_and_col_preserves_xy_axis_ids_bounds_and_titles() {
        let scatter_xml = format!(
            r#"<c:chartSpace xmlns:c="{CHART_NS}" xmlns:a="{DRAWINGML_NS}">
  <c:chart><c:plotArea>
    <c:scatterChart>
      <c:ser><c:idx val="0"/><c:order val="0"/>
        <c:xVal><c:numLit><c:ptCount val="2"/><c:pt idx="0"><c:v>1</c:v></c:pt><c:pt idx="1"><c:v>5</c:v></c:pt></c:numLit></c:xVal>
        <c:yVal><c:numLit><c:ptCount val="2"/><c:pt idx="0"><c:v>10</c:v></c:pt><c:pt idx="1"><c:v>50</c:v></c:pt></c:numLit></c:yVal>
      </c:ser>
      <c:axId val="11"/><c:axId val="22"/>
    </c:scatterChart>
    <c:valAx><c:axId val="11"/><c:scaling><c:min val="0"/><c:max val="10"/></c:scaling><c:axPos val="b"/>
      <c:title><c:tx><c:rich><a:p><a:r><a:t>XAxis</a:t></a:r></a:p></c:rich></c:tx></c:title>
    </c:valAx>
    <c:valAx><c:axId val="22"/><c:scaling><c:min val="0"/><c:max val="100"/></c:scaling><c:axPos val="l"/>
      <c:title><c:tx><c:rich><a:p><a:r><a:t>YAxis</a:t></a:r></a:p></c:rich></c:tx></c:title>
    </c:valAx>
  </c:plotArea></c:chart>
</c:chartSpace>"#
        );
        let (pkg, did) = build_chart_test_pkg(&scatter_xml, false);
        let mut store = TreePackageStore::new(pkg);

        // Scatter -> Bubble keeps X(11, "b") & Y(22, "l") with bounds & titles intact.
        store
            .transact_story(
                StoryScope::Body,
                [TreeDocOp::SetChartType {
                    drawing_id: did,
                    kind: ChartPlotKind::Bubble,
                }],
                TransactionOptions::interactive(),
            )
            .expect("scatter -> bubble");
        let bub = read_chart_summary(store.package(), store.package().main_part_id(), did).unwrap();
        assert_eq!(bub.plot_kind, Some(ChartPlotKind::Bubble));
        let bx = bub.axes.iter().find(|a| a.ax_id == 11).unwrap();
        let by = bub.axes.iter().find(|a| a.ax_id == 22).unwrap();
        assert_eq!(bx.kind, "valAx");
        assert_eq!(bx.pos.as_deref(), Some("b"));
        assert_eq!(bx.max, Some(10.0));
        assert_eq!(bx.title.as_deref(), Some("XAxis"));
        assert_eq!(by.kind, "valAx");
        assert_eq!(by.pos.as_deref(), Some("l"));
        assert_eq!(by.max, Some(100.0));
        assert_eq!(by.title.as_deref(), Some("YAxis"));

        // Bubble -> Col keeps X(11, "b") as catAx & Y(22, "l") as valAx without swapping!
        store
            .transact_story(
                StoryScope::Body,
                [TreeDocOp::SetChartType {
                    drawing_id: did,
                    kind: ChartPlotKind::Col,
                }],
                TransactionOptions::interactive(),
            )
            .expect("bubble -> col");
        let col = read_chart_summary(store.package(), store.package().main_part_id(), did).unwrap();
        assert_eq!(col.plot_kind, Some(ChartPlotKind::Col));
        let cx = col.axes.iter().find(|a| a.ax_id == 11).unwrap();
        let cy = col.axes.iter().find(|a| a.ax_id == 22).unwrap();
        assert_eq!(cx.kind, "catAx");
        assert_eq!(cx.pos.as_deref(), Some("b"));
        assert_eq!(cx.title.as_deref(), Some("XAxis"));
        assert_eq!(cy.kind, "valAx");
        assert_eq!(cy.pos.as_deref(), Some("l"));
        assert_eq!(cy.max, Some(100.0));
        assert_eq!(cy.title.as_deref(), Some("YAxis"));
    }
}
