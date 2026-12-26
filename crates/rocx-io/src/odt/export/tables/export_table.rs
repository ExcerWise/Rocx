use super::*;

const MAX_ODT_EXPORT_COLS: usize = 1_024;

fn check_odt_export_cols(cols: usize) -> Result<usize, IoError> {
    if cols > MAX_ODT_EXPORT_COLS {
        return Err(IoError::LimitExceeded(format!(
            "ODT export table column count {cols} exceeds maximum {MAX_ODT_EXPORT_COLS}"
        )));
    }
    Ok(cols)
}

/// Exports `<w:tbl>` into `out` as `<table:table>`.
pub(in super::super) fn export_table(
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
    check_odt_export_cols(grid_cols.len())?;
    let mut planned = plan_rows(&rows_raw, grid_cols.len(), &mce)?;
    let max_cols = planned
        .iter()
        .map(|r| {
            r.cells
                .last()
                .map_or(r.grid_before, |c| c.col_start.saturating_add(c.grid_span))
                .saturating_add(r.grid_after)
        })
        .max()
        .unwrap_or(0);
    check_odt_export_cols(max_cols)?;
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

pub(super) fn emit_planned_rows(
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

pub(super) fn emit_single_row(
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

pub(super) fn emit_single_cell(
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

pub(super) fn build_cell_text_overrides(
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

pub(super) fn parse_grid_cols(tbl: &OoxmlElement) -> Vec<i32> {
    let Some(grid) = find_wml_child(tbl, "tblGrid") else {
        return Vec::new();
    };
    child_elements(grid)
        .filter(|e| e.is_wml("gridCol"))
        .map(|col| parse_wml_i32(col, "w").unwrap_or(1440).max(1))
        .collect()
}

pub(super) fn collect_logical_table_children<'a>(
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

pub(super) fn plan_rows<'a>(
    rows: &[(&'a OoxmlElement, MceScope)],
    grid_len: usize,
    mce: &MceContext,
) -> Result<Vec<PlannedRow<'a>>, IoError> {
    check_odt_export_cols(grid_len)?;
    let mut planned: Vec<PlannedRow<'a>> = Vec::with_capacity(rows.len());
    let mut active_vmerge: Vec<Option<(usize, usize)>> = vec![None; grid_len.max(1)];

    for (r_idx, (tr_elem, tr_scope)) in rows.iter().enumerate() {
        let tr_pr = find_wml_child(tr_elem, "trPr");
        let is_header = tr_pr
            .and_then(|p| find_wml_child(p, "tblHeader"))
            .is_some_and(wml_on_off);
        let grid_before = check_odt_export_cols(
            tr_pr
                .and_then(|p| find_wml_child(p, "gridBefore"))
                .and_then(|e| parse_wml_u32(e, "val"))
                .unwrap_or(0) as usize,
        )?;
        let grid_after = check_odt_export_cols(
            tr_pr
                .and_then(|p| find_wml_child(p, "gridAfter"))
                .and_then(|e| parse_wml_u32(e, "val"))
                .unwrap_or(0) as usize,
        )?;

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
            let col_end = check_odt_export_cols(col.saturating_add(grid_span))?;

            if active_vmerge.len() < col_end {
                active_vmerge.resize(col_end, None);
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
                    for slot in &mut active_vmerge[col..col_end] {
                        *slot = Some((r_idx, cell_idx));
                    }
                }
                VMergeKind::None => {
                    for slot in &mut active_vmerge[col..col_end] {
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
            col = col_end;
        }
        check_odt_export_cols(col.saturating_add(grid_after))?;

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

    Ok(planned)
}

pub(super) fn parse_vmerge(tc_pr: Option<&OoxmlElement>) -> VMergeKind {
    let Some(vm) = tc_pr.and_then(|p| find_wml_child(p, "vMerge")) else {
        return VMergeKind::None;
    };
    if vm.wml_attr("val") == Some("restart") {
        VMergeKind::Restart
    } else {
        VMergeKind::Continue
    }
}

pub(super) fn resolve_table_style_chain(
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

pub(super) fn builtin_table_grid_style() -> StyleDefinition {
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

pub(super) fn register_table_auto_style(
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

pub(super) fn map_tbl_jc(val: &str) -> &'static str {
    match val {
        "center" => "center",
        "right" | "end" => "right",
        "left" | "start" => "left",
        _ => "margins",
    }
}

pub(super) fn register_col_auto_styles(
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

pub(super) fn register_row_auto_style(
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

pub(super) fn register_cell_auto_style(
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

pub(super) fn collect_base_table_borders(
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

pub(super) fn collect_base_margins(tbl_pr: Option<&OoxmlElement>) -> ResolvedCellMargins {
    let mut m = ResolvedCellMargins::default();
    if let Some(mar) = tbl_pr.and_then(|p| find_wml_child(p, "tblCellMar")) {
        apply_margin_elem(&mut m, mar);
    }
    m
}
