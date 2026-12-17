use super::{
    BTreeMap, CONDITION_PRECEDENCE, OoxmlElement, PlannedCell, PlannedRow, ResolvedCellMargins,
    ResolvedTableBox, TableBorderEdge, TableBorderWrite, TableEmitEnv, TableStyleConditional,
    TableStyleRegion, ThemeCatalog, child_elements, find_wml_child, format_odf_border,
    parse_wml_i32, parse_wml_u32, resolve_shading_from_map, resolve_wml_color_attr_key,
    wml_attr_map, wml_on_off,
};

pub(super) fn active_conditionals_for_cell<'a>(
    row_idx: usize,
    row: &PlannedRow<'_>,
    cell: &PlannedCell<'_>,
    env: &'a TableEmitEnv<'a>,
) -> Vec<&'a TableStyleConditional> {
    let look = env.tbl_look;
    let is_first_row = row_idx == 0;
    let is_last_row = row_idx + cell.row_span >= env.row_count;
    let is_first_col = cell.col_start == 0;
    let is_last_col = cell.col_start + cell.grid_span >= env.col_count;
    let is_hdr = row
        .tr_pr
        .and_then(|p| find_wml_child(p, "tblHeader"))
        .is_some_and(wml_on_off);

    let data_row_idx = if look.first_row {
        row_idx.saturating_sub(1)
    } else {
        row_idx
    };

    let mut matched = Vec::new();
    for &region in &CONDITION_PRECEDENCE {
        let applies = match region {
            TableStyleRegion::WholeTable => true,
            TableStyleRegion::FirstRow => (look.first_row && is_first_row) || is_hdr,
            TableStyleRegion::LastRow => look.last_row && is_last_row,
            TableStyleRegion::FirstCol => look.first_col && is_first_col,
            TableStyleRegion::LastCol => look.last_col && is_last_col,
            TableStyleRegion::Band1Horz => {
                !look.no_h_band
                    && !(look.first_row && is_first_row)
                    && data_row_idx.is_multiple_of(2)
            }
            TableStyleRegion::Band2Horz => {
                !look.no_h_band && !(look.first_row && is_first_row) && data_row_idx % 2 == 1
            }
            TableStyleRegion::Band1Vert => !look.no_v_band && cell.col_start.is_multiple_of(2),
            TableStyleRegion::Band2Vert => !look.no_v_band && cell.col_start % 2 == 1,
            TableStyleRegion::NwCell => {
                look.first_row && look.first_col && is_first_row && is_first_col
            }
            TableStyleRegion::NeCell => {
                look.first_row && look.last_col && is_first_row && is_last_col
            }
            TableStyleRegion::SwCell => {
                look.last_row && look.first_col && is_last_row && is_first_col
            }
            TableStyleRegion::SeCell => {
                look.last_row && look.last_col && is_last_row && is_last_col
            }
        };
        if !applies {
            continue;
        }
        for def in env.style_chain {
            if let Some(cond) = def.tbl_style_pr.iter().find(|c| c.region == region) {
                matched.push(cond);
            }
        }
    }
    matched
}

pub(super) fn resolve_cell_borders(
    tc_pr: Option<&OoxmlElement>,
    cell: &PlannedCell<'_>,
    conds: &[&TableStyleConditional],
    env: &TableEmitEnv<'_>,
    row_idx: usize,
    theme: &ThemeCatalog,
) -> ResolvedTableBox {
    let tbl_box = env.base_table_box;
    let at_top = row_idx == 0;
    let at_bottom = row_idx + cell.row_span >= env.row_count;
    let at_left = cell.col_start == 0;
    let at_right = cell.col_start + cell.grid_span >= env.col_count;

    let mut out = ResolvedTableBox {
        top: if at_top {
            tbl_box.top.clone()
        } else {
            tbl_box.inside_h.clone()
        },
        left: if at_left {
            tbl_box.left.clone()
        } else {
            tbl_box.inside_v.clone()
        },
        bottom: if at_bottom {
            tbl_box.bottom.clone()
        } else {
            tbl_box.inside_h.clone()
        },
        right: if at_right {
            tbl_box.right.clone()
        } else {
            tbl_box.inside_v.clone()
        },
        inside_h: None,
        inside_v: None,
    };

    let cell_edges = (at_top, at_left, at_bottom, at_right);
    for cond in conds {
        if cond.region == TableStyleRegion::WholeTable {
            continue;
        }
        apply_cond_border_writes(&mut out, &cond.tbl_borders, true, cell_edges, theme);
        apply_cond_border_writes(&mut out, &cond.tc_borders, false, cell_edges, theme);
    }

    if let Some(tb) = tc_pr.and_then(|p| find_wml_child(p, "tcBorders")) {
        apply_border_elem(&mut out, tb, theme);
    }
    out
}

pub(super) fn format_table_border_write(w: &TableBorderWrite, theme: &ThemeCatalog) -> String {
    let col = w
        .theme_color
        .as_deref()
        .and_then(|tc| {
            theme.resolve_color_with_modifiers(
                tc,
                w.theme_tint.as_deref(),
                w.theme_shade.as_deref(),
            )
        })
        .map(|rgb| rgb.to_hex())
        .or_else(|| w.color.clone());
    format_odf_border(&w.val, w.size_eighths_pt, col.as_deref())
}

pub(super) fn apply_cond_border_writes(
    out: &mut ResolvedTableBox,
    writes: &[TableBorderWrite],
    is_tbl_scope: bool,
    (at_top, at_left, at_bottom, at_right): (bool, bool, bool, bool),
    theme: &ThemeCatalog,
) {
    for w in writes {
        let formatted = format_table_border_write(w, theme);
        match w.edge {
            TableBorderEdge::Top if !is_tbl_scope || at_top => out.top = Some(formatted),
            TableBorderEdge::Left if !is_tbl_scope || at_left => out.left = Some(formatted),
            TableBorderEdge::Bottom if !is_tbl_scope || at_bottom => out.bottom = Some(formatted),
            TableBorderEdge::Right if !is_tbl_scope || at_right => out.right = Some(formatted),
            TableBorderEdge::InsideH => {
                if !at_top {
                    out.top = Some(formatted.clone());
                }
                if !at_bottom {
                    out.bottom = Some(formatted);
                }
            }
            TableBorderEdge::InsideV => {
                if !at_left {
                    out.left = Some(formatted.clone());
                }
                if !at_right {
                    out.right = Some(formatted);
                }
            }
            _ => {}
        }
    }
}

pub(super) fn resolve_cell_margins(
    tc_pr: Option<&OoxmlElement>,
    conds: &[&TableStyleConditional],
    env: &TableEmitEnv<'_>,
) -> ResolvedCellMargins {
    let mut m = env.base_margins.clone();
    let _ = conds.len();
    if let Some(mar) = tc_pr.and_then(|p| find_wml_child(p, "tcMar")) {
        apply_margin_elem(&mut m, mar);
    }
    m
}

pub(super) fn resolve_cell_bg(
    tc_pr: Option<&OoxmlElement>,
    conds: &[&TableStyleConditional],
    env: &TableEmitEnv<'_>,
    theme: &ThemeCatalog,
) -> Option<String> {
    let mut bg = None;
    for def in env.style_chain {
        for prop in &def.tc_pr {
            if prop.local_name == "shd"
                && let Some(c) = resolve_shading_from_map(&prop.attributes, theme)
            {
                bg = Some(c);
            }
        }
    }
    for cond in conds {
        for prop in &cond.tc_pr {
            if prop.local_name == "shd" {
                if let Some(c) = resolve_shading_from_map(&prop.attributes, theme) {
                    bg = Some(c);
                } else if is_explicit_clear_shd(&prop.attributes) {
                    bg = Some("transparent".to_owned());
                }
            }
        }
    }
    if let Some(shd) = tc_pr.and_then(|p| find_wml_child(p, "shd")) {
        let attrs = wml_attr_map(shd);
        if let Some(c) = resolve_shading_from_map(&attrs, theme) {
            bg = Some(c);
        } else if is_explicit_clear_shd(&attrs) {
            bg = Some("transparent".to_owned());
        }
    }
    bg
}

pub(super) fn is_explicit_clear_shd(attrs: &BTreeMap<String, String>) -> bool {
    let val = attrs.get("val").map(String::as_str);
    let fill = attrs.get("fill").map(String::as_str);
    (val == Some("clear") && fill == Some("auto")) || val == Some("nil")
}

pub(super) fn resolve_cell_valign(
    tc_pr: Option<&OoxmlElement>,
    conds: &[&TableStyleConditional],
) -> Option<&'static str> {
    let mut va = None;
    for cond in conds {
        for prop in &cond.tc_pr {
            if prop.local_name == "vAlign"
                && let Some(raw) = prop.attributes.get("val").map(String::as_str)
            {
                va = map_valign(raw);
            }
        }
    }
    if let Some(v) = tc_pr
        .and_then(|p| find_wml_child(p, "vAlign"))
        .and_then(|e| e.wml_attr("val"))
    {
        va = map_valign(v);
    }
    va
}

pub(super) fn map_valign(val: &str) -> Option<&'static str> {
    match val {
        "top" => Some("top"),
        "center" => Some("middle"),
        "bottom" => Some("bottom"),
        _ => None,
    }
}

pub(super) fn resolve_cell_text_direction(
    tc_pr: Option<&OoxmlElement>,
    conds: &[&TableStyleConditional],
) -> Option<(&'static str, &'static str)> {
    let mut td = None;
    for cond in conds {
        for prop in &cond.tc_pr {
            if prop.local_name == "textDirection"
                && let Some(raw) = prop.attributes.get("val").map(String::as_str)
                && let Some(mapped) = map_text_direction(raw)
            {
                td = Some(mapped);
            }
        }
    }
    if let Some(v) = tc_pr
        .and_then(|p| find_wml_child(p, "textDirection"))
        .and_then(|e| e.wml_attr("val"))
        && let Some(mapped) = map_text_direction(v)
    {
        td = Some(mapped);
    }
    td
}

pub(super) fn map_text_direction(val: &str) -> Option<(&'static str, &'static str)> {
    match val {
        "tbRl" => Some(("style:writing-mode", "tb-rl")),
        "btLr" => Some(("loext:writing-mode", "bt-lr")),
        _ => None,
    }
}

pub(super) fn apply_border_writes(
    box_: &mut ResolvedTableBox,
    writes: &[TableBorderWrite],
    theme: &ThemeCatalog,
) {
    for w in writes {
        let col = w
            .theme_color
            .as_deref()
            .and_then(|tc| {
                theme.resolve_color_with_modifiers(
                    tc,
                    w.theme_tint.as_deref(),
                    w.theme_shade.as_deref(),
                )
            })
            .map(|rgb| rgb.to_hex())
            .or_else(|| w.color.clone());
        let formatted = format_odf_border(&w.val, w.size_eighths_pt, col.as_deref());
        match w.edge {
            TableBorderEdge::Top => box_.top = Some(formatted),
            TableBorderEdge::Left => box_.left = Some(formatted),
            TableBorderEdge::Bottom => box_.bottom = Some(formatted),
            TableBorderEdge::Right => box_.right = Some(formatted),
            TableBorderEdge::InsideH => box_.inside_h = Some(formatted),
            TableBorderEdge::InsideV => box_.inside_v = Some(formatted),
            TableBorderEdge::Tl2Br | TableBorderEdge::Tr2Bl => {}
        }
    }
}

pub(super) fn apply_border_elem(
    box_: &mut ResolvedTableBox,
    elem: &OoxmlElement,
    theme: &ThemeCatalog,
) {
    for child in child_elements(elem) {
        let val = child.wml_attr("val").unwrap_or("single");
        let sz = parse_wml_u32(child, "sz");
        let attrs = wml_attr_map(child);
        let col = resolve_wml_color_attr_key(&attrs, "color", theme);
        let formatted = format_odf_border(val, sz, col.as_deref());
        match child.local_name.as_ref() {
            "top" => box_.top = Some(formatted),
            "left" | "start" => box_.left = Some(formatted),
            "bottom" => box_.bottom = Some(formatted),
            "right" | "end" => box_.right = Some(formatted),
            "insideH" => box_.inside_h = Some(formatted),
            "insideV" => box_.inside_v = Some(formatted),
            _ => {}
        }
    }
}

pub(super) fn apply_margin_elem(m: &mut ResolvedCellMargins, elem: &OoxmlElement) {
    for child in child_elements(elem) {
        if child.wml_attr("type").is_some_and(|t| t != "dxa") {
            continue;
        }
        let Some(w) = parse_wml_i32(child, "w") else {
            continue;
        };
        match child.local_name.as_ref() {
            "top" => m.top = Some(w),
            "left" | "start" => m.left = Some(w),
            "bottom" => m.bottom = Some(w),
            "right" | "end" => m.right = Some(w),
            _ => {}
        }
    }
}
