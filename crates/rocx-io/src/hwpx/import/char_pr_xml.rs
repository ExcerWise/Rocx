use super::*;

pub(super) fn write_char_pr_xml(
    header: &HwpxHeader,
    cp: &super::super::header::HwpxCharPr,
    out: &mut String,
) -> Result<(), IoError> {
    let east_asia = header.font_name("HANGUL", cp.font_ref_hangul);
    let latin = header.font_name("LATIN", cp.font_ref_latin);
    let half_pt = hwpunit_to_half_pt(cp.height_hu);
    let has_ul = !cp.underline_type.trim().eq_ignore_ascii_case("NONE")
        && !cp.underline_type.trim().is_empty();
    let has_strike = !cp.strikeout_shape.trim().eq_ignore_ascii_case("NONE")
        && !cp.strikeout_shape.trim().is_empty();

    let has_any = east_asia.is_some()
        || latin.is_some()
        || cp.bold
        || cp.italic
        || has_strike
        || cp.text_color.is_some()
        || (cp.ratio_hangul > 0 && cp.ratio_hangul != 100)
        || half_pt > 0
        || has_ul
        || cp.shade_color.is_some()
        || cp.superscript
        || cp.subscript;

    if !has_any {
        return Ok(());
    }

    out.push_str("<w:rPr>");
    if east_asia.is_some() || latin.is_some() {
        out.push_str("<w:rFonts");
        if let Some(lat) = latin {
            let esc = escape_xml_attr(lat).map_err(map_store_error)?;
            let _ = write!(out, r#" w:ascii="{esc}" w:hAnsi="{esc}""#);
        }
        if let Some(ea) = east_asia {
            let esc = escape_xml_attr(ea).map_err(map_store_error)?;
            let _ = write!(out, r#" w:eastAsia="{esc}""#);
        }
        out.push_str("/>");
    }
    if cp.bold {
        out.push_str("<w:b/>");
    }
    if cp.italic {
        out.push_str("<w:i/>");
    }
    if has_strike {
        out.push_str("<w:strike/>");
    }
    if let Some(color) = cp.text_color.as_deref() {
        let _ = write!(out, r#"<w:color w:val="{color}"/>"#);
    }
    if cp.ratio_hangul > 0 && cp.ratio_hangul != 100 {
        let _ = write!(out, r#"<w:w w:val="{}"/>"#, cp.ratio_hangul);
    }
    if half_pt > 0 {
        let _ = write!(
            out,
            r#"<w:sz w:val="{half_pt}"/><w:szCs w:val="{half_pt}"/>"#
        );
    }
    if has_ul {
        let _ = write!(out, r#"<w:u w:val="single""#);
        if let Some(ul_col) = cp.underline_color.as_deref() {
            let _ = write!(out, r#" w:color="{ul_col}""#);
        }
        out.push_str("/>");
    }
    if let Some(shade) = cp.shade_color.as_deref() {
        let _ = write!(
            out,
            r#"<w:shd w:val="clear" w:color="auto" w:fill="{shade}"/>"#
        );
    }
    if cp.superscript {
        out.push_str(r#"<w:vertAlign w:val="superscript"/>"#);
    } else if cp.subscript {
        out.push_str(r#"<w:vertAlign w:val="subscript"/>"#);
    }
    out.push_str("</w:rPr>");
    Ok(())
}

// ============================================================================
// Section, Page Setup, Headers & Footers
// ============================================================================

pub(super) fn translate_section(
    ctx: &mut HwpxImportCtx<'_>,
    sec_path: &str,
    is_last: bool,
    out: &mut String,
) -> Result<(), IoError> {
    ctx.current_part = sec_path.to_owned();
    let (_, sec_bytes) = find_archive_entry(ctx.archive, sec_path)
        .ok_or_else(|| IoError::InvalidInput(format!("missing HWPX section entry `{sec_path}`")))?;
    let root = read_xml_bounded(sec_bytes, ctx.limits).map_err(map_store_error)?;
    if !is_hwpx_elem(&root, "sec") {
        return Err(IoError::Hwpx(format!(
            "expected `<hs:sec>` root in `{sec_path}`, found `<{}>`",
            root.local_name
        )));
    }

    let mut setup = SectionPageSetup::default();
    let mut sec_body = String::new();
    translate_block_container(
        ctx,
        &root,
        RelScope::Document,
        0,
        Some(&mut setup),
        &mut sec_body,
    )?;

    if setup.mirror_margins {
        ctx.mirror_margins = true;
    }
    if sec_body.is_empty() && is_last {
        sec_body.push_str("<w:p/>");
    }
    out.push_str(&sec_body);

    let sect_pr = render_sect_pr(&setup);
    if is_last {
        out.push_str(&sect_pr);
    } else {
        let _ = write!(out, "<w:p><w:pPr>{sect_pr}</w:pPr></w:p>");
    }
    Ok(())
}

pub(super) fn parse_sec_pr(
    sec_pr: &RawXmlElement,
    setup: &mut SectionPageSetup,
) -> Result<(), IoError> {
    if let Some(page_pr) = find_child(sec_pr, "pagePr") {
        let raw_w = parse_i64_attr(page_pr, "width").unwrap_or(59_528);
        let raw_h = parse_i64_attr(page_pr, "height").unwrap_or(84_188);
        let land_raw = hwpx_attr(page_pr, "landscape")
            .unwrap_or("NARROWLY")
            .trim()
            .to_ascii_uppercase();
        let is_landscape = matches!(land_raw.as_str(), "WIDELY" | "LANDSCAPE" | "1" | "TRUE");
        let mut w_tw = hwpunit_to_twips(raw_w).max(720);
        let mut h_tw = hwpunit_to_twips(raw_h).max(720);
        if is_landscape && w_tw < h_tw {
            std::mem::swap(&mut w_tw, &mut h_tw);
        }
        setup.width_twips = w_tw;
        setup.height_twips = h_tw;
        setup.landscape = is_landscape;
        if let Some(gutter_type) = hwpx_attr(page_pr, "gutterType")
            && gutter_type.trim().eq_ignore_ascii_case("LEFT_RIGHT")
        {
            setup.mirror_margins = true;
        }

        if let Some(margin) = find_child(page_pr, "margin") {
            apply_sec_margins(margin, setup);
        }
    }
    if let Some(margin) = find_child(sec_pr, "margin") {
        apply_sec_margins(margin, setup);
    }
    if let Some(col_pr) = find_child(sec_pr, "colPr") {
        parse_col_pr(col_pr, setup);
    }
    Ok(())
}

pub(super) fn apply_sec_margins(margin: &RawXmlElement, setup: &mut SectionPageSetup) {
    if let Some(v) = parse_i64_attr(margin, "top") {
        setup.mar_top = hwpunit_to_twips(v).max(0);
    }
    if let Some(v) = parse_i64_attr(margin, "right") {
        setup.mar_right = hwpunit_to_twips(v).max(0);
    }
    if let Some(v) = parse_i64_attr(margin, "bottom") {
        setup.mar_bottom = hwpunit_to_twips(v).max(0);
    }
    if let Some(v) = parse_i64_attr(margin, "left") {
        setup.mar_left = hwpunit_to_twips(v).max(0);
    }
    if let Some(v) = parse_i64_attr(margin, "header") {
        setup.mar_header = hwpunit_to_twips(v).max(0);
    }
    if let Some(v) = parse_i64_attr(margin, "footer") {
        setup.mar_footer = hwpunit_to_twips(v).max(0);
    }
    if let Some(v) = parse_i64_attr(margin, "gutter") {
        setup.mar_gutter = hwpunit_to_twips(v).max(0);
    }
}

pub(super) fn parse_col_pr(col_pr: &RawXmlElement, setup: &mut SectionPageSetup) {
    let count = parse_u32_attr(col_pr, "colCount")
        .or_else(|| parse_u32_attr(col_pr, "colCnt"))
        .unwrap_or(1)
        .clamp(1, 45);
    setup.col_count = count;
    if let Some(gap) = parse_i64_attr(col_pr, "sameGap") {
        setup.col_gap_twips = hwpunit_to_twips(gap).max(0);
    }
    if hwpx_attr(col_pr, "sameSz").is_some() {
        setup.col_equal_width = parse_bool_flag(col_pr, "sameSz");
    }
}

pub(super) fn render_sect_pr(setup: &SectionPageSetup) -> String {
    let mut out = String::from("<w:sectPr>");
    for (hf_type, rid) in &setup.header_refs {
        let _ = write!(
            out,
            r#"<w:headerReference w:type="{hf_type}" r:id="{rid}"/>"#
        );
    }
    for (hf_type, rid) in &setup.footer_refs {
        let _ = write!(
            out,
            r#"<w:footerReference w:type="{hf_type}" r:id="{rid}"/>"#
        );
    }
    let orient = if setup.landscape {
        r#" w:orient="landscape""#
    } else {
        ""
    };
    let _ = write!(
        out,
        r#"<w:pgSz w:w="{}" w:h="{}"{orient}/><w:pgMar w:top="{}" w:right="{}" w:bottom="{}" w:left="{}" w:header="{}" w:footer="{}" w:gutter="{}"/>"#,
        setup.width_twips,
        setup.height_twips,
        setup.mar_top,
        setup.mar_right,
        setup.mar_bottom,
        setup.mar_left,
        setup.mar_header,
        setup.mar_footer,
        setup.mar_gutter
    );
    if setup.col_count > 1 {
        let eq = if setup.col_equal_width {
            r#" w:equalWidth="1""#
        } else {
            ""
        };
        let _ = write!(
            out,
            r#"<w:cols w:num="{}" w:space="{}"{eq}/>"#,
            setup.col_count, setup.col_gap_twips
        );
    } else {
        let _ = write!(out, r#"<w:cols w:space="{}"/>"#, setup.col_gap_twips);
    }
    if setup.has_first_hf {
        out.push_str("<w:titlePg/>");
    }
    out.push_str("</w:sectPr>");
    out
}

pub(super) fn translate_header_footer(
    ctx: &mut HwpxImportCtx<'_>,
    elem: &RawXmlElement,
    is_footer: bool,
    depth: usize,
    sec_setup: &mut SectionPageSetup,
) -> Result<(), IoError> {
    if depth >= MAX_HWPX_NESTING_DEPTH {
        return Err(IoError::LimitExceeded(format!(
            "HWPX nesting depth exceeds MAX_HWPX_NESTING_DEPTH {MAX_HWPX_NESTING_DEPTH}"
        )));
    }
    let apply = hwpx_attr(elem, "applyPageType")
        .unwrap_or("BOTH")
        .trim()
        .to_ascii_uppercase();
    let hf_type = match apply.as_str() {
        "EVEN" => {
            ctx.has_even_hf = true;
            "even".to_owned()
        }
        "FIRST" => {
            sec_setup.has_first_hf = true;
            "first".to_owned()
        }
        _ => "default".to_owned(),
    };

    let idx = if is_footer {
        ctx.footer_parts.len() + 1
    } else {
        ctx.header_parts.len() + 1
    };
    let file_name = if is_footer {
        format!("footer{idx}.xml")
    } else {
        format!("header{idx}.xml")
    };
    let part_path = format!("word/{file_name}");
    let rels_path = format!("word/_rels/{file_name}.rels");
    let root_tag = if is_footer { "w:ftr" } else { "w:hdr" };

    ctx.active_hf_rels = Some((rels_path.clone(), PartRelAlloc::default()));
    let mut inner = String::new();
    if let Some(sub) = find_child(elem, "subList") {
        translate_block_container(
            ctx,
            sub,
            RelScope::HeaderFooter,
            depth + 1,
            None,
            &mut inner,
        )?;
    } else {
        translate_block_container(
            ctx,
            elem,
            RelScope::HeaderFooter,
            depth + 1,
            None,
            &mut inner,
        )?;
    }
    if inner.is_empty() {
        inner.push_str("<w:p/>");
    }
    if let Some((path, alloc)) = ctx.active_hf_rels.take()
        && !alloc.is_empty()
    {
        ctx.part_rels.push((path, alloc.to_xml()?));
    }

    let xml = format!(
        r#"{XML_HEADER}<{root_tag} xmlns:w="{WML_NS}" xmlns:r="{RELS_NS}" xmlns:wp="{WP_NS}" xmlns:a="{DRAWINGML_NS}" xmlns:pic="{PIC_NS}">{inner}</{root_tag}>"#
    );
    if is_footer {
        let rid = ctx.doc_rels.alloc_rel(REL_TYPE_FOOTER, file_name, false);
        ctx.footer_parts.push((part_path, xml));
        sec_setup.footer_refs.push((hf_type, rid));
    } else {
        let rid = ctx.doc_rels.alloc_rel(REL_TYPE_HEADER, file_name, false);
        ctx.header_parts.push((part_path, xml));
        sec_setup.header_refs.push((hf_type, rid));
    }
    Ok(())
}

// ============================================================================
// Block & Paragraph Translation
// ============================================================================

pub(super) fn resolve_switch_branch(switch_elem: &RawXmlElement) -> Option<&RawXmlElement> {
    find_child(switch_elem, "default").or_else(|| find_child(switch_elem, "case"))
}

pub(super) fn translate_block_container(
    ctx: &mut HwpxImportCtx<'_>,
    container: &RawXmlElement,
    scope: RelScope,
    depth: usize,
    mut sec_setup: Option<&mut SectionPageSetup>,
    out: &mut String,
) -> Result<(), IoError> {
    if depth > MAX_HWPX_NESTING_DEPTH {
        return Err(IoError::LimitExceeded(format!(
            "HWPX nesting depth exceeds MAX_HWPX_NESTING_DEPTH {MAX_HWPX_NESTING_DEPTH}"
        )));
    }
    for child in child_elements(container) {
        ctx.cancel.check()?;
        if is_hwpx_elem(child, "p") {
            translate_paragraph(ctx, child, scope, depth, sec_setup.as_deref_mut(), out)?;
        } else if is_hwpx_elem(child, "tbl") {
            translate_table(ctx, child, scope, depth, out)?;
        } else if is_hwpx_elem(child, "switch")
            && let Some(branch) = resolve_switch_branch(child)
        {
            translate_block_container(
                ctx,
                branch,
                scope,
                depth + 1,
                sec_setup.as_deref_mut(),
                out,
            )?;
        }
    }
    Ok(())
}

pub(super) fn translate_paragraph(
    ctx: &mut HwpxImportCtx<'_>,
    p_elem: &RawXmlElement,
    scope: RelScope,
    depth: usize,
    sec_setup: Option<&mut SectionPageSetup>,
    out: &mut String,
) -> Result<(), IoError> {
    let para_pr_id = parse_u32_attr(p_elem, "paraPrIDRef").unwrap_or(0);
    let style_id = parse_u32_attr(p_elem, "styleIDRef").unwrap_or(0);
    let page_break = parse_bool_flag(p_elem, "pageBreak");
    let column_break = parse_bool_flag(p_elem, "columnBreak");

    let mut pb = ParaBuilder {
        ctx,
        scope,
        depth,
        sec_setup,
        para_pr_id,
        style_id,
        page_break,
        open_p_written: false,
        has_block_output: false,
        active_hyperlink: None,
        blocks_out: String::new(),
        runs_out: String::new(),
    };

    if column_break {
        pb.emit_inline_xml(r#"<w:r><w:br w:type="column"/></w:r>"#);
    }

    for child in child_elements(p_elem) {
        pb.ctx.cancel.check()?;
        if is_hwpx_elem(child, "run") {
            translate_run(&mut pb, child)?;
        } else if is_hwpx_elem(child, "tbl") {
            pb.flush_open_paragraph(false)?;
            translate_table(pb.ctx, child, pb.scope, pb.depth, &mut pb.blocks_out)?;
            pb.has_block_output = true;
        }
    }

    pb.flush_open_paragraph(!pb.has_block_output)?;
    out.push_str(&pb.blocks_out);
    Ok(())
}

pub(super) fn translate_run(
    pb: &mut ParaBuilder<'_, '_>,
    run_elem: &RawXmlElement,
) -> Result<(), IoError> {
    let char_pr_id = parse_u32_attr(run_elem, "charPrIDRef").unwrap_or(0);
    for child in child_elements(run_elem) {
        pb.ctx.cancel.check()?;
        translate_run_child(pb, child, char_pr_id)?;
    }
    Ok(())
}

pub(super) fn translate_run_child(
    pb: &mut ParaBuilder<'_, '_>,
    child: &RawXmlElement,
    char_pr_id: u32,
) -> Result<(), IoError> {
    let name = child.local_name.as_ref();
    if !is_hwpx_ns(&child.namespace) {
        return Ok(());
    }
    match name {
        "secPr" => {
            if let Some(setup) = pb.sec_setup.as_deref_mut() {
                parse_sec_pr(child, setup)?;
            }
        }
        "ctrl" => translate_ctrl(pb, child, char_pr_id)?,
        "t" => translate_text_elem(pb, child, char_pr_id)?,
        "tbl" => {
            pb.flush_open_paragraph(false)?;
            translate_table(pb.ctx, child, pb.scope, pb.depth, &mut pb.blocks_out)?;
            pb.has_block_output = true;
        }
        "pic" => {
            let mut img_xml = String::new();
            translate_pic(pb.ctx, child, pb.scope, &mut img_xml)?;
            pb.emit_inline_xml(&img_xml);
        }
        "header" | "footer" => {
            if let Some(setup) = pb.sec_setup.as_deref_mut() {
                translate_header_footer(pb.ctx, child, name == "footer", pb.depth, setup)?;
            }
        }
        "footNote" | "footnote" | "endNote" | "endnote" => {
            let is_end = name.eq_ignore_ascii_case("endnote");
            let mut note_ref = String::new();
            translate_note(pb.ctx, child, is_end, pb.depth, &mut note_ref)?;
            pb.emit_inline_xml(&note_ref);
        }
        "bookmark" => translate_bookmark_elem(pb, child, char_pr_id)?,
        "tab" => emit_simple_run_token(pb, char_pr_id, "<w:tab/>")?,
        "lineBreak" => emit_simple_run_token(pb, char_pr_id, "<w:br/>")?,
        "pageBreak" => emit_simple_run_token(pb, char_pr_id, r#"<w:br w:type="page"/>"#)?,
        "nbSpace" => emit_text_run(pb, char_pr_id, "\u{00A0}")?,
        "fwSpace" => emit_text_run(pb, char_pr_id, "\u{3000}")?,
        "switch" => {
            if let Some(branch) = resolve_switch_branch(child) {
                for bchild in child_elements(branch) {
                    translate_run_child(pb, bchild, char_pr_id)?;
                }
            }
        }
        other if is_unsupported_hwpx_element(other) => {
            pb.ctx.warn(
                ImportWarningKind::Loss,
                format!("omitted unsupported HWPX `<hp:{other}>` element"),
            );
            extract_shape_draw_text(pb, child, pb.depth)?;
        }
        _ => {}
    }
    Ok(())
}

pub(super) fn extract_shape_draw_text(
    pb: &mut ParaBuilder<'_, '_>,
    elem: &RawXmlElement,
    depth: usize,
) -> Result<(), IoError> {
    if depth > MAX_HWPX_NESTING_DEPTH {
        return Err(IoError::LimitExceeded(format!(
            "HWPX nesting depth exceeds MAX_HWPX_NESTING_DEPTH {MAX_HWPX_NESTING_DEPTH}"
        )));
    }
    if let Some(sub) = find_child(elem, "drawText").and_then(|dt| find_child(dt, "subList")) {
        pb.flush_open_paragraph(false)?;
        translate_block_container(pb.ctx, sub, pb.scope, depth + 1, None, &mut pb.blocks_out)?;
        pb.has_block_output = true;
    }
    if elem.local_name.as_ref() == "container" {
        for child in child_elements(elem) {
            if is_hwpx_ns(&child.namespace) {
                extract_shape_draw_text(pb, child, depth + 1)?;
            }
        }
    }
    Ok(())
}

pub(super) fn is_unsupported_hwpx_element(name: &str) -> bool {
    matches!(
        name,
        "equation"
            | "rect"
            | "line"
            | "ellipse"
            | "arc"
            | "curve"
            | "polygon"
            | "connectLine"
            | "container"
            | "textart"
            | "ole"
            | "memo"
            | "memoPr"
            | "btn"
            | "checkBtn"
            | "radioBtn"
            | "comboBox"
            | "edit"
            | "listBox"
            | "scrollBar"
            | "video"
            | "chart"
    )
}

pub(super) fn translate_ctrl(
    pb: &mut ParaBuilder<'_, '_>,
    ctrl: &RawXmlElement,
    char_pr_id: u32,
) -> Result<(), IoError> {
    for child in child_elements(ctrl) {
        if !is_hwpx_ns(&child.namespace) {
            continue;
        }
        match child.local_name.as_ref() {
            "colPr" => {
                if let Some(setup) = pb.sec_setup.as_deref_mut() {
                    parse_col_pr(child, setup);
                }
            }
            "header" | "footer" => {
                if let Some(setup) = pb.sec_setup.as_deref_mut() {
                    let is_footer = child.local_name.as_ref() == "footer";
                    translate_header_footer(pb.ctx, child, is_footer, pb.depth, setup)?;
                }
            }
            "footNote" | "footnote" | "endNote" | "endnote" => {
                let is_end = child.local_name.as_ref().eq_ignore_ascii_case("endnote");
                let mut note_ref = String::new();
                translate_note(pb.ctx, child, is_end, pb.depth, &mut note_ref)?;
                pb.emit_inline_xml(&note_ref);
            }
            "fieldBegin" => handle_field_begin(pb, child)?,
            "fieldEnd" => pb.flush_hyperlink()?,
            "bookmark" => translate_bookmark_elem(pb, child, char_pr_id)?,
            "pageNum" => {
                pb.emit_inline_xml(r#"<w:fldSimple w:instr=" PAGE "/>"#);
            }
            other if is_unsupported_hwpx_element(other) => {
                pb.ctx.warn(
                    ImportWarningKind::Loss,
                    format!("omitted unsupported HWPX `<hp:{other}>` control"),
                );
            }
            _ => {}
        }
    }
    Ok(())
}

pub(super) fn handle_field_begin(
    pb: &mut ParaBuilder<'_, '_>,
    field: &RawXmlElement,
) -> Result<(), IoError> {
    let field_type = hwpx_attr(field, "type")
        .unwrap_or_default()
        .trim()
        .to_ascii_uppercase();
    if field_type == "HYPERLINK" {
        pb.flush_hyperlink()?;
        let raw_url = extract_hyperlink_url(field);
        let clean = raw_url.as_deref().and_then(sanitize_hyperlink_url);
        if clean.is_none() {
            let display = raw_url.as_deref().unwrap_or("");
            pb.ctx.warn(
                ImportWarningKind::Loss,
                format!("stripped unsafe or empty hyperlink URL `{display}`"),
            );
        }
        pb.active_hyperlink = Some(ActiveHyperlink {
            clean_url: clean,
            runs_xml: String::new(),
        });
    } else if field_type == "BOOKMARK"
        && let Some(bm_name) = extract_field_param(field, &["Name", "name"]).or_else(|| {
            hwpx_attr(field, "name")
                .map(str::trim)
                .map(str::to_owned)
                .filter(|s| !s.is_empty())
        })
    {
        emit_bookmark_pair(pb, &bm_name, None)?;
    }
    Ok(())
}

pub(super) fn extract_field_param(field: &RawXmlElement, names: &[&str]) -> Option<String> {
    let params = find_child(field, "parameters")?;
    for param in child_elements(params) {
        if !is_hwpx_elem(param, "stringParam") {
            continue;
        }
        let Some(p_name) = hwpx_attr(param, "name") else {
            continue;
        };
        if names.iter().any(|cand| p_name.eq_ignore_ascii_case(cand)) {
            let txt = collect_raw_text(param);
            let trimmed = txt.trim();
            if !trimmed.is_empty() {
                return Some(trimmed.to_owned());
            }
        }
    }
    None
}

pub(super) fn extract_hyperlink_url(field: &RawXmlElement) -> Option<String> {
    if let Some(url) = extract_field_param(field, &["Path", "url", "href"]) {
        return Some(url);
    }
    let cmd = extract_field_param(field, &["Command"])
        .or_else(|| hwpx_attr(field, "command").map(str::to_owned))?;
    let trimmed = cmd.trim();
    if trimmed.is_empty() {
        return None;
    }
    if sanitize_hyperlink_url(trimmed).is_some() {
        return Some(trimmed.to_owned());
    }
    let before_semi = trimmed.split([';', '|']).next().unwrap_or(trimmed).trim();
    Some(before_semi.to_owned())
}

pub(super) fn collect_raw_text(elem: &RawXmlElement) -> String {
    let mut out = String::new();
    for node in &elem.children {
        if let RawXmlNode::Text(t) = node {
            out.push_str(t);
        }
    }
    out
}

pub(super) fn translate_bookmark_elem(
    pb: &mut ParaBuilder<'_, '_>,
    bm: &RawXmlElement,
    char_pr_id: u32,
) -> Result<(), IoError> {
    let raw_name = hwpx_attr(bm, "name").unwrap_or_default().trim();
    let inner_text = collect_raw_text(bm);
    let inner_opt = if inner_text.is_empty() {
        None
    } else {
        Some((inner_text, char_pr_id))
    };
    emit_bookmark_pair(pb, raw_name, inner_opt)
}

pub(super) fn emit_bookmark_pair(
    pb: &mut ParaBuilder<'_, '_>,
    raw_name: &str,
    inner: Option<(String, u32)>,
) -> Result<(), IoError> {
    pb.ctx.next_bookmark_id = pb.ctx.next_bookmark_id.saturating_add(1);
    let id = pb.ctx.next_bookmark_id;
    let name = if raw_name.is_empty() {
        format!("_HwpBookmark{id}")
    } else {
        raw_name.to_owned()
    };
    let esc_name = escape_xml_attr(&name).map_err(map_store_error)?;
    let start = format!(r#"<w:bookmarkStart w:id="{id}" w:name="{esc_name}"/>"#);
    pb.emit_inline_xml(&start);
    if let Some((text, char_pr_id)) = inner {
        emit_text_run(pb, char_pr_id, &text)?;
    }
    let end = format!(r#"<w:bookmarkEnd w:id="{id}"/>"#);
    pb.emit_inline_xml(&end);
    Ok(())
}
