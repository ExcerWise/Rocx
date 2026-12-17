use super::*;

pub(super) fn find_preceding_sibling_para(
    elem: &OoxmlElement,
    target_id: rocx_contracts::NodeId,
) -> Option<&OoxmlElement> {
    let mut prev_para: Option<&OoxmlElement> = None;
    for child in &elem.children {
        let Some(ce) = child.as_element() else {
            continue;
        };
        if ce.id == target_id {
            return prev_para;
        }
        if ce.kind == NodeKind::Paragraph || ce.is_wml("p") {
            prev_para = Some(ce);
        } else if !rocx_store::is_non_content_block_marker(ce) {
            prev_para = None;
            if let Some(hit) = find_preceding_sibling_para(ce, target_id) {
                return Some(hit);
            }
        }
    }
    None
}

pub(super) fn default_multilevel_levels(preset_id: &str) -> [MultilevelListLevelSpec; 9] {
    let spec = MultilevelListSpec::preset(preset_id)
        .or_else(|| MultilevelListSpec::preset("decimalOutline"));
    let mut out = std::array::from_fn(|idx| MultilevelListLevelSpec {
        ilvl: idx as u8,
        start: 1,
        num_fmt: "decimal".to_owned(),
        custom_format: None,
        lvl_text: format!("%{}.", idx + 1),
        lvl_jc: "left".to_owned(),
        suff: "tab".to_owned(),
        is_lgl: false,
        lvl_restart: None,
        linked_style_id: None,
        indent_left_twips: 360 * (idx as i32 + 1),
        hanging_twips: 360,
    });
    if let Some(s) = spec {
        for lvl in s.levels {
            if let Some(slot) = out.get_mut(usize::from(lvl.ilvl)) {
                *slot = lvl;
            }
        }
    }
    out
}

pub(super) fn derive_style_id_from_name(raw_name: &str) -> Option<String> {
    let trimmed = raw_name.trim();
    if trimmed.is_empty() {
        return None;
    }
    let mut out = String::with_capacity(trimmed.len() + 4);
    for ch in trimmed.chars() {
        if ch.is_ascii_alphanumeric() || ch == '_' || ch == '-' {
            out.push(ch);
        }
    }
    if out.is_empty()
        || !out
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
    {
        out.insert_str(0, "List");
    }
    Some(out.chars().take(64).collect())
}

pub(super) fn read_first_para_h_align(tc: &OoxmlElement) -> Option<&'static str> {
    let p = tc
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.kind == NodeKind::Paragraph)?;
    let p_pr = find_wml_child(p, "pPr")?;
    match find_wml_child(p_pr, "jc").and_then(|e| e.wml_attr("val")) {
        Some("left") => Some("left"),
        Some("center") => Some("center"),
        Some("right") => Some("right"),
        Some("both") => Some("both"),
        _ => None,
    }
}

pub(super) fn hydrate_table_pr_advanced(
    tbl_pr: &OoxmlElement,
    unit: LengthUnit,
    out: &mut TablePropertiesDialogState,
) {
    if let Some(jc) = find_wml_child(tbl_pr, "jc").and_then(|e| e.wml_attr("val"))
        && matches!(jc, "left" | "center" | "right")
    {
        out.table_alignment = jc.to_owned();
    }
    if let Some(tw) = find_wml_child(tbl_pr, "tblW") {
        let typ = tw.wml_attr("type").unwrap_or("dxa");
        let w = parse_attr_i32(tw, "w").unwrap_or(0);
        match typ {
            "auto" => out.table_width_enabled = false,
            "pct" => {
                out.table_width_enabled = true;
                out.table_width_unit = "pct".to_owned();
                out.table_width_pt_text = format!("{}%", format_num_trim(f64::from(w) / 50.0));
            }
            _ => {
                out.table_width_enabled = true;
                out.table_width_unit = "dxa".to_owned();
                out.table_width_pt_text = format_length(f64::from(w) / TWIPS_PER_PT, unit);
            }
        }
    }
    if let Some(layout) = find_wml_child(tbl_pr, "tblLayout") {
        out.auto_fit = layout.wml_attr("type").unwrap_or("autofit") != "fixed";
    }
    if let Some(ind) = find_wml_child(tbl_pr, "tblInd").and_then(|e| parse_attr_i32(e, "w")) {
        out.table_indent_pt_text = format_length(f64::from(ind) / TWIPS_PER_PT, unit);
    }
    if let Some(sp) = find_wml_child(tbl_pr, "tblCellSpacing")
        && sp.wml_attr("type").unwrap_or("dxa") == "dxa"
        && let Some(val) = parse_attr_i32(sp, "w")
    {
        out.cell_spacing_enabled = val > 0;
        out.cell_spacing_text = format_length(f64::from(val) / TWIPS_PER_PT, unit);
    }
    if let Some(mar) = find_wml_child(tbl_pr, "tblCellMar") {
        for (edge, dst) in [
            ("top", &mut out.def_mar_top_text),
            ("left", &mut out.def_mar_left_text),
            ("bottom", &mut out.def_mar_bottom_text),
            ("right", &mut out.def_mar_right_text),
        ] {
            if let Some(v) = find_wml_child(mar, edge).and_then(|e| parse_attr_i32(e, "w")) {
                *dst = format_length(f64::from(v) / TWIPS_PER_PT, unit);
            }
        }
    }
    if let Some(fp) = find_wml_child(tbl_pr, "tblpPr") {
        out.wrap_around = true;
        if let Some(h) = fp.wml_attr("horzAnchor") {
            out.pos_horz_anchor = h.to_owned();
        }
        if let Some(v) = fp.wml_attr("vertAnchor") {
            out.pos_vert_anchor = v.to_owned();
        }
        if let Some(x) = parse_attr_i32(fp, "tblpX") {
            out.pos_x_text = format_length(f64::from(x) / TWIPS_PER_PT, unit);
        }
        if let Some(y) = parse_attr_i32(fp, "tblpY") {
            out.pos_y_text = format_length(f64::from(y) / TWIPS_PER_PT, unit);
        }
        for (attr, dst) in [
            ("topFromText", &mut out.pos_dist_top_text),
            ("leftFromText", &mut out.pos_dist_left_text),
            ("bottomFromText", &mut out.pos_dist_bottom_text),
            ("rightFromText", &mut out.pos_dist_right_text),
        ] {
            if let Some(d) = parse_attr_i32(fp, attr) {
                *dst = format_length(f64::from(d) / TWIPS_PER_PT, unit);
            }
        }
    }
    if let Some(ov) = find_wml_child(tbl_pr, "tblOverlap").and_then(|e| e.wml_attr("val")) {
        out.pos_allow_overlap = ov != "never";
    }
    if let Some(cap) = find_wml_child(tbl_pr, "tblCaption").and_then(|e| e.wml_attr("val")) {
        out.alt_title = cap.to_owned();
    }
    if let Some(desc) = find_wml_child(tbl_pr, "tblDescription").and_then(|e| e.wml_attr("val")) {
        out.alt_description = desc.to_owned();
    }
}

pub(super) fn find_active_row_and_col<'a>(
    tbl: &'a OoxmlElement,
    target_tc: Option<&'a OoxmlElement>,
) -> (Vec<u64>, usize, Option<&'a OoxmlElement>, usize) {
    let rows: Vec<&'a OoxmlElement> = tbl
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .filter(|e| e.kind == NodeKind::TableRow)
        .map(std::sync::Arc::as_ref)
        .collect();
    let row_ids: Vec<u64> = rows.iter().map(|r| r.id.0).collect();
    let target_id = target_tc.map(|c| c.id);
    for (r_idx, row) in rows.iter().enumerate() {
        let cells: Vec<&'a OoxmlElement> = row
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .filter(|e| e.kind == NodeKind::TableCell)
            .map(std::sync::Arc::as_ref)
            .collect();
        for (c_idx, cell) in cells.iter().enumerate() {
            if Some(cell.id) == target_id {
                return (row_ids, r_idx, Some(*row), c_idx);
            }
        }
    }
    let first = rows.first().copied();
    (row_ids, 0, first, 0)
}

pub(super) fn hydrate_cell_advanced(
    tc: &OoxmlElement,
    unit: LengthUnit,
    out: &mut TablePropertiesDialogState,
) {
    out.cell_mar_top_text = out.def_mar_top_text.clone();
    out.cell_mar_left_text = out.def_mar_left_text.clone();
    out.cell_mar_bottom_text = out.def_mar_bottom_text.clone();
    out.cell_mar_right_text = out.def_mar_right_text.clone();
    if let Some(h_align) = read_first_para_h_align(tc) {
        out.cell_h_align = h_align.to_owned();
        out.row_h_align = h_align.to_owned();
        out.col_h_align = h_align.to_owned();
    }
    if let Some(tc_pr) = find_wml_child(tc, "tcPr") {
        if let Some(va) = find_wml_child(tc_pr, "vAlign").and_then(|e| e.wml_attr("val"))
            && matches!(va, "top" | "center" | "bottom")
        {
            out.cell_valign = va.to_owned();
            out.row_v_align = va.to_owned();
            out.col_v_align = va.to_owned();
        }
        if let Some(fill) = find_wml_child(tc_pr, "shd").and_then(|e| e.wml_attr("fill"))
            && fill.len() == 6
        {
            out.cell_fill_hex = fill.to_ascii_uppercase();
        }
        if let Some(tcw) = find_wml_child(tc_pr, "tcW") {
            let typ = tcw.wml_attr("type").unwrap_or("dxa");
            let w = parse_attr_i32(tcw, "w").unwrap_or(0);
            match typ {
                "auto" => out.cell_width_enabled = false,
                "pct" => {
                    out.cell_width_enabled = true;
                    out.cell_width_unit = "pct".to_owned();
                    out.cell_width_text = format!("{}%", format_num_trim(f64::from(w) / 50.0));
                }
                _ => {
                    out.cell_width_enabled = w > 0;
                    out.cell_width_unit = "dxa".to_owned();
                    out.cell_width_text = format_length(f64::from(w) / TWIPS_PER_PT, unit);
                }
            }
        }
        if let Some(tc_mar) = find_wml_child(tc_pr, "tcMar") {
            out.cell_use_default_margins = false;
            for (edge, dst) in [
                ("top", &mut out.cell_mar_top_text),
                ("left", &mut out.cell_mar_left_text),
                ("bottom", &mut out.cell_mar_bottom_text),
                ("right", &mut out.cell_mar_right_text),
            ] {
                if let Some(v) = find_wml_child(tc_mar, edge).and_then(|e| parse_attr_i32(e, "w")) {
                    *dst = format_length(f64::from(v) / TWIPS_PER_PT, unit);
                }
            }
        }
        out.cell_wrap_text = find_wml_child(tc_pr, "noWrap").is_none();
    }
}

pub(super) fn split_lang_and_region(lang_tag: &str) -> (&str, Option<&str>) {
    let trimmed = lang_tag.trim();
    let clean = trimmed.split_once('@').map_or(trimmed, |(p, _)| p);
    let base = clean.split_once('.').map_or(clean, |(p, _)| p);
    let mut parts = base.split(['-', '_']).filter(|s| !s.is_empty());
    let lang = parts.next().unwrap_or("");
    let region = parts.find(|sub| {
        (sub.len() == 2 && sub.bytes().all(|b| b.is_ascii_alphabetic()))
            || (sub.len() == 3 && sub.bytes().all(|b| b.is_ascii_digit()))
    });
    (lang, region)
}

/// Returns language- and region-appropriate numeric picture presets `(value, display_label)`
/// for [`TableFormulaDialogState`], with `"General"` as the first entry.
#[must_use]
pub fn locale_table_formula_formats(lang_tag: &str) -> Vec<(String, String)> {
    let locale = Locale::from_bcp47(lang_tag);
    let general_label = rocx_i18n::catalog(locale).translate("dialogs.tableFormula.formatGeneral");
    let (_, region) = split_lang_and_region(lang_tag);
    let presets: [&str; 3] = match locale {
        Locale::En => {
            if region.is_some_and(|r| r.eq_ignore_ascii_case("GB")) {
                ["#,##0.00", "£#,##0.00", "0%"]
            } else {
                ["#,##0.00", "$#,##0.00", "0%"]
            }
        }
        Locale::De
        | Locale::Es
        | Locale::It
        | Locale::Nl
        | Locale::El
        | Locale::Hr
        | Locale::Sl => ["#.##0,00", "#.##0,00 €", "0%"],
        Locale::Cs => ["# ##0,00", "# ##0,00 Kč", "0%"],
        Locale::Da => ["#.##0,00", "#.##0,00 kr.", "0%"],
        Locale::Sv => ["# ##0,00", "# ##0,00 kr", "0%"],
        Locale::Ro => ["#.##0,00", "#.##0,00 lei", "0%"],
        Locale::Hu => ["# ##0,00", "# ##0,00 Ft", "0%"],
        Locale::Ga | Locale::Mt => ["#,##0.00", "€#,##0.00", "0%"],
        Locale::Fr
        | Locale::PtPt
        | Locale::Et
        | Locale::Fi
        | Locale::Lt
        | Locale::Lv
        | Locale::Sk
        | Locale::Bg => ["# ##0,00", "# ##0,00 €", "0%"],
        Locale::Pl => ["# ##0,00", "# ##0,00 zł", "0%"],
        Locale::PtBr => {
            if region.is_some_and(|r| r.eq_ignore_ascii_case("PT")) {
                ["#.##0,00", "#.##0,00 €", "0%"]
            } else {
                ["#.##0,00", "R$ #.##0,00", "0%"]
            }
        }
        Locale::Ru => ["# ##0,00", "# ##0,00 ₽", "0%"],
        Locale::Tr => ["#.##0,00", "₺#.##0,00", "0%"],
        Locale::Id => ["#.##0,00", "Rp#.##0,00", "0%"],
        Locale::Ja => ["#,##0.00", "¥#,##0", "0%"],
        Locale::Ko => ["#,##0.00", "₩#,##0", "0%"],
        Locale::ZhCn => ["#,##0.00", "¥#,##0.00", "0%"],
        Locale::Ar => ["#,##0.00", "#,##0.00 ر.س", "0%"],
        Locale::He => ["#,##0.00", "₪#,##0.00", "0%"],
        Locale::Hi => ["#,##0.00", "₹#,##0.00", "0%"],
    };
    let mut out = Vec::with_capacity(1 + presets.len());
    out.push(("General".to_owned(), general_label));
    for p in presets {
        out.push((p.to_owned(), p.to_owned()));
    }
    out
}

pub(super) fn find_table_cell_in_tree(
    elem: &OoxmlElement,
    target_cell: Option<rocx_contracts::NodeId>,
    target_para: rocx_contracts::NodeId,
) -> Option<(&OoxmlElement, rocx_contracts::NodeId)> {
    if elem.is_wml("tbl") {
        for tr_node in &elem.children {
            let Some(tr) = tr_node.as_element().filter(|e| e.is_wml("tr")) else {
                continue;
            };
            for tc_node in &tr.children {
                let Some(tc) = tc_node.as_element().filter(|e| e.is_wml("tc")) else {
                    continue;
                };
                if let Some(deeper) = find_table_cell_in_tree(tc, target_cell, target_para) {
                    return Some(deeper);
                }
                let matched = target_cell.map_or_else(
                    || element_contains_node_id(tc, target_para),
                    |cid| tc.id == cid,
                );
                if matched {
                    return Some((elem, tc.id));
                }
            }
        }
    }
    for child in &elem.children {
        if let Some(ce) = child.as_element()
            && let Some(found) = find_table_cell_in_tree(ce, target_cell, target_para)
        {
            return Some(found);
        }
    }
    None
}

pub(super) fn element_contains_node_id(
    elem: &OoxmlElement,
    target: rocx_contracts::NodeId,
) -> bool {
    if elem.id == target {
        return true;
    }
    elem.children.iter().any(|c| {
        c.as_element()
            .is_some_and(|ce| element_contains_node_id(ce, target))
    })
}

pub(super) fn find_session_table_and_cell(
    session: &EditorSession,
) -> Option<(&OoxmlElement, rocx_contracts::NodeId)> {
    let part = story_part_ref(session.package(), session.selection().story())?;
    let explicit_cell = session.selection().table_cells().first().copied();
    let para_id = session.ordered_selection().start.paragraph_id;
    find_table_cell_in_tree(&part.root, explicit_cell, para_id)
}

pub(super) fn first_row_has_tbl_header(tbl: &OoxmlElement) -> bool {
    let Some(first_tr) = tbl
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.kind == NodeKind::TableRow)
    else {
        return false;
    };
    find_wml_child(first_tr, "trPr")
        .and_then(|pr| find_wml_child(pr, "tblHeader"))
        .is_some_and(|th| {
            th.wml_attr("val")
                .is_none_or(|v| !matches!(v, "0" | "false" | "off"))
        })
}

pub(super) fn first_row_cell_texts(tbl: &OoxmlElement, num_cols: usize) -> Vec<String> {
    let mut out = Vec::with_capacity(num_cols);
    let Some(first_tr) = tbl
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.kind == NodeKind::TableRow)
    else {
        return out;
    };
    for tc in first_tr
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .filter(|e| e.kind == NodeKind::TableCell)
    {
        let mut cell_text = String::new();
        for child in &tc.children {
            if let Some(p) = child.as_element().filter(|e| e.kind == NodeKind::Paragraph) {
                if !cell_text.is_empty() {
                    cell_text.push(' ');
                }
                cell_text.push_str(&rocx_store::project_final_paragraph_text(p));
            }
        }
        out.push(cell_text.trim().to_owned());
    }
    out
}

pub(super) fn fallback_table_col_count(tbl: &OoxmlElement) -> usize {
    let grid_cols = find_wml_child(tbl, "tblGrid").map_or(0, |g| {
        g.children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .filter(|e| e.is_wml("gridCol"))
            .count()
    });
    if grid_cols > 0 {
        return grid_cols;
    }
    tbl.children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.kind == NodeKind::TableRow)
        .map_or(1, |tr| {
            tr.children
                .iter()
                .filter_map(OoxmlNode::as_element)
                .filter(|e| e.kind == NodeKind::TableCell)
                .count()
                .max(1)
        })
}

pub(super) fn find_parent_elem_for_dialog(
    root: &OoxmlElement,
    target: NodeId,
) -> Option<&OoxmlElement> {
    for child in &root.children {
        let Some(ce) = child.as_element() else {
            continue;
        };
        if ce.id == target {
            return Some(root);
        }
        if let Some(found) = find_parent_elem_for_dialog(ce, target) {
            return Some(found);
        }
    }
    None
}

pub(super) fn collect_selected_paragraphs_for_dialog(
    session: &EditorSession,
) -> (Vec<NodeId>, Vec<String>) {
    let sel = session.ordered_selection();
    let start_id = sel.start.paragraph_id;
    let end_id = sel.end.paragraph_id;
    let Some(part) = story_part_ref(session.package(), session.selection().story()) else {
        return (vec![start_id], vec![String::new()]);
    };
    if start_id == end_id {
        let text = find_element_in_part(part, start_id)
            .map(rocx_store::project_final_paragraph_text)
            .unwrap_or_default();
        return (vec![start_id], vec![text]);
    }
    let Some(parent) = find_parent_elem_for_dialog(&part.root, start_id) else {
        let text = find_element_in_part(part, start_id)
            .map(rocx_store::project_final_paragraph_text)
            .unwrap_or_default();
        return (vec![start_id], vec![text]);
    };
    let s_idx = parent
        .children
        .iter()
        .position(|n| n.as_element().is_some_and(|e| e.id == start_id));
    let e_idx = parent
        .children
        .iter()
        .position(|n| n.as_element().is_some_and(|e| e.id == end_id));
    let (Some(lo), Some(hi)) = (s_idx, e_idx) else {
        let text = find_element_in_part(part, start_id)
            .map(rocx_store::project_final_paragraph_text)
            .unwrap_or_default();
        return (vec![start_id], vec![text]);
    };
    let (a, b) = if lo <= hi { (lo, hi) } else { (hi, lo) };
    let mut ids = Vec::new();
    let mut texts = Vec::new();
    for node in &parent.children[a..=b] {
        let Some(elem) = node.as_element() else {
            continue;
        };
        if elem.kind == NodeKind::Paragraph {
            ids.push(elem.id);
            texts.push(rocx_store::project_final_paragraph_text(elem));
        } else if matches!(
            elem.kind,
            NodeKind::Table | NodeKind::ContentControl | NodeKind::SubDoc
        ) {
            break;
        }
    }
    if ids.is_empty() {
        ids.push(start_id);
        texts.push(String::new());
    }
    (ids, texts)
}

pub(super) fn extract_first_fn_inner(formula: &str) -> Option<String> {
    let open = formula.find('(')?;
    let close = formula.rfind(')')?;
    if close <= open + 1 {
        return None;
    }
    let inner = formula[open + 1..close].trim();
    (!inner.is_empty()).then(|| inner.to_owned())
}

pub(super) fn format_byte_count(bytes: usize) -> String {
    if bytes < 1024 {
        format!("{bytes} B")
    } else if bytes < 1024 * 1024 {
        format!("{:.1} KB", (bytes as f64) / 1024.0)
    } else {
        format!("{:.2} MB", (bytes as f64) / (1024.0 * 1024.0))
    }
}

pub(super) fn collect_shape_link_targets(
    pkg: &OoxmlPackage,
    part: &OoxmlPart,
    current_drawing_id: NodeId,
) -> Vec<(u64, String)> {
    let mut out = Vec::new();
    let mut stack = vec![&part.root];
    while let Some(elem) = stack.pop() {
        if elem.kind == NodeKind::Drawing && elem.id != current_drawing_id {
            if let Some(sum) = read_shape_summary(pkg, &part.part_id, elem.id)
                && sum.linked_txbx_id.is_none()
            {
                let base_name = sum.name.trim();
                let label = if base_name.is_empty() {
                    format!("Shape #{}", elem.id.0)
                } else {
                    format!("{base_name} (#{})", elem.id.0)
                };
                out.push((elem.id.0, label));
            }
            continue;
        }
        for child in elem.children.iter().rev() {
            if let Some(ce) = child.as_element() {
                stack.push(ce);
            }
        }
    }
    out
}

pub(super) fn smartart_total_nodes(nodes: &[rocx_store::SmartArtNode]) -> usize {
    nodes
        .iter()
        .map(|n| 1 + smartart_total_nodes(&n.children))
        .sum()
}

pub(super) fn smartart_max_depth(node: &rocx_store::SmartArtNode) -> usize {
    1 + node
        .children
        .iter()
        .map(smartart_max_depth)
        .max()
        .unwrap_or(0)
}

pub(super) fn smartart_max_seq(nodes: &[rocx_store::SmartArtNode]) -> usize {
    let mut max_seq = 0usize;
    for node in nodes {
        if let Some(num) = node
            .id
            .strip_prefix('n')
            .and_then(|s| s.parse::<usize>().ok())
        {
            max_seq = max_seq.max(num);
        }
        max_seq = max_seq.max(smartart_max_seq(&node.children));
    }
    max_seq
}

pub(super) fn smartart_node_exists(nodes: &[rocx_store::SmartArtNode], id: &str) -> bool {
    nodes
        .iter()
        .any(|n| n.id == id || smartart_node_exists(&n.children, id))
}

pub(super) fn smartart_find_label<'a>(
    nodes: &'a [rocx_store::SmartArtNode],
    id: &str,
) -> Option<&'a str> {
    for node in nodes {
        if node.id == id {
            return Some(node.label.as_str());
        }
        if let Some(found) = smartart_find_label(&node.children, id) {
            return Some(found);
        }
    }
    None
}

pub(super) fn smartart_update_label(
    nodes: &mut [rocx_store::SmartArtNode],
    id: &str,
    label: &str,
) -> bool {
    for node in nodes {
        if node.id == id {
            if node.label == label {
                return false;
            }
            node.label = label.to_owned();
            return true;
        }
        if smartart_update_label(&mut node.children, id, label) {
            return true;
        }
    }
    false
}

pub(super) fn smartart_add_sibling_in(
    nodes: &mut Vec<rocx_store::SmartArtNode>,
    target_id: &str,
    new_node: &rocx_store::SmartArtNode,
) -> bool {
    if let Some(pos) = nodes.iter().position(|n| n.id == target_id) {
        nodes.insert(pos + 1, new_node.clone());
        return true;
    }
    for node in nodes.iter_mut() {
        if smartart_add_sibling_in(&mut node.children, target_id, new_node) {
            return true;
        }
    }
    false
}

pub(super) fn smartart_add_child_in(
    nodes: &mut [rocx_store::SmartArtNode],
    depth: usize,
    target_id: &str,
    new_node: &rocx_store::SmartArtNode,
) -> bool {
    for node in nodes.iter_mut() {
        if node.id == target_id {
            if depth >= rocx_store::MAX_SMARTART_DEPTH {
                return false;
            }
            node.children.push(new_node.clone());
            return true;
        }
        if smartart_add_child_in(&mut node.children, depth + 1, target_id, new_node) {
            return true;
        }
    }
    false
}

pub(super) fn smartart_promote_in(
    nodes: &mut Vec<rocx_store::SmartArtNode>,
    target_id: &str,
) -> bool {
    for p_idx in 0..nodes.len() {
        if let Some(c_idx) = nodes[p_idx].children.iter().position(|c| c.id == target_id) {
            let moved = nodes[p_idx].children.remove(c_idx);
            nodes.insert(p_idx + 1, moved);
            return true;
        }
        if smartart_promote_in(&mut nodes[p_idx].children, target_id) {
            return true;
        }
    }
    false
}

pub(super) fn smartart_demote_in(
    nodes: &mut Vec<rocx_store::SmartArtNode>,
    slice_depth: usize,
    target_id: &str,
) -> bool {
    if let Some(idx) = nodes.iter().position(|n| n.id == target_id) {
        if idx == 0 {
            return false;
        }
        let subtree_depth = smartart_max_depth(&nodes[idx]);
        if slice_depth + subtree_depth > rocx_store::MAX_SMARTART_DEPTH {
            return false;
        }
        let moved = nodes.remove(idx);
        nodes[idx - 1].children.push(moved);
        return true;
    }
    for node in nodes.iter_mut() {
        if smartart_demote_in(&mut node.children, slice_depth + 1, target_id) {
            return true;
        }
    }
    false
}

pub(super) fn smartart_move_in(
    nodes: &mut [rocx_store::SmartArtNode],
    target_id: &str,
    delta: isize,
) -> bool {
    if let Some(idx) = nodes.iter().position(|n| n.id == target_id) {
        let Some(target_idx) = idx.checked_add_signed(delta) else {
            return false;
        };
        if target_idx >= nodes.len() {
            return false;
        }
        nodes.swap(idx, target_idx);
        return true;
    }
    for node in nodes.iter_mut() {
        if smartart_move_in(&mut node.children, target_id, delta) {
            return true;
        }
    }
    false
}

pub(super) fn smartart_delete_in(
    nodes: &mut Vec<rocx_store::SmartArtNode>,
    is_root: bool,
    target_id: &str,
) -> SmartArtDeleteRes {
    if let Some(idx) = nodes.iter().position(|n| n.id == target_id) {
        if is_root && nodes.len() <= 1 {
            return SmartArtDeleteRes::Blocked;
        }
        nodes.remove(idx);
        let next = nodes
            .get(idx)
            .or_else(|| idx.checked_sub(1).and_then(|p| nodes.get(p)))
            .map(|n| n.id.clone());
        return SmartArtDeleteRes::Deleted(next);
    }
    for parent in nodes.iter_mut() {
        match smartart_delete_in(&mut parent.children, false, target_id) {
            SmartArtDeleteRes::NotFound => {}
            SmartArtDeleteRes::Blocked => return SmartArtDeleteRes::Blocked,
            SmartArtDeleteRes::Deleted(next) => {
                return SmartArtDeleteRes::Deleted(next.or_else(|| Some(parent.id.clone())));
            }
        }
    }
    SmartArtDeleteRes::NotFound
}

pub(super) fn smartart_flatten_rows(
    nodes: &[rocx_store::SmartArtNode],
    depth: usize,
    out: &mut Vec<SmartArtFlatRow>,
) {
    for node in nodes {
        out.push(SmartArtFlatRow {
            id: node.id.clone(),
            label: node.label.clone(),
            depth,
        });
        smartart_flatten_rows(&node.children, depth + 1, out);
    }
}

pub(super) fn smartart_nodes_to_json(nodes: &[rocx_store::SmartArtNode]) -> Vec<Value> {
    nodes
        .iter()
        .map(|n| {
            let children = smartart_nodes_to_json(&n.children);
            if n.role == rocx_store::SmartArtNodeRole::Assistant {
                json!({
                    "id": n.id,
                    "label": n.label,
                    "role": "assistant",
                    "children": children,
                })
            } else {
                json!({
                    "id": n.id,
                    "label": n.label,
                    "children": children,
                })
            }
        })
        .collect()
}

pub(super) fn smartart_nodes_valid(nodes: &[rocx_store::SmartArtNode]) -> bool {
    nodes.iter().all(|n| {
        rocx_store::is_valid_xml_text(&n.label)
            && n.label.chars().count() <= rocx_store::MAX_SMARTART_LABEL_CHARS
            && smartart_nodes_valid(&n.children)
    })
}
