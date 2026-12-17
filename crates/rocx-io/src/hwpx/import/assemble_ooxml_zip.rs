use super::*;

pub(super) fn translate_text_elem(
    pb: &mut ParaBuilder<'_, '_>,
    t_elem: &RawXmlElement,
    char_pr_id: u32,
) -> Result<(), IoError> {
    let mut text_buf = String::new();
    for node in &t_elem.children {
        match node {
            RawXmlNode::Text(s) => text_buf.push_str(s),
            RawXmlNode::Element(ce) if is_hwpx_ns(&ce.namespace) => match ce.local_name.as_ref() {
                "nbSpace" => text_buf.push('\u{00A0}'),
                "fwSpace" => text_buf.push('\u{3000}'),
                "hyphen" => text_buf.push('-'),
                "tab" => {
                    if !text_buf.is_empty() {
                        emit_text_run(pb, char_pr_id, &text_buf)?;
                        text_buf.clear();
                    }
                    emit_simple_run_token(pb, char_pr_id, "<w:tab/>")?;
                }
                "lineBreak" => {
                    if !text_buf.is_empty() {
                        emit_text_run(pb, char_pr_id, &text_buf)?;
                        text_buf.clear();
                    }
                    emit_simple_run_token(pb, char_pr_id, "<w:br/>")?;
                }
                _ => {}
            },
            RawXmlNode::Element(_) => {}
        }
    }
    if !text_buf.is_empty() {
        emit_text_run(pb, char_pr_id, &text_buf)?;
    }
    Ok(())
}

pub(super) fn sanitize_xml_text(ctx: &mut HwpxImportCtx<'_>, raw: &str) -> String {
    if is_valid_xml_text(raw) {
        return raw.to_owned();
    }
    ctx.warn(
        ImportWarningKind::Repair,
        "stripped invalid XML control characters from HWPX text",
    );
    raw.chars()
        .filter(|&c| {
            matches!(
                c,
                '\t' | '\n' | '\r' | '\u{20}'..='\u{D7FF}' | '\u{E000}'..='\u{FFFD}' | '\u{10000}'..='\u{10FFFF}'
            )
        })
        .collect()
}

pub(super) fn emit_text_run(
    pb: &mut ParaBuilder<'_, '_>,
    char_pr_id: u32,
    raw_text: &str,
) -> Result<(), IoError> {
    let cleaned = sanitize_xml_text(pb.ctx, raw_text);
    if cleaned.is_empty() {
        return Ok(());
    }
    let mut run_xml = String::from("<w:r>");
    if let Some(cp) = pb.ctx.header.char_pr(char_pr_id) {
        write_char_pr_xml(pb.ctx.header, cp, &mut run_xml)?;
    }
    let preserve = cleaned.starts_with(char::is_whitespace)
        || cleaned.ends_with(char::is_whitespace)
        || cleaned.contains('\u{00A0}')
        || cleaned.contains('\u{3000}');
    let esc = escape_xml(&cleaned).map_err(map_store_error)?;
    if preserve {
        let _ = write!(run_xml, r#"<w:t xml:space="preserve">{esc}</w:t></w:r>"#);
    } else {
        let _ = write!(run_xml, "<w:t>{esc}</w:t></w:r>");
    }
    pb.emit_inline_xml(&run_xml);
    Ok(())
}

pub(super) fn emit_simple_run_token(
    pb: &mut ParaBuilder<'_, '_>,
    char_pr_id: u32,
    token_xml: &str,
) -> Result<(), IoError> {
    let mut run_xml = String::from("<w:r>");
    if let Some(cp) = pb.ctx.header.char_pr(char_pr_id) {
        write_char_pr_xml(pb.ctx.header, cp, &mut run_xml)?;
    }
    run_xml.push_str(token_xml);
    run_xml.push_str("</w:r>");
    pb.emit_inline_xml(&run_xml);
    Ok(())
}

pub(super) fn check_table_bounds(rows: usize, cols: usize) -> Result<(), IoError> {
    if cols > MAX_HWPX_TABLE_COLS {
        return Err(IoError::LimitExceeded(format!(
            "HWPX table column count {cols} exceeds MAX_HWPX_TABLE_COLS {MAX_HWPX_TABLE_COLS}"
        )));
    }
    if rows > MAX_HWPX_TABLE_ROWS {
        return Err(IoError::LimitExceeded(format!(
            "HWPX table row count {rows} exceeds MAX_HWPX_TABLE_ROWS {MAX_HWPX_TABLE_ROWS}"
        )));
    }
    Ok(())
}

pub(super) fn parse_one_cell<'a>(
    tc_elem: &'a RawXmlElement,
    default_row: usize,
    default_col: usize,
) -> Result<ParsedCell<'a>, IoError> {
    let addr = find_child(tc_elem, "cellAddr");
    let col_addr = addr
        .and_then(|a| parse_u32_attr(a, "colAddr"))
        .map_or(default_col, |v| v as usize);
    let row_addr = addr
        .and_then(|a| parse_u32_attr(a, "rowAddr"))
        .map_or(default_row, |v| v as usize);

    let span = find_child(tc_elem, "cellSpan");
    let col_span = span
        .and_then(|s| parse_u32_attr(s, "colSpan"))
        .map_or(1, |v| (v as usize).max(1));
    let row_span = span
        .and_then(|s| parse_u32_attr(s, "rowSpan"))
        .map_or(1, |v| (v as usize).max(1));

    check_table_bounds(
        row_addr.saturating_add(row_span),
        col_addr.saturating_add(col_span),
    )?;

    let width_twips = find_child(tc_elem, "cellSz")
        .and_then(|sz| parse_i64_attr(sz, "width"))
        .map_or(DEFAULT_COL_WIDTH_TWIPS, |hu| hwpunit_to_twips(hu).max(120));

    let margins_twips = find_child(tc_elem, "cellMargin").map(|m| {
        let top = parse_i64_attr(m, "top").map_or(0, |v| hwpunit_to_twips(v).max(0));
        let left = parse_i64_attr(m, "left").map_or(0, |v| hwpunit_to_twips(v).max(0));
        let bottom = parse_i64_attr(m, "bottom").map_or(0, |v| hwpunit_to_twips(v).max(0));
        let right = parse_i64_attr(m, "right").map_or(0, |v| hwpunit_to_twips(v).max(0));
        (top, left, bottom, right)
    });

    Ok(ParsedCell {
        col_addr,
        row_addr,
        col_span,
        row_span,
        width_twips,
        border_fill_id: parse_u32_attr(tc_elem, "borderFillIDRef").unwrap_or(0),
        margins_twips,
        sub_list: find_child(tc_elem, "subList"),
    })
}

pub(super) fn parse_hwpx_table<'a>(
    ctx: &HwpxImportCtx<'_>,
    tbl_elem: &'a RawXmlElement,
    depth: usize,
) -> Result<ParsedTable<'a>, IoError> {
    if depth >= MAX_HWPX_NESTING_DEPTH {
        return Err(IoError::LimitExceeded(format!(
            "HWPX table nesting depth exceeds MAX_HWPX_NESTING_DEPTH {MAX_HWPX_NESTING_DEPTH}"
        )));
    }
    let declared_rows = parse_u32_attr(tbl_elem, "rowCnt").unwrap_or(0) as usize;
    let declared_cols = parse_u32_attr(tbl_elem, "colCnt").unwrap_or(0) as usize;
    check_table_bounds(declared_rows, declared_cols)?;

    let mut cells = Vec::new();
    let mut max_row = declared_rows;
    let mut max_col = declared_cols;

    for (r_idx, tr_elem) in child_elements(tbl_elem)
        .filter(|ce| is_hwpx_elem(ce, "tr"))
        .enumerate()
    {
        ctx.cancel.check()?;
        check_table_bounds(r_idx + 1, max_col)?;
        for (c_idx, tc_elem) in child_elements(tr_elem)
            .filter(|ce| is_hwpx_elem(ce, "tc"))
            .enumerate()
        {
            let cell = parse_one_cell(tc_elem, r_idx, c_idx)?;
            max_row = max_row.max(cell.row_addr.saturating_add(cell.row_span));
            max_col = max_col.max(cell.col_addr.saturating_add(cell.col_span));
            check_table_bounds(max_row, max_col)?;
            cells.push(cell);
        }
    }

    let num_rows = max_row.max(1);
    let num_cols = max_col.max(1);
    check_table_bounds(num_rows, num_cols)?;

    let mut col_widths_twips = vec![0i32; num_cols];
    for cell in &cells {
        if cell.col_span == 1 && cell.col_addr < num_cols && col_widths_twips[cell.col_addr] == 0 {
            col_widths_twips[cell.col_addr] = cell.width_twips;
        }
    }
    for cell in &cells {
        if cell.col_span > 1 {
            let per_col = (cell.width_twips / i32::try_from(cell.col_span).unwrap_or(1)).max(120);
            for w in col_widths_twips
                .iter_mut()
                .take(cell.col_addr.saturating_add(cell.col_span).min(num_cols))
                .skip(cell.col_addr)
            {
                if *w == 0 {
                    *w = per_col;
                }
            }
        }
    }
    for w in &mut col_widths_twips {
        if *w == 0 {
            *w = DEFAULT_COL_WIDTH_TWIPS;
        }
    }

    let mut grid = vec![vec![None; num_cols]; num_rows];
    for (idx, cell) in cells.iter().enumerate() {
        let r_end = cell.row_addr.saturating_add(cell.row_span).min(num_rows);
        let c_end = cell.col_addr.saturating_add(cell.col_span).min(num_cols);
        for (r, row_slots) in grid.iter_mut().enumerate().take(r_end).skip(cell.row_addr) {
            for (c, slot) in row_slots
                .iter_mut()
                .enumerate()
                .take(c_end)
                .skip(cell.col_addr)
            {
                if slot.is_some() {
                    continue;
                }
                *slot = if r == cell.row_addr && c == cell.col_addr {
                    Some(CellSlot::Origin(idx))
                } else if c == cell.col_addr {
                    Some(CellSlot::VSpanCont {
                        origin_idx: idx,
                        col_span: cell.col_span,
                    })
                } else {
                    Some(CellSlot::HSpanCovered)
                };
            }
        }
    }

    Ok(ParsedTable {
        num_rows,
        num_cols,
        border_fill_id: parse_u32_attr(tbl_elem, "borderFillIDRef").unwrap_or(0),
        col_widths_twips,
        cells,
        grid,
    })
}

pub(super) fn write_tbl_pr_xml(parsed: &ParsedTable<'_>, header: &HwpxHeader, out: &mut String) {
    let total_w: i32 = parsed
        .col_widths_twips
        .iter()
        .fold(0i32, |acc, &w| acc.saturating_add(w));
    let _ = write!(out, r#"<w:tblPr><w:tblW w:w="{total_w}" w:type="dxa"/>"#);
    if parsed.border_fill_id > 0
        && let Some(bf) = header.border_fill(parsed.border_fill_id)
        && border_fill_has_visible_border(bf)
    {
        out.push_str("<w:tblBorders>");
        write_border_edge("top", &bf.top, out);
        write_border_edge("left", &bf.left, out);
        write_border_edge("bottom", &bf.bottom, out);
        write_border_edge("right", &bf.right, out);
        out.push_str("</w:tblBorders>");
    }
    out.push_str(r#"<w:tblLayout w:type="fixed"/></w:tblPr>"#);
}

pub(super) fn write_cell_borders_and_shd(
    header: &HwpxHeader,
    border_fill_id: u32,
    out: &mut String,
) {
    if border_fill_id == 0 {
        return;
    }
    let Some(bf) = header.border_fill(border_fill_id) else {
        return;
    };
    if border_fill_has_visible_border(bf) {
        out.push_str("<w:tcBorders>");
        write_border_edge("top", &bf.top, out);
        write_border_edge("left", &bf.left, out);
        write_border_edge("bottom", &bf.bottom, out);
        write_border_edge("right", &bf.right, out);
        out.push_str("</w:tcBorders>");
    }
    write_border_fill_shd(bf, false, out);
}

pub(super) fn translate_table(
    ctx: &mut HwpxImportCtx<'_>,
    tbl_elem: &RawXmlElement,
    scope: RelScope,
    depth: usize,
    out: &mut String,
) -> Result<(), IoError> {
    let parsed = parse_hwpx_table(ctx, tbl_elem, depth)?;
    out.push_str("<w:tbl>");
    write_tbl_pr_xml(&parsed, ctx.header, out);
    out.push_str("<w:tblGrid>");
    for &w in &parsed.col_widths_twips {
        let _ = write!(out, r#"<w:gridCol w:w="{w}"/>"#);
    }
    out.push_str("</w:tblGrid>");

    for r in 0..parsed.num_rows {
        out.push_str("<w:tr>");
        for c in 0..parsed.num_cols {
            match parsed.grid[r][c] {
                Some(CellSlot::Origin(idx)) => {
                    let cell = &parsed.cells[idx];
                    render_table_cell(ctx, cell, scope, depth, out)?;
                }
                Some(CellSlot::VSpanCont {
                    origin_idx,
                    col_span,
                }) => {
                    let origin = &parsed.cells[origin_idx];
                    render_vmerge_cont_cell(ctx.header, origin, col_span, out);
                }
                Some(CellSlot::HSpanCovered) => {}
                None => {
                    let w = parsed.col_widths_twips[c];
                    let _ = write!(
                        out,
                        r#"<w:tc><w:tcPr><w:tcW w:w="{w}" w:type="dxa"/></w:tcPr><w:p/></w:tc>"#
                    );
                }
            }
        }
        out.push_str("</w:tr>");
    }
    out.push_str("</w:tbl>");
    Ok(())
}

pub(super) fn render_table_cell(
    ctx: &mut HwpxImportCtx<'_>,
    cell: &ParsedCell<'_>,
    scope: RelScope,
    depth: usize,
    out: &mut String,
) -> Result<(), IoError> {
    let _ = write!(
        out,
        r#"<w:tc><w:tcPr><w:tcW w:w="{}" w:type="dxa"/>"#,
        cell.width_twips
    );
    if cell.col_span > 1 {
        let _ = write!(out, r#"<w:gridSpan w:val="{}"/>"#, cell.col_span);
    }
    if cell.row_span > 1 {
        out.push_str(r#"<w:vMerge w:val="restart"/>"#);
    }
    write_cell_borders_and_shd(ctx.header, cell.border_fill_id, out);
    if let Some((top, left, bottom, right)) = cell.margins_twips {
        let _ = write!(
            out,
            r#"<w:tcMar><w:top w:w="{top}" w:type="dxa"/><w:left w:w="{left}" w:type="dxa"/><w:bottom w:w="{bottom}" w:type="dxa"/><w:right w:w="{right}" w:type="dxa"/></w:tcMar>"#
        );
    }
    out.push_str("</w:tcPr>");

    let mut cell_body = String::new();
    if let Some(sub) = cell.sub_list {
        translate_block_container(ctx, sub, scope, depth + 1, None, &mut cell_body)?;
    }
    if cell_body.is_empty() || !cell_body.ends_with("</w:p>") {
        cell_body.push_str("<w:p/>");
    }
    out.push_str(&cell_body);
    out.push_str("</w:tc>");
    Ok(())
}

pub(super) fn render_vmerge_cont_cell(
    header: &HwpxHeader,
    origin: &ParsedCell<'_>,
    col_span: usize,
    out: &mut String,
) {
    let _ = write!(
        out,
        r#"<w:tc><w:tcPr><w:tcW w:w="{}" w:type="dxa"/>"#,
        origin.width_twips
    );
    if col_span > 1 {
        let _ = write!(out, r#"<w:gridSpan w:val="{col_span}"/>"#);
    }
    out.push_str("<w:vMerge/>");
    write_cell_borders_and_shd(header, origin.border_fill_id, out);
    out.push_str("</w:tcPr><w:p/></w:tc>");
}

// ============================================================================
// Images (<hp:pic>) & Notes (<hp:footNote>, <hp:endNote>)
// ============================================================================

pub(super) fn classify_raster_ext(
    path: &str,
    media_type: Option<&str>,
) -> Option<(&'static str, &'static str)> {
    let ext = path.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase());
    match ext.as_deref() {
        Some("png") => Some(("png", "image/png")),
        Some("jpg") => Some(("jpg", "image/jpeg")),
        Some("jpeg") => Some(("jpeg", "image/jpeg")),
        Some("gif") => Some(("gif", "image/gif")),
        Some("bmp") => Some(("bmp", "image/bmp")),
        Some("webp") => Some(("webp", "image/webp")),
        _ => match media_type.map(str::trim) {
            Some("image/png") => Some(("png", "image/png")),
            Some("image/jpeg" | "image/jpg") => Some(("jpeg", "image/jpeg")),
            Some("image/gif") => Some(("gif", "image/gif")),
            Some("image/bmp") => Some(("bmp", "image/bmp")),
            Some("image/webp") => Some(("webp", "image/webp")),
            _ => None,
        },
    }
}

pub(super) fn resolve_binary_item<'a>(
    ctx: &'a HwpxImportCtx<'_>,
    id_ref: &str,
) -> Option<(&'a str, &'a [u8])> {
    if let Some(target_path) = ctx.manifest_items.get(id_ref)
        && let Some(found) = find_archive_entry(ctx.archive, target_path)
    {
        return Some(found);
    }
    if let Some(found) = find_archive_entry(ctx.archive, id_ref) {
        return Some(found);
    }
    let id_lower = id_ref.to_ascii_lowercase();
    for (path, bytes) in &ctx.archive.entries {
        let key = part_name_key(path);
        if let Some(after) = key.strip_prefix("bindata/") {
            let stem = after.rsplit_once('.').map_or(after, |(s, _)| s);
            if stem == id_lower || after == id_lower {
                return Some((path.as_str(), bytes.as_slice()));
            }
        }
    }
    None
}

pub(super) fn read_pic_dimensions_emu(
    pic_elem: &RawXmlElement,
    img_bytes: &[u8],
    mime: &'static str,
) -> (i64, i64) {
    let sz_elem = find_child(pic_elem, "curSz")
        .or_else(|| find_child(pic_elem, "orgSz"))
        .or_else(|| find_child(pic_elem, "sz"));
    if let Some(sz) = sz_elem {
        let w = parse_i64_attr(sz, "width").unwrap_or(0);
        let h = parse_i64_attr(sz, "height").unwrap_or(0);
        if w > 0 && h > 0 {
            return (hwpunit_to_emu(w).max(1), hwpunit_to_emu(h).max(1));
        }
    }
    if let Some((w_pt, h_pt)) = probe_image_natural_size_pt(img_bytes, Some(mime)) {
        #[allow(clippy::cast_possible_truncation)]
        let cx = ((w_pt * EMU_PER_PT).round() as i64).max(1);
        #[allow(clippy::cast_possible_truncation)]
        let cy = ((h_pt * EMU_PER_PT).round() as i64).max(1);
        return (cx, cy);
    }
    (DEFAULT_IMAGE_W_EMU, DEFAULT_IMAGE_H_EMU)
}

pub(super) fn translate_pic(
    ctx: &mut HwpxImportCtx<'_>,
    pic_elem: &RawXmlElement,
    scope: RelScope,
    out: &mut String,
) -> Result<(), IoError> {
    if ctx.image_count >= MAX_HWPX_IMAGES {
        return Err(IoError::LimitExceeded(format!(
            "HWPX embedded image count exceeds MAX_HWPX_IMAGES {MAX_HWPX_IMAGES}"
        )));
    }
    ctx.image_count = ctx.image_count.saturating_add(1);

    let id_ref = find_child(pic_elem, "img")
        .and_then(|img| hwpx_attr(img, "binaryItemIDRef"))
        .or_else(|| hwpx_attr(pic_elem, "binaryItemIDRef"))
        .map(str::trim)
        .filter(|s| !s.is_empty());

    let Some(id_ref) = id_ref else {
        ctx.warn(
            ImportWarningKind::UnreadablePart,
            "omitted `<hp:pic>` missing `binaryItemIDRef`",
        );
        return Ok(());
    };

    let Some((src_path, img_bytes)) = resolve_binary_item(ctx, id_ref) else {
        ctx.warn(
            ImportWarningKind::UnreadablePart,
            format!("missing HWPX binary image `{id_ref}`"),
        );
        return Ok(());
    };
    let src_path = src_path.to_owned();
    let img_bytes = img_bytes.to_vec();

    if img_bytes.len() > MAX_IMAGE_BYTES || img_bytes.len() > ctx.limits.max_part_bytes {
        ctx.warn(
            ImportWarningKind::Truncated,
            format!("image `{src_path}` exceeds maximum image size limit"),
        );
        return Ok(());
    }

    let media_type = ctx
        .archive
        .manifest_media_types
        .get(&src_path)
        .map(String::as_str);
    let Some((ext, mime)) = classify_raster_ext(&src_path, media_type) else {
        ctx.warn(
            ImportWarningKind::Loss,
            format!("omitted unsupported HWPX image format `{src_path}`"),
        );
        return Ok(());
    };

    let (cx, cy) = read_pic_dimensions_emu(pic_elem, &img_bytes, mime);
    let file_name = if let Some(existing) = ctx.media_by_source.get(&src_path) {
        existing.clone()
    } else {
        ctx.next_img_id = ctx.next_img_id.saturating_add(1);
        let pic_id = ctx.next_img_id;
        let fname = format!("img_{pic_id}.{ext}");
        let part = format!("word/media/{fname}");
        ctx.media_exts.insert((ext, mime));
        ctx.media_files.push((part, img_bytes));
        ctx.media_by_source.insert(src_path, fname.clone());
        fname
    };

    let pic_id = ctx.image_count;
    let rel_id = ctx.alloc_rel(scope, REL_TYPE_IMAGE, format!("media/{file_name}"), false);
    let _ = write!(
        out,
        r#"<w:r><w:drawing><wp:inline xmlns:wp="{WP_NS}" distT="0" distB="0" distL="0" distR="0"><wp:extent cx="{cx}" cy="{cy}"/><wp:docPr id="{pic_id}" name="Picture {pic_id}"/><a:graphic xmlns:a="{DRAWINGML_NS}"><a:graphicData uri="http://schemas.openxmlformats.org/drawingml/2006/picture"><pic:pic xmlns:pic="{PIC_NS}"><pic:nvPicPr><pic:cNvPr id="{pic_id}" name="Picture {pic_id}"/><pic:cNvPicPr/></pic:nvPicPr><pic:blipFill><a:blip r:embed="{rel_id}" xmlns:r="{RELS_NS}"/><a:stretch><a:fillRect/></a:stretch></pic:blipFill><pic:spPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="{cx}" cy="{cy}"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom></pic:spPr></pic:pic></a:graphicData></a:graphic></wp:inline></w:drawing></w:r>"#
    );
    Ok(())
}

pub(super) fn translate_note(
    ctx: &mut HwpxImportCtx<'_>,
    note_elem: &RawXmlElement,
    is_endnote: bool,
    depth: usize,
    out: &mut String,
) -> Result<(), IoError> {
    if depth >= MAX_HWPX_NESTING_DEPTH {
        return Err(IoError::LimitExceeded(format!(
            "HWPX note nesting depth exceeds MAX_HWPX_NESTING_DEPTH {MAX_HWPX_NESTING_DEPTH}"
        )));
    }
    let scope = if is_endnote {
        RelScope::Endnote
    } else {
        RelScope::Footnote
    };
    let id = if is_endnote {
        u32::try_from(ctx.endnotes.len() + 1).unwrap_or(u32::MAX)
    } else {
        u32::try_from(ctx.footnotes.len() + 1).unwrap_or(u32::MAX)
    };

    let mut body_xml = String::new();
    if let Some(sub) = find_child(note_elem, "subList") {
        translate_block_container(ctx, sub, scope, depth + 1, None, &mut body_xml)?;
    } else {
        translate_block_container(ctx, note_elem, scope, depth + 1, None, &mut body_xml)?;
    }
    if body_xml.is_empty() {
        body_xml.push_str("<w:p/>");
    }

    let item = NoteItem { id, body_xml };
    if is_endnote {
        ctx.endnotes.push(item);
        let _ = write!(out, r#"<w:r><w:endnoteReference w:id="{id}"/></w:r>"#);
    } else {
        ctx.footnotes.push(item);
        let _ = write!(out, r#"<w:r><w:footnoteReference w:id="{id}"/></w:r>"#);
    }
    Ok(())
}

// ============================================================================
// OPC Package Assembly
// ============================================================================

pub(super) fn build_notes_part_xml(notes: &[NoteItem], is_endnotes: bool) -> String {
    let (root_tag, item_tag) = if is_endnotes {
        ("w:endnotes", "w:endnote")
    } else {
        ("w:footnotes", "w:footnote")
    };
    let mut xml = format!(
        r#"{XML_HEADER}<{root_tag} xmlns:w="{WML_NS}" xmlns:r="{RELS_NS}" xmlns:wp="{WP_NS}" xmlns:a="{DRAWINGML_NS}" xmlns:pic="{PIC_NS}">"#
    );
    let _ = write!(
        xml,
        r#"<{item_tag} w:type="separator" w:id="-1"><w:p><w:r><w:separator/></w:r></w:p></{item_tag}><{item_tag} w:type="continuationSeparator" w:id="0"><w:p><w:r><w:continuationSeparator/></w:r></w:p></{item_tag}>"#
    );
    for note in notes {
        let _ = write!(
            xml,
            r#"<{item_tag} w:id="{}">{}</{item_tag}>"#,
            note.id, note.body_xml
        );
    }
    let _ = write!(xml, "</{root_tag}>");
    xml
}

pub(super) fn build_content_types_xml(
    media_exts: &BTreeSet<(&'static str, &'static str)>,
    overrides: &[(String, &'static str)],
) -> String {
    let mut xml = format!(
        r#"{XML_HEADER}<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="{CONTENT_TYPE_XML}"/>"#
    );
    for (ext, mime) in media_exts {
        let _ = write!(xml, r#"<Default Extension="{ext}" ContentType="{mime}"/>"#);
    }
    for (part_name, content_type) in overrides {
        let _ = write!(
            xml,
            r#"<Override PartName="{part_name}" ContentType="{content_type}"/>"#
        );
    }
    xml.push_str("</Types>");
    xml
}

pub(super) fn assemble_ooxml_zip(
    ctx: &mut HwpxImportCtx<'_>,
    body_inner: &str,
) -> Result<Vec<u8>, IoError> {
    let doc_xml = format!(
        r#"{XML_HEADER}<w:document xmlns:w="{WML_NS}" xmlns:r="{RELS_NS}" xmlns:wp="{WP_NS}" xmlns:a="{DRAWINGML_NS}" xmlns:pic="{PIC_NS}"><w:body>{body_inner}</w:body></w:document>"#
    );
    let styles_xml = build_styles_xml(ctx.header, &ctx.style_id_map)?;
    let numbering_xml = build_numbering_xml(ctx.header, &ctx.num_id_map)?;
    let mut settings_inner = String::new();
    if ctx.mirror_margins {
        settings_inner.push_str("<w:mirrorMargins/>");
    }
    if ctx.has_even_hf {
        settings_inner.push_str("<w:evenAndOddHeaders/>");
    }
    let settings_xml = if settings_inner.is_empty() {
        format!(r#"{XML_HEADER}<w:settings xmlns:w="{WML_NS}"/>"#)
    } else {
        format!(r#"{XML_HEADER}<w:settings xmlns:w="{WML_NS}">{settings_inner}</w:settings>"#)
    };

    ctx.doc_rels
        .alloc_rel(REL_TYPE_STYLES, "styles.xml".to_owned(), false);
    ctx.doc_rels
        .alloc_rel(REL_TYPE_SETTINGS, "settings.xml".to_owned(), false);

    let mut overrides: Vec<(String, &'static str)> = vec![
        ("/word/document.xml".to_owned(), CONTENT_TYPE_DOCUMENT_MAIN),
        ("/word/styles.xml".to_owned(), CONTENT_TYPE_STYLES),
        ("/word/settings.xml".to_owned(), CONTENT_TYPE_SETTINGS),
    ];

    let mut parts: BTreeMap<String, Vec<u8>> = BTreeMap::new();
    parts.insert("word/document.xml".to_owned(), doc_xml.into_bytes());
    parts.insert("word/styles.xml".to_owned(), styles_xml.into_bytes());
    parts.insert("word/settings.xml".to_owned(), settings_xml.into_bytes());

    if let Some(num_xml) = numbering_xml {
        ctx.doc_rels
            .alloc_rel(REL_TYPE_NUMBERING, "numbering.xml".to_owned(), false);
        overrides.push(("/word/numbering.xml".to_owned(), CONTENT_TYPE_NUMBERING));
        parts.insert("word/numbering.xml".to_owned(), num_xml.into_bytes());
    }
    if !ctx.footnotes.is_empty() {
        ctx.doc_rels
            .alloc_rel(REL_TYPE_FOOTNOTES, "footnotes.xml".to_owned(), false);
        overrides.push(("/word/footnotes.xml".to_owned(), CONTENT_TYPE_FOOTNOTES));
        parts.insert(
            "word/footnotes.xml".to_owned(),
            build_notes_part_xml(&ctx.footnotes, false).into_bytes(),
        );
    }
    if !ctx.endnotes.is_empty() {
        ctx.doc_rels
            .alloc_rel(REL_TYPE_ENDNOTES, "endnotes.xml".to_owned(), false);
        overrides.push(("/word/endnotes.xml".to_owned(), CONTENT_TYPE_ENDNOTES));
        parts.insert(
            "word/endnotes.xml".to_owned(),
            build_notes_part_xml(&ctx.endnotes, true).into_bytes(),
        );
    }

    for (path, xml) in &ctx.header_parts {
        overrides.push((format!("/{path}"), CONTENT_TYPE_HEADER));
        parts.insert(path.clone(), xml.as_bytes().to_vec());
    }
    for (path, xml) in &ctx.footer_parts {
        overrides.push((format!("/{path}"), CONTENT_TYPE_FOOTER));
        parts.insert(path.clone(), xml.as_bytes().to_vec());
    }
    for (path, xml) in &ctx.part_rels {
        parts.insert(path.clone(), xml.as_bytes().to_vec());
    }
    for (rels_path, alloc) in [
        ("word/_rels/footnotes.xml.rels", &ctx.footnote_rels),
        ("word/_rels/endnotes.xml.rels", &ctx.endnote_rels),
    ] {
        if !alloc.is_empty() {
            parts.insert(rels_path.to_owned(), alloc.to_xml()?.into_bytes());
        }
    }
    for (path, media_bytes) in &ctx.media_files {
        parts.insert(path.clone(), media_bytes.clone());
    }

    let mut root_rels = PartRelAlloc::default();
    root_rels.alloc_rel(
        REL_TYPE_OFFICE_DOCUMENT,
        "word/document.xml".to_owned(),
        false,
    );
    parts.insert("_rels/.rels".to_owned(), root_rels.to_xml()?.into_bytes());
    parts.insert(
        "word/_rels/document.xml.rels".to_owned(),
        ctx.doc_rels.to_xml()?.into_bytes(),
    );

    let ct_xml = build_content_types_xml(&ctx.media_exts, &overrides);
    parts.insert("[Content_Types].xml".to_owned(), ct_xml.into_bytes());

    let entries: Vec<(String, &[u8])> = parts
        .iter()
        .map(|(k, v)| (k.clone(), v.as_slice()))
        .collect();
    write_zip_deterministic(&entries).map_err(map_store_error)
}
