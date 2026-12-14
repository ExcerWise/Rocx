//! OOXML table (`<w:tbl>`) resolution and ODF `<table:table>` export.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;

use rocx_layout::{TableLookFlags, ThemeCatalog};
use rocx_store::{
    MAX_MCE_DEPTH, MAX_STYLE_CHAIN_DEPTH, MceContext, MceScope, OoxmlElement, StyleDefinition,
    StyleKind, TableBorderEdge, TableBorderWrite, TableStyleConditional, TableStyleRegion,
};

use crate::IoError;
use crate::limits::MAX_ODT_NESTING_DEPTH;
use crate::odt::export::story::{CellStyleOverrides, StoryCtx, emit_story_block_slice};
use crate::odt::export::styles::{
    ExportStyleScope, OdfParaStyleSpec, OdfTextStyleSpec, resolve_shading_from_map,
    resolve_wml_color_attr_key, warn_loss, wml_attr_map,
};
use crate::odt::export::xml::{
    child_elements, esc_attr, find_wml_child, parse_wml_i32, parse_wml_u32, wml_on_off,
};
use crate::odt::units::{format_odf_border, ooxml_color_to_odf, twips_to_odf_pt};

const CONDITION_PRECEDENCE: [TableStyleRegion; 13] = [
    TableStyleRegion::WholeTable,
    TableStyleRegion::Band1Vert,
    TableStyleRegion::Band2Vert,
    TableStyleRegion::Band1Horz,
    TableStyleRegion::Band2Horz,
    TableStyleRegion::FirstCol,
    TableStyleRegion::LastCol,
    TableStyleRegion::FirstRow,
    TableStyleRegion::LastRow,
    TableStyleRegion::NeCell,
    TableStyleRegion::NwCell,
    TableStyleRegion::SeCell,
    TableStyleRegion::SwCell,
];

#[derive(Debug, Clone, Default)]
struct ResolvedTableBox {
    top: Option<String>,
    left: Option<String>,
    bottom: Option<String>,
    right: Option<String>,
    inside_h: Option<String>,
    inside_v: Option<String>,
}

#[derive(Debug, Clone, Default)]
struct ResolvedCellMargins {
    top: Option<i32>,
    left: Option<i32>,
    bottom: Option<i32>,
    right: Option<i32>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum VMergeKind {
    None,
    Restart,
    Continue,
}

struct PlannedCell<'a> {
    elem: &'a OoxmlElement,
    mce_scope: MceScope,
    col_start: usize,
    grid_span: usize,
    row_span: usize,
    is_covered_vmerge: bool,
}

struct PlannedRow<'a> {
    tr_pr: Option<&'a OoxmlElement>,
    is_header: bool,
    grid_before: usize,
    grid_after: usize,
    cells: Vec<PlannedCell<'a>>,
}

/// Page break hints folded onto an exported `<table:table>`.
#[derive(Debug, Clone, Copy, Default)]
pub(super) struct TableBreakFlags {
    pub(super) before_page: bool,
    pub(super) after_page: bool,
}

/// Exports `<w:tbl>` into `out` as `<table:table>`.
pub(super) fn export_table(
    tbl: &OoxmlElement,
    out: &mut String,
    scope: ExportStyleScope,
    breaks: TableBreakFlags,
    ctx: &mut StoryCtx<'_>,
) -> Result<(), IoError> {
    ctx.cancel.check()?;
    if ctx.table_depth >= MAX_ODT_NESTING_DEPTH {
        warn_loss(
            ctx.warnings,
            Some(ctx.owner_part.as_str()),
            format!("nested table beyond MAX_ODT_NESTING_DEPTH ({MAX_ODT_NESTING_DEPTH}) omitted"),
        );
        return Ok(());
    }

    let tbl_pr = find_wml_child(tbl, "tblPr");
    let tbl_look = tbl_pr
        .and_then(|p| find_wml_child(p, "tblLook"))
        .map(TableLookFlags::from_element)
        .unwrap_or_default();
    if tbl_pr
        .and_then(|p| find_wml_child(p, "tblPrChange"))
        .is_some()
        || find_wml_child(tbl, "tblGrid")
            .and_then(|g| find_wml_child(g, "tblGridChange"))
            .is_some()
    {
        warn_loss(
            ctx.warnings,
            Some(ctx.owner_part.as_str()),
            "table property/grid tracked change history not preserved in ODT; exporting current layout",
        );
    }

    let style_chain = resolve_table_style_chain(tbl_pr, ctx);
    let mce = MceContext::standard();
    let tbl_scope = ctx.mce_scope.push_element(tbl).into_owned();
    let rows_raw = collect_logical_table_children(tbl, &tbl_scope, &mce, "tr");
    let mut grid_cols = parse_grid_cols(tbl);
    let mut planned = plan_rows(&rows_raw, grid_cols.len(), &mce);
    let max_cols = planned
        .iter()
        .map(|r| {
            r.cells
                .last()
                .map_or(r.grid_before, |c| c.col_start + c.grid_span)
                + r.grid_after
        })
        .max()
        .unwrap_or(0);
    while grid_cols.len() < max_cols {
        grid_cols.push(1440);
    }

    let col_count = grid_cols.len();
    let table_shd = tbl_pr
        .and_then(|p| find_wml_child(p, "shd"))
        .map(wml_attr_map)
        .and_then(|m| resolve_shading_from_map(&m, &ctx.styles.theme));
    let table_style_name = register_table_auto_style(
        tbl_pr,
        &grid_cols,
        &style_chain,
        table_shd.as_deref(),
        breaks,
        scope,
        ctx,
    )?;
    let col_style_names = register_col_auto_styles(&grid_cols, scope, ctx)?;

    ctx.table_seq = ctx.table_seq.saturating_add(1);
    let table_name = format!("Table{}", ctx.table_seq);
    let esc_tname = esc_attr(&table_name, ctx.warnings)?;
    let esc_tstyle = esc_attr(&table_style_name, ctx.warnings)?;
    let _ = write!(
        out,
        r#"<table:table table:name="{esc_tname}" table:style-name="{esc_tstyle}">"#
    );

    for cstyle in &col_style_names {
        let esc_c = esc_attr(cstyle, ctx.warnings)?;
        let _ = write!(out, r#"<table:table-column table:style-name="{esc_c}"/>"#);
    }

    let base_table_box = collect_base_table_borders(tbl_pr, &style_chain, &ctx.styles.theme);
    let base_margins = collect_base_margins(tbl_pr);

    let table_ctx = TableEmitEnv {
        style_chain: &style_chain,
        tbl_look,
        row_count: planned.len(),
        col_count,
        grid_cols: &grid_cols,
        base_table_box: &base_table_box,
        base_margins: &base_margins,
    };

    let prev_mce = std::mem::replace(&mut ctx.mce_scope, tbl_scope);
    let emit_res = emit_planned_rows(&mut planned, out, &table_ctx, scope, ctx);
    ctx.mce_scope = prev_mce;
    emit_res?;
    out.push_str("</table:table>");
    Ok(())
}

struct TableEmitEnv<'a> {
    style_chain: &'a [StyleDefinition],
    tbl_look: TableLookFlags,
    row_count: usize,
    col_count: usize,
    grid_cols: &'a [i32],
    base_table_box: &'a ResolvedTableBox,
    base_margins: &'a ResolvedCellMargins,
}

fn emit_planned_rows(
    planned: &mut [PlannedRow<'_>],
    out: &mut String,
    env: &TableEmitEnv<'_>,
    scope: ExportStyleScope,
    ctx: &mut StoryCtx<'_>,
) -> Result<(), IoError> {
    let header_end = planned.iter().take_while(|r| r.is_header).count();
    if header_end > 0 {
        out.push_str("<table:table-header-rows>");
        for (row_idx, row) in planned[..header_end].iter().enumerate() {
            emit_single_row(row_idx, row, out, env, scope, ctx)?;
        }
        out.push_str("</table:table-header-rows>");
    }
    for (offset, row) in planned[header_end..].iter().enumerate() {
        emit_single_row(header_end + offset, row, out, env, scope, ctx)?;
    }
    Ok(())
}

fn emit_single_row(
    row_idx: usize,
    row: &PlannedRow<'_>,
    out: &mut String,
    env: &TableEmitEnv<'_>,
    scope: ExportStyleScope,
    ctx: &mut StoryCtx<'_>,
) -> Result<(), IoError> {
    ctx.cancel.check()?;
    if row
        .tr_pr
        .and_then(|p| find_wml_child(p, "trPrChange"))
        .is_some()
    {
        warn_loss(
            ctx.warnings,
            Some(ctx.owner_part.as_str()),
            "table row tracked change history omitted in ODT export",
        );
    }

    let row_style = register_row_auto_style(row.tr_pr, scope, ctx)?;
    let esc_rstyle = esc_attr(&row_style, ctx.warnings)?;
    let _ = write!(out, r#"<table:table-row table:style-name="{esc_rstyle}">"#);

    for _ in 0..row.grid_before {
        out.push_str("<table:table-cell><text:p/></table:table-cell>");
    }

    for cell in &row.cells {
        if cell.is_covered_vmerge {
            for _ in 0..cell.grid_span {
                out.push_str("<table:covered-table-cell/>");
            }
            continue;
        }
        emit_single_cell(row_idx, row, cell, out, env, scope, ctx)?;
        for _ in 1..cell.grid_span {
            out.push_str("<table:covered-table-cell/>");
        }
    }

    for _ in 0..row.grid_after {
        out.push_str("<table:table-cell><text:p/></table:table-cell>");
    }
    out.push_str("</table:table-row>");
    Ok(())
}

fn emit_single_cell(
    row_idx: usize,
    row: &PlannedRow<'_>,
    cell: &PlannedCell<'_>,
    out: &mut String,
    env: &TableEmitEnv<'_>,
    scope: ExportStyleScope,
    ctx: &mut StoryCtx<'_>,
) -> Result<(), IoError> {
    let tc_pr = find_wml_child(cell.elem, "tcPr");
    if tc_pr
        .and_then(|p| find_wml_child(p, "tcPrChange"))
        .is_some()
    {
        warn_loss(
            ctx.warnings,
            Some(ctx.owner_part.as_str()),
            "table cell tracked change history omitted in ODT export",
        );
    }

    let conds = active_conditionals_for_cell(row_idx, row, cell, env);
    let cell_style_name = register_cell_auto_style(tc_pr, cell, &conds, env, row_idx, scope, ctx)?;
    let esc_cstyle = esc_attr(&cell_style_name, ctx.warnings)?;
    let _ = write!(out, r#"<table:table-cell table:style-name="{esc_cstyle}""#);
    if cell.grid_span > 1 {
        let _ = write!(out, r#" table:number-columns-spanned="{}""#, cell.grid_span);
    }
    if cell.row_span > 1 {
        let _ = write!(out, r#" table:number-rows-spanned="{}""#, cell.row_span);
    }
    out.push('>');

    let overrides = build_cell_text_overrides(&conds, &ctx.styles.theme);
    let children: Vec<&OoxmlElement> = child_elements(cell.elem)
        .filter(|e| !e.is_wml("tcPr"))
        .collect();
    ctx.table_depth += 1;
    let res = if children.is_empty() {
        out.push_str("<text:p/>");
        Ok(())
    } else {
        let prev = ctx.cell_overrides.replace(overrides);
        let prev_mce = std::mem::replace(&mut ctx.mce_scope, cell.mce_scope.clone());
        let r = emit_story_block_slice(&children, out, scope, ctx);
        ctx.mce_scope = prev_mce;
        ctx.cell_overrides = prev;
        r
    };
    ctx.table_depth -= 1;
    res?;

    out.push_str("</table:table-cell>");
    Ok(())
}

fn build_cell_text_overrides(
    conds: &[&TableStyleConditional],
    theme: &ThemeCatalog,
) -> CellStyleOverrides {
    let mut para = OdfParaStyleSpec::default();
    let mut text = OdfTextStyleSpec::default();
    for c in conds {
        if !c.p_pr.is_empty() {
            para.merge_from(&OdfParaStyleSpec::from_props(&c.p_pr, &[], &[], theme));
        }
        if !c.r_pr.is_empty() {
            text.merge_from(&OdfTextStyleSpec::from_props(&c.r_pr, theme));
        }
    }
    CellStyleOverrides { para, text }
}

fn parse_grid_cols(tbl: &OoxmlElement) -> Vec<i32> {
    let Some(grid) = find_wml_child(tbl, "tblGrid") else {
        return Vec::new();
    };
    child_elements(grid)
        .filter(|e| e.is_wml("gridCol"))
        .map(|col| parse_wml_i32(col, "w").unwrap_or(1440).max(1))
        .collect()
}

fn collect_logical_table_children<'a>(
    container: &'a OoxmlElement,
    scope: &MceScope,
    mce: &MceContext,
    wml_local: &str,
) -> Vec<(&'a OoxmlElement, MceScope)> {
    mce.logical_children(&container.children, scope, 0, MAX_MCE_DEPTH)
        .iter(scope)
        .filter_map(|item| {
            item.node
                .as_element()
                .filter(|e| e.is_wml(wml_local))
                .map(|e| (e.as_ref(), item.scope.push_element(e.as_ref()).into_owned()))
        })
        .collect()
}

fn plan_rows<'a>(
    rows: &[(&'a OoxmlElement, MceScope)],
    grid_len: usize,
    mce: &MceContext,
) -> Vec<PlannedRow<'a>> {
    let mut planned: Vec<PlannedRow<'a>> = Vec::with_capacity(rows.len());
    let mut active_vmerge: Vec<Option<(usize, usize)>> = vec![None; grid_len.max(1)];

    for (r_idx, (tr_elem, tr_scope)) in rows.iter().enumerate() {
        let tr_pr = find_wml_child(tr_elem, "trPr");
        let is_header = tr_pr
            .and_then(|p| find_wml_child(p, "tblHeader"))
            .is_some_and(wml_on_off);
        let grid_before = tr_pr
            .and_then(|p| find_wml_child(p, "gridBefore"))
            .and_then(|e| parse_wml_u32(e, "val"))
            .unwrap_or(0) as usize;
        let grid_after = tr_pr
            .and_then(|p| find_wml_child(p, "gridAfter"))
            .and_then(|e| parse_wml_u32(e, "val"))
            .unwrap_or(0) as usize;

        let mut cells: Vec<PlannedCell<'a>> = Vec::new();
        let mut seen_row_origins: BTreeSet<(usize, usize)> = BTreeSet::new();
        let mut col = grid_before;

        for (tc, tc_scope) in collect_logical_table_children(tr_elem, tr_scope, mce, "tc") {
            let tc_pr = find_wml_child(tc, "tcPr");
            let grid_span = tc_pr
                .and_then(|p| find_wml_child(p, "gridSpan"))
                .and_then(|e| parse_wml_u32(e, "val"))
                .unwrap_or(1)
                .clamp(1, 63) as usize;
            let vmerge = parse_vmerge(tc_pr);

            if active_vmerge.len() < col + grid_span {
                active_vmerge.resize(col + grid_span, None);
            }

            let cell_idx = cells.len();
            let mut is_covered = false;
            match vmerge {
                VMergeKind::Continue => {
                    if let Some((orig_r, orig_c)) = active_vmerge[col] {
                        is_covered = true;
                        if seen_row_origins.insert((orig_r, orig_c))
                            && let Some(orig_cell) = planned
                                .get_mut(orig_r)
                                .and_then(|pr| pr.cells.get_mut(orig_c))
                        {
                            orig_cell.row_span += 1;
                        }
                    }
                }
                VMergeKind::Restart => {
                    for slot in &mut active_vmerge[col..col + grid_span] {
                        *slot = Some((r_idx, cell_idx));
                    }
                }
                VMergeKind::None => {
                    for slot in &mut active_vmerge[col..col + grid_span] {
                        *slot = None;
                    }
                }
            }

            cells.push(PlannedCell {
                elem: tc,
                mce_scope: tc_scope,
                col_start: col,
                grid_span,
                row_span: 1,
                is_covered_vmerge: is_covered,
            });
            col += grid_span;
        }

        for slot in active_vmerge.iter_mut().take(grid_before) {
            *slot = None;
        }
        if active_vmerge.len() > col {
            for slot in &mut active_vmerge[col..] {
                *slot = None;
            }
        }

        planned.push(PlannedRow {
            tr_pr,
            is_header,
            grid_before,
            grid_after,
            cells,
        });
    }

    planned
}

fn parse_vmerge(tc_pr: Option<&OoxmlElement>) -> VMergeKind {
    let Some(vm) = tc_pr.and_then(|p| find_wml_child(p, "vMerge")) else {
        return VMergeKind::None;
    };
    if vm.wml_attr("val") == Some("restart") {
        VMergeKind::Restart
    } else {
        VMergeKind::Continue
    }
}

fn resolve_table_style_chain(
    tbl_pr: Option<&OoxmlElement>,
    ctx: &StoryCtx<'_>,
) -> Vec<StyleDefinition> {
    let style_id = tbl_pr
        .and_then(|p| find_wml_child(p, "tblStyle"))
        .and_then(|e| e.wml_attr("val"))
        .or(ctx.styles.default_table_style_id.as_deref());
    let Some(mut cur_id) = style_id else {
        return Vec::new();
    };

    let mut rev_chain = Vec::new();
    let mut seen = BTreeMap::new();
    for _ in 0..MAX_STYLE_CHAIN_DEPTH {
        if seen.insert(cur_id.to_owned(), ()).is_some() {
            break;
        }
        if let Some(def) = ctx.styles.table_styles.get(cur_id) {
            rev_chain.push(def.clone());
            if let Some(parent) = def.based_on.as_deref() {
                cur_id = parent;
                continue;
            }
        } else if cur_id == "TableGrid" {
            rev_chain.push(builtin_table_grid_style());
        }
        break;
    }
    rev_chain.reverse();
    rev_chain
}

fn builtin_table_grid_style() -> StyleDefinition {
    let make_edge = |edge| TableBorderWrite {
        edge,
        val: "single".to_owned(),
        size_eighths_pt: Some(4),
        space_pt: None,
        color: Some("auto".to_owned()),
        theme_color: None,
        theme_tint: None,
        theme_shade: None,
        shadow: None,
        frame: None,
    };
    let mut def = StyleDefinition::new(StyleKind::Table, "TableGrid", "Table Grid");
    def.tbl_borders = vec![
        make_edge(TableBorderEdge::Top),
        make_edge(TableBorderEdge::Left),
        make_edge(TableBorderEdge::Bottom),
        make_edge(TableBorderEdge::Right),
        make_edge(TableBorderEdge::InsideH),
        make_edge(TableBorderEdge::InsideV),
    ];
    def
}

fn register_table_auto_style(
    tbl_pr: Option<&OoxmlElement>,
    grid_cols: &[i32],
    style_chain: &[StyleDefinition],
    table_shd: Option<&str>,
    breaks: TableBreakFlags,
    scope: ExportStyleScope,
    ctx: &mut StoryCtx<'_>,
) -> Result<String, IoError> {
    let mut align: Option<&str> = None;
    let mut margin_left_twips: Option<i32> = None;
    let mut width_twips: Option<i32> = None;

    for def in style_chain {
        for prop in &def.tbl_pr {
            if prop.local_name == "jc"
                && let Some(val) = prop.attributes.get("val").map(String::as_str)
            {
                align = Some(map_tbl_jc(val));
            }
        }
    }

    if let Some(pr) = tbl_pr {
        if let Some(jc) = find_wml_child(pr, "jc").and_then(|e| e.wml_attr("val")) {
            align = Some(map_tbl_jc(jc));
        }
        if let Some(ind) = find_wml_child(pr, "tblInd")
            && ind.wml_attr("type").unwrap_or("dxa") == "dxa"
        {
            margin_left_twips = parse_wml_i32(ind, "w");
        }
        if let Some(w_el) = find_wml_child(pr, "tblW")
            && w_el.wml_attr("type").unwrap_or("dxa") == "dxa"
            && let Some(w) = parse_wml_i32(w_el, "w").filter(|&v| v > 0)
        {
            width_twips = Some(w);
        }
    }

    let _ = grid_cols.len();
    let mut attrs = String::from(r#" table:border-model="collapsing""#);
    if let Some(a) = align {
        let _ = write!(attrs, r#" table:align="{a}""#);
    }
    if let Some(w) = width_twips {
        let _ = write!(attrs, r#" style:width="{}""#, twips_to_odf_pt(w));
    }
    if let Some(ml) = margin_left_twips {
        let _ = write!(attrs, r#" fo:margin-left="{}""#, twips_to_odf_pt(ml));
    }
    if let Some(hex) = table_shd
        && let Some(odf) = ooxml_color_to_odf(hex)
    {
        let esc_bg = esc_attr(&odf, ctx.warnings)?;
        let _ = write!(attrs, r#" fo:background-color="{esc_bg}""#);
    }
    if breaks.before_page {
        attrs.push_str(r#" fo:break-before="page""#);
    }
    if breaks.after_page {
        attrs.push_str(r#" fo:break-after="page""#);
    }

    let inner = format!("<style:table-properties{attrs}/>");
    let (auto, _) = ctx.styles.auto_scope_mut(scope);
    auto.register("table", "Tbl", None, None, None, inner)
}

fn map_tbl_jc(val: &str) -> &'static str {
    match val {
        "center" => "center",
        "right" | "end" => "right",
        "left" | "start" => "left",
        _ => "margins",
    }
}

fn register_col_auto_styles(
    grid_cols: &[i32],
    scope: ExportStyleScope,
    ctx: &mut StoryCtx<'_>,
) -> Result<Vec<String>, IoError> {
    let mut out = Vec::with_capacity(grid_cols.len());
    for &w in grid_cols {
        let inner = format!(
            r#"<style:table-column-properties style:column-width="{}"/>"#,
            twips_to_odf_pt(w)
        );
        let (auto, _) = ctx.styles.auto_scope_mut(scope);
        out.push(auto.register("table-column", "co", None, None, None, inner)?);
    }
    Ok(out)
}

fn register_row_auto_style(
    tr_pr: Option<&OoxmlElement>,
    scope: ExportStyleScope,
    ctx: &mut StoryCtx<'_>,
) -> Result<String, IoError> {
    let mut attrs = String::new();
    if let Some(pr) = tr_pr {
        if let Some(tr_h) = find_wml_child(pr, "trHeight")
            && let Some(val) = parse_wml_i32(tr_h, "val").filter(|&v| v > 0)
        {
            let is_exact = tr_h.wml_attr("hRule") == Some("exact");
            let attr_name = if is_exact {
                "style:row-height"
            } else {
                "style:min-row-height"
            };
            let _ = write!(attrs, r#" {attr_name}="{}""#, twips_to_odf_pt(val));
        }
        if let Some(cs) = find_wml_child(pr, "cantSplit") {
            let val = if wml_on_off(cs) { "always" } else { "auto" };
            let _ = write!(attrs, r#" fo:keep-together="{val}""#);
        }
        if let Some(shd) = find_wml_child(pr, "shd")
            && let Some(hex) = resolve_shading_from_map(&wml_attr_map(shd), &ctx.styles.theme)
            && let Some(odf) = ooxml_color_to_odf(&hex)
        {
            let _ = write!(attrs, r#" fo:background-color="{odf}""#);
        }
    }
    let inner = if attrs.is_empty() {
        String::new()
    } else {
        format!("<style:table-row-properties{attrs}/>")
    };
    let (auto, _) = ctx.styles.auto_scope_mut(scope);
    auto.register("table-row", "ro", None, None, None, inner)
}

fn register_cell_auto_style(
    tc_pr: Option<&OoxmlElement>,
    cell: &PlannedCell<'_>,
    conds: &[&TableStyleConditional],
    env: &TableEmitEnv<'_>,
    row_idx: usize,
    scope: ExportStyleScope,
    ctx: &mut StoryCtx<'_>,
) -> Result<String, IoError> {
    let theme = &ctx.styles.theme;
    let borders = resolve_cell_borders(tc_pr, cell, conds, env, row_idx, theme);
    let margins = resolve_cell_margins(tc_pr, conds, env);
    let bg_color = resolve_cell_bg(tc_pr, conds, env, theme);
    let v_align = resolve_cell_valign(tc_pr, conds);
    let text_dir = resolve_cell_text_direction(tc_pr, conds);

    let mut attrs = String::new();
    if let Some(bg) = bg_color
        && let Some(odf) = ooxml_color_to_odf(&bg)
    {
        let esc_bg = esc_attr(&odf, ctx.warnings)?;
        let _ = write!(attrs, r#" fo:background-color="{esc_bg}""#);
    }
    if let Some(va) = v_align {
        let _ = write!(attrs, r#" style:vertical-align="{va}""#);
    }
    if let Some((attr_name, attr_val)) = text_dir {
        let _ = write!(attrs, r#" {attr_name}="{attr_val}""#);
    }
    if let Some(b) = &borders.top {
        let _ = write!(attrs, r#" fo:border-top="{b}""#);
    }
    if let Some(b) = &borders.left {
        let _ = write!(attrs, r#" fo:border-left="{b}""#);
    }
    if let Some(b) = &borders.bottom {
        let _ = write!(attrs, r#" fo:border-bottom="{b}""#);
    }
    if let Some(b) = &borders.right {
        let _ = write!(attrs, r#" fo:border-right="{b}""#);
    }
    if let Some(p) = margins.top {
        let _ = write!(attrs, r#" fo:padding-top="{}""#, twips_to_odf_pt(p));
    }
    if let Some(p) = margins.left {
        let _ = write!(attrs, r#" fo:padding-left="{}""#, twips_to_odf_pt(p));
    }
    if let Some(p) = margins.bottom {
        let _ = write!(attrs, r#" fo:padding-bottom="{}""#, twips_to_odf_pt(p));
    }
    if let Some(p) = margins.right {
        let _ = write!(attrs, r#" fo:padding-right="{}""#, twips_to_odf_pt(p));
    }

    let _ = env.grid_cols.len();
    let inner = if attrs.is_empty() {
        String::new()
    } else {
        format!("<style:table-cell-properties{attrs}/>")
    };
    let (auto, _) = ctx.styles.auto_scope_mut(scope);
    auto.register("table-cell", "ce", None, None, None, inner)
}

fn collect_base_table_borders(
    tbl_pr: Option<&OoxmlElement>,
    style_chain: &[StyleDefinition],
    theme: &ThemeCatalog,
) -> ResolvedTableBox {
    let mut b = ResolvedTableBox::default();
    for def in style_chain {
        apply_border_writes(&mut b, &def.tbl_borders, theme);
        apply_border_writes(&mut b, &def.tc_borders, theme);
        if let Some(whole) = def
            .tbl_style_pr
            .iter()
            .find(|c| c.region == TableStyleRegion::WholeTable)
        {
            apply_border_writes(&mut b, &whole.tbl_borders, theme);
            apply_border_writes(&mut b, &whole.tc_borders, theme);
        }
    }
    if let Some(tb) = tbl_pr.and_then(|p| find_wml_child(p, "tblBorders")) {
        apply_border_elem(&mut b, tb, theme);
    }
    b
}

fn collect_base_margins(tbl_pr: Option<&OoxmlElement>) -> ResolvedCellMargins {
    let mut m = ResolvedCellMargins::default();
    if let Some(mar) = tbl_pr.and_then(|p| find_wml_child(p, "tblCellMar")) {
        apply_margin_elem(&mut m, mar);
    }
    m
}

fn active_conditionals_for_cell<'a>(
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

fn resolve_cell_borders(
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

fn format_table_border_write(w: &TableBorderWrite, theme: &ThemeCatalog) -> String {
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

fn apply_cond_border_writes(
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

fn resolve_cell_margins(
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

fn resolve_cell_bg(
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

fn is_explicit_clear_shd(attrs: &BTreeMap<String, String>) -> bool {
    let val = attrs.get("val").map(String::as_str);
    let fill = attrs.get("fill").map(String::as_str);
    (val == Some("clear") && fill == Some("auto")) || val == Some("nil")
}

fn resolve_cell_valign(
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

fn map_valign(val: &str) -> Option<&'static str> {
    match val {
        "top" => Some("top"),
        "center" => Some("middle"),
        "bottom" => Some("bottom"),
        _ => None,
    }
}

fn resolve_cell_text_direction(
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

fn map_text_direction(val: &str) -> Option<(&'static str, &'static str)> {
    match val {
        "tbRl" => Some(("style:writing-mode", "tb-rl")),
        "btLr" => Some(("loext:writing-mode", "bt-lr")),
        _ => None,
    }
}

fn apply_border_writes(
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

fn apply_border_elem(box_: &mut ResolvedTableBox, elem: &OoxmlElement, theme: &ThemeCatalog) {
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

fn apply_margin_elem(m: &mut ResolvedCellMargins, elem: &OoxmlElement) {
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
