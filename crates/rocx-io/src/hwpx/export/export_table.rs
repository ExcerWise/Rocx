use super::*;

pub(super) fn emit_hwpx_text(text: &str, out: &mut String) -> Result<(), IoError> {
    if text.is_empty() {
        return Ok(());
    }
    let mut chunk = String::new();
    for ch in text.chars() {
        match ch {
            '\u{00A0}' => {
                flush_t_chunk(&mut chunk, out)?;
                out.push_str("<hp:nbSpace/>");
            }
            '\u{3000}' => {
                flush_t_chunk(&mut chunk, out)?;
                out.push_str("<hp:fwSpace/>");
            }
            _ => chunk.push(ch),
        }
    }
    flush_t_chunk(&mut chunk, out)
}

pub(super) fn flush_t_chunk(chunk: &mut String, out: &mut String) -> Result<(), IoError> {
    if chunk.is_empty() {
        return Ok(());
    }
    let esc = esc_text_val(chunk)?;
    let _ = write!(out, "<hp:t>{esc}</hp:t>");
    chunk.clear();
    Ok(())
}

pub(super) fn export_note_ref(
    ctx: &mut HwpxExportCtx<'_>,
    note_id: &str,
    is_endnote: bool,
    out: &mut String,
) -> Result<(), IoError> {
    if ctx.note_depth >= MAX_HWPX_NESTING_DEPTH {
        return Err(IoError::LimitExceeded(format!(
            "HWPX note nesting depth exceeds MAX_HWPX_NESTING_DEPTH {MAX_HWPX_NESTING_DEPTH}"
        )));
    }
    let (note_part, note_elem) = if is_endnote {
        (
            ctx.endnotes_part.clone(),
            ctx.endnotes.get(note_id).copied(),
        )
    } else {
        (
            ctx.footnotes_part.clone(),
            ctx.footnotes.get(note_id).copied(),
        )
    };
    let Some(elem) = note_elem else {
        return Ok(());
    };
    let num = ctx.next_note_num();
    let tag = if is_endnote {
        "hp:endNote"
    } else {
        "hp:footNote"
    };
    let _ = write!(
        out,
        "<hp:ctrl><{tag} number=\"{num}\" suffixChar=\"41\" instId=\"{num}\"><hp:subList id=\"\" textDirection=\"HORIZONTAL\" lineWrap=\"BREAK\" vertAlign=\"TOP\" linkListIDRef=\"0\" linkListNextIDRef=\"0\" textWidth=\"0\" textHeight=\"0\" hasTextRef=\"0\" hasNumRef=\"0\">"
    );
    ctx.note_depth += 1;
    let res = export_story_children(ctx, &note_part, elem, out);
    ctx.note_depth -= 1;
    res?;
    let _ = write!(out, "</hp:subList></{tag}></hp:ctrl>");
    Ok(())
}

// ============================================================================
// Images (<w:drawing> -> <hp:pic>)
// ============================================================================

pub(super) fn find_descendant<'a>(
    elem: &'a OoxmlElement,
    ns: &XmlNamespace,
    local: &str,
) -> Option<&'a OoxmlElement> {
    for child in child_elements(elem) {
        if child.namespace == *ns && child.local_name.as_ref() == local {
            return Some(child);
        }
        if let Some(found) = find_descendant(child, ns, local) {
            return Some(found);
        }
    }
    None
}

pub(super) fn export_w_drawing(
    ctx: &mut HwpxExportCtx<'_>,
    owner_part: &PartId,
    drawing: &OoxmlElement,
    out: &mut String,
) -> Result<(), IoError> {
    let Some(blip) = find_descendant(drawing, &XmlNamespace::DrawingMl, "blip") else {
        warn_loss(
            &mut ctx.warnings,
            Some(owner_part.as_str()),
            "omitted non-raster drawing or shape during HWPX export",
        );
        return Ok(());
    };
    let Some(embed_rid) = blip.attr(&XmlNamespace::Rels, "embed") else {
        if blip.attr(&XmlNamespace::Rels, "link").is_some() {
            warn_loss(
                &mut ctx.warnings,
                Some(owner_part.as_str()),
                "omitted external linked image during HWPX export",
            );
        }
        return Ok(());
    };
    let Some((TargetMode::Internal, target)) = resolve_rel_target(ctx.pkg, owner_part, embed_rid)
    else {
        warn_loss(
            &mut ctx.warnings,
            Some(owner_part.as_str()),
            "omitted drawing with unresolved image relationship during HWPX export",
        );
        return Ok(());
    };
    let Ok(part_id) = resolve_internal_target(Some(owner_part), &target) else {
        warn_loss(
            &mut ctx.warnings,
            Some(owner_part.as_str()),
            "omitted drawing with invalid internal image target during HWPX export",
        );
        return Ok(());
    };
    let reg_args = MediaRegisterArgs {
        pkg: ctx.pkg,
        max_part_bytes: ctx.limits.max_part_bytes,
        cancel: ctx.cancel,
    };
    let Some(RegisteredHwpxMedia {
        item_id: bin_id,
        natural_pt,
    }) = ctx
        .media
        .register_part(&reg_args, &part_id, &mut ctx.warnings)?
    else {
        return Ok(());
    };

    let (w_hu, h_hu) = resolve_drawing_size_hu(drawing, natural_pt);
    let pic_id = ctx.next_obj_id();
    let cx = w_hu / 2;
    let cy = h_hu / 2;
    let _ = write!(
        out,
        "<hp:pic id=\"{pic_id}\" zOrder=\"0\" numberingType=\"PICTURE\" textWrap=\"TOP_AND_BOTTOM\" textFlow=\"BOTH_SIDES\" lock=\"0\" dropcapstyle=\"None\" href=\"\" groupLevel=\"0\" instid=\"{pic_id}\" reverse=\"0\">\
           <hp:offset x=\"0\" y=\"0\"/>\
           <hp:orgSz width=\"{w_hu}\" height=\"{h_hu}\"/>\
           <hp:curSz width=\"{w_hu}\" height=\"{h_hu}\"/>\
           <hp:flip horizontal=\"0\" vertical=\"0\"/>\
           <hp:rotationInfo angle=\"0\" centerX=\"{cx}\" centerY=\"{cy}\" rotateimage=\"1\"/>\
           <hp:renderingInfo><hc:transMatrix e1=\"1\" e2=\"0\" e3=\"0\" e4=\"0\" e5=\"1\" e6=\"0\"/><hc:scaMatrix e1=\"1\" e2=\"0\" e3=\"0\" e4=\"0\" e5=\"1\" e6=\"0\"/><hc:rotMatrix e1=\"1\" e2=\"0\" e3=\"0\" e4=\"0\" e5=\"1\" e6=\"0\"/></hp:renderingInfo>\
           <hc:img binaryItemIDRef=\"{bin_id}\" bright=\"0\" contrast=\"0\" effect=\"REAL_PIC\" alpha=\"0\"/>\
           <hp:imgRect><hc:pt0 x=\"0\" y=\"0\"/><hc:pt1 x=\"{w_hu}\" y=\"0\"/><hc:pt2 x=\"{w_hu}\" y=\"{h_hu}\"/><hc:pt3 x=\"0\" y=\"{h_hu}\"/></hp:imgRect>\
           <hp:imgClip left=\"0\" right=\"{w_hu}\" top=\"0\" bottom=\"{h_hu}\"/>\
           <hp:inMargin left=\"0\" right=\"0\" top=\"0\" bottom=\"0\"/>\
           <hp:imgDim dimwidth=\"{w_hu}\" dimheight=\"{h_hu}\"/>\
           <hp:sz width=\"{w_hu}\" widthRelTo=\"ABSOLUTE\" height=\"{h_hu}\" heightRelTo=\"ABSOLUTE\" protect=\"0\"/>\
           <hp:pos treatAsChar=\"1\" affectLSpacing=\"0\" flowWithText=\"1\" allowOverlap=\"0\" holdAnchorAndSO=\"0\" vertRelTo=\"PARA\" horzRelTo=\"COLUMN\" vertAlign=\"TOP\" horzAlign=\"LEFT\" vertOffset=\"0\" horzOffset=\"0\"/>\
           <hp:outMargin left=\"0\" right=\"0\" top=\"0\" bottom=\"0\"/>\
         </hp:pic>"
    );
    Ok(())
}

pub(super) fn resolve_drawing_size_hu(
    drawing: &OoxmlElement,
    natural_pt: Option<(f64, f64)>,
) -> (i64, i64) {
    if let Some(ext) = find_descendant(drawing, &XmlNamespace::Wp, "extent") {
        let cx = parse_i64_attr_any(ext, "cx").unwrap_or(0);
        let cy = parse_i64_attr_any(ext, "cy").unwrap_or(0);
        if cx > 0 && cy > 0 {
            return (emu_to_hwpunit(cx).max(100), emu_to_hwpunit(cy).max(100));
        }
    }
    if let Some((w_pt, h_pt)) = natural_pt {
        #[allow(clippy::cast_possible_truncation)]
        let cx = (w_pt * EMU_PER_PT).round() as i64;
        #[allow(clippy::cast_possible_truncation)]
        let cy = (h_pt * EMU_PER_PT).round() as i64;
        return (emu_to_hwpunit(cx).max(100), emu_to_hwpunit(cy).max(100));
    }
    (DEFAULT_PIC_W_HU, DEFAULT_PIC_H_HU)
}

pub(super) fn classify_raster_media(
    bytes: &[u8],
    path: &str,
) -> Option<(&'static str, &'static str)> {
    if bytes.starts_with(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]) {
        return Some(("png", "image/png"));
    }
    if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        return Some(("jpg", "image/jpeg"));
    }
    if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        return Some(("gif", "image/gif"));
    }
    if bytes.starts_with(b"BM") {
        return Some(("bmp", "image/bmp"));
    }
    if bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        return Some(("webp", "image/webp"));
    }
    match path
        .rsplit_once('.')
        .map(|(_, e)| e.to_ascii_lowercase())
        .as_deref()
    {
        Some("png") => Some(("png", "image/png")),
        Some("jpg") => Some(("jpg", "image/jpeg")),
        Some("jpeg") => Some(("jpeg", "image/jpeg")),
        Some("gif") => Some(("gif", "image/gif")),
        Some("bmp") => Some(("bmp", "image/bmp")),
        Some("webp") => Some(("webp", "image/webp")),
        _ => None,
    }
}

pub(super) fn sha256_hex(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    let digest = hasher.finalize();
    let mut out = String::with_capacity(64);
    for b in digest {
        let _ = write!(out, "{b:02x}");
    }
    out
}

pub(super) fn export_table_paragraph(
    ctx: &mut HwpxExportCtx<'_>,
    owner_part: &PartId,
    tbl: &OoxmlElement,
    tbl_scope: &MceScope,
    leading_run_xml: Option<&str>,
    out: &mut String,
) -> Result<(), IoError> {
    let pid = ctx.next_para_id();
    let _ = write!(
        out,
        "<hp:p id=\"{pid}\" paraPrIDRef=\"0\" styleIDRef=\"0\" pageBreak=\"0\" columnBreak=\"0\" merged=\"0\">"
    );
    if let Some(leading) = leading_run_xml {
        out.push_str(leading);
    }
    out.push_str("<hp:run charPrIDRef=\"0\">");
    export_table(ctx, owner_part, tbl, tbl_scope, out)?;
    out.push_str("</hp:run></hp:p>\n");
    Ok(())
}

pub(super) fn export_table(
    ctx: &mut HwpxExportCtx<'_>,
    owner_part: &PartId,
    tbl: &OoxmlElement,
    tbl_scope: &MceScope,
    out: &mut String,
) -> Result<(), IoError> {
    if ctx.table_depth >= MAX_HWPX_NESTING_DEPTH {
        return Err(IoError::LimitExceeded(format!(
            "HWPX table nesting depth exceeds MAX_HWPX_NESTING_DEPTH {MAX_HWPX_NESTING_DEPTH}"
        )));
    }
    let mce = MceContext::standard();
    let rows_raw: Vec<(&OoxmlElement, MceScope)> = mce
        .logical_children(&tbl.children, tbl_scope, 0, MAX_MCE_DEPTH)
        .iter(tbl_scope)
        .filter_map(|item| {
            item.node
                .as_element()
                .filter(|e| e.is_wml("tr"))
                .map(|e| (e.as_ref(), item.scope.push_element(e.as_ref()).into_owned()))
        })
        .collect();
    if rows_raw.len() > MAX_HWPX_TABLE_ROWS {
        return Err(IoError::LimitExceeded(format!(
            "HWPX table row count {} exceeds MAX_HWPX_TABLE_ROWS {MAX_HWPX_TABLE_ROWS}",
            rows_raw.len()
        )));
    }

    let mut grid_cols = parse_tbl_grid(tbl);
    let planned_rows = plan_table_rows(&rows_raw, grid_cols.len(), &mce)?;
    let max_cols = planned_rows
        .iter()
        .filter_map(|r| r.cells.last().map(|c| c.col_start + c.grid_span))
        .max()
        .unwrap_or(1)
        .max(grid_cols.len());
    if max_cols > MAX_HWPX_TABLE_COLS {
        return Err(IoError::LimitExceeded(format!(
            "HWPX table col count {max_cols} exceeds MAX_HWPX_TABLE_COLS {MAX_HWPX_TABLE_COLS}"
        )));
    }
    while grid_cols.len() < max_cols {
        grid_cols.push(DEFAULT_COL_WIDTH_TWIPS);
    }

    let tbl_pr = find_wml_child(tbl, "tblPr");
    let tbl_style_id = tbl_pr
        .and_then(|p| find_wml_child(p, "tblStyle"))
        .and_then(|s| s.wml_attr("val"))
        .map(str::to_owned);
    let tbl_look = tbl_pr
        .and_then(|p| find_wml_child(p, "tblLook"))
        .map(TableLookFlags::from_element)
        .unwrap_or_default();
    let tbl_box = parse_table_borders(
        tbl_pr.and_then(|p| find_wml_child(p, "tblBorders")),
        &ctx.theme,
    );
    let tbl_bg = tbl_pr
        .and_then(|p| find_wml_child(p, "shd"))
        .and_then(|s| resolve_shd_hex(s, &ctx.theme));
    let tbl_bf_id = ctx.header.intern_border_fill(HwpxBorderFill {
        id: 0,
        left: tbl_box.left.clone(),
        right: tbl_box.right.clone(),
        top: tbl_box.top.clone(),
        bottom: tbl_box.bottom.clone(),
        bg_color: tbl_bg.clone(),
    })?;
    let tbl_margins_hu =
        parse_cell_margins_hu(tbl_pr.and_then(|p| find_wml_child(p, "tblCellMar")));

    let total_w_hu: i64 = grid_cols.iter().map(|&w| twips_to_hwpunit(w)).sum();
    let total_h_hu: i64 = planned_rows.iter().map(|r| r.height_hu).sum();
    let repeat_header = u8::from(planned_rows.first().is_some_and(|r| r.is_header));
    let tbl_id = ctx.next_obj_id();

    let _ = write!(
        out,
        "<hp:tbl id=\"{tbl_id}\" zOrder=\"0\" numberingType=\"TABLE\" textWrap=\"TOP_AND_BOTTOM\" textFlow=\"BOTH_SIDES\" lock=\"0\" dropcapstyle=\"None\" pageBreak=\"CELL\" repeatHeader=\"{repeat_header}\" rowCnt=\"{}\" colCnt=\"{max_cols}\" cellSpacing=\"0\" borderFillIDRef=\"{tbl_bf_id}\" noAdjust=\"0\">\
         <hp:sz width=\"{total_w_hu}\" widthRelTo=\"ABSOLUTE\" height=\"{total_h_hu}\" heightRelTo=\"ABSOLUTE\" protect=\"0\"/>\
         <hp:pos treatAsChar=\"1\" affectLSpacing=\"0\" flowWithText=\"1\" allowOverlap=\"0\" holdAnchorAndSO=\"0\" vertRelTo=\"PARA\" horzRelTo=\"COLUMN\" vertAlign=\"TOP\" horzAlign=\"LEFT\" vertOffset=\"0\" horzOffset=\"0\"/>\
         <hp:outMargin left=\"0\" right=\"0\" top=\"0\" bottom=\"0\"/>\
         <hp:inMargin left=\"0\" right=\"0\" top=\"0\" bottom=\"0\"/>",
        planned_rows.len(),
    );

    ctx.table_depth += 1;
    let row_count = planned_rows.len();
    let cell_ctx_args = TableRenderArgs {
        owner_part,
        grid_cols: &grid_cols,
        row_count,
        col_count: max_cols,
        tbl_box: &tbl_box,
        tbl_bg: tbl_bg.as_deref(),
        tbl_margins_hu,
        tbl_style_id: tbl_style_id.as_deref(),
        tbl_look,
    };
    let render_res = emit_table_rows(ctx, &planned_rows, &cell_ctx_args, out);
    ctx.table_depth -= 1;
    render_res?;

    out.push_str("</hp:tbl>");
    Ok(())
}

pub(super) fn emit_table_rows(
    ctx: &mut HwpxExportCtx<'_>,
    planned_rows: &[PlannedRow<'_>],
    args: &TableRenderArgs<'_>,
    out: &mut String,
) -> Result<(), IoError> {
    for (r_idx, row) in planned_rows.iter().enumerate() {
        ctx.cancel.check()?;
        out.push_str("<hp:tr>");
        for cell in &row.cells {
            if cell.is_covered_vmerge {
                continue;
            }
            let row_end = (r_idx + cell.row_span).min(planned_rows.len());
            let span_height_hu: i64 = planned_rows[r_idx..row_end]
                .iter()
                .map(|r| r.height_hu)
                .sum();
            emit_table_cell(ctx, r_idx, span_height_hu, cell, args, out)?;
        }
        out.push_str("</hp:tr>");
    }
    Ok(())
}

pub(super) fn emit_table_cell(
    ctx: &mut HwpxExportCtx<'_>,
    r_idx: usize,
    span_height_hu: i64,
    cell: &PlannedCell<'_>,
    args: &TableRenderArgs<'_>,
    out: &mut String,
) -> Result<(), IoError> {
    let tc_pr = find_wml_child(cell.elem, "tcPr");
    let cell_bf = resolve_cell_border_fill(tc_pr, r_idx, cell, args, &ctx.theme);
    let bf_id = ctx.header.intern_border_fill(cell_bf)?;

    let col_end = (cell.col_start + cell.grid_span).min(args.grid_cols.len());
    let span_w_tw: i32 = args.grid_cols[cell.col_start..col_end].iter().sum();
    let tc_w_hu = tc_pr
        .and_then(|p| find_wml_child(p, "tcW"))
        .filter(|w| w.wml_attr("type").is_none_or(|t| t == "dxa"))
        .and_then(|w| parse_wml_i32(w, "w"))
        .map_or_else(|| twips_to_hwpunit(span_w_tw), twips_to_hwpunit)
        .max(100);
    let (m_top, m_left, m_bottom, m_right) = tc_pr
        .and_then(|p| find_wml_child(p, "tcMar"))
        .map_or(args.tbl_margins_hu, |m| parse_cell_margins_hu(Some(m)));

    let _ = write!(
        out,
        "<hp:tc name=\"\" header=\"0\" hasMargin=\"1\" protect=\"0\" editable=\"0\" dirty=\"0\" borderFillIDRef=\"{bf_id}\">\
         <hp:subList id=\"\" textDirection=\"HORIZONTAL\" lineWrap=\"BREAK\" vertAlign=\"TOP\" linkListIDRef=\"0\" linkListNextIDRef=\"0\" textWidth=\"0\" textHeight=\"0\" hasTextRef=\"0\" hasNumRef=\"0\">"
    );

    let cell_style_ctx = TableCellStyleContext {
        table_style_id: args.tbl_style_id,
        tbl_look: args.tbl_look,
        row_index: r_idx,
        row_count: args.row_count,
        col_index: cell.col_start,
        col_count: args.col_count,
    };
    emit_cell_blocks(
        ctx,
        args.owner_part,
        cell.elem,
        &cell.mce_scope,
        &cell_style_ctx,
        out,
    )?;

    let _ = write!(
        out,
        "</hp:subList>\
         <hp:cellAddr colAddr=\"{}\" rowAddr=\"{r_idx}\"/>\
         <hp:cellSpan colSpan=\"{}\" rowSpan=\"{}\"/>\
         <hp:cellSz width=\"{tc_w_hu}\" height=\"{span_height_hu}\"/>\
         <hp:cellMargin left=\"{m_left}\" right=\"{m_right}\" top=\"{m_top}\" bottom=\"{m_bottom}\"/>\
         </hp:tc>",
        cell.col_start, cell.grid_span, cell.row_span,
    );
    Ok(())
}

pub(super) fn emit_cell_blocks(
    ctx: &mut HwpxExportCtx<'_>,
    owner_part: &PartId,
    tc_elem: &OoxmlElement,
    cell_scope: &MceScope,
    cell_style_ctx: &TableCellStyleContext<'_>,
    out: &mut String,
) -> Result<(), IoError> {
    let wrote = emit_cell_blocks_inner(ctx, owner_part, tc_elem, cell_scope, cell_style_ctx, out)?;
    if !wrote {
        let pid = ctx.next_para_id();
        let _ = write!(
            out,
            "<hp:p id=\"{pid}\" paraPrIDRef=\"0\" styleIDRef=\"0\" pageBreak=\"0\" columnBreak=\"0\" merged=\"0\"/>"
        );
    }
    Ok(())
}

pub(super) fn emit_cell_blocks_inner(
    ctx: &mut HwpxExportCtx<'_>,
    owner_part: &PartId,
    container: &OoxmlElement,
    scope: &MceScope,
    cell_style_ctx: &TableCellStyleContext<'_>,
    out: &mut String,
) -> Result<bool, IoError> {
    let mce = MceContext::standard();
    let mut wrote = false;
    let logical = mce.logical_children(&container.children, scope, 0, MAX_MCE_DEPTH);
    for item in logical.iter(scope) {
        let Some(child) = item.node.as_element() else {
            continue;
        };
        let child_scope = item.scope.push_element(child);
        if child.is_wml("p") {
            export_paragraph(
                ctx,
                owner_part,
                child,
                child_scope.as_ref(),
                Some(cell_style_ctx),
                None,
                out,
            )?;
            wrote = true;
        } else if child.is_wml("tbl") {
            export_table_paragraph(ctx, owner_part, child, child_scope.as_ref(), None, out)?;
            wrote = true;
        } else if child.is_wml("sdt")
            && let Some(content) = find_wml_child(child, "sdtContent")
        {
            let content_scope = child_scope.push_element(content);
            wrote |= emit_cell_blocks_inner(
                ctx,
                owner_part,
                content,
                content_scope.as_ref(),
                cell_style_ctx,
                out,
            )?;
        } else if child.is_wml("ins") || child.is_wml("moveTo") {
            wrote |= emit_cell_blocks_inner(
                ctx,
                owner_part,
                child,
                child_scope.as_ref(),
                cell_style_ctx,
                out,
            )?;
        }
    }
    Ok(wrote)
}

pub(super) fn parse_tbl_grid(tbl: &OoxmlElement) -> Vec<i32> {
    let Some(grid) = find_wml_child(tbl, "tblGrid") else {
        return Vec::new();
    };
    child_elements(grid)
        .filter(|e| e.is_wml("gridCol"))
        .map(|col| {
            parse_wml_i32(col, "w")
                .unwrap_or(DEFAULT_COL_WIDTH_TWIPS)
                .max(120)
        })
        .collect()
}

pub(super) fn plan_table_rows<'a>(
    rows_raw: &[(&'a OoxmlElement, MceScope)],
    grid_len: usize,
    mce: &MceContext,
) -> Result<Vec<PlannedRow<'a>>, IoError> {
    let mut planned: Vec<PlannedRow<'a>> = Vec::with_capacity(rows_raw.len());
    let mut active_vmerge: Vec<Option<(usize, usize)>> = vec![None; grid_len];

    for (r_idx, (tr, tr_scope)) in rows_raw.iter().enumerate() {
        let tr_pr = find_wml_child(tr, "trPr");
        let is_header =
            tr_pr.is_some_and(|p| find_wml_child(p, "tblHeader").is_some_and(wml_on_off));
        let height_hu = tr_pr
            .and_then(|p| find_wml_child(p, "trHeight"))
            .and_then(|h| parse_wml_i32(h, "val"))
            .map_or(1_000, |tw| twips_to_hwpunit(tw.max(100)));
        let grid_before = tr_pr
            .and_then(|p| find_wml_child(p, "gridBefore"))
            .and_then(|g| parse_wml_u32(g, "val"))
            .unwrap_or(0) as usize;

        let mut col_cursor = grid_before;
        let mut cells = Vec::new();

        for item in mce
            .logical_children(&tr.children, tr_scope, 0, MAX_MCE_DEPTH)
            .iter(tr_scope)
        {
            let Some(tc) = item.node.as_element().filter(|e| e.is_wml("tc")) else {
                continue;
            };
            let tc = tc.as_ref();
            let tc_scope = item.scope.push_element(tc).into_owned();
            let tc_pr = find_wml_child(tc, "tcPr");
            let grid_span = tc_pr
                .and_then(|p| find_wml_child(p, "gridSpan"))
                .and_then(|g| parse_wml_u32(g, "val"))
                .unwrap_or(1)
                .max(1) as usize;
            let vmerge = parse_vmerge(tc_pr);
            let col_start = col_cursor;
            col_cursor = col_cursor.saturating_add(grid_span);
            if col_cursor > MAX_HWPX_TABLE_COLS {
                return Err(IoError::LimitExceeded(format!(
                    "HWPX table col count {col_cursor} exceeds MAX_HWPX_TABLE_COLS {MAX_HWPX_TABLE_COLS}"
                )));
            }
            if active_vmerge.len() < col_cursor {
                active_vmerge.resize(col_cursor, None);
            }

            let is_covered = apply_vmerge_step(
                vmerge,
                r_idx,
                cells.len(),
                col_start..col_cursor,
                &mut planned,
                &mut active_vmerge,
            );

            cells.push(PlannedCell {
                elem: tc,
                mce_scope: tc_scope,
                col_start,
                grid_span,
                row_span: 1,
                is_covered_vmerge: is_covered,
                last_extended_row: None,
            });
        }

        planned.push(PlannedRow {
            height_hu,
            is_header,
            cells,
        });
    }
    Ok(planned)
}

pub(super) fn apply_vmerge_step(
    vmerge: VMergeKind,
    r_idx: usize,
    cell_idx: usize,
    cols: std::ops::Range<usize>,
    planned: &mut [PlannedRow<'_>],
    active_vmerge: &mut [Option<(usize, usize)>],
) -> bool {
    match vmerge {
        VMergeKind::Continue => {
            let origin_match = active_vmerge[cols.start].filter(|&origin_ref| {
                active_vmerge[cols.clone()]
                    .iter()
                    .all(|slot| *slot == Some(origin_ref))
            });
            if let Some((origin_r, origin_idx)) = origin_match {
                let origin = &mut planned[origin_r].cells[origin_idx];
                if origin.last_extended_row != Some(r_idx) {
                    origin.row_span = origin.row_span.saturating_add(1);
                    origin.last_extended_row = Some(r_idx);
                }
                true
            } else {
                active_vmerge[cols].fill(None);
                false
            }
        }
        VMergeKind::Restart => {
            active_vmerge[cols].fill(Some((r_idx, cell_idx)));
            false
        }
        VMergeKind::None => {
            active_vmerge[cols].fill(None);
            false
        }
    }
}

pub(super) fn parse_vmerge(tc_pr: Option<&OoxmlElement>) -> VMergeKind {
    let Some(vm) = tc_pr.and_then(|p| find_wml_child(p, "vMerge")) else {
        return VMergeKind::None;
    };
    match vm.wml_attr("val").map(str::trim) {
        Some(v) if v.eq_ignore_ascii_case("restart") => VMergeKind::Restart,
        _ => VMergeKind::Continue,
    }
}

pub(super) fn parse_wml_border_side(
    edge: Option<&OoxmlElement>,
    theme: &ThemeCatalog,
) -> Option<HwpxBorderSide> {
    let e = edge?;
    let val = e.wml_attr("val").unwrap_or("single").trim();
    if matches!(val, "none" | "nil") {
        return Some(HwpxBorderSide::default());
    }
    let line_type = match val.to_ascii_lowercase().as_str() {
        "dashed" | "dash" => "DASH",
        "dotted" => "DOT",
        "dotdash" => "DASH_DOT",
        "dotdotdash" => "DASH_DOT_DOT",
        "double" => "DOUBLE_SLIM",
        "triple" => "TRIPLE",
        "wave" => "WAVE",
        _ => "SOLID",
    }
    .to_owned();
    let sz_eighths = parse_wml_u32(e, "sz").unwrap_or(4).clamp(1, 96);
    let mm = f64::from(sz_eighths) / 22.677_165;
    let width_mm = format!("{mm:.2} mm");
    let color =
        Some(resolve_wml_color_attr(e, "color", theme).unwrap_or_else(|| "000000".to_owned()));
    Some(HwpxBorderSide {
        line_type,
        width_mm,
        color,
    })
}

pub(super) fn parse_table_borders(
    borders: Option<&OoxmlElement>,
    theme: &ThemeCatalog,
) -> TableBorderBox {
    let Some(b) = borders else {
        return TableBorderBox::default();
    };
    TableBorderBox {
        top: parse_wml_border_side(find_wml_child(b, "top"), theme).unwrap_or_default(),
        left: parse_wml_border_side(find_wml_child(b, "left"), theme).unwrap_or_default(),
        bottom: parse_wml_border_side(find_wml_child(b, "bottom"), theme).unwrap_or_default(),
        right: parse_wml_border_side(find_wml_child(b, "right"), theme).unwrap_or_default(),
        inside_h: parse_wml_border_side(find_wml_child(b, "insideH"), theme).unwrap_or_default(),
        inside_v: parse_wml_border_side(find_wml_child(b, "insideV"), theme).unwrap_or_default(),
    }
}

pub(super) fn resolve_cell_border_fill(
    tc_pr: Option<&OoxmlElement>,
    r_idx: usize,
    cell: &PlannedCell<'_>,
    args: &TableRenderArgs<'_>,
    theme: &ThemeCatalog,
) -> HwpxBorderFill {
    let tc_borders = tc_pr.and_then(|p| find_wml_child(p, "tcBorders"));
    let is_top = r_idx == 0;
    let is_bottom = r_idx + cell.row_span >= args.row_count;
    let is_left = cell.col_start == 0;
    let is_right = cell.col_start + cell.grid_span >= args.col_count;

    let top = tc_borders
        .and_then(|b| parse_wml_border_side(find_wml_child(b, "top"), theme))
        .unwrap_or_else(|| {
            if is_top {
                args.tbl_box.top.clone()
            } else {
                args.tbl_box.inside_h.clone()
            }
        });
    let bottom = tc_borders
        .and_then(|b| parse_wml_border_side(find_wml_child(b, "bottom"), theme))
        .unwrap_or_else(|| {
            if is_bottom {
                args.tbl_box.bottom.clone()
            } else {
                args.tbl_box.inside_h.clone()
            }
        });
    let left = tc_borders
        .and_then(|b| parse_wml_border_side(find_wml_child(b, "left"), theme))
        .unwrap_or_else(|| {
            if is_left {
                args.tbl_box.left.clone()
            } else {
                args.tbl_box.inside_v.clone()
            }
        });
    let right = tc_borders
        .and_then(|b| parse_wml_border_side(find_wml_child(b, "right"), theme))
        .unwrap_or_else(|| {
            if is_right {
                args.tbl_box.right.clone()
            } else {
                args.tbl_box.inside_v.clone()
            }
        });

    let bg_color = tc_pr
        .and_then(|p| find_wml_child(p, "shd"))
        .and_then(|s| resolve_shd_hex(s, theme))
        .or_else(|| args.tbl_bg.map(str::to_owned));

    HwpxBorderFill {
        id: 0,
        left,
        right,
        top,
        bottom,
        bg_color,
    }
}

pub(super) fn parse_cell_margins_hu(mar: Option<&OoxmlElement>) -> (i64, i64, i64, i64) {
    let Some(m) = mar else {
        return (
            DEFAULT_CELL_MARGIN_HU,
            DEFAULT_CELL_MARGIN_HU,
            DEFAULT_CELL_MARGIN_HU,
            DEFAULT_CELL_MARGIN_HU,
        );
    };
    let read_side = |name: &str| -> i64 {
        find_wml_child(m, name)
            .and_then(|e| parse_wml_i32(e, "w"))
            .map_or(DEFAULT_CELL_MARGIN_HU, |tw| twips_to_hwpunit(tw.max(0)))
    };
    (
        read_side("top"),
        read_side("left"),
        read_side("bottom"),
        read_side("right"),
    )
}

pub(super) fn resolve_wml_color_attr(
    elem: &OoxmlElement,
    attr_name: &str,
    theme: &ThemeCatalog,
) -> Option<String> {
    if attr_name == "color"
        && let Some(theme_key) = elem.wml_attr("themeColor")
        && let Some(base) = theme.resolve_color(theme_key)
    {
        let tinted = rocx_layout::apply_theme_tint_shade(
            base,
            elem.wml_attr("themeTint"),
            elem.wml_attr("themeShade"),
        );
        return Some(rgb_to_hex(tinted));
    }
    let raw = elem.wml_attr(attr_name)?.trim();
    if raw.is_empty() || raw.eq_ignore_ascii_case("auto") || raw.eq_ignore_ascii_case("none") {
        return None;
    }
    super::super::units::parse_hwpx_color(raw)
}

pub(super) fn resolve_shd_hex(shd: &OoxmlElement, theme: &ThemeCatalog) -> Option<String> {
    if let Some(theme_key) = shd.wml_attr("themeFill")
        && let Some(base) = theme.resolve_color(theme_key)
    {
        let tinted = rocx_layout::apply_theme_tint_shade(
            base,
            shd.wml_attr("themeFillTint"),
            shd.wml_attr("themeFillShade"),
        );
        return Some(rgb_to_hex(tinted));
    }
    let fill = shd.wml_attr("fill")?.trim();
    if fill.is_empty() || fill.eq_ignore_ascii_case("auto") || fill.eq_ignore_ascii_case("none") {
        return None;
    }
    super::super::units::parse_hwpx_color(fill)
}

// ============================================================================
// Content HPF Manifest & Spine
// ============================================================================

pub(super) fn build_content_hpf_xml(
    sections: &[(String, String)],
    media: &[StoredBinData],
) -> Result<String, IoError> {
    let mut xml = String::with_capacity(1024);
    xml.push_str("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n");
    let _ = writeln!(
        xml,
        "<opf:package xmlns:opf=\"{HWPX_OPF_NS}\" version=\"\" unique-identifier=\"\" id=\"\">"
    );
    xml.push_str("  <opf:metadata>\n");
    xml.push_str("    <opf:title/>\n");
    xml.push_str("    <opf:language>ko</opf:language>\n");
    xml.push_str("  </opf:metadata>\n");
    xml.push_str("  <opf:manifest>\n");
    xml.push_str(
        "    <opf:item id=\"header\" href=\"header.xml\" media-type=\"application/xml\"/>\n",
    );
    for (idx, _) in sections.iter().enumerate() {
        let _ = writeln!(
            xml,
            "    <opf:item id=\"section{idx}\" href=\"section{idx}.xml\" media-type=\"application/xml\"/>"
        );
    }
    for bin in media {
        let esc_id = esc_attr_val(&bin.item_id)?;
        let esc_href = esc_attr_val(&bin.hpf_href)?;
        let esc_mime = esc_attr_val(bin.mime)?;
        let _ = writeln!(
            xml,
            "    <opf:item id=\"{esc_id}\" href=\"{esc_href}\" media-type=\"{esc_mime}\" isEmbeded=\"1\"/>"
        );
    }
    xml.push_str("  </opf:manifest>\n");
    xml.push_str("  <opf:spine>\n");
    xml.push_str("    <opf:itemref idref=\"header\" linear=\"yes\"/>\n");
    for (idx, _) in sections.iter().enumerate() {
        let _ = writeln!(
            xml,
            "    <opf:itemref idref=\"section{idx}\" linear=\"yes\"/>"
        );
    }
    xml.push_str("  </opf:spine>\n");
    xml.push_str("</opf:package>\n");
    Ok(xml)
}
