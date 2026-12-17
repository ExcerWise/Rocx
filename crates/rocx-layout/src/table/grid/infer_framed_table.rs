use super::{
    Arc, FloatHorzAnchor, FloatVertAnchor, FloatXSpec, FloatYSpec, MAX_PARAGRAPH_SPACING_PT,
    MarkupViewMode, NodeKind, OoxmlElement, OoxmlNode, RawCell, RawRow, TableAlign, TableFloatSpec,
    TblWidth, Twips, attr_twips_f64, effective_p_pr_for_mode, find_wml_child, on_off_str,
    parse_twips_measure, parse_width_elem, wml_attr,
};

pub(super) fn read_is_fixed_layout(
    tbl_pr: Option<&OoxmlElement>,
    style_chain: &[(
        &rocx_store::StyleDefinition,
        &crate::cascade::StyleTableMargins,
    )],
) -> bool {
    if let Some(el) = tbl_pr.and_then(|p| find_wml_child(p, "tblLayout")) {
        return wml_attr(el, "type") == Some("fixed");
    }
    let mut fixed = false;
    for (def, _) in style_chain {
        for prop in &def.tbl_pr {
            if prop.local_name == "tblLayout" {
                fixed = prop.attributes.get("type").map(String::as_str) == Some("fixed");
            }
        }
    }
    fixed
}

pub(super) fn read_bidi_visual(
    tbl_pr: Option<&OoxmlElement>,
    style_chain: &[(
        &rocx_store::StyleDefinition,
        &crate::cascade::StyleTableMargins,
    )],
) -> bool {
    let mut bidi = false;
    for (def, _) in style_chain {
        for prop in &def.tbl_pr {
            if prop.local_name == "bidiVisual" {
                bidi = prop
                    .attributes
                    .get("val")
                    .map(String::as_str)
                    .is_none_or(on_off_str);
            }
        }
    }
    if let Some(el) = tbl_pr.and_then(|p| find_wml_child(p, "bidiVisual")) {
        return wml_attr(el, "val").is_none_or(on_off_str);
    }
    bidi
}

pub(super) fn parse_cell_spacing_attrs(ty: &str, raw: &str) -> Option<f64> {
    match ty {
        "nil" | "auto" | "pct" => Some(0.0),
        _ => parse_twips_measure(raw).map(|tw| {
            Twips(tw.max(0))
                .to_points()
                .value()
                .clamp(0.0, MAX_PARAGRAPH_SPACING_PT)
        }),
    }
}

pub(super) fn parse_cell_spacing_elem(el: &OoxmlElement) -> Option<f64> {
    let ty = wml_attr(el, "type").unwrap_or("dxa");
    let raw = wml_attr(el, "w").unwrap_or("0");
    parse_cell_spacing_attrs(ty, raw)
}

pub(super) fn read_table_cell_spacing(
    tbl_pr: Option<&OoxmlElement>,
    style_chain: &[(
        &rocx_store::StyleDefinition,
        &crate::cascade::StyleTableMargins,
    )],
) -> f64 {
    let mut spacing = 0.0_f64;
    for (def, _) in style_chain {
        for prop in &def.tbl_pr {
            if prop.local_name == "tblCellSpacing" {
                let ty = prop
                    .attributes
                    .get("type")
                    .map(String::as_str)
                    .unwrap_or("dxa");
                let raw = prop.attributes.get("w").map(String::as_str).unwrap_or("0");
                if let Some(sp) = parse_cell_spacing_attrs(ty, raw) {
                    spacing = sp;
                }
            }
        }
    }
    if let Some(el) = tbl_pr.and_then(|p| find_wml_child(p, "tblCellSpacing"))
        && let Some(sp) = parse_cell_spacing_elem(el)
    {
        return sp;
    }
    spacing
}

pub(super) fn read_tbl_text_attr(tbl_pr: Option<&OoxmlElement>, local: &str) -> Option<Arc<str>> {
    let el = tbl_pr.and_then(|p| find_wml_child(p, local))?;
    let val = wml_attr(el, "val")?.trim();
    (!val.is_empty()).then(|| Arc::from(val))
}

pub(super) fn read_table_align(
    tbl_pr: Option<&OoxmlElement>,
    style_chain: &[(
        &rocx_store::StyleDefinition,
        &crate::cascade::StyleTableMargins,
    )],
) -> TableAlign {
    if let Some(el) = tbl_pr.and_then(|p| find_wml_child(p, "jc")) {
        return match wml_attr(el, "val") {
            Some("center") => TableAlign::Center,
            Some("right" | "end") => TableAlign::Right,
            _ => TableAlign::Left,
        };
    }
    let mut align = TableAlign::Left;
    for (def, _) in style_chain {
        for prop in &def.tbl_pr {
            if prop.local_name == "jc" {
                align = match prop.attributes.get("val").map(String::as_str) {
                    Some("center") => TableAlign::Center,
                    Some("right" | "end") => TableAlign::Right,
                    _ => TableAlign::Left,
                };
            }
        }
    }
    align
}

pub(super) fn read_table_indent(
    tbl_pr: Option<&OoxmlElement>,
    style_chain: &[(
        &rocx_store::StyleDefinition,
        &crate::cascade::StyleTableMargins,
    )],
    depth: usize,
) -> f64 {
    let mut ind = 0.0_f64;
    for (def, _) in style_chain {
        for prop in &def.tbl_pr {
            if prop.local_name == "tblInd"
                && let Some(raw) = prop.attributes.get("w")
                && let Some(tw) = parse_twips_measure(raw)
            {
                ind = Twips(tw).to_points().value();
            }
        }
    }
    if let Some(el) = tbl_pr.and_then(|p| find_wml_child(p, "tblInd")) {
        let ty = wml_attr(el, "type").unwrap_or("dxa");
        match ty {
            "nil" | "auto" => {}
            "dxa" => {
                if let Some(raw) = wml_attr(el, "w")
                    && let Some(tw) = parse_twips_measure(raw)
                {
                    ind = Twips(tw)
                        .to_points()
                        .value()
                        .clamp(-MAX_PARAGRAPH_SPACING_PT, MAX_PARAGRAPH_SPACING_PT);
                }
            }
            _ => {
                if let TblWidth::Dxa(pt) = parse_width_elem(el) {
                    ind = pt;
                }
            }
        }
    }
    if depth > 0 { ind.max(0.0) } else { ind }
}

pub(super) fn parse_tbl_p_pr(tbl_pr: &OoxmlElement) -> Option<TableFloatSpec> {
    let fp = find_wml_child(tbl_pr, "tblpPr")?;
    let horz_anchor = match wml_attr(fp, "horzAnchor") {
        Some("page") => FloatHorzAnchor::Page,
        Some("margin") => FloatHorzAnchor::Margin,
        _ => FloatHorzAnchor::Text,
    };
    let vert_anchor = match wml_attr(fp, "vertAnchor") {
        Some("page") => FloatVertAnchor::Page,
        Some("text") => FloatVertAnchor::Text,
        _ => FloatVertAnchor::Margin,
    };
    let x_spec = match wml_attr(fp, "tblpXSpec") {
        Some("left" | "inside") => Some(FloatXSpec::Left),
        Some("center") => Some(FloatXSpec::Center),
        Some("right" | "outside") => Some(FloatXSpec::Right),
        _ => None,
    };
    let y_spec = match wml_attr(fp, "tblpYSpec") {
        Some("inline") => Some(FloatYSpec::Inline),
        Some("top" | "inside") => Some(FloatYSpec::Top),
        Some("center") => Some(FloatYSpec::Center),
        Some("bottom" | "outside") => Some(FloatYSpec::Bottom),
        _ => None,
    };
    let x_pt = attr_twips_f64(fp, "tblpX").unwrap_or(0.0);
    let y_pt = attr_twips_f64(fp, "tblpY").unwrap_or(0.0);
    let nonneg_pad = |name| attr_twips_f64(fp, name).filter(|v| *v > 0.0).unwrap_or(0.0);
    let overlap_never = find_wml_child(tbl_pr, "tblOverlap")
        .and_then(|el| wml_attr(el, "val"))
        .is_some_and(|v| matches!(v.trim(), "never" | "0" | "false"));
    Some(TableFloatSpec {
        horz_anchor,
        vert_anchor,
        x_spec,
        x_pt,
        y_spec,
        y_pt,
        left_from_text_pt: nonneg_pad("leftFromText"),
        right_from_text_pt: nonneg_pad("rightFromText"),
        top_from_text_pt: nonneg_pad("topFromText"),
        bottom_from_text_pt: nonneg_pad("bottomFromText"),
        overlap_never,
    })
}

pub(super) fn first_cell_frame_pr(cell: &RawCell, mode: MarkupViewMode) -> Option<&OoxmlElement> {
    let p = cell
        .elem
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.kind == NodeKind::Paragraph || e.is_wml("p"))?;
    let p_pr = effective_p_pr_for_mode(find_wml_child(p, "pPr"), mode)?;
    find_wml_child(p_pr, "framePr")
}

pub(super) fn has_frame_position_attrs(fp: &OoxmlElement) -> bool {
    wml_attr(fp, "x").is_some()
        || wml_attr(fp, "xAlign").is_some()
        || wml_attr(fp, "y").is_some()
        || wml_attr(fp, "yAlign").is_some()
}

/// Promotes legacy framed tables (where Word places identical positioning `<w:framePr>` on cell
/// paragraphs rather than modern `<w:tblpPr>`) to a table-level [`TableFloatSpec`].
pub(super) fn infer_framed_table_float_spec(
    raw_rows: &[RawRow],
    mode: MarkupViewMode,
) -> Option<TableFloatSpec> {
    let first_row = raw_rows.first()?;
    let fp = first_cell_frame_pr(first_row.cells.first()?, mode)?;
    if !has_frame_position_attrs(fp) {
        return None;
    }
    // Require the second cell (if any) to also carry `<w:framePr>` so a standalone framed
    // paragraph inside an ordinary table does not float the entire table.
    if let Some(second_cell) = first_row.cells.get(1)
        && first_cell_frame_pr(second_cell, mode).is_none()
    {
        return None;
    }

    let horz_anchor = match wml_attr(fp, "hAnchor") {
        Some("page") => FloatHorzAnchor::Page,
        Some("margin") => FloatHorzAnchor::Margin,
        _ => FloatHorzAnchor::Text,
    };
    let vert_anchor = match wml_attr(fp, "vAnchor") {
        Some("page") => FloatVertAnchor::Page,
        Some("margin") => FloatVertAnchor::Margin,
        _ => FloatVertAnchor::Text,
    };
    let x_spec = match wml_attr(fp, "xAlign") {
        Some("left" | "inside") => Some(FloatXSpec::Left),
        Some("center") => Some(FloatXSpec::Center),
        Some("right" | "outside") => Some(FloatXSpec::Right),
        _ => None,
    };
    let y_spec = match wml_attr(fp, "yAlign") {
        Some("inline") => Some(FloatYSpec::Inline),
        Some("top" | "inside") => Some(FloatYSpec::Top),
        Some("center") => Some(FloatYSpec::Center),
        Some("bottom" | "outside") => Some(FloatYSpec::Bottom),
        _ => None,
    };
    let x_pt = attr_twips_f64(fp, "x").unwrap_or(0.0);
    let y_pt = attr_twips_f64(fp, "y").unwrap_or(0.0);
    let h_pad = attr_twips_f64(fp, "hSpace")
        .filter(|v| *v > 0.0)
        .unwrap_or(0.0);
    let v_pad = attr_twips_f64(fp, "vSpace")
        .filter(|v| *v > 0.0)
        .unwrap_or(0.0);
    Some(TableFloatSpec {
        horz_anchor,
        vert_anchor,
        x_spec,
        x_pt,
        y_spec,
        y_pt,
        left_from_text_pt: h_pad,
        right_from_text_pt: h_pad,
        top_from_text_pt: v_pad,
        bottom_from_text_pt: v_pad,
        overlap_never: false,
    })
}
