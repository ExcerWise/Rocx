use super::{
    Arc, BTreeSet, ChartLegendPos, ChartPlotKind, ChartSeriesUpdate, ChartXmlBuilder,
    ExtractedFirstPlot, NodeIdAllocator, NodeKind, OoxmlElement, OoxmlNode, OoxmlPackage,
    OoxmlText, PartId, StoreRejection, TargetMode, XmlNamespace, a_elem, attr_local,
    build_str_cache_children, child_val_str, find_child_local, format_chart_num,
    is_plot_element_name, map_store_err, part_name_key, push_unique_part, read_num_points,
    read_str_points, rels_part_for, remove_empty_rels_part, remove_part, remove_relationship,
    splice_plot_and_axes, sync_axes_for_target_kind, update_num_data_container,
    update_str_data_container, validate_non_empty_xml, validate_num_vec, validate_series_update,
};

pub(super) fn replace_or_insert_child(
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

pub(super) fn remove_children_named(parent: &OoxmlElement, local: &str) -> Vec<OoxmlNode> {
    parent
        .children
        .iter()
        .filter(|c| {
            c.as_element()
                .is_none_or(|e| e.local_name.as_ref() != local)
        })
        .cloned()
        .collect()
}

pub(super) fn update_series_tx(
    ser: &OoxmlElement,
    name: &str,
    builder: &ChartXmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Arc<OoxmlElement> {
    if let Some(tx) = find_child_local(ser, "tx")
        && let Some(str_ref) = find_child_local(tx, "strRef")
    {
        let old_cache = find_child_local(str_ref, "strCache").map(Arc::as_ref);
        let new_cache =
            build_str_cache_children(old_cache, &[name.to_owned()], "strCache", builder, alloc);
        let mut ref_children = remove_children_named(str_ref, "strCache");
        ref_children.push(OoxmlNode::Element(new_cache));
        return replace_or_insert_child(tx, "strRef", str_ref.with_children(ref_children));
    }
    let v_el = OoxmlNode::Element(builder.text_elem(alloc, "v", name));
    builder.elem(alloc, "tx", Vec::new(), vec![v_el])
}

pub(super) fn apply_update_to_ser(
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
                &[
                    "idx",
                    "order",
                    "tx",
                    "spPr",
                    "marker",
                    "dPt",
                    "dLbls",
                    "trendline",
                    "errBars",
                ],
            ))
            .clone();
        } else {
            let existing = find_child_local(&updated, "cat").map(Arc::as_ref);
            let cat = update_str_data_container(existing, "cat", cats, builder, alloc);
            updated = (*upsert_ser_child(
                &updated,
                "cat",
                cat,
                &[
                    "idx",
                    "order",
                    "tx",
                    "spPr",
                    "marker",
                    "dPt",
                    "dLbls",
                    "trendline",
                    "errBars",
                ],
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
            &[
                "idx",
                "order",
                "tx",
                "spPr",
                "marker",
                "dPt",
                "dLbls",
                "trendline",
                "errBars",
            ],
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
                "idx",
                "order",
                "tx",
                "spPr",
                "marker",
                "dPt",
                "dLbls",
                "trendline",
                "errBars",
                "cat",
                "xVal",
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
                "idx",
                "order",
                "tx",
                "spPr",
                "marker",
                "dPt",
                "dLbls",
                "trendline",
                "errBars",
                "cat",
                "xVal",
                "val",
                "yVal",
            ],
        ))
        .clone();
    }
    Ok(Arc::new(updated))
}

pub(super) fn upsert_ser_child(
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

pub(super) fn apply_update_chart_series(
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
        let is_xy = matches!(plot_el.local_name.as_ref(), "scatterChart" | "bubbleChart");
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
        next_pa_children.push(OoxmlNode::Element(
            plot_el.with_children(next_plot_children),
        ));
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

pub(super) fn detach_external_data_rel(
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

pub(super) fn build_title_element(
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
    let body_pr = OoxmlNode::Element(a_elem(
        alloc,
        NodeKind::Generic,
        "bodyPr",
        Vec::new(),
        Vec::new(),
    ));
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
    builder.elem(
        alloc,
        "title",
        Vec::new(),
        vec![OoxmlNode::Element(tx), overlay],
    )
}

pub(super) fn apply_set_chart_title(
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

pub(super) fn apply_set_chart_legend(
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
            let lpos =
                OoxmlNode::Element(builder.val_elem(alloc, "legendPos", resolved_pos.as_c_str()));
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

pub(super) fn convert_series_for_target_kind(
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
            Some(update_str_data_container(
                None, "cat", &strs, builder, alloc,
            ))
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

pub(super) fn build_default_axis(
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
    children.push(OoxmlNode::Element(builder.val_elem(
        alloc,
        "crossAx",
        &cross_ax.to_string(),
    )));
    builder.elem(alloc, kind, Vec::new(), children)
}

pub(super) fn is_axis_element_name(name: &str) -> bool {
    matches!(name, "catAx" | "valAx" | "dateAx" | "serAx")
}

pub(super) fn axis_id_of(ax: &OoxmlElement) -> Option<u64> {
    child_val_str(ax, "axId")
        .and_then(|s| s.parse::<u64>().ok())
        .filter(|&id| id > 0)
}

pub(super) fn collect_plot_ax_id_refs(plot_el: &OoxmlElement) -> Vec<u64> {
    plot_el
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .filter(|e| e.local_name.as_ref() == "axId")
        .filter_map(|e| attr_local(e, "val").and_then(|s| s.parse::<u64>().ok()))
        .filter(|&id| id > 0)
        .collect()
}

pub(super) fn extract_first_plot_info(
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
                    converted_series.push(OoxmlNode::Element(convert_series_for_target_kind(
                        ser, target, builder, alloc,
                    )));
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

pub(super) fn apply_set_chart_type(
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

    let (adjusted_other, final_axes) =
        sync_axes_for_target_kind(extracted, target, &mut plot_children, builder, alloc);
    let new_plot = builder.elem(alloc, target.xml_local_name(), Vec::new(), plot_children);
    let pa_children = splice_plot_and_axes(adjusted_other, new_plot, final_axes);

    let next_pa = plot_area.with_children(pa_children);
    let next_chart = replace_or_insert_child(chart_el, "plotArea", next_pa);
    Ok(replace_or_insert_child(root, "chart", next_chart))
}

pub(super) fn build_plot_header_children(
    target: ChartPlotKind,
    builder: &ChartXmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Vec<OoxmlNode> {
    let mut out = Vec::new();
    match target {
        ChartPlotKind::Bar => {
            out.push(OoxmlNode::Element(builder.val_elem(alloc, "barDir", "bar")));
            out.push(OoxmlNode::Element(builder.val_elem(
                alloc,
                "grouping",
                "clustered",
            )));
        }
        ChartPlotKind::Col => {
            out.push(OoxmlNode::Element(builder.val_elem(alloc, "barDir", "col")));
            out.push(OoxmlNode::Element(builder.val_elem(
                alloc,
                "grouping",
                "clustered",
            )));
        }
        ChartPlotKind::Line | ChartPlotKind::Area => {
            out.push(OoxmlNode::Element(
                builder.val_elem(alloc, "grouping", "standard"),
            ));
        }
        ChartPlotKind::Pie | ChartPlotKind::Doughnut => {
            out.push(OoxmlNode::Element(builder.val_elem(
                alloc,
                "varyColors",
                "1",
            )));
        }
        ChartPlotKind::OfPie => {
            out.push(OoxmlNode::Element(builder.val_elem(
                alloc,
                "ofPieType",
                "pie",
            )));
            out.push(OoxmlNode::Element(builder.val_elem(
                alloc,
                "varyColors",
                "1",
            )));
        }
        ChartPlotKind::Radar => {
            out.push(OoxmlNode::Element(builder.val_elem(
                alloc,
                "radarStyle",
                "standard",
            )));
        }
        ChartPlotKind::Scatter => {
            out.push(OoxmlNode::Element(builder.val_elem(
                alloc,
                "scatterStyle",
                "lineMarker",
            )));
        }
        ChartPlotKind::Bubble => {
            out.push(OoxmlNode::Element(builder.val_elem(
                alloc,
                "varyColors",
                "0",
            )));
        }
    }
    out
}

pub(super) fn append_plot_footer_children(
    target: ChartPlotKind,
    plot_children: &mut Vec<OoxmlNode>,
    builder: &ChartXmlBuilder,
    alloc: &mut NodeIdAllocator,
) {
    match target {
        ChartPlotKind::Doughnut => {
            plot_children.push(OoxmlNode::Element(
                builder.val_elem(alloc, "holeSize", "50"),
            ));
        }
        ChartPlotKind::OfPie => {
            plot_children.push(OoxmlNode::Element(builder.val_elem(
                alloc,
                "secondPieSize",
                "75",
            )));
        }
        ChartPlotKind::Bubble => {
            plot_children.push(OoxmlNode::Element(builder.val_elem(
                alloc,
                "bubbleScale",
                "100",
            )));
            plot_children.push(OoxmlNode::Element(builder.val_elem(
                alloc,
                "sizeRepresents",
                "area",
            )));
        }
        _ => {}
    }
}
