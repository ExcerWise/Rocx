use super::*;

pub(super) fn collect_table_rows_at_depth<'a>(
    paras: &[&'a DocParagraph],
    depth: u32,
) -> Vec<DocTableRow<'a>> {
    let mut rows = Vec::new();
    let mut cur_row: Vec<Vec<&'a DocParagraph>> = Vec::new();
    let mut cur_cell: Vec<&'a DocParagraph> = Vec::new();
    let mut last_edges: Vec<i32> = Vec::new();

    for &p in paras {
        if para_table_depth(p) > depth {
            cur_cell.push(p);
            continue;
        }
        let is_row_end = if depth <= 1 {
            p.para_props.is_ttp
        } else {
            p.para_props.is_inner_ttp
        };
        let is_cell_end = if depth <= 1 {
            p.ends_cell
        } else {
            p.para_props.is_inner_table_cell
        };
        if is_row_end {
            if !cur_cell.is_empty() {
                cur_row.push(std::mem::take(&mut cur_cell));
            }
            let row_edges = if !p.para_props.table_col_edges_twips.is_empty() {
                last_edges = p.para_props.table_col_edges_twips.clone();
                last_edges.clone()
            } else {
                last_edges.clone()
            };
            if !cur_row.is_empty() && rows.len() < MAX_DOC_TABLE_ROWS {
                rows.push(DocTableRow {
                    cells: std::mem::take(&mut cur_row),
                    edges: row_edges,
                    row_height_twips: p.para_props.table_row_height_twips,
                    cant_split: p.para_props.table_cant_split,
                    is_header: p.para_props.table_header,
                    autofit: p.para_props.table_autofit,
                    bidi_visual: p.para_props.table_bidi,
                    dxa_gap_half: p.para_props.table_dxa_gap_half,
                    table_cell_margins: p.para_props.table_cell_margins,
                    jc: p.para_props.table_jc,
                    table_float: p.para_props.table_float,
                    cell_props: p.para_props.table_cell_props.clone(),
                });
            }
        } else {
            cur_cell.push(p);
            if is_cell_end && cur_row.len() < MAX_DOC_TABLE_COLS {
                cur_row.push(std::mem::take(&mut cur_cell));
            }
        }
    }
    if !cur_cell.is_empty() {
        cur_row.push(cur_cell);
    }
    if !cur_row.is_empty() && rows.len() < MAX_DOC_TABLE_ROWS {
        rows.push(DocTableRow {
            cells: cur_row,
            edges: last_edges,
            row_height_twips: None,
            cant_split: false,
            is_header: false,
            autofit: false,
            bidi_visual: false,
            dxa_gap_half: None,
            table_cell_margins: crate::doc::sprm::DocCellMargins::default(),
            jc: None,
            table_float: crate::doc::sprm::DocTableFloatProps::default(),
            cell_props: Vec::new(),
        });
    }
    rows
}

pub(super) fn build_unified_grid_edges(rows: &[DocTableRow<'_>]) -> Vec<i32> {
    let mut raw: Vec<i32> = Vec::new();
    for row in rows {
        if row.edges.len() >= 2 {
            raw.extend_from_slice(&row.edges);
        }
    }
    if raw.len() >= 2 {
        raw.sort_unstable();
        let mut merged: Vec<i32> = Vec::with_capacity(MAX_DOC_TABLE_COLS + 1);
        for e in raw {
            if merged.last().is_none_or(|&prev| e - prev > 20) {
                if merged.len() > MAX_DOC_TABLE_COLS {
                    if let Some(last) = merged.last_mut() {
                        *last = (*last).max(e);
                    }
                    break;
                }
                merged.push(e);
            }
        }
        if merged.len() >= 2 {
            return merged;
        }
    }
    let max_cols = rows
        .iter()
        .map(|r| r.cells.len())
        .max()
        .unwrap_or(1)
        .clamp(1, MAX_DOC_TABLE_COLS);
    (0..=max_cols as i32).map(|c| c * 2400).collect()
}

pub(super) fn nearest_grid_edge_idx(grid_edges: &[i32], x: i32) -> usize {
    let mut best_idx = 0usize;
    let mut best_dist = i64::MAX;
    for (idx, &edge) in grid_edges.iter().enumerate() {
        let dist = (i64::from(edge) - i64::from(x)).abs();
        if dist < best_dist {
            best_dist = dist;
            best_idx = idx;
        }
    }
    best_idx
}

pub(super) fn doc_table_jc_name(jc: Option<u8>) -> Option<&'static str> {
    match jc {
        Some(1) => Some("center"),
        Some(2) => Some("right"),
        _ => None,
    }
}

pub(super) fn write_tr_pr_xml(row: &DocTableRow<'_>, grid_before: usize, out: &mut String) {
    let has_height = row.row_height_twips.is_some_and(|h| h != 0);
    let jc_val = doc_table_jc_name(row.jc);
    if grid_before == 0 && !row.cant_split && !has_height && !row.is_header && jc_val.is_none() {
        return;
    }
    out.push_str("<w:trPr>");
    if grid_before > 0 {
        let _ = write!(out, r#"<w:gridBefore w:val="{grid_before}"/>"#);
    }
    if row.cant_split {
        out.push_str("<w:cantSplit/>");
    }
    if let Some(h) = row.row_height_twips
        && h != 0
    {
        let abs_h = i32::from(h).unsigned_abs();
        let rule = if h < 0 { "exact" } else { "atLeast" };
        let _ = write!(out, r#"<w:trHeight w:val="{abs_h}" w:hRule="{rule}"/>"#);
    }
    if row.is_header {
        out.push_str("<w:tblHeader/>");
    }
    if let Some(jc) = jc_val {
        let _ = write!(out, r#"<w:jc w:val="{jc}"/>"#);
    }
    out.push_str("</w:trPr>");
}

pub(super) fn emit_table_row(
    row: &DocTableRow<'_>,
    grid_edges: &[i32],
    ctx: &TableRenderCtx<'_>,
    out: &mut String,
    warnings: &mut WarningCollector,
) -> Result<(), IoError> {
    let grid_cols = grid_edges.len() - 1;
    let has_row_edges = row.edges.len() > row.cells.len() && !row.cells.is_empty();
    let grid_before = if has_row_edges {
        nearest_grid_edge_idx(grid_edges, row.edges[0]).min(grid_cols - 1)
    } else {
        0
    };
    out.push_str("<w:tr>");
    write_tr_pr_xml(row, grid_before, out);
    if has_row_edges {
        let mut grid_cursor = 0usize;
        for (c, cell_paras) in row.cells.iter().enumerate() {
            if grid_cursor >= grid_cols {
                break;
            }
            let x0 = row.edges[c];
            let x1 = row.edges[c + 1];
            let g0 = nearest_grid_edge_idx(grid_edges, x0).clamp(grid_cursor, grid_cols - 1);
            let g1 = nearest_grid_edge_idx(grid_edges, x1).clamp(g0 + 1, grid_cols);
            let span = (g1 - g0).max(1);
            let w = (x1 - x0).max(180);
            let cprops = row.cell_props.get(c).copied().unwrap_or_default();
            emit_table_cell(cell_paras, (w, span, cprops), ctx, out, warnings)?;
            grid_cursor = g1;
        }
    } else if row.cells.len() == 1 {
        let total_w = (grid_edges[grid_cols] - grid_edges[0]).max(180);
        let cprops = row.cell_props.first().copied().unwrap_or_default();
        emit_table_cell(
            &row.cells[0],
            (total_w, grid_cols, cprops),
            ctx,
            out,
            warnings,
        )?;
    } else {
        let mut col_idx = 0usize;
        for (c, cell_paras) in row.cells.iter().enumerate() {
            if col_idx >= grid_cols {
                break;
            }
            let span = if c + 1 == row.cells.len() {
                grid_cols - col_idx
            } else {
                1
            };
            let w = (grid_edges[col_idx + span] - grid_edges[col_idx]).max(180);
            let cprops = row.cell_props.get(c).copied().unwrap_or_default();
            emit_table_cell(cell_paras, (w, span, cprops), ctx, out, warnings)?;
            col_idx += span;
        }
    }
    out.push_str("</w:tr>");
    Ok(())
}

pub(super) fn write_cell_margins_xml(
    tag: &str,
    margins: crate::doc::sprm::DocCellMargins,
    out: &mut String,
) {
    if margins.is_empty() {
        return;
    }
    let _ = write!(out, "<w:{tag}>");
    for (side, val) in [
        ("top", margins.top),
        ("left", margins.left),
        ("bottom", margins.bottom),
        ("right", margins.right),
    ] {
        if let Some(w) = val {
            let _ = write!(out, r#"<w:{side} w:w="{w}" w:type="dxa"/>"#);
        }
    }
    let _ = write!(out, "</w:{tag}>");
}

pub(super) fn emit_table_cell(
    cell_paras: &[&DocParagraph],
    cell_layout: (i32, usize, crate::doc::sprm::DocTableCellProps),
    ctx: &TableRenderCtx<'_>,
    out: &mut String,
    warnings: &mut WarningCollector,
) -> Result<(), IoError> {
    let (width_twips, grid_span, cell_props) = cell_layout;
    let _ = write!(
        out,
        r#"<w:tc><w:tcPr><w:tcW w:w="{width_twips}" w:type="dxa"/>"#
    );
    if grid_span > 1 {
        let _ = write!(out, r#"<w:gridSpan w:val="{grid_span}"/>"#);
    }
    match cell_props.vmerge {
        Some(true) => out.push_str(r#"<w:vMerge w:val="restart"/>"#),
        Some(false) => out.push_str("<w:vMerge/>"),
        None => {}
    }
    write_cell_margins_xml("tcMar", cell_props.margins, out);
    match cell_props.valign {
        Some(1) => out.push_str(r#"<w:vAlign w:val="center"/>"#),
        Some(2) => out.push_str(r#"<w:vAlign w:val="bottom"/>"#),
        _ => {}
    }
    out.push_str("</w:tcPr>");
    let mut ends_with_para = false;
    let mut idx = 0usize;
    while idx < cell_paras.len() {
        if ctx.depth < MAX_DOC_NESTED_TABLE_DEPTH && para_table_depth(cell_paras[idx]) > ctx.depth {
            let start = idx;
            let mut nested_depth = para_table_depth(cell_paras[idx]);
            idx += 1;
            while idx < cell_paras.len() && para_table_depth(cell_paras[idx]) > ctx.depth {
                nested_depth = nested_depth.min(para_table_depth(cell_paras[idx]));
                idx += 1;
            }
            let nested_ctx = TableRenderCtx {
                style_ids: ctx.style_ids,
                fmt: ctx.fmt,
                depth: nested_depth.min(MAX_DOC_NESTED_TABLE_DEPTH),
            };
            let before_len = out.len();
            render_table_group_at_depth(&cell_paras[start..idx], &nested_ctx, out, warnings)?;
            if out.len() > before_len {
                ends_with_para = false;
            }
        } else {
            render_paragraph(cell_paras[idx], ctx.style_ids, ctx.fmt, None, out, warnings)?;
            ends_with_para = true;
            idx += 1;
        }
    }
    if !ends_with_para {
        out.push_str("<w:p/>");
    }
    out.push_str("</w:tc>");
    Ok(())
}

pub(super) fn write_tblp_pr_xml(fp: crate::doc::sprm::DocTableFloatProps, out: &mut String) {
    if !fp.is_floating() {
        return;
    }
    out.push_str("<w:tblpPr");
    for (attr, val) in [
        ("leftFromText", fp.left_from_text),
        ("rightFromText", fp.right_from_text),
        ("topFromText", fp.top_from_text),
        ("bottomFromText", fp.bottom_from_text),
    ] {
        if let Some(v) = val
            && v >= 0
        {
            let _ = write!(out, r#" w:{attr}="{v}""#);
        }
    }
    let pc = fp.pc.unwrap_or(0);
    let vert_anchor = match (pc >> 4) & 3 {
        0 => "margin",
        1 => "page",
        _ => "text",
    };
    let horz_anchor = match (pc >> 6) & 3 {
        1 => "margin",
        2 => "page",
        _ => "text",
    };
    let _ = write!(
        out,
        r#" w:vertAnchor="{vert_anchor}" w:horzAnchor="{horz_anchor}""#
    );
    match fp.dxa_abs {
        Some(-4) => out.push_str(r#" w:tblpXSpec="center""#),
        Some(-8) => out.push_str(r#" w:tblpXSpec="right""#),
        Some(-12) => out.push_str(r#" w:tblpXSpec="inside""#),
        Some(-16) => out.push_str(r#" w:tblpXSpec="outside""#),
        Some(x) => {
            let _ = write!(out, r#" w:tblpX="{x}""#);
        }
        None => {}
    }
    match fp.dya_abs {
        Some(-4) => out.push_str(r#" w:tblpYSpec="top""#),
        Some(-8) => out.push_str(r#" w:tblpYSpec="center""#),
        Some(-12) => out.push_str(r#" w:tblpYSpec="bottom""#),
        Some(-16) => out.push_str(r#" w:tblpYSpec="inside""#),
        Some(-20) => out.push_str(r#" w:tblpYSpec="outside""#),
        Some(y) => {
            let _ = write!(out, r#" w:tblpY="{y}""#);
        }
        None => {}
    }
    out.push_str("/>");
}

pub(super) fn render_table_group_at_depth(
    paras: &[&DocParagraph],
    ctx: &TableRenderCtx<'_>,
    out: &mut String,
    warnings: &mut WarningCollector,
) -> Result<(), IoError> {
    let rows = collect_table_rows_at_depth(paras, ctx.depth);
    if rows.is_empty() {
        return Ok(());
    }
    let grid_edges = build_unified_grid_edges(&rows);
    let grid_cols = grid_edges.len() - 1;
    let left_edge = grid_edges[0];
    let total_w = (grid_edges[grid_cols] - left_edge).max(180);
    let tbl_jc = doc_table_jc_name(rows.first().and_then(|r| r.jc));
    let tbl_float = rows.first().map(|r| r.table_float).unwrap_or_default();
    let tbl_autofit = rows.first().is_some_and(|r| r.autofit);
    let tbl_bidi = rows.first().is_some_and(|r| r.bidi_visual);
    let resolved_cell_mar = rows
        .first()
        .map(|r| {
            let gap = r.dxa_gap_half.and_then(|g| u16::try_from(g).ok());
            crate::doc::sprm::DocCellMargins {
                top: r.table_cell_margins.top,
                left: r.table_cell_margins.left.or(gap),
                bottom: r.table_cell_margins.bottom,
                right: r.table_cell_margins.right.or(gap),
            }
        })
        .unwrap_or_default();
    out.push_str("<w:tbl><w:tblPr>");
    write_tblp_pr_xml(tbl_float, out);
    if tbl_bidi {
        out.push_str("<w:bidiVisual/>");
    }
    let _ = write!(out, r#"<w:tblW w:w="{total_w}" w:type="dxa"/>"#);
    if let Some(jc) = tbl_jc {
        let _ = write!(out, r#"<w:jc w:val="{jc}"/>"#);
    } else if left_edge != 0 {
        let _ = write!(out, r#"<w:tblInd w:w="{left_edge}" w:type="dxa"/>"#);
    }
    out.push_str("<w:tblBorders><w:top w:val=\"single\" w:sz=\"4\" w:space=\"0\" w:color=\"auto\"/><w:left w:val=\"single\" w:sz=\"4\" w:space=\"0\" w:color=\"auto\"/><w:bottom w:val=\"single\" w:sz=\"4\" w:space=\"0\" w:color=\"auto\"/><w:right w:val=\"single\" w:sz=\"4\" w:space=\"0\" w:color=\"auto\"/><w:insideH w:val=\"single\" w:sz=\"4\" w:space=\"0\" w:color=\"auto\"/><w:insideV w:val=\"single\" w:sz=\"4\" w:space=\"0\" w:color=\"auto\"/></w:tblBorders>");
    if !tbl_autofit {
        out.push_str(r#"<w:tblLayout w:type="fixed"/>"#);
    }
    write_cell_margins_xml("tblCellMar", resolved_cell_mar, out);
    out.push_str("</w:tblPr><w:tblGrid>");
    for pair in grid_edges.windows(2) {
        let w = (pair[1] - pair[0]).max(180);
        let _ = write!(out, r#"<w:gridCol w:w="{w}"/>"#);
    }
    out.push_str("</w:tblGrid>");
    for row in &rows {
        emit_table_row(row, &grid_edges, ctx, out, warnings)?;
    }
    out.push_str("</w:tbl>");
    Ok(())
}

pub(super) fn render_paragraph(
    p: &DocParagraph,
    style_ids: &BTreeMap<u16, String>,
    fmt: &DocFormattingCatalog,
    sec_hdr_ftr: Option<&mut SectionHdrFtr<'_>>,
    out: &mut String,
    warnings: &mut WarningCollector,
) -> Result<(), IoError> {
    out.push_str("<w:p>");
    let inherited_bidi = style_effective_bidi(p.para_props.istd, &fmt.styles);
    let mut mark_rpr = String::new();
    if let Some(chp) = &p.mark_chp {
        write_rpr_xml(chp, fmt, &mut mark_rpr);
    }
    write_ppr_xml_with_bidi(
        &p.para_props,
        style_ids,
        inherited_bidi,
        p.sect_pr.as_ref(),
        sec_hdr_ftr,
        &mark_rpr,
        out,
    );
    for item in &p.runs {
        match item {
            DocInlineItem::Text { text, chp } => {
                write_text_run(text, chp, fmt, out, warnings)?;
            }
            DocInlineItem::Break(kind) => match kind {
                DocBreakKind::Line => out.push_str("<w:r><w:br/></w:r>"),
                DocBreakKind::Page => out.push_str(r#"<w:r><w:br w:type="page"/></w:r>"#),
                DocBreakKind::Column => out.push_str(r#"<w:r><w:br w:type="column"/></w:r>"#),
            },
            DocInlineItem::Tab { chp } => {
                out.push_str("<w:r>");
                write_rpr_xml(chp, fmt, out);
                out.push_str("<w:tab/></w:r>");
            }
            DocInlineItem::Hyperlink { rel_id, runs } => {
                let _ = write!(out, r#"<w:hyperlink r:id="{rel_id}">"#);
                for (txt, chp) in runs {
                    write_text_run(txt, chp, fmt, out, warnings)?;
                }
                out.push_str("</w:hyperlink>");
            }
            DocInlineItem::Image {
                rel_id,
                width_emu,
                height_emu,
                pic_id,
            } => {
                write_drawing_run(rel_id, *width_emu, *height_emu, *pic_id, out);
            }
            DocInlineItem::NoteRef { is_endnote, id } => {
                let tag = if *is_endnote {
                    "endnoteReference"
                } else {
                    "footnoteReference"
                };
                let _ = write!(out, r#"<w:r><w:{tag} w:id="{id}"/></w:r>"#);
            }
            DocInlineItem::CommentRef { id } => {
                let _ = write!(out, r#"<w:r><w:commentReference w:id="{id}"/></w:r>"#);
            }
        }
    }
    out.push_str("</w:p>");
    Ok(())
}

pub(super) fn doc_line_spacing_attrs(raw: Option<(i16, u16)>) -> Option<(u32, &'static str)> {
    let (dya, mult) = raw?;
    if mult != 0 {
        (dya > 0).then(|| (u32::from(dya as u16), "auto"))
    } else if dya > 0 {
        Some((u32::from(dya as u16), "atLeast"))
    } else if dya < 0 {
        Some((i32::from(dya).unsigned_abs(), "exact"))
    } else {
        None
    }
}

pub(super) fn has_common_ppr_fields(pp: &DocParaProps, outline_fallback: Option<u8>) -> bool {
    pp.keep_next.is_some()
        || pp.keep_lines.is_some()
        || pp.page_break_before.is_some()
        || pp.frame.is_active()
        || pp.ilfo.is_some()
        || !pp.tab_stops.is_empty()
        || pp.bidi.is_some()
        || pp.space_before_twips.is_some()
        || pp.space_after_twips.is_some()
        || doc_line_spacing_attrs(pp.line_spacing_raw).is_some()
        || pp.left_indent_twips.is_some()
        || pp.right_indent_twips.is_some()
        || pp.first_indent_twips.is_some()
        || pp.jc.is_some()
        || pp.outline_lvl.or(outline_fallback).is_some_and(|l| l <= 8)
}

pub(super) fn write_on_off_ppr_flag(out: &mut String, tag: &str, val: Option<bool>) {
    match val {
        Some(true) => {
            let _ = write!(out, "<w:{tag}/>");
        }
        Some(false) => {
            let _ = write!(out, r#"<w:{tag} w:val="0"/>"#);
        }
        None => {}
    }
}

pub(super) fn write_frame_pr_xml(frame: crate::doc::sprm::DocFrameProps, out: &mut String) {
    if !frame.is_active() {
        return;
    }
    out.push_str("<w:framePr");
    if let Some(w) = frame.width_twips.filter(|&w| w > 0) {
        let _ = write!(out, r#" w:w="{w}""#);
    }
    if let Some(raw_h) = frame.height_abs_raw {
        let h = raw_h & 0x7FFF;
        if h > 0 {
            let rule = if (raw_h & 0x8000) != 0 {
                "atLeast"
            } else {
                "exact"
            };
            let _ = write!(out, r#" w:h="{h}" w:hRule="{rule}""#);
        } else {
            out.push_str(r#" w:hRule="auto""#);
        }
    }
    if let Some(hs) = frame.h_space_twips.filter(|&v| v >= 0) {
        let _ = write!(out, r#" w:hSpace="{hs}""#);
    }
    if let Some(vs) = frame.v_space_twips.filter(|&v| v >= 0) {
        let _ = write!(out, r#" w:vSpace="{vs}""#);
    }
    let wrap = match frame.wrap.unwrap_or(0) {
        1 => "notBeside",
        2 => "around",
        3 => "none",
        4 => "tight",
        5 => "through",
        _ => "auto",
    };
    let pc = frame.pc.unwrap_or(0x20);
    let v_anchor = match (pc >> 4) & 3 {
        0 => "margin",
        1 => "page",
        _ => "text",
    };
    let h_anchor = match (pc >> 6) & 3 {
        1 => "margin",
        2 => "page",
        _ => "text",
    };
    let _ = write!(
        out,
        r#" w:wrap="{wrap}" w:vAnchor="{v_anchor}" w:hAnchor="{h_anchor}""#
    );
    match frame.dxa_abs {
        Some(0) => out.push_str(r#" w:xAlign="left""#),
        Some(-4) => out.push_str(r#" w:xAlign="center""#),
        Some(-8) => out.push_str(r#" w:xAlign="right""#),
        Some(-12) => out.push_str(r#" w:xAlign="inside""#),
        Some(-16) => out.push_str(r#" w:xAlign="outside""#),
        Some(x) => {
            let _ = write!(out, r#" w:x="{x}""#);
        }
        None => {}
    }
    match frame.dya_abs {
        Some(-4) => out.push_str(r#" w:yAlign="top""#),
        Some(-8) => out.push_str(r#" w:yAlign="center""#),
        Some(-12) => out.push_str(r#" w:yAlign="bottom""#),
        Some(-16) => out.push_str(r#" w:yAlign="inside""#),
        Some(-20) => out.push_str(r#" w:yAlign="outside""#),
        Some(y) => {
            let _ = write!(out, r#" w:y="{y}""#);
        }
        None => {}
    }
    match frame.lock_anchor {
        Some(true) => out.push_str(r#" w:anchorLock="1""#),
        Some(false) => out.push_str(r#" w:anchorLock="0""#),
        None => {}
    }
    out.push_str("/>");
}

pub(super) fn style_effective_bidi(
    istd: u16,
    styles: &BTreeMap<u16, crate::doc::sprm::DocStyleEntry>,
) -> bool {
    let mut cur = Some(istd);
    for _ in 0..32 {
        let Some(id) = cur else {
            break;
        };
        let Some(st) = styles.get(&id) else {
            break;
        };
        if let Some(b) = st.pap.bidi {
            return b;
        }
        cur = st.based_on;
    }
    false
}

pub(super) fn write_common_ppr_fields(
    pp: &DocParaProps,
    inherited_bidi: bool,
    outline_fallback: Option<u8>,
    out: &mut String,
) {
    write_on_off_ppr_flag(out, "keepNext", pp.keep_next);
    write_on_off_ppr_flag(out, "keepLines", pp.keep_lines);
    write_on_off_ppr_flag(out, "pageBreakBefore", pp.page_break_before);
    write_frame_pr_xml(pp.frame, out);
    if let Some(ilfo) = pp.ilfo {
        let ilvl = if ilfo == 0 {
            0
        } else {
            pp.ilvl.unwrap_or(0).min(8)
        };
        let _ = write!(
            out,
            r#"<w:numPr><w:ilvl w:val="{ilvl}"/><w:numId w:val="{ilfo}"/></w:numPr>"#
        );
    }
    write_tabs_xml(&pp.tab_stops, out);
    write_on_off_ppr_flag(out, "bidi", pp.bidi);
    let line_attr = doc_line_spacing_attrs(pp.line_spacing_raw);
    if pp.space_before_twips.is_some() || pp.space_after_twips.is_some() || line_attr.is_some() {
        out.push_str("<w:spacing");
        if let Some(b) = pp.space_before_twips {
            let _ = write!(out, r#" w:before="{b}""#);
        }
        if let Some(a) = pp.space_after_twips {
            let _ = write!(out, r#" w:after="{a}""#);
        }
        if let Some((line, rule)) = line_attr {
            let _ = write!(out, r#" w:line="{line}" w:lineRule="{rule}""#);
        }
        out.push_str("/>");
    }
    write_ind_xml(pp, out);
    if let Some(raw_jc) = pp.jc {
        let effective_bidi = pp.bidi.unwrap_or(inherited_bidi);
        let logical_jc = if !pp.jc_is_logical && effective_bidi {
            match raw_jc {
                0 => 2,
                2 => 0,
                other => other,
            }
        } else {
            raw_jc
        };
        let val = match logical_jc {
            1 => "center",
            2 => "right",
            3 => "both",
            _ => "left",
        };
        let _ = write!(out, r#"<w:jc w:val="{val}"/>"#);
    }
    if let Some(lvl) = pp.outline_lvl.or(outline_fallback).filter(|&l| l <= 8) {
        let _ = write!(out, r#"<w:outlineLvl w:val="{lvl}"/>"#);
    }
}

pub(super) fn write_ppr_xml_with_bidi(
    pp: &DocParaProps,
    style_ids: &BTreeMap<u16, String>,
    inherited_bidi: bool,
    sect_pr: Option<&DocSectionProps>,
    sec_hdr_ftr: Option<&mut SectionHdrFtr<'_>>,
    mark_rpr_xml: &str,
    out: &mut String,
) {
    let style_id = style_ids.get(&pp.istd).map(String::as_str);
    let has_props = style_id.is_some()
        || has_common_ppr_fields(pp, None)
        || !mark_rpr_xml.is_empty()
        || sect_pr.is_some();
    if !has_props {
        return;
    }
    out.push_str("<w:pPr>");
    if let Some(sid) = style_id
        && let Ok(esc) = escape_xml_attr(sid)
    {
        let _ = write!(out, r#"<w:pStyle w:val="{esc}"/>"#);
    }
    write_common_ppr_fields(pp, inherited_bidi, None, out);
    out.push_str(mark_rpr_xml);
    if let Some(sec) = sect_pr {
        let (hdr, ftr) = match sec_hdr_ftr {
            Some(hf) if !hf.consumed => {
                hf.consumed = true;
                (hf.header_rid, hf.footer_rid)
            }
            _ => (None, None),
        };
        write_sect_pr_xml(sec, hdr, ftr, out);
    }
    out.push_str("</w:pPr>");
}

pub(super) fn write_style_ppr_xml(
    st: &crate::doc::sprm::DocStyleEntry,
    styles: &BTreeMap<u16, crate::doc::sprm::DocStyleEntry>,
    out: &mut String,
) {
    let outline_fallback = (1..=9).contains(&st.sti).then(|| (st.sti - 1) as u8);
    if !has_common_ppr_fields(&st.pap, outline_fallback) {
        return;
    }
    let inherited_bidi = st.based_on.is_some_and(|b| style_effective_bidi(b, styles));
    out.push_str("<w:pPr>");
    write_common_ppr_fields(&st.pap, inherited_bidi, outline_fallback, out);
    out.push_str("</w:pPr>");
}
