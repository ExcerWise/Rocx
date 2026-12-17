use std::collections::{BTreeMap, BTreeSet};

use rocx_store::{OoxmlElement, StyleDefinition, TableBorderWrite, TableStyleRegion};

use super::borders::{BorderOwner, CellBorderBox, TableBorderBox};
use super::grid::{CellMargins, CellVAlign};
use crate::cascade::{
    PartialMarginsPt, StyleCascade, StyleTableMargins, TABLE_CONDITION_PRECEDENCE, TableLookFlags,
    on_off_str, parse_margin_container, read_cnf_style_into, resolve_shading_full,
};
use crate::line_break::{find_wml_child, wml_attr};
use crate::model::ShadingPatternSpec;
use crate::theme::{RgbColor, ThemeCatalog};

pub(super) struct ConditionInput<'a> {
    pub(super) look: TableLookFlags,
    pub(super) row_index: usize,
    pub(super) row_count: usize,
    pub(super) col_start: usize,
    pub(super) grid_span: usize,
    pub(super) col_count: usize,
    pub(super) tr_pr: Option<&'a OoxmlElement>,
    pub(super) tc_pr: Option<&'a OoxmlElement>,
}

pub(super) fn active_table_conditions(input: ConditionInput<'_>) -> Vec<TableStyleRegion> {
    let mut active = BTreeSet::new();
    active.insert(TableStyleRegion::WholeTable as u8);
    if let Some(cnf) = input.tr_pr.and_then(|c| find_wml_child(c, "cnfStyle")) {
        read_cnf_style_into(cnf, &mut active, false);
    }
    if let Some(cnf) = input.tc_pr.and_then(|c| find_wml_child(c, "cnfStyle")) {
        read_cnf_style_into(cnf, &mut active, false);
    }

    let is_first_row = has_reg(&active, TableStyleRegion::FirstRow)
        || (input.look.first_row && input.row_index == 0);
    let is_last_row = has_reg(&active, TableStyleRegion::LastRow)
        || (input.look.last_row && input.row_index + 1 == input.row_count);
    let is_first_col = has_reg(&active, TableStyleRegion::FirstCol)
        || (input.look.first_col && input.col_start == 0);
    let is_last_col = has_reg(&active, TableStyleRegion::LastCol)
        || (input.look.last_col && input.col_start + input.grid_span >= input.col_count);

    let stated_v = has_reg(&active, TableStyleRegion::Band1Vert)
        || has_reg(&active, TableStyleRegion::Band2Vert);
    if !stated_v && !input.look.no_v_band && !is_first_col && !is_last_col {
        let band = input
            .col_start
            .saturating_sub(usize::from(input.look.first_col));
        active.insert(if band.is_multiple_of(2) {
            TableStyleRegion::Band1Vert as u8
        } else {
            TableStyleRegion::Band2Vert as u8
        });
    }
    let stated_h = has_reg(&active, TableStyleRegion::Band1Horz)
        || has_reg(&active, TableStyleRegion::Band2Horz);
    if !stated_h && !input.look.no_h_band && !is_first_row && !is_last_row {
        let band = input
            .row_index
            .saturating_sub(usize::from(input.look.first_row));
        active.insert(if band.is_multiple_of(2) {
            TableStyleRegion::Band1Horz as u8
        } else {
            TableStyleRegion::Band2Horz as u8
        });
    }

    if is_first_col {
        active.insert(TableStyleRegion::FirstCol as u8);
    }
    if is_last_col {
        active.insert(TableStyleRegion::LastCol as u8);
    }
    if is_first_row {
        active.insert(TableStyleRegion::FirstRow as u8);
    }
    if is_last_row {
        active.insert(TableStyleRegion::LastRow as u8);
    }
    if is_first_row && is_first_col {
        active.insert(TableStyleRegion::NwCell as u8);
    }
    if is_first_row && is_last_col {
        active.insert(TableStyleRegion::NeCell as u8);
    }
    if is_last_row && is_first_col {
        active.insert(TableStyleRegion::SwCell as u8);
    }
    if is_last_row && is_last_col {
        active.insert(TableStyleRegion::SeCell as u8);
    }

    TABLE_CONDITION_PRECEDENCE
        .iter()
        .copied()
        .filter(|r| active.contains(&(*r as u8)))
        .collect()
}

fn has_reg(set: &BTreeSet<u8>, reg: TableStyleRegion) -> bool {
    set.contains(&(reg as u8))
}

pub(super) fn resolve_table_margins(
    tbl_pr: Option<&OoxmlElement>,
    style_chain: &[(&StyleDefinition, &StyleTableMargins)],
) -> CellMargins {
    let mut mar = CellMargins::default();
    for (_, sm) in style_chain {
        mar.apply_partial(sm.tbl_cell_mar);
    }
    if let Some(el) = tbl_pr.and_then(|p| find_wml_child(p, "tblCellMar")) {
        mar.apply_partial(parse_margin_container(el));
    }
    mar
}

pub(super) fn resolve_cell_margins(
    table_mar: CellMargins,
    row_ex_mar: Option<PartialMarginsPt>,
    tc_pr: Option<&OoxmlElement>,
    regions: &[TableStyleRegion],
    style_chain: &[(&StyleDefinition, &StyleTableMargins)],
) -> CellMargins {
    let mut mar = table_mar;
    for (_, sm) in style_chain {
        mar.apply_partial(sm.tc_mar);
    }
    for &reg in regions {
        for (_, sm) in style_chain {
            for (c_reg, c_mar) in &sm.cond_tc_mar {
                if *c_reg == reg {
                    mar.apply_partial(*c_mar);
                }
            }
        }
    }
    if let Some(ex) = row_ex_mar {
        mar.apply_partial(ex);
    }
    if let Some(el) = tc_pr.and_then(|p| find_wml_child(p, "tcMar")) {
        mar.apply_partial(parse_margin_container(el));
    }
    mar
}

pub(super) fn resolve_table_shading(
    tbl_pr: Option<&OoxmlElement>,
    style_chain: &[(&StyleDefinition, &StyleTableMargins)],
    cascade: &StyleCascade,
) -> (Option<RgbColor>, Option<ShadingPatternSpec>) {
    let mut shd = (None, None);
    for (def, _) in style_chain {
        for prop in &def.tbl_pr {
            if prop.local_name == "shd" {
                shd = resolve_shading_full(&prop.attributes, Some(cascade.theme()));
            }
        }
    }
    if let Some(el) = tbl_pr.and_then(|p| find_wml_child(p, "shd")) {
        shd = resolve_shd_elem_full(el, cascade.theme());
    }
    shd
}

pub(super) fn resolve_cell_shading_full(
    table_shd: (Option<RgbColor>, Option<ShadingPatternSpec>),
    row_ex_shd: (Option<RgbColor>, Option<ShadingPatternSpec>),
    tc_pr: Option<&OoxmlElement>,
    regions: &[TableStyleRegion],
    style_chain: &[(&StyleDefinition, &StyleTableMargins)],
    theme: &ThemeCatalog,
) -> (Option<RgbColor>, Option<ShadingPatternSpec>) {
    let mut shd = table_shd;
    for (def, _) in style_chain {
        for prop in &def.tc_pr {
            if prop.local_name == "shd" {
                shd = resolve_shading_full(&prop.attributes, Some(theme));
            }
        }
    }
    for &reg in regions {
        for (def, _) in style_chain {
            for cond in &def.tbl_style_pr {
                if cond.region == reg {
                    for prop in &cond.tc_pr {
                        if prop.local_name == "shd" {
                            shd = resolve_shading_full(&prop.attributes, Some(theme));
                        }
                    }
                }
            }
        }
    }
    if row_ex_shd.0.is_some() || row_ex_shd.1.is_some() {
        shd = row_ex_shd;
    }
    if let Some(el) = tc_pr.and_then(|p| find_wml_child(p, "shd")) {
        shd = resolve_shd_elem_full(el, theme);
    }
    shd
}

pub(super) fn resolve_shd_elem_full(
    shd: &OoxmlElement,
    theme: &ThemeCatalog,
) -> (Option<RgbColor>, Option<ShadingPatternSpec>) {
    let mut attrs = BTreeMap::new();
    for a in &shd.attributes {
        attrs.insert(
            a.local_name.as_ref().to_owned(),
            a.value.as_ref().to_owned(),
        );
    }
    resolve_shading_full(&attrs, Some(theme))
}

pub(super) fn resolve_cell_valign(
    tc_pr: Option<&OoxmlElement>,
    regions: &[TableStyleRegion],
    style_chain: &[(&StyleDefinition, &StyleTableMargins)],
) -> CellVAlign {
    let mut align = CellVAlign::Top;
    for (def, _) in style_chain {
        for prop in &def.tc_pr {
            if prop.local_name == "vAlign" {
                align = parse_valign_str(prop.attributes.get("val").map(String::as_str));
            }
        }
    }
    for &reg in regions {
        for (def, _) in style_chain {
            for cond in &def.tbl_style_pr {
                if cond.region == reg {
                    for prop in &cond.tc_pr {
                        if prop.local_name == "vAlign" {
                            align =
                                parse_valign_str(prop.attributes.get("val").map(String::as_str));
                        }
                    }
                }
            }
        }
    }
    if let Some(va) = tc_pr.and_then(|p| find_wml_child(p, "vAlign")) {
        align = parse_valign_str(wml_attr(va, "val"));
    }
    align
}

pub(super) fn resolve_cell_text_direction(
    tc_pr: Option<&OoxmlElement>,
    regions: &[TableStyleRegion],
    style_chain: &[(&StyleDefinition, &StyleTableMargins)],
) -> rocx_fonts::TextDirection {
    let mut dir = rocx_fonts::TextDirection::LrTb;
    for (def, _) in style_chain {
        for prop in &def.tc_pr {
            if prop.local_name == "textDirection"
                && let Some(parsed) = prop
                    .attributes
                    .get("val")
                    .and_then(|s| rocx_fonts::TextDirection::parse_wml(s))
            {
                dir = parsed;
            }
        }
    }
    for &reg in regions {
        for (def, _) in style_chain {
            for cond in &def.tbl_style_pr {
                if cond.region == reg {
                    for prop in &cond.tc_pr {
                        if prop.local_name == "textDirection"
                            && let Some(parsed) = prop
                                .attributes
                                .get("val")
                                .and_then(|s| rocx_fonts::TextDirection::parse_wml(s))
                        {
                            dir = parsed;
                        }
                    }
                }
            }
        }
    }
    if let Some(parsed) = tc_pr
        .and_then(|p| find_wml_child(p, "textDirection"))
        .and_then(|el| wml_attr(el, "val"))
        .and_then(rocx_fonts::TextDirection::parse_wml)
    {
        dir = parsed;
    }
    dir
}

fn parse_valign_str(raw: Option<&str>) -> CellVAlign {
    match raw {
        Some("center") => CellVAlign::Center,
        Some("bottom") => CellVAlign::Bottom,
        _ => CellVAlign::Top,
    }
}

fn find_flag_prop(props: &[rocx_store::OoxmlProperty], local_name: &str) -> Option<bool> {
    props
        .iter()
        .rev()
        .find(|p| p.local_name == local_name)
        .map(|p| {
            p.attributes
                .get("val")
                .map(String::as_str)
                .is_none_or(on_off_str)
        })
}

pub(super) fn resolve_cell_flag(
    tc_pr: Option<&OoxmlElement>,
    local_name: &str,
    regions: &[TableStyleRegion],
    style_chain: &[(&StyleDefinition, &StyleTableMargins)],
) -> bool {
    if let Some(el) = tc_pr.and_then(|p| find_wml_child(p, local_name)) {
        return wml_attr(el, "val").is_none_or(on_off_str);
    }
    let mut flag = false;
    for (def, _) in style_chain {
        if let Some(v) = find_flag_prop(&def.tc_pr, local_name) {
            flag = v;
        }
    }
    for &reg in regions {
        for (def, _) in style_chain {
            for cond in def.tbl_style_pr.iter().filter(|c| c.region == reg) {
                if let Some(v) = find_flag_prop(&cond.tc_pr, local_name) {
                    flag = v;
                }
            }
        }
    }
    flag
}

#[derive(Clone, Copy)]
pub(super) struct RegionBoundaryFlags {
    pub(super) top_outer: bool,
    pub(super) bottom_outer: bool,
    pub(super) left_outer: bool,
    pub(super) right_outer: bool,
}

pub(super) fn resolve_table_base_borders(
    tbl_pr: Option<&OoxmlElement>,
    style_chain: &[(&StyleDefinition, &StyleTableMargins)],
    theme: &ThemeCatalog,
) -> TableBorderBox {
    let mut box_b = TableBorderBox::default();
    for (def, _) in style_chain {
        box_b.apply_writes(&def.tbl_borders, BorderOwner::StyleDefault, theme);
        for cond in &def.tbl_style_pr {
            if cond.region == TableStyleRegion::WholeTable {
                box_b.apply_writes(&cond.tbl_borders, BorderOwner::StyleDefault, theme);
            }
        }
    }
    if let Some(bdr) = tbl_pr.and_then(|p| find_wml_child(p, "tblBorders")) {
        box_b.apply_element(bdr, BorderOwner::TableDefault, theme);
    }
    box_b
}

pub(super) fn resolve_tbl_pr_ex_borders(
    tbl_pr_ex: &OoxmlElement,
    base: &TableBorderBox,
    theme: &ThemeCatalog,
) -> Option<TableBorderBox> {
    let bdr = find_wml_child(tbl_pr_ex, "tblBorders")?;
    let mut out = base.clone();
    out.apply_element(bdr, BorderOwner::RowEx, theme);
    Some(out)
}

pub(super) fn resolve_cell_border_box(
    tc_pr: Option<&OoxmlElement>,
    regions_with_bounds: &[(TableStyleRegion, RegionBoundaryFlags)],
    style_chain: &[(&StyleDefinition, &StyleTableMargins)],
    theme: &ThemeCatalog,
) -> CellBorderBox {
    let mut out = CellBorderBox::default();
    for (def, _) in style_chain {
        out.apply_writes(&def.tc_borders, BorderOwner::StyleDefault, theme);
        for cond in &def.tbl_style_pr {
            if cond.region == TableStyleRegion::WholeTable {
                out.apply_writes(&cond.tc_borders, BorderOwner::StyleDefault, theme);
            }
        }
    }
    for &(reg, bounds) in regions_with_bounds {
        if reg == TableStyleRegion::WholeTable {
            continue;
        }
        for (def, _) in style_chain {
            for cond in &def.tbl_style_pr {
                if cond.region == reg {
                    apply_cond_tbl_borders(
                        &mut out,
                        &cond.tbl_borders,
                        bounds,
                        BorderOwner::StyleConditional,
                        theme,
                    );
                    out.apply_writes(&cond.tc_borders, BorderOwner::StyleConditional, theme);
                }
            }
        }
    }
    if let Some(bdr) = tc_pr.and_then(|p| find_wml_child(p, "tcBorders")) {
        out.apply_element(bdr, BorderOwner::Cell, theme);
    }
    out
}

fn apply_cond_tbl_borders(
    out: &mut CellBorderBox,
    writes: &[TableBorderWrite],
    bounds: RegionBoundaryFlags,
    owner: BorderOwner,
    theme: &ThemeCatalog,
) {
    if writes.is_empty() {
        return;
    }
    let mut tb = TableBorderBox::default();
    tb.apply_writes(writes, owner, theme);
    let top = if bounds.top_outer {
        &tb.top
    } else {
        &tb.inside_h
    };
    if !top.is_omitted() {
        out.top = top.clone();
    }
    let bottom = if bounds.bottom_outer {
        &tb.bottom
    } else {
        &tb.inside_h
    };
    if !bottom.is_omitted() {
        out.bottom = bottom.clone();
    }
    let left = if bounds.left_outer {
        &tb.left
    } else {
        &tb.inside_v
    };
    if !left.is_omitted() {
        out.left = left.clone();
    }
    let right = if bounds.right_outer {
        &tb.right
    } else {
        &tb.inside_v
    };
    if !right.is_omitted() {
        out.right = right.clone();
    }
}
