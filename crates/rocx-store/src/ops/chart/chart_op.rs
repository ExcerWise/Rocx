use super::{
    AppliedOpSummary, Arc, BTreeMap, CX_NS, ChartAxisSummary, ChartLegendPos, ChartPlotKind,
    ChartSeriesSummary, ChartSeriesUpdate, ChartSummary, ChartXmlBuilder, ImpactClass,
    MAX_CHART_POINTS, MAX_CHART_SCAN_DEPTH, MAX_CHART_SERIES, MAX_MCE_DEPTH, MceContext, MceScope,
    NodeId, NodeIdAllocator, NodeKind, OoxmlElement, OoxmlNode, OoxmlPackage, OoxmlPart, PartId,
    PartIndex, StoreRejection, TargetMode, TreeDocOp, XmlNamespace, ancestor_sdt_lock,
    apply_set_chart_axis_bounds, apply_set_chart_legend, apply_set_chart_title,
    apply_set_chart_type, apply_update_chart_series, detach_external_data_rel,
    ensure_ns_bindings_if_absent, ensure_part, find_element_indexed, has_revision_ancestor,
    is_valid_xml_text, map_store_err, replace_or_insert_child, resolve_internal_target,
    subtree_has_revision_markup, unprefixed_attr, validate_non_empty_xml,
};

pub(super) fn find_child_local<'a>(
    el: &'a OoxmlElement,
    local: &str,
) -> Option<&'a Arc<OoxmlElement>> {
    el.children
        .iter()
        .find_map(|c| c.as_element().filter(|e| e.local_name.as_ref() == local))
}

pub(super) fn attr_local<'a>(el: &'a OoxmlElement, local: &str) -> Option<&'a str> {
    el.attributes
        .iter()
        .find(|a| a.local_name.as_ref() == local)
        .map(|a| a.value.as_ref())
}

pub(super) fn child_val_str<'a>(parent: &'a OoxmlElement, child_name: &str) -> Option<&'a str> {
    find_child_local(parent, child_name).and_then(|c| attr_local(c, "val"))
}

pub(super) fn extract_plain_text(el: &OoxmlElement) -> String {
    let mut buf = String::new();
    collect_text_bounded(el, 0, &mut buf);
    buf.trim().to_owned()
}

pub(super) fn collect_text_bounded(el: &OoxmlElement, depth: usize, buf: &mut String) {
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

pub(super) fn extract_rich_title(el: &OoxmlElement) -> String {
    let mut parts = Vec::new();
    collect_rich_paragraphs(el, 0, &mut parts);
    parts.join(" ").trim().to_owned()
}

pub(super) fn collect_rich_paragraphs(el: &OoxmlElement, depth: usize, out: &mut Vec<String>) {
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

pub(super) fn collect_dml_t(el: &OoxmlElement, depth: usize, buf: &mut String) {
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

pub(super) fn chart_rel_id(chart_el: &OoxmlElement) -> Option<&str> {
    chart_el
        .attributes
        .iter()
        .find(|a| {
            a.local_name.as_ref() == "id"
                && (a.namespace == XmlNamespace::Rels || a.namespace == XmlNamespace::None)
        })
        .or_else(|| {
            chart_el
                .attributes
                .iter()
                .find(|a| a.local_name.as_ref() == "id")
        })
        .map(|a| a.value.as_ref())
}

pub(super) fn resolve_chart_part_id(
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

pub(super) fn is_chart_ex_root(root: &OoxmlElement) -> bool {
    root.namespace.as_str() == CX_NS || root.namespace.as_str().contains("chartex")
}

pub(super) fn is_plot_element_name(name: &str) -> bool {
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

pub(super) fn detect_plot_kind(plot_el: &OoxmlElement) -> Option<ChartPlotKind> {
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

pub(super) fn read_str_points(container: &OoxmlElement) -> Vec<String> {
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

pub(super) fn read_num_points(container: &OoxmlElement) -> Vec<f64> {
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

pub(super) fn read_title_text(container: &OoxmlElement) -> Option<String> {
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

pub(super) fn summarize_series(ser: &OoxmlElement, idx: usize) -> ChartSeriesSummary {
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

pub(super) fn summarize_axis(ax: &OoxmlElement) -> ChartAxisSummary {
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

pub(super) fn summarize_chart_ex(chart_part_id: PartId, root: &OoxmlElement) -> ChartSummary {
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
        &[("a", XmlNamespace::DrawingMl), ("r", XmlNamespace::Rels)],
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

pub(super) fn require_editable_chart_drawing(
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

pub(super) fn validate_series_update(update: &ChartSeriesUpdate) -> Result<(), StoreRejection> {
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

pub(super) fn validate_num_vec(label: &str, values: &[f64]) -> Result<(), StoreRejection> {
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

pub(super) fn format_chart_num(v: f64) -> String {
    if v == 0.0 {
        return "0".to_owned();
    }
    if (v - v.round()).abs() < 1e-9 && v.abs() < 1e12 {
        format!("{}", v.round() as i64)
    } else {
        format!("{v}")
    }
}

pub(super) fn build_str_cache_children(
    existing_cache: Option<&OoxmlElement>,
    items: &[String],
    cache_tag: &str,
    builder: &ChartXmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Arc<OoxmlElement> {
    let _ = existing_cache;
    let count_str = items.len().to_string();
    let mut children = Vec::with_capacity(items.len() + 1);
    children.push(OoxmlNode::Element(
        builder.val_elem(alloc, "ptCount", &count_str),
    ));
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

pub(super) fn build_num_cache_children(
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
    children.push(OoxmlNode::Element(
        builder.val_elem(alloc, "ptCount", &count_str),
    ));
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

pub(super) fn update_str_data_container(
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
    builder.elem(
        alloc,
        tag_name,
        Vec::new(),
        vec![OoxmlNode::Element(new_lit)],
    )
}

pub(super) fn update_num_data_container(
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
    builder.elem(
        alloc,
        tag_name,
        Vec::new(),
        vec![OoxmlNode::Element(new_lit)],
    )
}
