use super::{
    Arc, BTreeSet, ChartAxisBoundsUpdate, ChartAxisTarget, ChartPlotKind, ChartXmlBuilder,
    ExtractedFirstPlot, NodeIdAllocator, OoxmlElement, OoxmlNode, StoreRejection, axis_id_of,
    build_default_axis, build_title_element, child_val_str, find_child_local, format_chart_num,
    is_axis_element_name, is_plot_element_name, remove_children_named, replace_or_insert_child,
    upsert_ser_child, validate_non_empty_xml,
};

pub(super) fn target_axis_spec(
    target: ChartPlotKind,
) -> ((&'static str, &'static str), (&'static str, &'static str)) {
    if target.uses_xy_values() {
        (("valAx", "b"), ("valAx", "l"))
    } else if target == ChartPlotKind::Bar {
        (("catAx", "l"), ("valAx", "b"))
    } else {
        (("catAx", "b"), ("valAx", "l"))
    }
}

pub(super) fn rewrite_axis_element(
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
    builder.elem(
        alloc,
        tag,
        with_cross.attributes.to_vec(),
        with_cross.children.to_vec(),
    )
}

pub(super) fn pick_first_plot_xy_axis_ids(
    extracted: &ExtractedFirstPlot,
    owned_ids: &BTreeSet<u64>,
) -> (Option<u64>, Option<u64>) {
    let mut candidates: Vec<(u64, &str, Option<&str>)> = Vec::new();
    for node in &extracted.other_nodes {
        let Some(ax) = node
            .as_element()
            .filter(|e| is_axis_element_name(e.local_name.as_ref()))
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
        .or_else(|| {
            candidates
                .iter()
                .find(|(_, _, pos)| matches!(pos, Some("l" | "r")))
        })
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

pub(super) fn sync_axes_for_target_kind(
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
            if let Some(ax) = node
                .as_element()
                .filter(|e| is_axis_element_name(e.local_name.as_ref()))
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
                let Some(ax) = node
                    .as_element()
                    .filter(|e| is_axis_element_name(e.local_name.as_ref()))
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
            let Some(ax) = node
                .as_element()
                .filter(|e| is_axis_element_name(e.local_name.as_ref()))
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
        plot_children.push(OoxmlNode::Element(builder.val_elem(
            alloc,
            "axId",
            &id.to_string(),
        )));
    }
    (adjusted_other, final_axes)
}

pub(super) fn splice_plot_and_axes(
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

pub(super) fn validate_axis_bounds(update: &ChartAxisBoundsUpdate) -> Result<(), StoreRejection> {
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

pub(super) fn is_horizontal_xy_val_axis(ax: &OoxmlElement, ax_idx: usize) -> bool {
    match child_val_str(ax, "axPos") {
        Some("b" | "t") => true,
        Some("l" | "r") => false,
        _ => ax_idx == 0,
    }
}

pub(super) fn axis_matches_target(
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

pub(super) fn update_axis_element(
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

pub(super) fn apply_set_chart_axis_bounds(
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
