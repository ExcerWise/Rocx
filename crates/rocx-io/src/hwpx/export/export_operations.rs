use super::*;

// ============================================================================
// Sections & Headers/Footers
// ============================================================================

pub(super) fn index_notes<'a>(
    pkg: &'a OoxmlPackage,
    doc_part: &PartId,
    rel_type: &str,
    fallback_path: &str,
    tag_name: &str,
) -> (PartId, BTreeMap<String, &'a OoxmlElement>) {
    let part_id = find_related_part(pkg, doc_part, rel_type, fallback_path)
        .unwrap_or_else(|| doc_part.clone());
    let mut map = BTreeMap::new();
    if let Some(part) = pkg.part(&part_id) {
        for child in child_elements(&part.root) {
            if child.is_wml(tag_name)
                && let Some(id) = child.wml_attr("id")
            {
                let trimmed = id.trim();
                let ntype = child.wml_attr("type").map(str::trim);
                if trimmed.parse::<i32>().is_ok_and(|v| v > 0)
                    && !matches!(
                        ntype,
                        Some("separator" | "continuationSeparator" | "continuationNotice")
                    )
                {
                    map.insert(trimmed.to_owned(), child);
                }
            }
        }
    }
    (part_id, map)
}

pub(super) fn is_bare_sect_break_para(p: &OoxmlElement) -> bool {
    for child in child_elements(p) {
        if !child.is_wml("pPr") {
            return false;
        }
        for p_child in child_elements(child) {
            if !matches!(p_child.local_name.as_ref(), "sectPr" | "rPr" | "pPrChange") {
                return false;
            }
        }
    }
    true
}

pub(super) fn split_body_sections<'a>(
    pkg: &OoxmlPackage,
    doc_part: &PartId,
    body_elem: &'a OoxmlElement,
) -> Result<Vec<BodySection<'a>>, IoError> {
    type RawSection<'a> = (Option<&'a OoxmlElement>, Vec<(&'a OoxmlElement, MceScope)>);
    let mut raw_sections: Vec<RawSection<'a>> = Vec::new();
    let mut cur_blocks: Vec<(&'a OoxmlElement, MceScope)> = Vec::new();
    let mut final_sect_pr: Option<&'a OoxmlElement> = None;

    let mce = MceContext::standard();
    let scope = MceScope::from_part_and_container(pkg.part(doc_part), body_elem);
    let logical = mce.logical_children(&body_elem.children, &scope, 0, MAX_MCE_DEPTH);
    for item in logical.iter(&scope) {
        let Some(child) = item.node.as_element() else {
            continue;
        };
        let child = child.as_ref();
        if child.is_wml("sectPr") {
            final_sect_pr = Some(child);
            continue;
        }
        let child_scope = item.scope.push_element(child).into_owned();
        let para_sect_pr = if child.is_wml("p") {
            find_wml_child(child, "pPr").and_then(|p| find_wml_child(p, "sectPr"))
        } else {
            None
        };
        if let Some(sp) = para_sect_pr {
            if !is_bare_sect_break_para(child) || cur_blocks.is_empty() {
                cur_blocks.push((child, child_scope));
            }
            raw_sections.push((Some(sp), std::mem::take(&mut cur_blocks)));
        } else {
            cur_blocks.push((child, child_scope));
        }
    }

    if !cur_blocks.is_empty() || raw_sections.is_empty() {
        raw_sections.push((final_sect_pr, cur_blocks));
    }

    let mut out = Vec::with_capacity(raw_sections.len());
    let mut prev_hdrs = HeaderFooterSlots::default();
    let mut prev_ftrs = HeaderFooterSlots::default();

    for (sect_pr, blocks) in raw_sections {
        let mut spec = SectionPageSpec::default();
        if let Some(sp) = sect_pr {
            parse_sect_pr(sp, pkg, doc_part, &mut spec, &prev_hdrs, &prev_ftrs);
        } else {
            spec.headers = prev_hdrs.clone();
            spec.footers = prev_ftrs.clone();
        }
        prev_hdrs = spec.headers.clone();
        prev_ftrs = spec.footers.clone();
        out.push(BodySection { spec, blocks });
    }
    Ok(out)
}

pub(super) fn parse_sect_pr(
    sp: &OoxmlElement,
    pkg: &OoxmlPackage,
    doc_part: &PartId,
    spec: &mut SectionPageSpec,
    prev_hdrs: &HeaderFooterSlots,
    prev_ftrs: &HeaderFooterSlots,
) {
    if let Some(pg_sz) = find_wml_child(sp, "pgSz") {
        let w_tw = parse_wml_i32(pg_sz, "w").unwrap_or(11_906).max(720);
        let h_tw = parse_wml_i32(pg_sz, "h").unwrap_or(16_838).max(720);
        spec.width_hu = twips_to_hwpunit(w_tw);
        spec.height_hu = twips_to_hwpunit(h_tw);
        spec.landscape = pg_sz
            .wml_attr("orient")
            .is_some_and(|v| v.trim().eq_ignore_ascii_case("landscape"));
    }
    if let Some(pg_mar) = find_wml_child(sp, "pgMar") {
        if let Some(v) = parse_wml_i32(pg_mar, "top") {
            spec.mar_top_hu = twips_to_hwpunit(v.max(0));
        }
        if let Some(v) = parse_wml_i32(pg_mar, "right") {
            spec.mar_right_hu = twips_to_hwpunit(v.max(0));
        }
        if let Some(v) = parse_wml_i32(pg_mar, "bottom") {
            spec.mar_bottom_hu = twips_to_hwpunit(v.max(0));
        }
        if let Some(v) = parse_wml_i32(pg_mar, "left") {
            spec.mar_left_hu = twips_to_hwpunit(v.max(0));
        }
        if let Some(v) = parse_wml_i32(pg_mar, "header") {
            spec.mar_header_hu = twips_to_hwpunit(v.max(0));
        }
        if let Some(v) = parse_wml_i32(pg_mar, "footer") {
            spec.mar_footer_hu = twips_to_hwpunit(v.max(0));
        }
        if let Some(v) = parse_wml_i32(pg_mar, "gutter") {
            spec.mar_gutter_hu = twips_to_hwpunit(v.max(0));
        }
    }
    if let Some(cols) = find_wml_child(sp, "cols") {
        spec.col_count = parse_wml_u32(cols, "num").unwrap_or(1).clamp(1, 45);
        if let Some(space) = parse_wml_i32(cols, "space") {
            spec.col_gap_hu = twips_to_hwpunit(space.max(0));
        }
        if cols.wml_attr("equalWidth").is_some() {
            spec.col_equal = wml_on_off(cols);
        }
    }

    spec.headers = prev_hdrs.clone();
    spec.footers = prev_ftrs.clone();
    for child in child_elements(sp) {
        if child.is_wml("headerReference") {
            assign_hf_slot(pkg, doc_part, child, &mut spec.headers);
        } else if child.is_wml("footerReference") {
            assign_hf_slot(pkg, doc_part, child, &mut spec.footers);
        }
    }
}

pub(super) fn assign_hf_slot(
    pkg: &OoxmlPackage,
    doc_part: &PartId,
    elem: &OoxmlElement,
    slots: &mut HeaderFooterSlots,
) {
    let Some(rid) = elem
        .attr(&XmlNamespace::Rels, "id")
        .or_else(|| elem.wml_attr("id"))
    else {
        return;
    };
    let Some((TargetMode::Internal, target)) = resolve_rel_target(pkg, doc_part, rid) else {
        return;
    };
    let Ok(part_id) = resolve_internal_target(Some(doc_part), &target) else {
        return;
    };
    match elem.wml_attr("type").map(str::trim) {
        Some("first") => slots.first = Some(part_id),
        Some("even") => slots.even = Some(part_id),
        _ => slots.default = Some(part_id),
    }
}

pub(super) fn render_section_xml(
    ctx: &mut HwpxExportCtx<'_>,
    sec: &BodySection<'_>,
    sec_idx: usize,
) -> Result<String, IoError> {
    let mut xml = String::with_capacity(2048);
    xml.push_str("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n");
    let _ = writeln!(
        xml,
        "<hs:sec xmlns:hs=\"{HWPX_HS_NS}\" xmlns:hp=\"{HWPX_HP_NS}\" xmlns:hh=\"{HWPX_HH_NS}\" xmlns:hc=\"{HWPX_HC_NS}\">"
    );

    let sec_prefix = build_section_prefix_xml(ctx, &sec.spec, sec_idx)?;
    let mut prefix_pending = Some(sec_prefix);
    let doc_part = ctx.doc_part.clone();

    for (block, block_scope) in &sec.blocks {
        let block = *block;
        ctx.cancel.check()?;
        if block.is_wml("p") {
            let leading = prefix_pending.take();
            export_paragraph(
                ctx,
                &doc_part,
                block,
                block_scope,
                None,
                leading.as_deref(),
                &mut xml,
            )?;
        } else if block.is_wml("tbl") {
            let leading = prefix_pending.take();
            export_table_paragraph(
                ctx,
                &doc_part,
                block,
                block_scope,
                leading.as_deref(),
                &mut xml,
            )?;
        } else if block.is_wml("sdt")
            && let Some(content) = find_wml_child(block, "sdtContent")
        {
            let content_scope = block_scope.push_element(content);
            export_block_container_with_prefix(
                ctx,
                &doc_part,
                content,
                content_scope.as_ref(),
                &mut prefix_pending,
                &mut xml,
            )?;
        } else if block.is_wml("ins") || block.is_wml("moveTo") {
            export_block_container_with_prefix(
                ctx,
                &doc_part,
                block,
                block_scope,
                &mut prefix_pending,
                &mut xml,
            )?;
        }
    }

    if let Some(leading) = prefix_pending.take() {
        emit_empty_sec_anchor_para(ctx, &leading, &mut xml);
    }

    xml.push_str("</hs:sec>\n");
    Ok(xml)
}

pub(super) fn export_block_container_with_prefix(
    ctx: &mut HwpxExportCtx<'_>,
    owner_part: &PartId,
    container: &OoxmlElement,
    scope: &MceScope,
    prefix_pending: &mut Option<String>,
    out: &mut String,
) -> Result<(), IoError> {
    let mce = MceContext::standard();
    let logical = mce.logical_children(&container.children, scope, 0, MAX_MCE_DEPTH);
    for item in logical.iter(scope) {
        let Some(child) = item.node.as_element() else {
            continue;
        };
        let child_scope = item.scope.push_element(child);
        if child.is_wml("p") {
            let leading = prefix_pending.take();
            export_paragraph(
                ctx,
                owner_part,
                child,
                child_scope.as_ref(),
                None,
                leading.as_deref(),
                out,
            )?;
        } else if child.is_wml("tbl") {
            let leading = prefix_pending.take();
            export_table_paragraph(
                ctx,
                owner_part,
                child,
                child_scope.as_ref(),
                leading.as_deref(),
                out,
            )?;
        } else if child.is_wml("sdt")
            && let Some(content) = find_wml_child(child, "sdtContent")
        {
            let content_scope = child_scope.push_element(content);
            export_block_container_with_prefix(
                ctx,
                owner_part,
                content,
                content_scope.as_ref(),
                prefix_pending,
                out,
            )?;
        } else if child.is_wml("ins") || child.is_wml("moveTo") {
            export_block_container_with_prefix(
                ctx,
                owner_part,
                child,
                child_scope.as_ref(),
                prefix_pending,
                out,
            )?;
        }
    }
    Ok(())
}

pub(super) fn emit_empty_sec_anchor_para(
    ctx: &mut HwpxExportCtx<'_>,
    prefix: &str,
    out: &mut String,
) {
    let pid = ctx.next_para_id();
    let _ = writeln!(
        out,
        "<hp:p id=\"{pid}\" paraPrIDRef=\"0\" styleIDRef=\"0\" pageBreak=\"0\" columnBreak=\"0\" merged=\"0\">{prefix}</hp:p>"
    );
}

pub(super) fn build_section_prefix_xml(
    ctx: &mut HwpxExportCtx<'_>,
    spec: &SectionPageSpec,
    sec_idx: usize,
) -> Result<String, IoError> {
    let landscape = if spec.landscape { "WIDELY" } else { "NARROWLY" };
    let gutter_type = if ctx.mirror_margins {
        "LEFT_RIGHT"
    } else {
        "LEFT_ONLY"
    };
    let same_sz = u8::from(spec.col_equal);
    let mut out = String::with_capacity(512);
    let _ = write!(
        out,
        "<hp:run charPrIDRef=\"0\">\
         <hp:secPr id=\"\" textDirection=\"HORIZONTAL\" spaceColumns=\"{}\" tabStop=\"8000\" outlineShapeIDRef=\"1\" memoShapeIDRef=\"0\" textVerticalWidthHead=\"0\">\
           <hp:grid lineGrid=\"0\" charGrid=\"0\" wonggojiFormat=\"0\"/>\
           <hp:startNum pageStartsOn=\"BOTH\" page=\"{}\" pic=\"0\" tbl=\"0\" equation=\"0\"/>\
           <hp:pagePr landscape=\"{landscape}\" width=\"{}\" height=\"{}\" gutterType=\"{gutter_type}\">\
             <hp:margin header=\"{}\" footer=\"{}\" gutter=\"{}\" left=\"{}\" right=\"{}\" top=\"{}\" bottom=\"{}\"/>\
           </hp:pagePr>\
         </hp:secPr>\
         <hp:ctrl>\
           <hp:colPr id=\"\" type=\"NEWSPAPER\" layout=\"LEFT\" colCount=\"{}\" sameSz=\"{same_sz}\" sameGap=\"{}\"/>",
        spec.col_gap_hu,
        if sec_idx == 0 { 1 } else { 0 },
        spec.width_hu,
        spec.height_hu,
        spec.mar_header_hu,
        spec.mar_footer_hu,
        spec.mar_gutter_hu,
        spec.mar_left_hu,
        spec.mar_right_hu,
        spec.mar_top_hu,
        spec.mar_bottom_hu,
        spec.col_count,
        spec.col_gap_hu,
    );

    emit_hf_entries(ctx, false, &spec.headers, &mut out)?;
    emit_hf_entries(ctx, true, &spec.footers, &mut out)?;

    out.push_str("</hp:ctrl></hp:run>");
    Ok(out)
}

pub(super) fn emit_hf_entries(
    ctx: &mut HwpxExportCtx<'_>,
    is_footer: bool,
    slots: &HeaderFooterSlots,
    out: &mut String,
) -> Result<(), IoError> {
    let tag = if is_footer { "hp:footer" } else { "hp:header" };
    for (apply_type, part_opt) in [
        ("BOTH", slots.default.as_ref()),
        ("FIRST", slots.first.as_ref()),
        ("EVEN", slots.even.as_ref()),
    ] {
        let Some(part_id) = part_opt else {
            continue;
        };
        let Some(part) = ctx.pkg.part(part_id) else {
            continue;
        };
        let id = ctx.next_obj_id();
        let _ = write!(
            out,
            "<{tag} id=\"{id}\" applyPageType=\"{apply_type}\"><hp:subList id=\"\" textDirection=\"HORIZONTAL\" lineWrap=\"BREAK\" vertAlign=\"TOP\" linkListIDRef=\"0\" linkListNextIDRef=\"0\" textWidth=\"0\" textHeight=\"0\" hasTextRef=\"0\" hasNumRef=\"0\">"
        );
        export_story_children(ctx, part_id, &part.root, out)?;
        let _ = write!(out, "</hp:subList></{tag}>");
    }
    Ok(())
}

// ============================================================================
// Story, Paragraphs, Runs & Inlines
// ============================================================================

pub(super) fn export_story_children(
    ctx: &mut HwpxExportCtx<'_>,
    owner_part: &PartId,
    container: &OoxmlElement,
    out: &mut String,
) -> Result<(), IoError> {
    let mce = MceContext::standard();
    let scope = MceScope::from_part_and_container(ctx.pkg.part(owner_part), container);
    export_story_children_mce(ctx, owner_part, container, &mce, &scope, 0, out)
}

pub(super) fn export_story_children_mce(
    ctx: &mut HwpxExportCtx<'_>,
    owner_part: &PartId,
    container: &OoxmlElement,
    mce: &MceContext,
    scope: &MceScope,
    depth: usize,
    out: &mut String,
) -> Result<(), IoError> {
    let mut wrote_any = false;
    let logical = mce.logical_children(&container.children, scope, depth, MAX_MCE_DEPTH);
    for item in logical.iter(scope) {
        let Some(child) = item.node.as_element() else {
            continue;
        };
        ctx.cancel.check()?;
        let child_scope = item.scope.push_element(child);
        if child.is_wml("p") {
            export_paragraph(
                ctx,
                owner_part,
                child,
                child_scope.as_ref(),
                None,
                None,
                out,
            )?;
            wrote_any = true;
        } else if child.is_wml("tbl") {
            export_table_paragraph(ctx, owner_part, child, child_scope.as_ref(), None, out)?;
            wrote_any = true;
        } else if child.is_wml("sdt")
            && let Some(content) = find_wml_child(child, "sdtContent")
        {
            let content_scope = child_scope.push_element(content);
            export_story_children_mce(
                ctx,
                owner_part,
                content,
                mce,
                content_scope.as_ref(),
                depth + 1,
                out,
            )?;
            wrote_any = true;
        } else if child.is_wml("ins") || child.is_wml("moveTo") {
            export_story_children_mce(
                ctx,
                owner_part,
                child,
                mce,
                child_scope.as_ref(),
                depth + 1,
                out,
            )?;
            wrote_any = true;
        }
    }
    if !wrote_any && depth == 0 {
        let pid = ctx.next_para_id();
        let _ = write!(
            out,
            "<hp:p id=\"{pid}\" paraPrIDRef=\"0\" styleIDRef=\"0\" pageBreak=\"0\" columnBreak=\"0\" merged=\"0\"/>"
        );
    }
    Ok(())
}

pub(super) fn export_paragraph(
    ctx: &mut HwpxExportCtx<'_>,
    owner_part: &PartId,
    p_elem: &OoxmlElement,
    scope: &MceScope,
    table_ctx: Option<&TableCellStyleContext<'_>>,
    leading_run_xml: Option<&str>,
    out: &mut String,
) -> Result<(), IoError> {
    let p_pr = find_wml_child(p_elem, "pPr");
    let p_style_id = p_pr
        .and_then(|p| find_wml_child(p, "pStyle"))
        .and_then(|ps| ps.wml_attr("val"));
    let resolved_para = ctx.cascade.resolve_paragraph(p_style_id, p_pr, table_ctx);

    let para_pr_id = intern_para_pr_resolved(&mut ctx.header, &ctx.num_map, &resolved_para)?;
    let style_id = resolved_para
        .style_id
        .as_deref()
        .and_then(|sid| ctx.style_id_map.get(sid).copied())
        .unwrap_or(0);
    let page_break = u8::from(resolved_para.page_break_before());
    let column_break = u8::from(has_column_break(p_elem));
    let pid = ctx.next_para_id();

    let _ = write!(
        out,
        "<hp:p id=\"{pid}\" paraPrIDRef=\"{para_pr_id}\" styleIDRef=\"{style_id}\" pageBreak=\"{page_break}\" columnBreak=\"{column_break}\" merged=\"0\">"
    );
    if let Some(leading) = leading_run_xml {
        out.push_str(leading);
    }

    let mce = MceContext::standard();
    let mut runs_xml = String::new();
    let logical = mce.logical_children(&p_elem.children, scope, 0, MAX_MCE_DEPTH);
    for item in logical.iter(scope) {
        let Some(child) = item.node.as_element() else {
            continue;
        };
        ctx.cancel.check()?;
        export_para_child(
            ctx,
            owner_part,
            child,
            &resolved_para.default_run_style,
            item.scope,
            &mut runs_xml,
        )?;
    }
    if runs_xml.is_empty() && leading_run_xml.is_none() {
        let char_pr_id =
            intern_char_pr_resolved(&mut ctx.header, &resolved_para.default_run_style)?;
        let _ = write!(out, "<hp:run charPrIDRef=\"{char_pr_id}\"/>");
    } else {
        out.push_str(&runs_xml);
    }
    out.push_str("</hp:p>\n");
    Ok(())
}

pub(super) fn has_column_break(p_elem: &OoxmlElement) -> bool {
    child_elements(p_elem)
        .filter(|e| e.is_wml("r"))
        .flat_map(child_elements)
        .any(|c| c.is_wml("br") && c.wml_attr("type") == Some("column"))
}

pub(super) fn export_para_child(
    ctx: &mut HwpxExportCtx<'_>,
    owner_part: &PartId,
    child: &OoxmlElement,
    base_run: &ResolvedRunStyle,
    scope: &MceScope,
    out: &mut String,
) -> Result<(), IoError> {
    if child.is_wml("pPr") || child.is_wml("del") || child.is_wml("moveFrom") {
        return Ok(());
    }
    let child_scope = scope.push_element(child);
    if child.is_wml("r") {
        return export_run(ctx, owner_part, child, base_run, child_scope.as_ref(), out);
    }
    if child.is_wml("hyperlink") {
        return export_hyperlink(ctx, owner_part, child, base_run, child_scope.as_ref(), out);
    }
    if child.is_wml("bookmarkStart") {
        return export_bookmark_start(ctx, child, out);
    }
    if child.is_wml("fldSimple") {
        return export_fld_simple(ctx, owner_part, child, base_run, child_scope.as_ref(), out);
    }
    if child.is_wml("ins") || child.is_wml("moveTo") {
        let mce = MceContext::standard();
        let logical = mce.logical_children(&child.children, child_scope.as_ref(), 0, MAX_MCE_DEPTH);
        for item in logical.iter(child_scope.as_ref()) {
            if let Some(inner) = item.node.as_element() {
                export_para_child(ctx, owner_part, inner, base_run, item.scope, out)?;
            }
        }
        return Ok(());
    }
    if child.is_wml("sdt")
        && let Some(content) = find_wml_child(child, "sdtContent")
    {
        let content_scope = child_scope.push_element(content);
        let mce = MceContext::standard();
        let logical =
            mce.logical_children(&content.children, content_scope.as_ref(), 0, MAX_MCE_DEPTH);
        for item in logical.iter(content_scope.as_ref()) {
            if let Some(inner) = item.node.as_element() {
                export_para_child(ctx, owner_part, inner, base_run, item.scope, out)?;
            }
        }
        return Ok(());
    }
    if child.namespace == XmlNamespace::Omml {
        warn_loss(
            &mut ctx.warnings,
            Some(owner_part.as_str()),
            "omitted OMML math equation during HWPX export",
        );
    }
    Ok(())
}

pub(super) fn export_hyperlink(
    ctx: &mut HwpxExportCtx<'_>,
    owner_part: &PartId,
    hl_elem: &OoxmlElement,
    base_run: &ResolvedRunStyle,
    scope: &MceScope,
    out: &mut String,
) -> Result<(), IoError> {
    let raw_url = hl_elem
        .attr(&XmlNamespace::Rels, "id")
        .or_else(|| hl_elem.wml_attr("id"))
        .and_then(|rid| resolve_rel_target(ctx.pkg, owner_part, rid))
        .and_then(|(mode, target)| (mode == TargetMode::External).then_some(target));

    let clean_url = raw_url.as_deref().and_then(sanitize_hyperlink_url);
    let mce = MceContext::standard();
    let logical = mce.logical_children(&hl_elem.children, scope, 0, MAX_MCE_DEPTH);
    let Some(url) = clean_url else {
        if raw_url.is_some() {
            warn_loss(
                &mut ctx.warnings,
                Some(owner_part.as_str()),
                "stripped unsafe hyperlink URL during HWPX export",
            );
        } else if hl_elem.wml_attr("anchor").is_some() {
            warn_loss(
                &mut ctx.warnings,
                Some(owner_part.as_str()),
                "stripped internal anchor hyperlink to plain text during HWPX export",
            );
        }
        for item in logical.iter(scope) {
            if let Some(child) = item.node.as_element() {
                export_para_child(ctx, owner_part, child, base_run, item.scope, out)?;
            }
        }
        return Ok(());
    };

    let fid = ctx.next_field_id();
    let esc_url = esc_text_val(&url)?;
    let _ = write!(
        out,
        "<hp:run charPrIDRef=\"0\"><hp:ctrl><hp:fieldBegin id=\"{fid}\" type=\"HYPERLINK\" name=\"\" editable=\"0\" dirty=\"1\" zorder=\"-1\" fieldid=\"{fid}\"><hp:parameters count=\"2\" name=\"\"><hp:stringParam name=\"Command\">{esc_url}</hp:stringParam><hp:stringParam name=\"Path\">{esc_url}</hp:stringParam></hp:parameters></hp:fieldBegin></hp:ctrl></hp:run>"
    );
    for item in logical.iter(scope) {
        if let Some(child) = item.node.as_element() {
            export_para_child(ctx, owner_part, child, base_run, item.scope, out)?;
        }
    }
    let _ = write!(
        out,
        "<hp:run charPrIDRef=\"0\"><hp:ctrl><hp:fieldEnd beginIDRef=\"{fid}\" fieldid=\"{fid}\"/></hp:ctrl></hp:run>"
    );
    Ok(())
}

pub(super) fn export_bookmark_start(
    ctx: &mut HwpxExportCtx<'_>,
    bm: &OoxmlElement,
    out: &mut String,
) -> Result<(), IoError> {
    let Some(name) = bm.wml_attr("name").map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(());
    };
    if name == "_GoBack" {
        return Ok(());
    }
    let esc_name = esc_attr_val(name)?;
    let _ = ctx;
    let _ = write!(
        out,
        "<hp:run charPrIDRef=\"0\"><hp:ctrl><hp:bookmark name=\"{esc_name}\"/></hp:ctrl></hp:run>"
    );
    Ok(())
}

pub(super) fn export_fld_simple(
    ctx: &mut HwpxExportCtx<'_>,
    owner_part: &PartId,
    fld: &OoxmlElement,
    base_run: &ResolvedRunStyle,
    scope: &MceScope,
    out: &mut String,
) -> Result<(), IoError> {
    let instr = fld.wml_attr("instr").unwrap_or_default();
    let cmd = instr.split_whitespace().next().unwrap_or_default();
    if cmd.eq_ignore_ascii_case("PAGE") {
        out.push_str("<hp:run charPrIDRef=\"0\"><hp:ctrl><hp:pageNum pos=\"TOP_LEFT\" formatType=\"DIGIT\" sideChar=\"\"/></hp:ctrl></hp:run>");
        return Ok(());
    }
    let mce = MceContext::standard();
    let logical = mce.logical_children(&fld.children, scope, 0, MAX_MCE_DEPTH);
    for item in logical.iter(scope) {
        if let Some(child) = item.node.as_element() {
            export_para_child(ctx, owner_part, child, base_run, item.scope, out)?;
        }
    }
    Ok(())
}

pub(super) fn export_run(
    ctx: &mut HwpxExportCtx<'_>,
    owner_part: &PartId,
    r_elem: &OoxmlElement,
    base_run: &ResolvedRunStyle,
    scope: &MceScope,
    out: &mut String,
) -> Result<(), IoError> {
    let r_pr = find_wml_child(r_elem, "rPr");
    let r_style_id = r_pr
        .and_then(|p| find_wml_child(p, "rStyle"))
        .and_then(|rs| rs.wml_attr("val"));
    let resolved_run = ctx.cascade.resolve_run(base_run, r_style_id, r_pr);
    let char_pr_id = intern_char_pr_resolved(&mut ctx.header, &resolved_run)?;

    let mce = MceContext::standard();
    let logical = mce.logical_children(&r_elem.children, scope, 0, MAX_MCE_DEPTH);
    let mut inner = String::new();
    for item in logical.iter(scope) {
        let Some(child) = item.node.as_element() else {
            continue;
        };
        ctx.cancel.check()?;
        export_run_child(ctx, owner_part, child, &mut inner)?;
    }
    if !inner.is_empty() {
        let _ = write!(out, "<hp:run charPrIDRef=\"{char_pr_id}\">{inner}</hp:run>");
    }
    Ok(())
}

pub(super) fn export_run_child(
    ctx: &mut HwpxExportCtx<'_>,
    owner_part: &PartId,
    child: &OoxmlElement,
    out: &mut String,
) -> Result<(), IoError> {
    if child.is_wml("rPr")
        || child.is_wml("footnoteRef")
        || child.is_wml("endnoteRef")
        || child.is_wml("fldChar")
        || child.is_wml("instrText")
    {
        return Ok(());
    }
    if child.is_wml("t") {
        return emit_hwpx_text(&collect_text(child), out);
    }
    if child.is_wml("tab") {
        out.push_str("<hp:tab/>");
        return Ok(());
    }
    if child.is_wml("br") {
        match child.wml_attr("type").map(str::trim) {
            Some("page") => out.push_str("<hp:pageBreak/>"),
            Some("column") => {}
            _ => out.push_str("<hp:lineBreak/>"),
        }
        return Ok(());
    }
    if child.is_wml("drawing") {
        return export_w_drawing(ctx, owner_part, child, out);
    }
    if child.is_wml("footnoteReference") {
        if let Some(id) = child.wml_attr("id") {
            return export_note_ref(ctx, id.trim(), false, out);
        }
        return Ok(());
    }
    if child.is_wml("endnoteReference") {
        if let Some(id) = child.wml_attr("id") {
            return export_note_ref(ctx, id.trim(), true, out);
        }
        return Ok(());
    }
    if child.is_wml("pict") || child.is_wml("object") || child.is_wml("control") {
        warn_loss(
            &mut ctx.warnings,
            Some(owner_part.as_str()),
            format!(
                "omitted unsupported `<w:{}>` element in HWPX export",
                child.local_name
            ),
        );
    }
    Ok(())
}
