use super::*;

pub(super) fn is_synthetic_note_spacer_run(run: &OoxmlElement) -> bool {
    if find_wml_child(run, "rPr").is_some() {
        return false;
    }
    let mut non_rpr = child_elements(run).filter(|c| !c.is_wml("rPr"));
    match (non_rpr.next(), non_rpr.next()) {
        (Some(only), None) if only.is_wml("t") => collect_element_text(only) == " ",
        _ => false,
    }
}

pub(super) fn is_text_bearing_run(run: &OoxmlElement) -> bool {
    child_elements(run).any(|c| {
        c.namespace == XmlNamespace::Wml
            && match c.local_name.as_ref() {
                "t" | "tab" | "cr" | "sym" => true,
                "br" => c.wml_attr("type") != Some("page"),
                _ => false,
            }
    })
}

pub(super) fn resolve_para_list_info(
    direct: &OdfParaStyleSpec,
    p_style_id: Option<&str>,
    ctx: &mut StoryCtx<'_>,
) -> Option<(String, u8, Option<u32>)> {
    if let Some(nid) = direct.num_id.as_deref() {
        if nid == "0" {
            return None;
        }
        let ilvl = direct.ilvl.unwrap_or(0);
        let start = ctx.numbering.take_start_override(nid, ilvl);
        return Some((nid.to_owned(), ilvl, start));
    }
    if let Some(sid) = p_style_id
        && let Some((nid, ilvl)) = ctx.styles.style_num_link(sid)
    {
        let nid = nid.to_owned();
        let eff_ilvl = direct.ilvl.unwrap_or(ilvl);
        let start = ctx.numbering.take_start_override(&nid, eff_ilvl);
        return Some((nid, eff_ilvl, start));
    }
    None
}

pub(super) fn resolve_para_outline_level(
    direct: &OdfParaStyleSpec,
    p_style_id: Option<&str>,
    ctx: &StoryCtx<'_>,
) -> Option<u8> {
    if let Some(lvl) = direct.outline_lvl {
        return Some(lvl.saturating_add(1));
    }
    let id = p_style_id?;
    ctx.styles.style_outline_level(id)
}

pub(super) fn build_effective_para_spec(
    direct: &OdfParaStyleSpec,
    p_style_id: Option<&str>,
    ctx: &StoryCtx<'_>,
) -> OdfParaStyleSpec {
    let mut spec = OdfParaStyleSpec::default();
    if let Some(ov) = &ctx.cell_overrides {
        spec.merge_from(&ov.para);
    }
    let _ = p_style_id;
    spec.merge_from(direct);
    spec
}

pub(super) fn register_para_auto_style(
    spec: &OdfParaStyleSpec,
    para_text_spec: &OdfTextStyleSpec,
    parent_odf: Option<&str>,
    master_page: Option<&str>,
    scope: ExportStyleScope,
    ctx: &mut StoryCtx<'_>,
) -> Result<Option<String>, IoError> {
    let mut eff_text = para_text_spec.clone();
    if let Some(sup) = spec.suppress_auto_hyphens {
        eff_text.hyphenate.get_or_insert(!sup);
    }
    if spec.is_empty() && eff_text.is_empty() && master_page.is_none() {
        return Ok(parent_odf.map(str::to_owned));
    }
    let mut inner = String::new();
    spec.write_xml(&mut inner, ctx.warnings)?;
    let (auto, fonts) = ctx.styles.auto_scope_mut(scope);
    eff_text.write_xml(&mut inner, fonts, ctx.warnings)?;
    if inner.is_empty() && master_page.is_none() {
        return Ok(parent_odf.map(str::to_owned));
    }
    let name = auto.register("paragraph", "P", parent_odf, master_page, None, inner)?;
    Ok(Some(name))
}

pub(super) fn emit_para_inline_segments(
    p: &OoxmlElement,
    scope: ExportStyleScope,
    ctx: &mut StoryCtx<'_>,
) -> Result<Vec<(bool, String)>, IoError> {
    let mut col = InlineCollector::default();
    let nodes: Vec<&OoxmlElement> = child_elements(p).filter(|e| !e.is_wml("pPr")).collect();
    emit_inline_elements(&nodes, &mut col, scope, ctx)?;
    if !col.field_stack.is_empty() {
        warn_loss(
            ctx.warnings,
            Some(ctx.owner_part.as_str()),
            "unclosed complex OOXML field emitted cached result",
        );
        while let Some(st) = col.field_stack.pop() {
            col.target_buf().push_str(&st.result_xml);
        }
    }
    Ok(col.finish())
}

pub(super) fn emit_inline_elements(
    elems: &[&OoxmlElement],
    col: &mut InlineCollector,
    scope: ExportStyleScope,
    ctx: &mut StoryCtx<'_>,
) -> Result<(), IoError> {
    emit_inline_elements_mce(elems, col, scope, ctx, 0)
}

pub(super) fn emit_inline_elements_mce(
    elems: &[&OoxmlElement],
    col: &mut InlineCollector,
    scope: ExportStyleScope,
    ctx: &mut StoryCtx<'_>,
    depth: usize,
) -> Result<(), IoError> {
    if depth > MAX_MCE_DEPTH {
        return Ok(());
    }
    let mce = MceContext::standard();
    let expanded = mce.expand_element_slice(elems, &ctx.mce_scope, depth, MAX_MCE_DEPTH);
    for (el, item_scope) in expanded {
        ctx.cancel.check()?;
        let elem_scope = item_scope.push_element(el).into_owned();
        let prev_mce = std::mem::replace(&mut ctx.mce_scope, elem_scope);
        let res = emit_single_inline_elem(el, col, scope, ctx, &mce, depth);
        ctx.mce_scope = prev_mce;
        res?;
    }
    Ok(())
}

pub(super) fn emit_single_inline_elem(
    el: &OoxmlElement,
    col: &mut InlineCollector,
    scope: ExportStyleScope,
    ctx: &mut StoryCtx<'_>,
    mce: &MceContext,
    depth: usize,
) -> Result<(), IoError> {
    match (el.namespace.clone(), el.local_name.as_ref()) {
        (XmlNamespace::Wml, "r") => {
            let run_scope = ctx.mce_scope.clone();
            emit_run_elem(el, col, scope, ctx, mce, &run_scope)?;
        }
        (XmlNamespace::Wml, "hyperlink") => emit_hyperlink_elem(el, col, scope, ctx)?,
        (XmlNamespace::Wml, "fldSimple") => emit_fld_simple_elem(el, col, scope, ctx)?,
        (XmlNamespace::Wml, "bookmarkStart" | "bookmarkEnd") => {
            emit_bookmark_elem(el, col.target_buf(), ctx)?;
        }
        (XmlNamespace::Wml, "commentRangeStart" | "commentRangeEnd") => {
            emit_comment_range_marker(el, col.target_buf(), scope, ctx)?;
        }
        (XmlNamespace::Wml, "ins" | "moveTo") => {
            if el.is_wml("moveTo") {
                warn_loss(
                    ctx.warnings,
                    Some(ctx.owner_part.as_str()),
                    "tracked inline moveTo degraded to insertion in ODT export",
                );
            }
            let cid = ctx.revisions.register_insertion(el);
            let esc_cid = esc_attr(&cid, ctx.warnings)?;
            let _ = write!(
                col.target_buf(),
                r#"<text:change-start text:change-id="{esc_cid}"/>"#
            );
            let children: Vec<&OoxmlElement> = child_elements(el).collect();
            emit_inline_elements_mce(&children, col, scope, ctx, depth + 1)?;
            let _ = write!(
                col.target_buf(),
                r#"<text:change-end text:change-id="{esc_cid}"/>"#
            );
        }
        (XmlNamespace::Wml, "del" | "moveFrom") => {
            emit_inline_deletion(el, col, scope, ctx)?;
        }
        (XmlNamespace::Wml, "sdt") => {
            if let Some(content) = find_wml_child(el, "sdtContent") {
                let c_scope = ctx.mce_scope.push_element(content).into_owned();
                let prev_mce = std::mem::replace(&mut ctx.mce_scope, c_scope);
                let children: Vec<&OoxmlElement> = child_elements(content).collect();
                let res = emit_inline_elements_mce(&children, col, scope, ctx, depth + 1);
                ctx.mce_scope = prev_mce;
                res?;
            }
        }
        (XmlNamespace::Wml, "smartTag" | "customXml") => {
            let children: Vec<&OoxmlElement> = child_elements(el).collect();
            emit_inline_elements_mce(&children, col, scope, ctx, depth + 1)?;
        }
        (XmlNamespace::Wml, "drawing") => {
            let mut d_ctx = DrawingEmitCtx {
                pkg: ctx.pkg,
                owner_part: &ctx.owner_part,
                auto_scope: ctx.styles.auto_scope_mut(scope).0,
                media: ctx.media,
                cancel: ctx.cancel,
                warnings: ctx.warnings,
            };
            let xml = export_w_drawing(el, &mut d_ctx)?;
            col.target_buf().push_str(&xml);
        }
        (XmlNamespace::Wml, "pict") => {
            let mut d_ctx = DrawingEmitCtx {
                pkg: ctx.pkg,
                owner_part: &ctx.owner_part,
                auto_scope: ctx.styles.auto_scope_mut(scope).0,
                media: ctx.media,
                cancel: ctx.cancel,
                warnings: ctx.warnings,
            };
            let xml = export_vml_pict(el, &mut d_ctx)?;
            col.target_buf().push_str(&xml);
        }
        (XmlNamespace::Omml, _) => {
            let txt = collect_element_text(el);
            if !txt.is_empty() {
                write_odf_text_with_ws(&txt, col.target_buf(), ctx.warnings)?;
                warn_loss(
                    ctx.warnings,
                    Some(ctx.owner_part.as_str()),
                    "OMML math expression degraded to plain text in ODT export",
                );
            }
        }
        _ => {}
    }
    Ok(())
}

pub(super) fn emit_inline_deletion(
    el: &OoxmlElement,
    col: &mut InlineCollector,
    scope: ExportStyleScope,
    ctx: &mut StoryCtx<'_>,
) -> Result<(), IoError> {
    if el.is_wml("moveFrom") {
        warn_loss(
            ctx.warnings,
            Some(ctx.owner_part.as_str()),
            "tracked inline moveFrom degraded to deletion in ODT export",
        );
    }
    let prev_pts = std::mem::take(&mut ctx.para_text_spec);
    let mut del_col = InlineCollector::default();
    let children: Vec<&OoxmlElement> = child_elements(el).collect();
    let emit_res = emit_inline_elements(&children, &mut del_col, scope, ctx);
    ctx.para_text_spec = prev_pts;
    emit_res?;
    let del_runs: String = del_col.finish().into_iter().map(|(_, s)| s).collect();
    let deleted_xml = if del_runs.is_empty() {
        let plain = collect_element_text(el);
        let mut p_txt = String::new();
        if !plain.is_empty() {
            write_odf_text_with_ws(&plain, &mut p_txt, ctx.warnings)?;
        }
        format!("<text:p>{p_txt}</text:p>")
    } else {
        format!("<text:p>{del_runs}</text:p>")
    };
    let cid = ctx.revisions.register_deletion(el, deleted_xml);
    let esc_cid = esc_attr(&cid, ctx.warnings)?;
    let _ = write!(
        col.target_buf(),
        r#"<text:change text:change-id="{esc_cid}"/>"#
    );
    Ok(())
}

pub(super) fn emit_run_elem(
    r: &OoxmlElement,
    col: &mut InlineCollector,
    scope: ExportStyleScope,
    ctx: &mut StoryCtx<'_>,
    mce: &MceContext,
    mce_scope: &MceScope,
) -> Result<(), IoError> {
    let rpr = find_wml_child(r, "rPr");
    let rpr_change_id = rpr
        .and_then(|pr| find_wml_child(pr, "rPrChange"))
        .map(|rc| ctx.revisions.register_format_change(rc));

    if let Some(top) = col.field_stack.last_mut()
        && !top.in_result
        && !has_fld_char(r)
    {
        for child in child_elements(r) {
            if child.is_wml("instrText") {
                top.instr.push_str(&collect_element_text(child));
            }
        }
        return Ok(());
    }

    if has_fld_char(r) {
        for child in child_elements(r) {
            if child.is_wml("fldChar") {
                handle_fld_char(child, rpr, col, scope, ctx)?;
            } else if child.is_wml("instrText")
                && let Some(top) = col.field_stack.last_mut()
                && !top.in_result
            {
                top.instr.push_str(&collect_element_text(child));
            }
        }
        return Ok(());
    }

    if let Some(cid) = &rpr_change_id {
        let esc_cid = esc_attr(cid, ctx.warnings)?;
        let _ = write!(
            col.target_buf(),
            r#"<text:change-start text:change-id="{esc_cid}"/>"#
        );
    }

    let mut run_content = String::new();
    let logical = mce.logical_children(&r.children, mce_scope, 0, MAX_MCE_DEPTH);
    for item in logical.iter(mce_scope) {
        let Some(child) = item.node.as_element() else {
            continue;
        };
        if child.is_wml("rPr") {
            continue;
        }
        emit_run_child(child, rpr, &mut run_content, col, scope, ctx)?;
    }

    flush_run_content(rpr, &mut run_content, col, scope, ctx)?;

    if let Some(cid) = rpr_change_id {
        let esc_cid = esc_attr(&cid, ctx.warnings)?;
        let _ = write!(
            col.target_buf(),
            r#"<text:change-end text:change-id="{esc_cid}"/>"#
        );
    }
    Ok(())
}

pub(super) fn has_fld_char(r: &OoxmlElement) -> bool {
    child_elements(r).any(|e| e.is_wml("fldChar"))
}

pub(super) fn handle_fld_char(
    fld_char: &OoxmlElement,
    rpr: Option<&OoxmlElement>,
    col: &mut InlineCollector,
    scope: ExportStyleScope,
    ctx: &mut StoryCtx<'_>,
) -> Result<(), IoError> {
    match fld_char.wml_attr("fldCharType") {
        Some("begin") => {
            col.field_stack.push(ComplexFieldState {
                in_result: false,
                instr: String::new(),
                result_xml: String::new(),
                result_plain: String::new(),
                first_rpr: rpr.map(|p| OdfTextStyleSpec::from_rpr_elem(p, &ctx.styles.theme)),
                first_r_style: rpr
                    .and_then(|p| find_wml_child(p, "rStyle"))
                    .and_then(|e| e.wml_attr("val"))
                    .map(str::to_owned),
            });
        }
        Some("separate") => {
            if let Some(top) = col.field_stack.last_mut() {
                top.in_result = true;
            }
        }
        Some("end") => {
            if let Some(top) = col.field_stack.pop() {
                let emitted = resolve_field_to_odf(
                    &top.instr,
                    &top.result_xml,
                    &top.result_plain,
                    top.first_rpr.as_ref(),
                    top.first_r_style.as_deref(),
                    scope,
                    ctx,
                )?;
                col.target_buf().push_str(&emitted);
            }
        }
        _ => {}
    }
    Ok(())
}

pub(super) fn flush_run_content(
    rpr: Option<&OoxmlElement>,
    run_content: &mut String,
    col: &mut InlineCollector,
    scope: ExportStyleScope,
    ctx: &mut StoryCtx<'_>,
) -> Result<(), IoError> {
    if !run_content.is_empty() {
        let pending = std::mem::take(run_content);
        let styled = wrap_with_run_style(rpr, pending, scope, ctx)?;
        col.target_buf().push_str(&styled);
    }
    Ok(())
}

pub(super) fn emit_run_child(
    child: &OoxmlElement,
    rpr: Option<&OoxmlElement>,
    run_content: &mut String,
    col: &mut InlineCollector,
    scope: ExportStyleScope,
    ctx: &mut StoryCtx<'_>,
) -> Result<(), IoError> {
    if child.is_wml("t") || child.is_wml("delText") {
        let raw = collect_element_text(child);
        let text = if col.trim_one_leading_space {
            col.trim_one_leading_space = false;
            raw.strip_prefix(' ').unwrap_or(&raw)
        } else {
            raw.as_str()
        };
        if let Some(top) = col.field_stack.last_mut()
            && top.in_result
        {
            top.result_plain.push_str(text);
        }
        write_odf_text_with_ws(text, run_content, ctx.warnings)?;
        return Ok(());
    }
    col.trim_one_leading_space = false;
    match (child.namespace.clone(), child.local_name.as_ref()) {
        (XmlNamespace::Wml, "tab") => run_content.push_str("<text:tab/>"),
        (XmlNamespace::Wml, "cr") => run_content.push_str("<text:line-break/>"),
        (XmlNamespace::Wml, "softHyphen") => run_content.push('\u{00AD}'),
        (XmlNamespace::Wml, "noBreakHyphen") => run_content.push('\u{2011}'),
        (XmlNamespace::Wml, "br") => {
            if child.wml_attr("type") == Some("page") {
                flush_run_content(rpr, run_content, col, scope, ctx)?;
                col.split_for_page_break();
            } else {
                run_content.push_str("<text:line-break/>");
            }
        }
        (XmlNamespace::Wml, "sym") => {
            let font_latin = rpr
                .and_then(|pr| find_wml_child(pr, "rFonts"))
                .and_then(|f| f.wml_attr("ascii").or_else(|| f.wml_attr("hAnsi")));
            emit_w_sym(child, font_latin, run_content, ctx.warnings)?;
        }
        (XmlNamespace::Wml, "footnoteRef" | "endnoteRef") => {
            col.trim_one_leading_space = true;
        }
        (XmlNamespace::Wml, "footnoteReference" | "endnoteReference") => {
            if let Some(id) = child.wml_attr("id") {
                let is_endnote = child.local_name.as_ref() == "endnoteReference";
                let default_ref_style = if is_endnote {
                    "EndnoteReference"
                } else {
                    "FootnoteReference"
                };
                flush_run_content(rpr, run_content, col, scope, ctx)?;
                let mut note_xml = String::new();
                emit_note_ref(id, is_endnote, &mut note_xml, ctx)?;
                if !note_xml.is_empty() {
                    let r_style_id = rpr
                        .and_then(|pr| find_wml_child(pr, "rStyle"))
                        .and_then(|e| e.wml_attr("val"))
                        .filter(|s| *s != default_ref_style);
                    let direct_spec =
                        rpr.map(|pr| OdfTextStyleSpec::from_rpr_elem(pr, &ctx.styles.theme));
                    let wrapped = wrap_with_text_spec(
                        r_style_id,
                        direct_spec.as_ref(),
                        note_xml,
                        scope,
                        ctx,
                    )?;
                    col.target_buf().push_str(&wrapped);
                }
            }
        }
        (XmlNamespace::Wml, "commentReference") => {
            if let Some(id) = child.wml_attr("id") {
                flush_run_content(rpr, run_content, col, scope, ctx)?;
                emit_comment_tree(id, col.target_buf(), scope, ctx)?;
            }
        }
        (XmlNamespace::Wml, "drawing") => {
            let mut d_ctx = DrawingEmitCtx {
                pkg: ctx.pkg,
                owner_part: &ctx.owner_part,
                auto_scope: ctx.styles.auto_scope_mut(scope).0,
                media: ctx.media,
                cancel: ctx.cancel,
                warnings: ctx.warnings,
            };
            let xml = export_w_drawing(child, &mut d_ctx)?;
            run_content.push_str(&xml);
        }
        (XmlNamespace::Wml, "pict") => {
            let mut d_ctx = DrawingEmitCtx {
                pkg: ctx.pkg,
                owner_part: &ctx.owner_part,
                auto_scope: ctx.styles.auto_scope_mut(scope).0,
                media: ctx.media,
                cancel: ctx.cancel,
                warnings: ctx.warnings,
            };
            let xml = export_vml_pict(child, &mut d_ctx)?;
            run_content.push_str(&xml);
        }
        _ => {}
    }
    Ok(())
}

pub(super) fn emit_w_sym(
    sym: &OoxmlElement,
    run_font: Option<&str>,
    out: &mut String,
    warnings: &mut WarningCollector,
) -> Result<(), IoError> {
    let hex = sym.wml_attr("char").unwrap_or_default();
    let Some(cp) = u32::from_str_radix(hex.trim(), 16).ok() else {
        return Ok(());
    };
    let Some(raw_ch) = char::from_u32(cp) else {
        return Ok(());
    };
    let font = sym.wml_attr("font").or(run_font);
    let mapped = font
        .and_then(detect_symbol_encoding)
        .map_or(raw_ch, |enc| remap_symbol_char(enc, raw_ch));
    let s = mapped.to_string();
    write_odf_text_with_ws(&s, out, warnings)
}

pub(super) fn wrap_with_run_style(
    rpr: Option<&OoxmlElement>,
    inner_xml: String,
    scope: ExportStyleScope,
    ctx: &mut StoryCtx<'_>,
) -> Result<String, IoError> {
    let r_style_id = rpr
        .and_then(|pr| find_wml_child(pr, "rStyle"))
        .and_then(|e| e.wml_attr("val"));
    let direct_spec = rpr.map(|pr| OdfTextStyleSpec::from_rpr_elem(pr, &ctx.styles.theme));
    wrap_with_text_spec(r_style_id, direct_spec.as_ref(), inner_xml, scope, ctx)
}

pub(super) fn wrap_with_text_spec(
    r_style_id: Option<&str>,
    direct_spec: Option<&OdfTextStyleSpec>,
    inner_xml: String,
    scope: ExportStyleScope,
    ctx: &mut StoryCtx<'_>,
) -> Result<String, IoError> {
    let parent_odf = r_style_id
        .and_then(|id| ctx.styles.odf_char_style_name(id))
        .map(str::to_owned);

    let mut effective_spec = OdfTextStyleSpec::default();
    if let Some(ov) = &ctx.cell_overrides {
        effective_spec.merge_from(&ov.text);
    }
    if let Some(ds) = direct_spec {
        effective_spec.merge_from(ds);
    }

    if effective_spec.is_empty() && parent_odf.is_none() {
        return Ok(inner_xml);
    }
    if parent_odf.is_none()
        && !ctx.para_text_spec.is_empty()
        && effective_spec == ctx.para_text_spec
    {
        return Ok(inner_xml);
    }

    let mut props_xml = String::new();
    let mut dummy_fonts = BTreeSet::new();
    effective_spec.write_xml(&mut props_xml, &mut dummy_fonts, ctx.warnings)?;

    let style_name = if props_xml.is_empty() {
        parent_odf.unwrap_or_default()
    } else {
        let (auto, fonts) = ctx.styles.auto_scope_mut(scope);
        fonts.extend(dummy_fonts);
        auto.register("text", "T", parent_odf.as_deref(), None, None, props_xml)?
    };
    if style_name.is_empty() {
        return Ok(inner_xml);
    }
    let esc_st = esc_attr(&style_name, ctx.warnings)?;
    Ok(format!(
        r#"<text:span text:style-name="{esc_st}">{inner_xml}</text:span>"#
    ))
}

pub(super) fn emit_hyperlink_elem(
    hl: &OoxmlElement,
    col: &mut InlineCollector,
    scope: ExportStyleScope,
    ctx: &mut StoryCtx<'_>,
) -> Result<(), IoError> {
    let mut inner_col = InlineCollector::default();
    let children: Vec<&OoxmlElement> = child_elements(hl).collect();
    emit_inline_elements(&children, &mut inner_col, scope, ctx)?;
    let inner_xml: String = inner_col.finish().into_iter().map(|(_, s)| s).collect();

    let rid = hl.attr(&XmlNamespace::Rels, "id");
    let anchor = hl.wml_attr("anchor").filter(|s| !s.is_empty());

    let resolved_href = if let Some(rel_id) = rid {
        match resolve_rel_by_id(ctx.pkg, &ctx.owner_part, rel_id) {
            Some(ResolvedRel::External(raw)) => sanitize_hyperlink_href(raw, anchor, ctx.warnings),
            _ => None,
        }
    } else {
        anchor.map(|a| format!("#{a}"))
    };

    let Some(href) = resolved_href else {
        if rid.is_some() {
            ctx.warnings.push(ImportWarning {
                kind: ImportWarningKind::Repair,
                part: Some(ctx.owner_part.as_str().to_owned()),
                message: "stripped unsafe or unresolvable hyperlink target during ODT export"
                    .to_owned(),
            });
        }
        col.target_buf().push_str(&inner_xml);
        return Ok(());
    };

    ctx.styles.need_hyperlink_style = true;
    let esc_href = esc_attr(&href, ctx.warnings)?;
    let _ = write!(
        col.target_buf(),
        r#"<text:a xlink:type="simple" xlink:href="{esc_href}" text:style-name="Internet_20_link">{inner_xml}</text:a>"#
    );
    Ok(())
}

pub(super) fn sanitize_hyperlink_href(
    raw: &str,
    anchor: Option<&str>,
    _warnings: &mut WarningCollector,
) -> Option<String> {
    let base = sanitize_hyperlink_url(raw)?;
    if let Some(a) = anchor
        && !base.contains('#')
    {
        Some(format!("{base}#{a}"))
    } else {
        Some(base)
    }
}

pub(super) fn emit_fld_simple_elem(
    fld: &OoxmlElement,
    col: &mut InlineCollector,
    scope: ExportStyleScope,
    ctx: &mut StoryCtx<'_>,
) -> Result<(), IoError> {
    let instr = fld.wml_attr("instr").unwrap_or_default();
    let mut inner_col = InlineCollector::default();
    let children: Vec<&OoxmlElement> = child_elements(fld).collect();
    emit_inline_elements(&children, &mut inner_col, scope, ctx)?;
    let result_xml: String = inner_col.finish().into_iter().map(|(_, s)| s).collect();
    let result_plain = collect_element_text(fld);
    let first_rpr_elem = children
        .iter()
        .copied()
        .find(|c| c.is_wml("r"))
        .and_then(|r| find_wml_child(r, "rPr"));
    let first_rpr = first_rpr_elem.map(|p| OdfTextStyleSpec::from_rpr_elem(p, &ctx.styles.theme));
    let first_r_style = first_rpr_elem
        .and_then(|p| find_wml_child(p, "rStyle"))
        .and_then(|e| e.wml_attr("val"));
    let emitted = resolve_field_to_odf(
        instr,
        &result_xml,
        &result_plain,
        first_rpr.as_ref(),
        first_r_style,
        scope,
        ctx,
    )?;
    col.target_buf().push_str(&emitted);
    Ok(())
}
