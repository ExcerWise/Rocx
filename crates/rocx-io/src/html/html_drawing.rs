use super::*;

/// Clears run formatting that is already implied by emitting `<h1..6>` or `<pre><code>`,
/// so export does not materialize heading bold/size or code-block monospace/size as inline tags.
pub(super) fn strip_block_implied_run_style(
    base_run: &mut HtmlRunStyle,
    outline_lvl: Option<u8>,
    is_code_block: bool,
) {
    if let Some(lvl) = outline_lvl {
        base_run.bold = false;
        if base_run.font_size_hp == HEADING_FONT_SIZES_HP.get(usize::from(lvl.min(5))).copied() {
            base_run.font_size_hp = None;
        }
    } else if is_code_block {
        base_run.monospace = false;
        if base_run.font_size_hp == Some(CODE_BLOCK_FONT_SIZE_HP) {
            base_run.font_size_hp = None;
        }
    }
}

pub(super) fn collect_body_list_sequence(
    children: &[OoxmlNode],
    depth: usize,
    styles: &BTreeMap<String, StyleDefinition>,
    default_para_id: Option<&str>,
    sequence: &mut Vec<(String, u8)>,
) {
    if depth > MAX_WALK_DEPTH {
        return;
    }
    for node in children {
        let Some(elem) = node.as_element() else {
            continue;
        };
        if is_deleted_elem(elem) || elem.is_wml("sectPr") {
            continue;
        }
        if elem.kind == NodeKind::Paragraph || elem.is_wml("p") {
            let p_pr = find_wml_child(elem, "pPr");
            let style_id = p_pr
                .and_then(|p| find_wml_child(p, "pStyle"))
                .and_then(|s| s.wml_attr("val"))
                .or(default_para_id);
            let chain = style_id
                .map(|id| resolve_style_chain_from_map(styles, id))
                .unwrap_or_default();
            if let Some((num_id, ilvl)) = resolve_num_pr(p_pr, &chain) {
                sequence.push((num_id, ilvl));
            }
        } else if elem.kind == NodeKind::ContentControl || elem.is_wml("sdt") {
            if let Some(content) = elem
                .children
                .iter()
                .filter_map(OoxmlNode::as_element)
                .find(|c| c.kind == NodeKind::ContentControlContent || c.is_wml("sdtContent"))
            {
                collect_body_list_sequence(
                    &content.children,
                    depth + 1,
                    styles,
                    default_para_id,
                    sequence,
                );
            }
        } else if is_inserted_wrapper(elem) {
            collect_body_list_sequence(
                &elem.children,
                depth + 1,
                styles,
                default_para_id,
                sequence,
            );
        }
    }
}

pub(super) fn resolve_style_chain_from_map(
    styles: &BTreeMap<String, StyleDefinition>,
    start_id: &str,
) -> Vec<StyleDefinition> {
    let mut chain = Vec::new();
    let mut seen = BTreeSet::new();
    let mut cur = Some(start_id.to_owned());
    while let Some(id) = cur {
        if chain.len() >= MAX_STYLE_CHAIN_DEPTH || !seen.insert(id.clone()) {
            break;
        }
        let Some(def) = styles.get(&id) else {
            break;
        };
        cur = def.based_on.clone();
        chain.push(def.clone());
    }
    chain
}

pub(super) fn list_level_continues(num_id: &str, lvl: u8, remaining: &[(String, u8)]) -> bool {
    for (id, ilvl) in remaining {
        if id == num_id {
            return *ilvl >= lvl;
        }
        if *ilvl <= lvl {
            return false;
        }
    }
    false
}

pub(super) fn flush_finished_lists(
    ctx: &mut HtmlExportCtx<'_>,
    max_keep_depth: Option<usize>,
    out: &mut String,
) {
    if ctx.in_table_cell {
        ctx.flush_lists(out);
        return;
    }
    while let Some(top) = ctx.list_stack.last() {
        let should_keep = if max_keep_depth.is_some_and(|d| ctx.list_stack.len() > d) {
            false
        } else {
            let lvl = u8::try_from(ctx.list_stack.len() - 1).unwrap_or(MAX_WORD_LIST_LEVEL);
            let remaining = ctx.list_sequence.get(ctx.list_cursor..).unwrap_or(&[]);
            list_level_continues(&top.num_id, lvl, remaining)
        };
        if should_keep {
            break;
        }
        pop_open_html_list(ctx, out);
    }
}

pub(super) fn pop_open_html_list(ctx: &mut HtmlExportCtx<'_>, out: &mut String) {
    if let Some(item) = ctx.list_stack.pop() {
        if item.li_open {
            out.push_str("</li>");
        }
        out.push_str(if item.ordered { "</ol>" } else { "</ul>" });
    }
}

pub(super) fn emit_html_list_item(
    num_id: &str,
    ilvl: u8,
    style_attr: &str,
    inline_buf: &str,
    ctx: &mut HtmlExportCtx<'_>,
    out: &mut String,
) {
    let ordered = ctx.list_ordered.get(num_id).copied().unwrap_or(false);
    let target_depth = usize::from(ilvl.min(MAX_WORD_LIST_LEVEL)) + 1;

    while ctx.list_stack.len() > target_depth {
        pop_open_html_list(ctx, out);
    }

    if ctx.list_stack.len() == target_depth
        && let Some(top) = ctx.list_stack.last()
        && (top.num_id != num_id || top.ordered != ordered)
    {
        pop_open_html_list(ctx, out);
    }

    while ctx.list_stack.len() < target_depth {
        if let Some(parent) = ctx.list_stack.last_mut()
            && !parent.li_open
        {
            out.push_str("<li>");
            parent.li_open = true;
        }
        out.push_str(if ordered { "<ol>" } else { "<ul>" });
        ctx.list_stack.push(OpenHtmlList {
            num_id: num_id.to_owned(),
            ordered,
            li_open: false,
        });
    }

    if let Some(top) = ctx.list_stack.last_mut() {
        if top.li_open {
            out.push_str("</li>");
        }
        let _ = write!(out, "<li{style_attr}>{inline_buf}");
        top.li_open = true;
    }
}

pub(super) fn para_left_indent_twips(p_pr: Option<&OoxmlElement>) -> Option<i32> {
    let pr = p_pr?;
    let ind = find_wml_child(pr, "ind")?;
    ind.wml_attr("left")
        .and_then(|s| s.trim().parse::<i32>().ok())
        .filter(|&v| v > 0)
}

pub(super) fn build_para_inline_css(
    p_pr: Option<&OoxmlElement>,
    list_indent_offset_twips: i32,
) -> String {
    let Some(pr) = p_pr else {
        return String::new();
    };
    let mut parts = Vec::new();
    if let Some(jc) = find_wml_child(pr, "jc").and_then(|e| e.wml_attr("val")) {
        let align = match jc.trim() {
            "center" => Some(HtmlAlign::Center),
            "right" | "end" => Some(HtmlAlign::Right),
            "both" => Some(HtmlAlign::Both),
            _ => None,
        };
        if let Some(a) = align {
            parts.push(format!("text-align:{}", a.as_css()));
        }
    }
    if let Some(left) = para_left_indent_twips(Some(pr))
        .map(|v| v.saturating_sub(list_indent_offset_twips))
        .filter(|&v| v > 0)
    {
        let pt = f64::from(left) / 20.0;
        let formatted = format!("{pt:.2}");
        let trimmed = formatted.trim_end_matches('0').trim_end_matches('.');
        parts.push(format!("margin-left:{trimmed}pt"));
    }
    parts.join(";")
}

pub(super) fn has_bottom_p_bdr(p_pr: &OoxmlElement) -> bool {
    find_wml_child(p_pr, "pBdr")
        .and_then(|b| find_wml_child(b, "bottom"))
        .is_some()
}

pub(super) fn para_contains_page_break(para: &OoxmlElement) -> bool {
    para.children.iter().any(|n| {
        n.as_element().is_some_and(|r| {
            r.is_wml("r")
                && r.children.iter().any(|rn| {
                    rn.as_element()
                        .is_some_and(|c| c.is_wml("br") && c.wml_attr("type") == Some("page"))
                })
        })
    })
}

pub(super) fn emit_html_inlines(
    children: &[OoxmlNode],
    depth: usize,
    owner_part: &PartId,
    base_run: &HtmlRunStyle,
    ctx: &mut HtmlExportCtx<'_>,
    out: &mut String,
) -> Result<(), IoError> {
    if depth > MAX_WALK_DEPTH {
        return Ok(());
    }
    for node in children {
        ctx.cancel.check()?;
        let Some(elem) = node.as_element() else {
            continue;
        };
        if is_deleted_elem(elem) || elem.is_wml("pPr") {
            continue;
        }
        if elem.kind == NodeKind::Run || elem.is_wml("r") {
            emit_html_run(elem, owner_part, base_run, ctx, out)?;
        } else if elem.kind == NodeKind::Hyperlink || elem.is_wml("hyperlink") {
            emit_html_hyperlink(elem, depth + 1, owner_part, base_run, ctx, out)?;
        } else if elem.kind == NodeKind::ContentControl || elem.is_wml("sdt") {
            if let Some(content) = elem
                .children
                .iter()
                .filter_map(OoxmlNode::as_element)
                .find(|c| c.kind == NodeKind::ContentControlContent || c.is_wml("sdtContent"))
            {
                emit_html_inlines(&content.children, depth + 1, owner_part, base_run, ctx, out)?;
            }
        } else if is_inserted_wrapper(elem) || elem.is_wml("fldSimple") {
            emit_html_inlines(&elem.children, depth + 1, owner_part, base_run, ctx, out)?;
        }
    }
    Ok(())
}

pub(super) fn emit_html_hyperlink(
    link: &OoxmlElement,
    depth: usize,
    owner_part: &PartId,
    base_run: &HtmlRunStyle,
    ctx: &mut HtmlExportCtx<'_>,
    out: &mut String,
) -> Result<(), IoError> {
    let mut inner = String::new();
    emit_html_inlines(&link.children, depth, owner_part, base_run, ctx, &mut inner)?;
    let url = link
        .attr(&XmlNamespace::Rels, "id")
        .and_then(|rid| {
            ctx.pkg
                .relationships()
                .for_owner(Some(owner_part))
                .iter()
                .find(|r| r.id == rid && r.rel_type == REL_TYPE_HYPERLINK)
        })
        .and_then(|r| sanitize_hyperlink_url(&r.raw_target));
    if let Some(safe) = url {
        let esc = escape_clean_xml_attr(&safe)?;
        let _ = write!(out, "<a href=\"{esc}\">{inner}</a>");
    } else if let Some(anchor) = link.wml_attr("anchor").filter(|a| is_safe_fragment_id(a)) {
        let esc = escape_clean_xml_attr(anchor)?;
        let _ = write!(out, "<a href=\"#{esc}\">{inner}</a>");
    } else {
        out.push_str(&inner);
    }
    Ok(())
}

pub(super) fn emit_html_run(
    run: &OoxmlElement,
    owner_part: &PartId,
    base_run: &HtmlRunStyle,
    ctx: &mut HtmlExportCtx<'_>,
    out: &mut String,
) -> Result<(), IoError> {
    let mut style = base_run.clone();
    if let Some(r_pr) = find_wml_child(run, "rPr") {
        if let Some(rs) = find_wml_child(r_pr, "rStyle").and_then(|e| e.wml_attr("val")) {
            let chain = ctx.resolve_style_chain(rs);
            for def in chain.iter().rev() {
                apply_props_to_run_style(&def.r_pr, ctx, &mut style);
            }
        }
        apply_rpr_elem_to_run_style(r_pr, ctx, &mut style);
    }

    for child in &run.children {
        let Some(ce) = child.as_element() else {
            continue;
        };
        if ce.is_wml("rPr") || is_deleted_elem(ce) {
            continue;
        }
        if ce.is_wml("t") {
            let mut txt = String::new();
            for tn in &ce.children {
                if let Some(t) = tn.as_text() {
                    txt.push_str(&t.value);
                }
            }
            if !txt.is_empty() {
                let esc = escape_clean_xml(&txt)?;
                wrap_styled_text(&esc, &style, out);
            }
        } else if ce.is_wml("tab") {
            out.push_str("&#9;");
        } else if ce.is_wml("br") || ce.is_wml("cr") {
            if ce.wml_attr("type") != Some("page") {
                out.push_str("<br/>");
            }
        } else if ce.is_wml("footnoteReference")
            && let Some(id) = ce.wml_attr("id")
        {
            emit_html_footnote_ref(id, ctx, out)?;
        } else if ce.is_wml("drawing") {
            emit_html_drawing(ce, owner_part, ctx, out)?;
        }
    }
    Ok(())
}

pub(super) fn wrap_styled_text(escaped_text: &str, style: &HtmlRunStyle, out: &mut String) {
    let mut prefix = String::new();
    let mut suffix = String::new();
    let mut css = Vec::new();
    if let Some(c) = &style.color_hex {
        css.push(format!("color:#{c}"));
    }
    if let Some(bg) = &style.bg_hex {
        css.push(format!("background-color:#{bg}"));
    }
    if let Some(sz) = style.font_size_hp {
        let pt = f64::from(sz) / 2.0;
        css.push(format!("font-size:{pt:.1}pt"));
    }
    if !css.is_empty() {
        let _ = write!(prefix, "<span style=\"{}\">", css.join(";"));
        suffix.insert_str(0, "</span>");
    }
    for (flag, open, close) in [
        (style.monospace, "<code>", "</code>"),
        (style.bold, "<strong>", "</strong>"),
        (style.italic, "<em>", "</em>"),
        (style.underline, "<u>", "</u>"),
        (style.strike, "<s>", "</s>"),
    ] {
        if flag {
            prefix.push_str(open);
            suffix.insert_str(0, close);
        }
    }
    if let Some(va) = style.vert_align {
        let (open, close) = match va {
            HtmlVertAlign::Superscript => ("<sup>", "</sup>"),
            HtmlVertAlign::Subscript => ("<sub>", "</sub>"),
        };
        prefix.push_str(open);
        suffix.insert_str(0, close);
    }
    out.push_str(&prefix);
    out.push_str(escaped_text);
    out.push_str(&suffix);
}

pub(super) fn emit_html_footnote_ref(
    id: &str,
    ctx: &mut HtmlExportCtx<'_>,
    out: &mut String,
) -> Result<(), IoError> {
    let Some(&fn_elem) = ctx.footnotes.get(id) else {
        return Ok(());
    };
    let owner_part = ctx
        .footnotes_part_id
        .unwrap_or_else(|| ctx.pkg.main_part_id());
    let num = ctx.next_footnote_seq;
    ctx.next_footnote_seq = ctx.next_footnote_seq.saturating_add(1);

    let mut body_html = String::new();
    for child in &fn_elem.children {
        let Some(p) = child.as_element() else {
            continue;
        };
        if p.is_wml("p") {
            if !body_html.is_empty() {
                body_html.push(' ');
            }
            emit_html_inlines(
                &p.children,
                0,
                owner_part,
                &HtmlRunStyle::default(),
                ctx,
                &mut body_html,
            )?;
        }
    }
    ctx.current_footnotes.push((num, body_html));

    if ctx.split_chapters {
        let _ = write!(
            out,
            "<a id=\"fnref-{num}\" epub:type=\"noteref\" href=\"#fn-{num}\"><sup>{num}</sup></a>"
        );
    } else {
        let _ = write!(
            out,
            "<sup id=\"fnref-{num}\"><a href=\"#fn-{num}\">{num}</a></sup>"
        );
    }
    Ok(())
}

pub(super) fn render_footnotes_section(footnotes: &[(usize, String)], is_epub: bool) -> String {
    if footnotes.is_empty() {
        return String::new();
    }
    let mut out = if is_epub {
        String::from("\n<section class=\"footnotes\" epub:type=\"footnotes\">\n<hr/>\n<ol>\n")
    } else {
        String::from("\n<section class=\"footnotes\">\n<hr/>\n<ol>\n")
    };
    for (num, body) in footnotes {
        let epub_attr = if is_epub {
            " epub:type=\"footnote\""
        } else {
            ""
        };
        let _ = writeln!(
            out,
            "<li id=\"fn-{num}\"{epub_attr}>{body} <a href=\"#fnref-{num}\">&#8617;</a></li>"
        );
    }
    out.push_str("</ol>\n</section>\n");
    out
}

pub(super) fn emit_html_drawing(
    drawing: &OoxmlElement,
    owner_part: &PartId,
    ctx: &mut HtmlExportCtx<'_>,
    out: &mut String,
) -> Result<(), IoError> {
    let Some(rid) = find_blip_embed_rid(drawing, 0) else {
        return Ok(());
    };
    let Some(rel) = ctx
        .pkg
        .relationships()
        .for_owner(Some(owner_part))
        .iter()
        .find(|r| {
            r.id == rid && r.rel_type == REL_TYPE_IMAGE && r.target_mode == TargetMode::Internal
        })
    else {
        return Ok(());
    };
    let target = rel
        .resolved_target
        .clone()
        .or_else(|| resolve_internal_target(Some(owner_part), &rel.raw_target).ok());
    let Some(part_id) = target else {
        return Ok(());
    };
    let Some(raw) = find_raw_part_bytes(ctx.pkg, &part_id) else {
        return Ok(());
    };
    let Some((ext, mime, payload)) = normalize_export_image(raw, ctx.warnings) else {
        return Ok(());
    };
    let (w_px, h_px) = find_drawing_extent_px(drawing, &payload);
    let alt = find_drawing_alt(drawing).unwrap_or_default();
    let esc_alt = escape_clean_xml_attr(&alt)?;

    let src = if ctx.split_chapters {
        let filename = if let Some((existing, _, _)) = ctx.image_paths.get(&part_id) {
            existing.clone()
        } else {
            let idx = ctx.images.len() + 1;
            let name = format!("img-{idx:04}.{ext}");
            ctx.image_paths
                .insert(part_id, (name.clone(), mime, payload.clone()));
            ctx.images.push(HtmlExportImage {
                filename: name.clone(),
                mime,
                bytes: payload,
            });
            name
        };
        format!("images/{filename}")
    } else {
        let b64 = BASE64_STANDARD.encode(&payload);
        format!("data:{mime};base64,{b64}")
    };

    let _ = write!(
        out,
        "<img src=\"{src}\" alt=\"{esc_alt}\" width=\"{w_px}\" height=\"{h_px}\"/>"
    );
    Ok(())
}

pub(super) fn normalize_export_image(
    raw: &[u8],
    warnings: &mut WarningCollector,
) -> Option<(&'static str, &'static str, Vec<u8>)> {
    if raw.starts_with(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]) {
        return Some(("png", "image/png", raw.to_vec()));
    }
    if raw.starts_with(&[0xFF, 0xD8, 0xFF]) {
        return Some(("jpg", "image/jpeg", raw.to_vec()));
    }
    let Ok(raster) = decode_raster_image(raw) else {
        push_html_warning(
            warnings,
            ImportWarningKind::Loss,
            "omitted unsupported embedded image during HTML/EPUB export",
        );
        return None;
    };
    let mut png_bytes = Vec::new();
    let mut cursor = Cursor::new(&mut png_bytes);
    if PngEncoder::new_with_quality(
        &mut cursor,
        CompressionType::Default,
        PngFilterType::Adaptive,
    )
    .write_image(
        &raster.rgba8,
        raster.width_px,
        raster.height_px,
        ExtendedColorType::Rgba8,
    )
    .is_err()
    {
        return None;
    }
    Some(("png", "image/png", png_bytes))
}

pub(super) fn emit_html_table(
    tbl: &OoxmlElement,
    depth: usize,
    ctx: &mut HtmlExportCtx<'_>,
    out: &mut String,
) -> Result<(), IoError> {
    if depth > MAX_WALK_DEPTH {
        return Ok(());
    }
    let rows = collect_ooxml_table_rows(tbl);
    if rows.is_empty() {
        return Ok(());
    }

    let span_matrix = compute_html_rowspan_matrix(&rows);
    let header_end = rows.iter().take_while(|(is_hdr, _)| *is_hdr).count();

    out.push_str("<table>\n");
    let was_in_cell = ctx.in_table_cell;
    ctx.in_table_cell = true;

    if header_end > 0 {
        out.push_str("<thead>\n");
        for r_idx in 0..header_end {
            emit_html_tr(&rows[r_idx].1, &span_matrix[r_idx], true, depth, ctx, out)?;
        }
        out.push_str("</thead>\n");
    }
    if header_end < rows.len() {
        out.push_str("<tbody>\n");
        for r_idx in header_end..rows.len() {
            emit_html_tr(
                &rows[r_idx].1,
                &span_matrix[r_idx],
                rows[r_idx].0,
                depth,
                ctx,
                out,
            )?;
        }
        out.push_str("</tbody>\n");
    }

    ctx.in_table_cell = was_in_cell;
    out.push_str("</table>\n");
    Ok(())
}

pub(super) fn collect_ooxml_table_rows(tbl: &OoxmlElement) -> Vec<(bool, Vec<&OoxmlElement>)> {
    let mut rows = Vec::new();
    for node in &tbl.children {
        let Some(tr) = node.as_element() else {
            continue;
        };
        if !tr.is_wml("tr") || is_deleted_elem(tr) {
            continue;
        }
        let is_hdr = find_wml_child(tr, "trPr")
            .and_then(|p| find_wml_child(p, "tblHeader"))
            .is_some();
        let cells: Vec<&OoxmlElement> = tr
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .map(std::sync::Arc::as_ref)
            .filter(|c| c.is_wml("tc"))
            .collect();
        if !cells.is_empty() {
            rows.push((is_hdr, cells));
        }
    }
    rows
}

pub(super) fn build_row_grid_slots(cells: &[&OoxmlElement]) -> Vec<(Option<HtmlVMerge>, usize)> {
    let mut row_slots = Vec::new();
    for tc in cells {
        let tc_pr = find_wml_child(tc, "tcPr");
        let cs = tc_pr
            .and_then(|p| find_wml_child(p, "gridSpan"))
            .and_then(|g| g.wml_attr("val"))
            .and_then(|s| s.trim().parse::<usize>().ok())
            .unwrap_or(1)
            .clamp(1, MAX_HTML_TABLE_COLS);
        let vm = tc_pr.and_then(|p| find_wml_child(p, "vMerge")).map(|m| {
            if m.wml_attr("val") == Some("restart") {
                HtmlVMerge::Restart
            } else {
                HtmlVMerge::Continue
            }
        });
        for k in 0..cs {
            row_slots.push((vm, if k == 0 { cs } else { 0 }));
        }
    }
    row_slots
}
