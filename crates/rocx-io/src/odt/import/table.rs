use super::*;

pub(super) fn emit_table_block(
    ctx: &mut OdtImportContext<'_>,
    out: &mut String,
    state: &mut StoryStreamState,
    tbl_elem: &RawXmlElement,
    story: StoryKind,
    depth: usize,
) -> Result<(), IoError> {
    if depth >= MAX_ODT_NESTING_DEPTH {
        return Err(IoError::LimitExceeded(format!(
            "ODT table nesting depth exceeds {MAX_ODT_NESTING_DEPTH}"
        )));
    }
    let scope = story.style_scope();
    let tbl_style_name = odf_attr(tbl_elem, ODF_TABLE_NS, "style-name");
    let tbl_props = ctx.catalog.resolve_table(scope, tbl_style_name);

    if story == StoryKind::MainBody {
        if tbl_props.break_before_page == Some(true) && ctx.sections.section_has_content {
            out.push_str(r#"<w:p><w:r><w:br w:type="page"/></w:r></w:p>"#);
        }
        ctx.sections.section_has_content = true;
    }

    let mut raw_cols = Vec::new();
    collect_raw_table_cols(tbl_elem, &mut raw_cols);
    let mut raw_rows = Vec::new();
    collect_raw_table_rows(ctx, tbl_elem, scope, false, &mut raw_rows);

    let (cols, trimmed_extra_col_start) = expand_table_cols(ctx, &raw_cols, scope)?;
    let expanded_rows = expand_table_rows(ctx, &raw_rows, scope)?;
    let declared_col_cap = trimmed_extra_col_start.unwrap_or(cols.len());

    let mut row_cells: Vec<Vec<ParsedCellItem<'_>>> = Vec::with_capacity(expanded_rows.len());
    let mut max_active_cols = 0usize;
    for row_def in &expanded_rows {
        ctx.cancel.check()?;
        let cells = parse_row_cells(ctx, row_def.elem, scope, declared_col_cap)?;
        let row_span_cols = row_grid_span_sum(&cells);
        if row_span_cols > MAX_ODT_TABLE_COLS {
            return Err(IoError::LimitExceeded(format!(
                "ODT table column count {row_span_cols} exceeds MAX_ODT_TABLE_COLS ({MAX_ODT_TABLE_COLS})"
            )));
        }
        max_active_cols = max_active_cols.max(row_span_cols);
        row_cells.push(cells);
    }

    let final_col_count = compute_final_col_count(&cols, trimmed_extra_col_start, max_active_cols)?;
    let col_widths = resolve_grid_widths_twips(&cols, final_col_count, &tbl_props);

    let mut tbl_ctx = TableEmitCtx {
        ctx,
        out,
        state,
        col_widths: &col_widths,
        vmerges: BTreeMap::new(),
        story,
        depth,
    };
    write_table_xml(&mut tbl_ctx, &tbl_props, &expanded_rows, &row_cells)?;

    if story == StoryKind::MainBody && tbl_props.break_after_page == Some(true) {
        out.push_str(r#"<w:p><w:r><w:br w:type="page"/></w:r></w:p>"#);
    }
    Ok(())
}

pub(super) fn collect_raw_table_cols<'a>(
    container: &'a RawXmlElement,
    out: &mut Vec<&'a RawXmlElement>,
) {
    for child in element_children(container) {
        if child.namespace.as_str() != ODF_TABLE_NS {
            continue;
        }
        match child.local_name.as_ref() {
            "table-column" => out.push(child),
            "table-columns" | "table-header-columns" => collect_raw_table_cols(child, out),
            _ => {}
        }
    }
}

pub(super) fn collect_raw_table_rows<'a>(
    ctx: &OdtImportContext<'_>,
    container: &'a RawXmlElement,
    scope: OdtStyleScope,
    in_header: bool,
    out: &mut Vec<ParsedRowDef<'a>>,
) {
    for child in element_children(container) {
        if child.namespace.as_str() != ODF_TABLE_NS {
            continue;
        }
        match child.local_name.as_ref() {
            "table-row" => {
                let style_name = odf_attr(child, ODF_TABLE_NS, "style-name");
                let props = ctx.catalog.resolve_table_row(scope, style_name);
                let repeat = parse_repeat_attr(child, "number-rows-repeated");
                out.push(ParsedRowDef {
                    elem: child,
                    is_header: in_header,
                    props,
                    repeat,
                });
            }
            "table-header-rows" => collect_raw_table_rows(ctx, child, scope, true, out),
            "table-rows" | "table-row-group" => {
                collect_raw_table_rows(ctx, child, scope, in_header, out);
            }
            _ => {}
        }
    }
}

pub(super) fn parse_repeat_attr(elem: &RawXmlElement, local: &str) -> usize {
    odf_attr(elem, ODF_TABLE_NS, local)
        .and_then(|v| v.trim().parse::<usize>().ok())
        .unwrap_or(1)
        .max(1)
}

pub(super) fn expand_table_cols(
    ctx: &mut OdtImportContext<'_>,
    raw_cols: &[&RawXmlElement],
    scope: OdtStyleScope,
) -> Result<(Vec<ParsedColDef>, Option<usize>), IoError> {
    let mut cols = Vec::new();
    let mut trimmed_extra_start = None;
    let last_idx = raw_cols.len().saturating_sub(1);

    for (idx, col_el) in raw_cols.iter().enumerate() {
        let repeat = parse_repeat_attr(col_el, "number-columns-repeated");
        let style_name = odf_attr(col_el, ODF_TABLE_NS, "style-name");
        let def_cell_style = odf_attr(col_el, ODF_TABLE_NS, "default-cell-style-name");
        let props = ctx.catalog.resolve_table_col(scope, style_name);
        let def_cell = ctx.catalog.resolve_table_cell(scope, def_cell_style);

        let is_trailing_empty = idx == last_idx && !def_cell.has_visible_borders_or_shading();
        let remaining_cap = MAX_ODT_TABLE_COLS.saturating_sub(cols.len());

        if repeat > MAX_ODT_REPEAT_COUNT || repeat > remaining_cap {
            if is_trailing_empty {
                if trimmed_extra_start.is_none() {
                    trimmed_extra_start = Some(cols.len());
                }
                let keep = remaining_cap.min(MAX_ODT_REPEAT_COUNT);
                for _ in 0..keep {
                    cols.push(ParsedColDef {
                        props: props.clone(),
                    });
                }
                ctx.warn(
                    ImportWarningKind::Truncated,
                    None,
                    format!("trimmed trailing empty repeated table columns (repeat={repeat})"),
                );
                continue;
            }
            return Err(IoError::LimitExceeded(format!(
                "ODT table column repeat count {repeat} exceeds limits"
            )));
        }
        for _ in 0..repeat {
            cols.push(ParsedColDef {
                props: props.clone(),
            });
        }
    }
    Ok((cols, trimmed_extra_start))
}

pub(super) fn expand_table_rows<'a>(
    ctx: &mut OdtImportContext<'_>,
    raw_rows: &[ParsedRowDef<'a>],
    scope: OdtStyleScope,
) -> Result<Vec<ParsedRowDef<'a>>, IoError> {
    let mut out = Vec::new();
    let last_idx = raw_rows.len().saturating_sub(1);

    for (idx, row_def) in raw_rows.iter().enumerate() {
        ctx.cancel.check()?;
        let repeat = row_def.repeat;
        let trailing_empty = idx == last_idx && is_table_row_empty(ctx, row_def, scope);
        let remaining_cap = MAX_ODT_TABLE_ROWS.saturating_sub(out.len());

        if trailing_empty && (repeat >= MAX_ODT_REPEAT_COUNT || repeat > remaining_cap) {
            let keep = usize::from(out.is_empty());
            for _ in 0..keep {
                out.push(ParsedRowDef {
                    repeat: 1,
                    ..row_def.clone()
                });
            }
            ctx.warn(
                ImportWarningKind::Truncated,
                None,
                format!("trimmed trailing empty repeated table rows (repeat={repeat})"),
            );
            continue;
        }
        if repeat > MAX_ODT_REPEAT_COUNT || repeat > remaining_cap {
            return Err(IoError::LimitExceeded(format!(
                "ODT table row repeat count {repeat} exceeds limits"
            )));
        }

        for _ in 0..repeat {
            out.push(ParsedRowDef {
                repeat: 1,
                ..row_def.clone()
            });
        }
    }
    Ok(out)
}

pub(super) fn is_table_row_empty(
    ctx: &OdtImportContext<'_>,
    row: &ParsedRowDef<'_>,
    scope: OdtStyleScope,
) -> bool {
    if row.is_header || row.props.has_visible_shading() {
        return false;
    }
    for cell in element_children(row.elem) {
        if cell.namespace.as_str() != ODF_TABLE_NS {
            continue;
        }
        let local = cell.local_name.as_ref();
        if local != "table-cell" && local != "covered-table-cell" {
            continue;
        }
        let style_name = odf_attr(cell, ODF_TABLE_NS, "style-name");
        let props = ctx.catalog.resolve_table_cell(scope, style_name);
        if !is_table_cell_empty(cell, &props) {
            return false;
        }
    }
    true
}

pub(super) fn is_table_cell_empty(cell: &RawXmlElement, props: &OdtTableCellProps) -> bool {
    if props.has_visible_borders_or_shading() {
        return false;
    }
    if odf_attr(cell, ODF_TABLE_NS, "number-columns-spanned")
        .and_then(|v| v.trim().parse::<usize>().ok())
        .is_some_and(|n| n > 1)
    {
        return false;
    }
    if odf_attr(cell, ODF_TABLE_NS, "number-rows-spanned")
        .and_then(|v| v.trim().parse::<usize>().ok())
        .is_some_and(|n| n > 1)
    {
        return false;
    }
    for node in &cell.children {
        match node {
            RawXmlNode::Text(t) if !t.trim().is_empty() => return false,
            RawXmlNode::Text(_) => {}
            RawXmlNode::Element(el) => {
                if el.namespace.as_str() == ODF_TEXT_NS
                    && el.local_name.as_ref() == "p"
                    && el.attributes.is_empty()
                    && is_empty_plain_paragraph(el)
                {
                    continue;
                }
                return false;
            }
        }
    }
    true
}

pub(super) fn is_empty_plain_paragraph(p: &RawXmlElement) -> bool {
    p.children
        .iter()
        .all(|n| matches!(n, RawXmlNode::Text(t) if t.trim().is_empty()))
}

pub(super) fn compute_cell_col_need(
    covered: bool,
    repeat: usize,
    span_cols: usize,
    skip_covered: usize,
) -> (usize, usize) {
    if covered {
        (
            repeat.saturating_sub(skip_covered),
            skip_covered.saturating_sub(repeat),
        )
    } else {
        (
            repeat.saturating_mul(span_cols),
            skip_covered.saturating_add(repeat.saturating_mul(span_cols.saturating_sub(1))),
        )
    }
}

pub(super) fn parse_row_cells<'a>(
    ctx: &mut OdtImportContext<'_>,
    row_el: &'a RawXmlElement,
    scope: OdtStyleScope,
    declared_col_count: usize,
) -> Result<Vec<ParsedCellItem<'a>>, IoError> {
    let raw_cells: Vec<&RawXmlElement> = element_children(row_el)
        .filter(|e| {
            e.namespace.as_str() == ODF_TABLE_NS
                && matches!(e.local_name.as_ref(), "table-cell" | "covered-table-cell")
        })
        .collect();

    let mut trailing_empty = vec![false; raw_cells.len()];
    let mut all_after_empty = true;
    for (idx, cell) in raw_cells.iter().enumerate().rev() {
        let style_name = odf_attr(cell, ODF_TABLE_NS, "style-name");
        let props = ctx.catalog.resolve_table_cell(scope, style_name);
        let empty = is_table_cell_empty(cell, &props);
        all_after_empty &= empty;
        trailing_empty[idx] = all_after_empty;
    }

    let mut acc = RowCellAcc {
        out: Vec::with_capacity(raw_cells.len()),
        active_cols: 0,
        skip_covered: 0,
        declared_col_count,
    };
    for (idx, cell) in raw_cells.iter().enumerate() {
        let covered = cell.local_name.as_ref() == "covered-table-cell";
        let repeat = parse_repeat_attr(cell, "number-columns-repeated");
        let span_cols = if covered {
            1
        } else {
            odf_attr(cell, ODF_TABLE_NS, "number-columns-spanned")
                .and_then(|v| v.trim().parse::<usize>().ok())
                .unwrap_or(1)
                .max(1)
        };
        let span_rows = odf_attr(cell, ODF_TABLE_NS, "number-rows-spanned")
            .and_then(|v| v.trim().parse::<usize>().ok())
            .unwrap_or(1)
            .max(1);
        let style_name = odf_attr(cell, ODF_TABLE_NS, "style-name");
        let props = ctx.catalog.resolve_table_cell(scope, style_name);
        let item = ParsedCellItem {
            elem: cell,
            covered,
            repeat,
            span_cols,
            span_rows,
            props,
        };
        acc.push_or_trim(ctx, item, trailing_empty[idx])?;
    }
    Ok(acc.out)
}

pub(super) fn row_grid_span_sum(cells: &[ParsedCellItem<'_>]) -> usize {
    let mut sum = 0usize;
    let mut skip_covered = 0usize;
    for c in cells {
        if c.covered {
            let unskipped = c.repeat.saturating_sub(skip_covered);
            skip_covered = skip_covered.saturating_sub(c.repeat);
            sum = sum.saturating_add(unskipped);
        } else {
            for _ in 0..c.repeat {
                sum = sum.saturating_add(c.span_cols);
                skip_covered = skip_covered.saturating_add(c.span_cols.saturating_sub(1));
            }
        }
    }
    sum
}

pub(super) fn compute_final_col_count(
    cols: &[ParsedColDef],
    trimmed_extra_start: Option<usize>,
    max_active_cols: usize,
) -> Result<usize, IoError> {
    let effective_cols = match trimmed_extra_start {
        Some(base) => cols.len().min(max_active_cols.max(base)),
        None => cols.len().max(max_active_cols),
    };
    let final_count = effective_cols.max(1);
    if final_count > MAX_ODT_TABLE_COLS {
        return Err(IoError::LimitExceeded(format!(
            "ODT table column count {final_count} exceeds MAX_ODT_TABLE_COLS ({MAX_ODT_TABLE_COLS})"
        )));
    }
    Ok(final_count)
}

pub(super) fn resolve_grid_widths_twips(
    cols: &[ParsedColDef],
    col_count: usize,
    tbl_props: &OdtTableProps,
) -> Vec<i32> {
    let total_target = tbl_props
        .width_twips
        .filter(|&w| w > 0)
        .unwrap_or(DEFAULT_PAGE_CONTENT_WIDTH_TWIPS);
    let mut widths = vec![0i32; col_count];
    let mut remaining_twips = total_target;
    let mut unspecified_weights = Vec::new();
    let mut total_weight = 0.0_f64;

    for (idx, slot) in widths.iter_mut().enumerate() {
        let props = cols.get(idx).map(|c| &c.props);
        if let Some(w) = props.and_then(|p| p.width_twips).filter(|&w| w > 0) {
            *slot = w;
            remaining_twips = remaining_twips.saturating_sub(w);
        } else {
            let weight = props
                .and_then(|p| p.rel_width)
                .filter(|w| w.is_finite() && *w > 0.0)
                .unwrap_or(1.0);
            total_weight += weight;
            unspecified_weights.push((idx, weight));
        }
    }

    if !unspecified_weights.is_empty() {
        let pool = remaining_twips.max((unspecified_weights.len() as i32) * 360);
        for (idx, weight) in unspecified_weights {
            let share = ((f64::from(pool)) * (weight / total_weight.max(1.0))).round() as i32;
            widths[idx] = share.max(60);
        }
    }
    widths
}

pub(super) fn write_table_xml(
    tbl: &mut TableEmitCtx<'_, '_>,
    tbl_props: &OdtTableProps,
    rows: &[ParsedRowDef<'_>],
    row_cells: &[Vec<ParsedCellItem<'_>>],
) -> Result<(), IoError> {
    tbl.out.push_str("<w:tbl><w:tblPr>");
    write_tbl_pr_inner_xml(tbl.out, tbl_props)?;
    tbl.out.push_str("</w:tblPr><w:tblGrid>");
    for &w in tbl.col_widths {
        let _ = write!(tbl.out, r#"<w:gridCol w:w="{w}"/>"#);
    }
    tbl.out.push_str("</w:tblGrid>");

    if rows.is_empty() {
        tbl.out.push_str("<w:tr>");
        for &w in tbl.col_widths {
            let _ = write!(
                tbl.out,
                r#"<w:tc><w:tcPr><w:tcW w:w="{w}" w:type="dxa"/></w:tcPr><w:p/></w:tc>"#
            );
        }
        tbl.out.push_str("</w:tr></w:tbl>");
        return Ok(());
    }

    for (row_def, cells) in rows.iter().zip(row_cells.iter()) {
        write_table_row_xml(tbl, row_def, cells)?;
    }
    tbl.out.push_str("</w:tbl>");
    Ok(())
}

pub(super) fn write_table_row_xml(
    tbl: &mut TableEmitCtx<'_, '_>,
    row_def: &ParsedRowDef<'_>,
    cells: &[ParsedCellItem<'_>],
) -> Result<(), IoError> {
    tbl.out.push_str("<w:tr>");
    write_tr_pr_xml(tbl.out, row_def)?;
    let row_shading = row_def
        .props
        .has_visible_shading()
        .then_some(row_def.props.shading_hex.as_deref())
        .flatten();

    let mut col_idx = 0usize;
    let mut skip_covered = 0usize;

    for cell in cells {
        for _ in 0..cell.repeat {
            if cell.covered {
                if skip_covered > 0 {
                    skip_covered -= 1;
                    continue;
                }
                let eff_props = with_row_shading(&cell.props, row_shading);
                col_idx = emit_covered_cell_or_pad(tbl, col_idx, &mut skip_covered, &eff_props)?;
            } else {
                col_idx = emit_open_table_cell(tbl, cell, col_idx, &mut skip_covered, row_shading)?;
            }
        }
    }

    let empty_props = with_row_shading(&OdtTableCellProps::default(), row_shading);
    while col_idx < tbl.col_widths.len() {
        let mut dummy_skip = 0usize;
        col_idx = emit_covered_cell_or_pad(tbl, col_idx, &mut dummy_skip, &empty_props)?;
    }

    tbl.out.push_str("</w:tr>");
    Ok(())
}

pub(super) fn with_row_shading(
    props: &OdtTableCellProps,
    row_shading: Option<&str>,
) -> OdtTableCellProps {
    if props.shading_hex.is_some() || row_shading.is_none() {
        return props.clone();
    }
    let mut out = props.clone();
    out.shading_hex = row_shading.map(str::to_owned);
    out
}

pub(super) fn write_tr_pr_xml(out: &mut String, row_def: &ParsedRowDef<'_>) -> Result<(), IoError> {
    if row_def.props.cant_split.is_none()
        && row_def.props.height_twips.is_none()
        && !row_def.is_header
    {
        return Ok(());
    }
    out.push_str("<w:trPr>");
    match row_def.props.cant_split {
        Some(true) => out.push_str("<w:cantSplit/>"),
        Some(false) => out.push_str(r#"<w:cantSplit w:val="0"/>"#),
        None => {}
    }
    if let Some(h) = row_def.props.height_twips {
        let rule = if row_def.props.height_is_exact {
            "exact"
        } else {
            "atLeast"
        };
        let clamped = h.max(0);
        let _ = write!(out, r#"<w:trHeight w:val="{clamped}" w:hRule="{rule}"/>"#);
    }
    if row_def.is_header {
        out.push_str("<w:tblHeader/>");
    }
    out.push_str("</w:trPr>");
    Ok(())
}

pub(super) fn emit_covered_cell_or_pad(
    tbl: &mut TableEmitCtx<'_, '_>,
    col_idx: usize,
    skip_covered: &mut usize,
    fallback_props: &OdtTableCellProps,
) -> Result<usize, IoError> {
    if let Some((rem, span, anchor_props)) = tbl.vmerges.get_mut(&col_idx) {
        let span_val = *span;
        let props_clone = anchor_props.clone();
        *rem = rem.saturating_sub(1);
        if *rem == 0 {
            tbl.vmerges.remove(&col_idx);
        }
        *skip_covered = skip_covered.saturating_add(span_val.saturating_sub(1));
        let w = span_width(tbl.col_widths, col_idx, span_val);
        emit_tc_shell(
            tbl.out,
            w,
            span_val,
            Some("continue"),
            &props_clone,
            "<w:p/>",
        )?;
        return Ok(col_idx + span_val);
    }
    let w = span_width(tbl.col_widths, col_idx, 1);
    emit_tc_shell(tbl.out, w, 1, None, fallback_props, "<w:p/>")?;
    Ok(col_idx + 1)
}

pub(super) fn emit_open_table_cell(
    tbl: &mut TableEmitCtx<'_, '_>,
    cell: &ParsedCellItem<'_>,
    col_idx: usize,
    skip_covered: &mut usize,
    row_shading: Option<&str>,
) -> Result<usize, IoError> {
    let eff_props = with_row_shading(&cell.props, row_shading);
    let span = cell.span_cols.min(MAX_ODT_TABLE_COLS);
    for c in col_idx..col_idx.saturating_add(span) {
        tbl.vmerges.remove(&c);
    }
    let v_mode = if cell.span_rows > 1 {
        tbl.vmerges
            .insert(col_idx, (cell.span_rows - 1, span, eff_props.clone()));
        Some("restart")
    } else {
        None
    };
    *skip_covered = skip_covered.saturating_add(span.saturating_sub(1));

    let mut cell_body = String::new();
    emit_block_children(
        tbl.ctx,
        &mut cell_body,
        tbl.state,
        cell.elem,
        tbl.story,
        tbl.depth + 1,
    )?;
    if cell_body.is_empty() || cell_body.ends_with("</w:tbl>") {
        cell_body.push_str("<w:p/>");
    }

    let w = span_width(tbl.col_widths, col_idx, span);
    emit_tc_shell(tbl.out, w, span, v_mode, &eff_props, &cell_body)?;
    Ok(col_idx + span)
}

pub(super) fn span_width(col_widths: &[i32], start: usize, span: usize) -> i32 {
    let end = start.saturating_add(span).min(col_widths.len());
    col_widths
        .get(start..end)
        .map_or(1440, |s| s.iter().copied().sum::<i32>().max(60))
}

pub(super) fn emit_tc_shell(
    out: &mut String,
    width_twips: i32,
    grid_span: usize,
    v_merge: Option<&str>,
    props: &OdtTableCellProps,
    body_xml: &str,
) -> Result<(), IoError> {
    out.push_str("<w:tc><w:tcPr>");
    let _ = write!(out, r#"<w:tcW w:w="{width_twips}" w:type="dxa"/>"#);
    if grid_span > 1 {
        let _ = write!(out, r#"<w:gridSpan w:val="{grid_span}"/>"#);
    }
    match v_merge {
        Some("restart") => out.push_str(r#"<w:vMerge w:val="restart"/>"#),
        Some(_) => out.push_str("<w:vMerge/>"),
        None => {}
    }
    write_borders_xml(out, "tcBorders", &props.borders)?;
    if let Some(fill) = props.shading_hex.as_deref()
        && is_valid_xml_text(fill)
    {
        if fill == "nil" {
            out.push_str(r#"<w:shd w:val="clear" w:color="auto" w:fill="auto"/>"#);
        } else {
            let esc = escape_xml_attr(fill).map_err(map_store_error)?;
            let _ = write!(
                out,
                r#"<w:shd w:val="clear" w:color="auto" w:fill="{esc}"/>"#
            );
        }
    }
    write_tc_margins(out, props);
    if let Some(td) = props.text_direction {
        let _ = write!(out, r#"<w:textDirection w:val="{td}"/>"#);
    }
    if let Some(va) = props.v_align {
        let _ = write!(out, r#"<w:vAlign w:val="{va}"/>"#);
    }
    let _ = write!(out, "</w:tcPr>{body_xml}</w:tc>");
    Ok(())
}

pub(super) fn write_tc_margins(out: &mut String, props: &OdtTableCellProps) {
    if props.pad_top_twips.is_none()
        && props.pad_left_twips.is_none()
        && props.pad_bottom_twips.is_none()
        && props.pad_right_twips.is_none()
    {
        return;
    }
    out.push_str("<w:tcMar>");
    for (edge, opt) in [
        ("top", props.pad_top_twips),
        ("left", props.pad_left_twips),
        ("bottom", props.pad_bottom_twips),
        ("right", props.pad_right_twips),
    ] {
        if let Some(v) = opt {
            let _ = write!(out, r#"<w:{edge} w:w="{}" w:type="dxa"/>"#, v.max(0));
        }
    }
    out.push_str("</w:tcMar>");
}
