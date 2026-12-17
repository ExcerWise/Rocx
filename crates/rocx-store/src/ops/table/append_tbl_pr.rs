use super::{
    AppliedOpSummary, Arc, HashSet, ImpactClass, MAX_PAGE_SIZE_TWIPS, MAX_TWIPS_SIGNED, NodeId,
    NodeIdAllocator, NodeKind, OoxmlElement, OoxmlNode, OoxmlPackage, PartId, PartIndex,
    SetTableLookArgs, StoreRejection, TableBorderEdge, TableBorderWrite,
    TableCellHorizontalAlignment, TableCellMarginsSpec, TableCellVerticalAlignment,
    TableFloatingPositionSpec, TableLookSpec, TableWidthUnit, WmlBuilder, ancestor_sdt_lock,
    build_borders_container, commit_part_to_package, find_element_indexed, is_valid_xml_text,
    replace_element_in_part, require_table_editable, sort_property_children,
    subtree_has_revision_markup, update_tbl_pr, update_tc_pr, upsert_wml_attr,
    validate_table_borders,
};

pub(super) fn validate_and_mutate_cells<F>(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target_part: &PartId,
    cell_ids: &[NodeId],
    alloc: &mut NodeIdAllocator,
    mut mutate_cell: F,
) -> Result<AppliedOpSummary, StoreRejection>
where
    F: FnMut(&OoxmlElement, &WmlBuilder, &mut NodeIdAllocator) -> Arc<OoxmlElement>,
{
    if cell_ids.is_empty() {
        return Err(StoreRejection::InvalidArgs(
            "cell_ids cannot be empty".to_owned(),
        ));
    }
    let part = pkg
        .part(target_part)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();

    let mut unique_ids = Vec::with_capacity(cell_ids.len());
    let mut seen = HashSet::with_capacity(cell_ids.len());
    for &cid in cell_ids {
        if seen.insert(cid) {
            let cell =
                find_element_indexed(&part, index, cid).ok_or(StoreRejection::NodeNotFound)?;
            if cell.kind != NodeKind::TableCell {
                return Err(StoreRejection::InvalidOperation(
                    "target node is not a table cell".to_owned(),
                ));
            }
            if subtree_has_revision_markup(cell) {
                return Err(StoreRejection::TrackedChangesUnsupported);
            }
            let lock = ancestor_sdt_lock(&part, index, cid);
            if lock.content_locked || lock.data_bound {
                return Err(StoreRejection::ContentControlLocked);
            }
            unique_ids.push(cid);
        }
    }

    let builder = WmlBuilder::for_part(&part);
    let mut updated_part = part;
    let mut working_index = index.clone();

    for &cid in &unique_ids {
        let cell = find_element_indexed(&updated_part, &working_index, cid)
            .ok_or(StoreRejection::NodeNotFound)?
            .clone();
        let next_cell = mutate_cell(&cell, &builder, alloc);
        updated_part = replace_element_in_part(&updated_part, &working_index, cid, next_cell)?;
        working_index = PartIndex::build(&updated_part);
    }

    *index = working_index;
    Arc::make_mut(&mut pkg.parts).insert(updated_part.part_id.clone(), updated_part);

    Ok(AppliedOpSummary {
        impact: ImpactClass::ParagraphLocal,
        dirty_nodes: unique_ids,
        created_nodes: Vec::new(),
        deleted_nodes: Vec::new(),
        touched_parts: vec![target_part.clone()],
    })
}

pub(crate) fn normalize_hex_fill(raw: &str) -> Result<String, StoreRejection> {
    if raw.eq_ignore_ascii_case("auto") {
        return Ok("auto".to_owned());
    }
    let trimmed = raw.strip_prefix('#').unwrap_or(raw);
    if trimmed.len() == 6 && trimmed.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Ok(trimmed.to_ascii_uppercase());
    }
    Err(StoreRejection::InvalidArgs(format!(
        "fill_hex `{raw}` must be 6 hex digits or `auto`"
    )))
}

pub(super) fn apply_set_table_cell_borders(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target_part: &PartId,
    cell_ids: &[NodeId],
    borders: &[TableBorderWrite],
    alloc: &mut NodeIdAllocator,
) -> Result<AppliedOpSummary, StoreRejection> {
    validate_table_borders(borders, true)?;
    validate_and_mutate_cells(
        pkg,
        index,
        target_part,
        cell_ids,
        alloc,
        |cell, builder, alloc| {
            update_tc_pr(
                cell,
                |children, alloc| {
                    let mut out: Vec<OoxmlNode> = children
                        .into_iter()
                        .filter(|n| n.as_element().is_none_or(|e| !e.is_wml("tcBorders")))
                        .collect();
                    if !borders.is_empty() {
                        out.push(OoxmlNode::Element(build_borders_container(
                            "tcBorders",
                            borders,
                            &TableBorderEdge::TC_ORDER,
                            builder,
                            alloc,
                        )));
                    }
                    out
                },
                builder,
                alloc,
            )
        },
    )
}

pub(super) fn apply_set_table_cell_fill(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target_part: &PartId,
    cell_ids: &[NodeId],
    fill_hex: Option<&str>,
    alloc: &mut NodeIdAllocator,
) -> Result<AppliedOpSummary, StoreRejection> {
    let normalized = fill_hex.map(normalize_hex_fill).transpose()?;
    validate_and_mutate_cells(
        pkg,
        index,
        target_part,
        cell_ids,
        alloc,
        |cell, builder, alloc| {
            update_tc_pr(
                cell,
                |children, alloc| {
                    let existing_shd = children
                        .iter()
                        .filter_map(OoxmlNode::as_element)
                        .find(|e| e.is_wml("shd"))
                        .cloned();
                    let mut out: Vec<OoxmlNode> = children
                        .into_iter()
                        .filter(|n| n.as_element().is_none_or(|e| !e.is_wml("shd")))
                        .collect();
                    if let Some(ref fill) = normalized {
                        let shd = match existing_shd {
                            Some(prev) => {
                                let mut attrs = upsert_wml_attr(
                                    &prev.attributes,
                                    "fill",
                                    fill.clone(),
                                    builder,
                                );
                                if prev.wml_attr("val").is_none() {
                                    attrs =
                                        upsert_wml_attr(&attrs, "val", "clear".to_owned(), builder);
                                }
                                if prev.wml_attr("color").is_none() {
                                    attrs = upsert_wml_attr(
                                        &attrs,
                                        "color",
                                        "auto".to_owned(),
                                        builder,
                                    );
                                }
                                builder.with_updated_attrs(&prev, attrs, Some(alloc.alloc()))
                            }
                            None => builder.generic_wml(
                                alloc.alloc(),
                                "shd",
                                vec![
                                    builder.attr("val", "clear"),
                                    builder.attr("color", "auto"),
                                    builder.attr("fill", fill.as_str()),
                                ],
                                Vec::new(),
                            ),
                        };
                        out.push(OoxmlNode::Element(shd));
                    }
                    out
                },
                builder,
                alloc,
            )
        },
    )
}

pub(super) fn with_tc_v_align(
    children: Vec<OoxmlNode>,
    alignment: Option<TableCellVerticalAlignment>,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Vec<OoxmlNode> {
    let mut out: Vec<OoxmlNode> = children
        .into_iter()
        .filter(|n| n.as_element().is_none_or(|e| !e.is_wml("vAlign")))
        .collect();
    if let Some(align) = alignment {
        out.push(OoxmlNode::Element(builder.generic_wml(
            alloc.alloc(),
            "vAlign",
            vec![builder.attr("val", align.as_wml_str())],
            Vec::new(),
        )));
    }
    out
}

pub(super) fn validate_table_width(width: i32, unit: TableWidthUnit) -> Result<(), StoreRejection> {
    match unit {
        TableWidthUnit::Auto => Ok(()),
        TableWidthUnit::Dxa => {
            if !(0..=MAX_PAGE_SIZE_TWIPS).contains(&width) {
                return Err(StoreRejection::InvalidArgs(format!(
                    "table/cell width {width} dxa must be in 0..={MAX_PAGE_SIZE_TWIPS}"
                )));
            }
            Ok(())
        }
        TableWidthUnit::Pct => {
            if !(0..=5000).contains(&width) {
                return Err(StoreRejection::InvalidArgs(format!(
                    "table/cell percentage width {width} must be in 0..=5000 (50ths of a percent)"
                )));
            }
            Ok(())
        }
    }
}

pub(super) fn validate_margins_spec(margins: &TableCellMarginsSpec) -> Result<(), StoreRejection> {
    let max = MAX_PAGE_SIZE_TWIPS as u32;
    for (edge, val) in [
        ("top", margins.top),
        ("bottom", margins.bottom),
        ("left", margins.left),
        ("right", margins.right),
    ] {
        if let Some(v) = val
            && v > max
        {
            return Err(StoreRejection::InvalidArgs(format!(
                "cell margin {edge}={v} exceeds {max} twips"
            )));
        }
    }
    Ok(())
}

pub(super) fn validate_opt_token(
    name: &str,
    val: Option<&str>,
    allowed: &[&str],
) -> Result<(), StoreRejection> {
    if let Some(token) = val
        && !allowed.contains(&token)
    {
        return Err(StoreRejection::InvalidArgs(format!(
            "invalid {name} `{token}`"
        )));
    }
    Ok(())
}

pub(super) fn validate_floating_position_spec(
    spec: &TableFloatingPositionSpec,
) -> Result<(), StoreRejection> {
    validate_opt_token(
        "horz_anchor",
        spec.horz_anchor.as_deref(),
        &["margin", "page", "text"],
    )?;
    validate_opt_token(
        "vert_anchor",
        spec.vert_anchor.as_deref(),
        &["margin", "page", "text"],
    )?;
    validate_opt_token(
        "tblp_x_spec",
        spec.tblp_x_spec.as_deref(),
        &["left", "center", "right", "inside", "outside"],
    )?;
    validate_opt_token(
        "tblp_y_spec",
        spec.tblp_y_spec.as_deref(),
        &["top", "center", "bottom", "inside", "outside", "inline"],
    )?;
    validate_opt_token("overlap", spec.overlap.as_deref(), &["overlap", "never"])?;
    for (axis, coord) in [("tblp_x", spec.tblp_x), ("tblp_y", spec.tblp_y)] {
        if let Some(c) = coord
            && !(-MAX_TWIPS_SIGNED..=MAX_TWIPS_SIGNED).contains(&c)
        {
            return Err(StoreRejection::InvalidArgs(format!(
                "{axis} coordinate {c} out of range"
            )));
        }
    }
    let max_dist = MAX_PAGE_SIZE_TWIPS as u32;
    for (side, dist) in [
        ("left_from_text", spec.left_from_text),
        ("right_from_text", spec.right_from_text),
        ("top_from_text", spec.top_from_text),
        ("bottom_from_text", spec.bottom_from_text),
    ] {
        if let Some(d) = dist
            && d > max_dist
        {
            return Err(StoreRejection::InvalidArgs(format!(
                "{side}={d} exceeds {max_dist} twips"
            )));
        }
    }
    Ok(())
}

pub(super) fn build_width_elem(
    local_name: &str,
    width: i32,
    unit: TableWidthUnit,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Arc<OoxmlElement> {
    let w_val = if unit == TableWidthUnit::Auto {
        0
    } else {
        width
    };
    builder.generic_wml(
        alloc.alloc(),
        local_name,
        vec![
            builder.attr("w", w_val.to_string()),
            builder.attr("type", unit.as_wml_str()),
        ],
        Vec::new(),
    )
}

pub(super) fn build_cell_margins_elem(
    container_local: &str,
    margins: &TableCellMarginsSpec,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Arc<OoxmlElement> {
    let mut children = Vec::new();
    for (edge, val) in [
        ("top", margins.top),
        ("left", margins.left),
        ("bottom", margins.bottom),
        ("right", margins.right),
    ] {
        if let Some(v) = val {
            children.push(OoxmlNode::Element(builder.generic_wml(
                alloc.alloc(),
                edge,
                vec![
                    builder.attr("w", v.to_string()),
                    builder.attr("type", "dxa"),
                ],
                Vec::new(),
            )));
        }
    }
    builder.generic_wml(alloc.alloc(), container_local, Vec::new(), children)
}

pub(super) fn build_tbl_look_elem(
    look: TableLookSpec,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Arc<OoxmlElement> {
    let flag = |b: bool| if b { "1" } else { "0" };
    builder.generic_wml(
        alloc.alloc(),
        "tblLook",
        vec![
            builder.attr("val", look.to_wml_val_hex()),
            builder.attr("firstRow", flag(look.first_row)),
            builder.attr("lastRow", flag(look.last_row)),
            builder.attr("firstColumn", flag(look.first_column)),
            builder.attr("lastColumn", flag(look.last_column)),
            builder.attr("noHBand", flag(look.no_h_band)),
            builder.attr("noVBand", flag(look.no_v_band)),
        ],
        Vec::new(),
    )
}

pub(super) fn build_tbl_p_pr_elem(
    spec: &TableFloatingPositionSpec,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Arc<OoxmlElement> {
    let mut attrs = Vec::new();
    for (name, val) in [
        ("leftFromText", spec.left_from_text.map(|v| v.to_string())),
        ("rightFromText", spec.right_from_text.map(|v| v.to_string())),
        ("topFromText", spec.top_from_text.map(|v| v.to_string())),
        (
            "bottomFromText",
            spec.bottom_from_text.map(|v| v.to_string()),
        ),
        ("vertAnchor", spec.vert_anchor.clone()),
        ("horzAnchor", spec.horz_anchor.clone()),
        ("tblpXSpec", spec.tblp_x_spec.clone()),
        ("tblpX", spec.tblp_x.map(|v| v.to_string())),
        ("tblpYSpec", spec.tblp_y_spec.clone()),
        ("tblpY", spec.tblp_y.map(|v| v.to_string())),
    ] {
        if let Some(v) = val {
            attrs.push(builder.attr(name, v));
        }
    }
    builder.generic_wml(alloc.alloc(), "tblpPr", attrs, Vec::new())
}

pub(super) fn update_paragraph_jc_attr(
    p: &OoxmlElement,
    h_align: TableCellHorizontalAlignment,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Arc<OoxmlElement> {
    let existing_ppr = p
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml("pPr"));
    let mut ppr_children: Vec<OoxmlNode> = existing_ppr
        .map_or_else(Vec::new, |ppr| ppr.children.to_vec())
        .into_iter()
        .filter(|n| n.as_element().is_none_or(|e| !e.is_wml("jc")))
        .collect();
    ppr_children.push(OoxmlNode::Element(builder.generic_wml(
        alloc.alloc(),
        "jc",
        vec![builder.attr("val", h_align.as_wml_str())],
        Vec::new(),
    )));
    let sorted_ppr = sort_property_children("pPr", ppr_children);
    let next_ppr = match existing_ppr {
        Some(prev) => prev.with_children(sorted_ppr),
        None => builder.generic_wml(alloc.alloc(), "pPr", Vec::new(), sorted_ppr),
    };

    let mut next_children = Vec::with_capacity(p.children.len() + 1);
    let mut replaced = false;
    for child in &p.children {
        if child.as_element().is_some_and(|e| e.is_wml("pPr")) {
            next_children.push(OoxmlNode::Element(Arc::clone(&next_ppr)));
            replaced = true;
        } else {
            next_children.push(child.clone());
        }
    }
    if !replaced {
        next_children.insert(0, OoxmlNode::Element(next_ppr));
    }
    p.with_children(next_children)
}

pub(super) fn update_cell_paragraphs_h_align(
    tc: &OoxmlElement,
    h_align: TableCellHorizontalAlignment,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Arc<OoxmlElement> {
    let next_children = tc
        .children
        .iter()
        .map(|node| match node {
            OoxmlNode::Element(e) if e.kind == NodeKind::Paragraph => {
                OoxmlNode::Element(update_paragraph_jc_attr(e, h_align, builder, alloc))
            }
            _ => node.clone(),
        })
        .collect();
    tc.with_children(next_children)
}

pub(super) fn validate_optional_xml_val(
    name: &str,
    opt: Option<&Option<String>>,
) -> Result<(), StoreRejection> {
    if let Some(Some(s)) = opt
        && !is_valid_xml_text(s)
    {
        return Err(StoreRejection::InvalidArgs(format!(
            "{name} contains invalid XML characters"
        )));
    }
    Ok(())
}

pub(super) fn validate_table_look_args(args: &SetTableLookArgs<'_>) -> Result<(), StoreRejection> {
    if let Some((w, unit)) = args.width {
        validate_table_width(w, unit)?;
    }
    if let Some(ind) = args.indent_twips
        && !(0..=MAX_PAGE_SIZE_TWIPS).contains(&ind)
    {
        return Err(StoreRejection::InvalidArgs(format!(
            "table indent {ind} must be in 0..={MAX_PAGE_SIZE_TWIPS}"
        )));
    }
    if let Some(margins) = args.default_cell_margins {
        validate_margins_spec(&margins)?;
    }
    if let Some(Some(sp)) = args.cell_spacing_twips
        && sp > MAX_PAGE_SIZE_TWIPS as u32
    {
        return Err(StoreRejection::InvalidArgs(format!(
            "cell spacing {sp} exceeds {MAX_PAGE_SIZE_TWIPS} twips"
        )));
    }
    if let Some(Some(fp)) = args.floating_position {
        validate_floating_position_spec(fp)?;
    }
    validate_optional_xml_val("caption", args.caption)?;
    validate_optional_xml_val("description", args.description)?;
    Ok(())
}

pub(super) fn is_replaced_tbl_pr_child(elem: &OoxmlElement, args: &SetTableLookArgs<'_>) -> bool {
    (args.look.is_some() && elem.is_wml("tblLook"))
        || (args.auto_fit.is_some() && elem.is_wml("tblLayout"))
        || (args.width.is_some() && elem.is_wml("tblW"))
        || (args.indent_twips.is_some() && elem.is_wml("tblInd"))
        || (args.default_cell_margins.is_some() && elem.is_wml("tblCellMar"))
        || (args.cell_spacing_twips.is_some() && elem.is_wml("tblCellSpacing"))
        || (args.floating_position.is_some()
            && (elem.is_wml("tblpPr") || elem.is_wml("tblOverlap")))
        || (args.caption.is_some() && elem.is_wml("tblCaption"))
        || (args.description.is_some() && elem.is_wml("tblDescription"))
}

pub(super) fn append_tbl_pr_look_options(
    out: &mut Vec<OoxmlNode>,
    args: &SetTableLookArgs<'_>,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) {
    if let Some(look) = args.look {
        out.push(OoxmlNode::Element(build_tbl_look_elem(
            look, builder, alloc,
        )));
    }
    if let Some(auto_fit) = args.auto_fit {
        let mode = if auto_fit { "autofit" } else { "fixed" };
        out.push(OoxmlNode::Element(builder.generic_wml(
            alloc.alloc(),
            "tblLayout",
            vec![builder.attr("type", mode)],
            Vec::new(),
        )));
    }
    if let Some((w, unit)) = args.width {
        out.push(OoxmlNode::Element(build_width_elem(
            "tblW", w, unit, builder, alloc,
        )));
    }
    if let Some(ind) = args.indent_twips {
        out.push(OoxmlNode::Element(builder.generic_wml(
            alloc.alloc(),
            "tblInd",
            vec![
                builder.attr("w", ind.to_string()),
                builder.attr("type", "dxa"),
            ],
            Vec::new(),
        )));
    }
    if let Some(margins) = args.default_cell_margins {
        out.push(OoxmlNode::Element(build_cell_margins_elem(
            "tblCellMar",
            &margins,
            builder,
            alloc,
        )));
    }
    if let Some(Some(sp)) = args.cell_spacing_twips {
        out.push(OoxmlNode::Element(builder.generic_wml(
            alloc.alloc(),
            "tblCellSpacing",
            vec![
                builder.attr("w", sp.to_string()),
                builder.attr("type", "dxa"),
            ],
            Vec::new(),
        )));
    }
    if let Some(Some(fp)) = args.floating_position {
        out.push(OoxmlNode::Element(build_tbl_p_pr_elem(fp, builder, alloc)));
        if let Some(overlap) = &fp.overlap {
            out.push(OoxmlNode::Element(builder.generic_wml(
                alloc.alloc(),
                "tblOverlap",
                vec![builder.attr("val", overlap.as_str())],
                Vec::new(),
            )));
        }
    }
    if let Some(Some(cap)) = args.caption
        && !cap.is_empty()
    {
        out.push(OoxmlNode::Element(builder.generic_wml(
            alloc.alloc(),
            "tblCaption",
            vec![builder.attr("val", cap.as_str())],
            Vec::new(),
        )));
    }
    if let Some(Some(desc)) = args.description
        && !desc.is_empty()
    {
        out.push(OoxmlNode::Element(builder.generic_wml(
            alloc.alloc(),
            "tblDescription",
            vec![builder.attr("val", desc.as_str())],
            Vec::new(),
        )));
    }
}

pub(super) fn apply_set_table_look_and_options(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target_part: &PartId,
    args: SetTableLookArgs<'_>,
    alloc: &mut NodeIdAllocator,
) -> Result<AppliedOpSummary, StoreRejection> {
    validate_table_look_args(&args)?;
    let part = pkg
        .part(target_part)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    let tbl = require_table_editable(&part, index, args.table_id, false)?.clone();
    let builder = WmlBuilder::for_part(&part);
    let updated_tbl = update_tbl_pr(
        &tbl,
        |children, alloc| {
            let mut out: Vec<OoxmlNode> = children
                .into_iter()
                .filter(|n| {
                    n.as_element()
                        .is_none_or(|e| !is_replaced_tbl_pr_child(e, &args))
                })
                .collect();
            append_tbl_pr_look_options(&mut out, &args, &builder, alloc);
            out
        },
        &builder,
        alloc,
    );
    let updated_part = replace_element_in_part(&part, index, args.table_id, updated_tbl)?;
    commit_part_to_package(pkg, index, updated_part);
    Ok(AppliedOpSummary {
        impact: ImpactClass::FlowStructural,
        dirty_nodes: vec![args.table_id],
        created_nodes: Vec::new(),
        deleted_nodes: Vec::new(),
        touched_parts: vec![target_part.clone()],
    })
}

pub(super) fn apply_set_table_bidi_visual(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target_part: &PartId,
    table_id: NodeId,
    bidi_visual: bool,
    alloc: &mut NodeIdAllocator,
) -> Result<AppliedOpSummary, StoreRejection> {
    let part = pkg
        .part(target_part)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    let tbl = require_table_editable(&part, index, table_id, false)?.clone();
    let builder = WmlBuilder::for_part(&part);
    let updated_tbl = update_tbl_pr(
        &tbl,
        |children, alloc| {
            let mut out: Vec<OoxmlNode> = children
                .into_iter()
                .filter(|n| n.as_element().is_none_or(|e| !e.is_wml("bidiVisual")))
                .collect();
            if bidi_visual {
                out.push(OoxmlNode::Element(builder.generic_wml(
                    alloc.alloc(),
                    "bidiVisual",
                    Vec::new(),
                    Vec::new(),
                )));
            }
            out
        },
        &builder,
        alloc,
    );
    let updated_part = replace_element_in_part(&part, index, table_id, updated_tbl)?;
    commit_part_to_package(pkg, index, updated_part);
    Ok(AppliedOpSummary {
        impact: ImpactClass::FlowStructural,
        dirty_nodes: vec![table_id],
        created_nodes: Vec::new(),
        deleted_nodes: Vec::new(),
        touched_parts: vec![target_part.clone()],
    })
}
