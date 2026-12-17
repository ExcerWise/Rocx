use super::{
    ASVG_NS, BTreeMap, CropRectFraction, DrawingAttrs, MAX_A11Y_WALK_DEPTH, MarkupViewMode, NodeId,
    NodeKind, OoxmlElement, OoxmlNode, ParagraphBox, PositionedRun, PositionedRunKind,
    RevisionKind, StyleDefinition, Value, XmlNamespace, find_wml_child, json, resolve_style_chain,
};

pub(super) const fn revision_kind_str(kind: RevisionKind) -> &'static str {
    match kind {
        RevisionKind::Insertion => "insertion",
        RevisionKind::Deletion => "deletion",
        RevisionKind::MoveFrom => "moveFrom",
        RevisionKind::MoveTo => "moveTo",
        RevisionKind::FormatChange => "formatChange",
        RevisionKind::ParagraphMarkInsert => "paragraphMarkInsert",
        RevisionKind::ParagraphMarkDelete => "paragraphMarkDelete",
        RevisionKind::TableRowInsert => "tableRowInsert",
        RevisionKind::TableRowDelete => "tableRowDelete",
        RevisionKind::TableCellMerge => "tableCellMerge",
        RevisionKind::TableCellInsert => "tableCellInsert",
        RevisionKind::TableCellDelete => "tableCellDelete",
        RevisionKind::NumberingChange => "numberingChange",
        RevisionKind::CustomXmlInsert => "customXmlInsert",
        RevisionKind::CustomXmlDelete => "customXmlDelete",
        RevisionKind::CustomXmlMoveFrom => "customXmlMoveFrom",
        RevisionKind::CustomXmlMoveTo => "customXmlMoveTo",
    }
}

pub(super) const fn markup_mode_str(mode: MarkupViewMode) -> &'static str {
    match mode {
        MarkupViewMode::AllMarkup => "allMarkup",
        MarkupViewMode::SimpleMarkup => "simpleMarkup",
        MarkupViewMode::NoMarkup => "noMarkup",
        MarkupViewMode::Original => "original",
    }
}

pub(super) fn collect_drawing_attrs(drawing: &OoxmlElement) -> DrawingAttrs {
    let mut out = DrawingAttrs::default();
    let mut stack = vec![drawing];
    while let Some(el) = stack.pop() {
        inspect_drawing_el(el, &mut out);
        for child in &el.children {
            if let OoxmlNode::Element(ce) = child {
                stack.push(ce);
            }
        }
    }
    out
}

pub(super) fn inspect_drawing_el(el: &OoxmlElement, out: &mut DrawingAttrs) {
    match el.local_name.as_ref() {
        "anchor" => {
            out.is_anchor = true;
            out.behind_doc = matches!(
                el.attr(&XmlNamespace::None, "behindDoc"),
                Some("1" | "true")
            );
        }
        "wrapSquare" => out.wrap_style = Some("square"),
        "wrapTight" => out.wrap_style = Some("tight"),
        "wrapThrough" => out.wrap_style = Some("through"),
        "wrapTopAndBottom" => out.wrap_style = Some("topAndBottom"),
        "wrapNone" => {
            out.wrap_style = Some(if out.behind_doc {
                "behindText"
            } else {
                "inFrontOfText"
            });
        }
        "extent" if out.width_emu.is_none() => {
            out.width_emu = el
                .attr(&XmlNamespace::None, "cx")
                .and_then(|s| s.parse::<i64>().ok());
            out.height_emu = el
                .attr(&XmlNamespace::None, "cy")
                .and_then(|s| s.parse::<i64>().ok());
        }
        "xfrm" => {
            out.rotation_60k = el
                .attr(&XmlNamespace::None, "rot")
                .and_then(|s| s.parse::<i32>().ok())
                .unwrap_or(0);
            out.flip_h = matches!(el.attr(&XmlNamespace::None, "flipH"), Some("1" | "true"));
            out.flip_v = matches!(el.attr(&XmlNamespace::None, "flipV"), Some("1" | "true"));
        }
        "alphaModFix" => {
            if let Some(amt) = el
                .attr(&XmlNamespace::None, "amt")
                .and_then(|s| s.parse::<f64>().ok())
            {
                out.opacity_pct = Some((amt / 1000.0).round().clamp(0.0, 100.0) as i32);
            }
        }
        "srcRect" => {
            out.crop = CropRectFraction {
                left: parse_crop(el, "l"),
                top: parse_crop(el, "t"),
                right: parse_crop(el, "r"),
                bottom: parse_crop(el, "b"),
            };
        }
        "docPr" if out.alt_text.is_none() => {
            let _ = ASVG_NS;
            out.alt_text = el.attr(&XmlNamespace::None, "descr").map(ToOwned::to_owned);
        }
        _ => {}
    }
}

pub(super) fn parse_crop(el: &OoxmlElement, attr: &str) -> f64 {
    el.attr(&XmlNamespace::None, attr)
        .and_then(|s| s.parse::<f64>().ok())
        .map_or(0.0, |v| (v / 100_000.0).clamp(0.0, 0.99))
}

pub(super) fn find_enclosing_table_for_para(
    root: &OoxmlElement,
    target_para: NodeId,
) -> Option<(&OoxmlElement, Option<&OoxmlElement>, Option<&OoxmlElement>)> {
    fn walk<'a>(
        el: &'a OoxmlElement,
        target: NodeId,
        tbl: Option<&'a OoxmlElement>,
        row: Option<&'a OoxmlElement>,
        cell: Option<&'a OoxmlElement>,
        depth: usize,
    ) -> Option<(
        &'a OoxmlElement,
        Option<&'a OoxmlElement>,
        Option<&'a OoxmlElement>,
    )> {
        if depth > MAX_A11Y_WALK_DEPTH {
            return None;
        }
        let next_tbl = if el.kind == NodeKind::Table || el.is_wml("tbl") {
            Some(el)
        } else {
            tbl
        };
        let next_row = if el.kind == NodeKind::TableRow || el.is_wml("tr") {
            Some(el)
        } else {
            row
        };
        let next_cell = if el.kind == NodeKind::TableCell || el.is_wml("tc") {
            Some(el)
        } else {
            cell
        };
        if el.id == target {
            return next_tbl.map(|t| (t, next_row, next_cell));
        }
        for child in &el.children {
            if let OoxmlNode::Element(ce) = child
                && let Some(found) = walk(ce, target, next_tbl, next_row, next_cell, depth + 1)
            {
                return Some(found);
            }
        }
        None
    }
    walk(root, target_para, None, None, None, 0)
}

pub(super) fn collect_grid_widths(tbl: &OoxmlElement) -> Vec<i32> {
    find_wml_child(tbl, "tblGrid")
        .map(|grid| {
            grid.children
                .iter()
                .filter_map(OoxmlNode::as_element)
                .filter(|e| e.is_wml("gridCol"))
                .filter_map(|e| e.wml_attr("w").and_then(|s| s.parse::<i32>().ok()))
                .collect()
        })
        .unwrap_or_default()
}

pub(super) fn resolve_col_index(row: Option<&OoxmlElement>, cell_id: Option<NodeId>) -> usize {
    let (Some(r), Some(cid)) = (row, cell_id) else {
        return 0;
    };
    r.children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .filter(|e| e.kind == NodeKind::TableCell || e.is_wml("tc"))
        .position(|c| c.id == cid)
        .unwrap_or(0)
}

pub(super) fn rect_json(rect: rocx_paint_ir::kurbo::Rect) -> Value {
    json!({
        "leftPt": rect.x0,
        "topPt": rect.y0,
        "widthPt": rect.width(),
        "heightPt": rect.height(),
    })
}

pub(super) fn style_heading_level(
    styles: &BTreeMap<String, StyleDefinition>,
    style_id: &str,
) -> Option<u8> {
    let chain = resolve_style_chain(styles, style_id);
    for def in chain {
        if let Some(lvl) =
            heading_level_from_label(&def.style_id).or_else(|| heading_level_from_label(&def.name))
        {
            return Some(lvl);
        }
    }
    heading_level_from_label(style_id)
}

pub(super) fn heading_level_from_label(label: &str) -> Option<u8> {
    let norm = label.trim().to_ascii_lowercase();
    let suffix = norm.strip_prefix("heading")?.trim();
    let n = suffix.parse::<u8>().ok()?;
    (1..=6).contains(&n).then_some(n)
}

pub(super) fn is_list_paragraph(para: &ParagraphBox, elem: &OoxmlElement) -> bool {
    if let Some(ppr) = find_wml_child(elem, "pPr")
        && let Some(num_pr) = find_wml_child(ppr, "numPr")
        && find_wml_child(num_pr, "numId")
            .and_then(|e| e.wml_attr("val"))
            .is_some_and(|v| !v.trim().is_empty() && v.trim() != "0")
    {
        return true;
    }
    para.lines.iter().any(|line| {
        line.runs
            .iter()
            .any(|r| r.kind == PositionedRunKind::ListMarker)
    })
}

pub(super) fn slice_run_text(run: &PositionedRun, utf8_text: &str) -> String {
    let start = run.utf16_start as usize;
    let end = start.saturating_add(run.utf16_len as usize);
    let mut u16_acc = 0usize;
    let mut byte_start = None;
    let mut byte_end = utf8_text.len();
    for (idx, ch) in utf8_text.char_indices() {
        if byte_start.is_none() && u16_acc >= start {
            byte_start = Some(idx);
        }
        if u16_acc >= end {
            byte_end = idx;
            break;
        }
        u16_acc += ch.len_utf16();
    }
    let Some(s) = byte_start else {
        return String::new();
    };
    utf8_text.get(s..byte_end).unwrap_or("").to_owned()
}

pub(super) fn extract_drawing_alt(root: &OoxmlElement) -> Option<String> {
    let mut stack = vec![root];
    let mut visited = 0usize;
    while let Some(el) = stack.pop() {
        visited += 1;
        if visited > 4_096 {
            return None;
        }
        if matches!(el.local_name.as_ref(), "docPr" | "cNvPr") {
            for attr in ["descr", "title", "name"] {
                if let Some(val) = el
                    .attr(&XmlNamespace::None, attr)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    return Some(val.to_owned());
                }
            }
        }
        for child in el.children.iter().rev() {
            if let Some(ce) = child.as_element() {
                stack.push(ce.as_ref());
            }
        }
    }
    None
}
