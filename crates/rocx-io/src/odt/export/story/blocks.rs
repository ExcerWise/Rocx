use super::*;

pub(super) fn index_notes_map<'a>(
    pkg: &'a OoxmlPackage,
    part_id: &PartId,
    elem_name: &str,
) -> BTreeMap<String, &'a OoxmlElement> {
    let mut map = BTreeMap::new();
    let Some(part) = pkg.part(part_id) else {
        return map;
    };
    for child in child_elements(&part.root) {
        if !child.is_wml(elem_name) {
            continue;
        }
        let Some(id) = child.wml_attr("id") else {
            continue;
        };
        let note_ty = child.wml_attr("type").unwrap_or("normal");
        if id == "-1" || id == "0" || note_ty != "normal" {
            continue;
        }
        map.insert(id.to_owned(), child);
    }
    map
}

pub(super) fn collect_comment_marker_ids(root: &OoxmlElement, anchored: &mut BTreeSet<String>) {
    let mut stack = vec![root];
    while let Some(el) = stack.pop() {
        if (el.is_wml("commentRangeStart") || el.is_wml("commentReference"))
            && let Some(id) = el.wml_attr("id")
        {
            anchored.insert(id.to_owned());
        }
        for child in el.children.iter().rev() {
            if let OoxmlNode::Element(ce) = child {
                stack.push(ce.as_ref());
            }
        }
    }
}

pub(super) fn index_bookmarks_in_blocks(
    blocks: &[(&OoxmlElement, MceScope)],
) -> BTreeMap<String, String> {
    let mut map = BTreeMap::new();
    let mut stack: Vec<&OoxmlElement> = blocks.iter().map(|(el, _)| *el).collect();
    while let Some(el) = stack.pop() {
        if el.is_wml("bookmarkStart")
            && let Some(id) = el.wml_attr("id")
            && let Some(name) = el.wml_attr("name")
        {
            map.insert(id.to_owned(), name.to_owned());
        }
        for child in el.children.iter().rev() {
            if let OoxmlNode::Element(ce) = child {
                stack.push(ce.as_ref());
            }
        }
    }
    map
}

/// Emits an ordered slice of block-level elements (`w:p`, `w:tbl`, `w:sdt`, `w:ins`, `w:del`, etc.).
pub(in super::super) fn emit_story_block_slice(
    blocks: &[&OoxmlElement],
    out: &mut String,
    scope: ExportStyleScope,
    ctx: &mut StoryCtx<'_>,
) -> Result<(), IoError> {
    let mce = MceContext::standard();
    let logical_blocks = mce.expand_element_slice(blocks, &ctx.mce_scope, 0, MAX_MCE_DEPTH);
    let prev_bm = std::mem::replace(
        &mut ctx.bookmarks_by_id,
        index_bookmarks_in_blocks(&logical_blocks),
    );
    let mut list_emitter = ListStreamEmitter::new(scope);
    let res = emit_blocks_inner(&logical_blocks, out, scope, &mut list_emitter, ctx);
    list_emitter.close_all(out);
    ctx.bookmarks_by_id = prev_bm;
    res
}

pub(super) fn is_standalone_page_break_para(el: &OoxmlElement) -> bool {
    if !el.is_wml("p") {
        return false;
    }
    let mut single_run: Option<&OoxmlElement> = None;
    for child in &el.children {
        match child {
            OoxmlNode::Text(t) if t.value.trim().is_empty() => {}
            OoxmlNode::Element(ce) if ce.is_wml("r") && single_run.is_none() => {
                single_run = Some(ce.as_ref());
            }
            _ => return false,
        }
    }
    let Some(run) = single_run else {
        return false;
    };
    let mut has_page_br = false;
    for child in &run.children {
        match child {
            OoxmlNode::Text(t) if t.value.trim().is_empty() => {}
            OoxmlNode::Element(ce)
                if ce.is_wml("br")
                    && !has_page_br
                    && ce.wml_attr("type") == Some("page")
                    && ce.wml_attr("clear").is_none() =>
            {
                has_page_br = true;
            }
            _ => return false,
        }
    }
    has_page_br
}

pub(super) fn emit_blocks_inner(
    blocks: &[(&OoxmlElement, MceScope)],
    out: &mut String,
    scope: ExportStyleScope,
    list_emitter: &mut ListStreamEmitter,
    ctx: &mut StoryCtx<'_>,
) -> Result<(), IoError> {
    let mut idx = 0usize;
    let mut pending_tbl_break_before = false;
    while idx < blocks.len() {
        ctx.cancel.check()?;
        let (block, block_scope) = &blocks[idx];
        let block = *block;
        if block.is_wml("p") {
            if idx > 0
                && is_standalone_page_break_para(block)
                && ctx.owner_part.as_str() == "word/document.xml"
                && blocks.get(idx + 1).is_some_and(|(n, _)| n.is_wml("tbl"))
            {
                pending_tbl_break_before = true;
                idx += 1;
                continue;
            }
            let dc_consumed = try_emit_drop_cap_pair(blocks, idx, out, scope, list_emitter, ctx)?;
            if dc_consumed > 0 {
                idx += dc_consumed;
                continue;
            }
            let break_after = !is_standalone_page_break_para(block)
                && ctx.owner_part.as_str() != "word/comments.xml"
                && blocks
                    .get(idx + 1)
                    .is_some_and(|(n, _)| is_standalone_page_break_para(n));
            let prev_mce = std::mem::replace(
                &mut ctx.mce_scope,
                block_scope.push_element(block).into_owned(),
            );
            let res = emit_paragraph_block(block, out, scope, list_emitter, break_after, ctx);
            ctx.mce_scope = prev_mce;
            res?;
            if break_after {
                idx += 1;
            }
        } else if block.is_wml("tbl") {
            list_emitter.close_all(out);
            ensure_section_break_before_table(out, scope, ctx)?;
            let before_page = std::mem::take(&mut pending_tbl_break_before);
            let after_page = ctx.owner_part.as_str() == "word/document.xml"
                && blocks
                    .get(idx + 1)
                    .is_some_and(|(n, _)| is_standalone_page_break_para(n));
            let prev_mce = std::mem::replace(&mut ctx.mce_scope, block_scope.clone());
            let res = export_table(
                block,
                out,
                scope,
                TableBreakFlags {
                    before_page,
                    after_page,
                },
                ctx,
            );
            ctx.mce_scope = prev_mce;
            res?;
            if after_page {
                idx += 1;
            }
        } else if block.is_wml("sdt") {
            if let Some(content) = find_wml_child(block, "sdtContent") {
                let sdt_scope = block_scope.push_element(block);
                let content_scope = sdt_scope.push_element(content);
                let mce = MceContext::standard();
                let logical = mce.logical_children(
                    &content.children,
                    content_scope.as_ref(),
                    0,
                    MAX_MCE_DEPTH,
                );
                let inner: Vec<(&OoxmlElement, MceScope)> = logical
                    .iter(content_scope.as_ref())
                    .filter_map(|item| {
                        item.node
                            .as_element()
                            .map(|el| (el.as_ref(), item.scope.clone()))
                    })
                    .collect();
                emit_blocks_inner(&inner, out, scope, list_emitter, ctx)?;
            }
        } else if block.is_wml("ins") || block.is_wml("moveTo") {
            let prev_mce = std::mem::replace(
                &mut ctx.mce_scope,
                block_scope.push_element(block).into_owned(),
            );
            let res = emit_block_insertion(block, out, scope, list_emitter, ctx);
            ctx.mce_scope = prev_mce;
            res?;
        } else if block.is_wml("del") || block.is_wml("moveFrom") {
            let prev_mce = std::mem::replace(
                &mut ctx.mce_scope,
                block_scope.push_element(block).into_owned(),
            );
            let res = emit_block_deletion(block, out, scope, list_emitter, ctx);
            ctx.mce_scope = prev_mce;
            res?;
        } else if block.is_wml("bookmarkStart") || block.is_wml("bookmarkEnd") {
            let mut bm = String::new();
            emit_bookmark_elem(block, &mut bm, ctx)?;
            if !bm.is_empty() {
                list_emitter.close_all(out);
                let _ = write!(out, "<text:p>{bm}</text:p>");
            }
        } else if block.namespace == XmlNamespace::Omml {
            let txt = collect_element_text(block);
            if !txt.is_empty() {
                list_emitter.close_all(out);
                ensure_section_break_before_table(out, scope, ctx)?;
                let mut p_xml = String::new();
                write_odf_text_with_ws(&txt, &mut p_xml, ctx.warnings)?;
                let _ = write!(out, "<text:p>{p_xml}</text:p>");
            }
            warn_loss(
                ctx.warnings,
                Some(ctx.owner_part.as_str()),
                "block OMML math expression degraded to plain text in ODT export",
            );
        }
        idx += 1;
    }
    Ok(())
}

pub(super) fn ensure_section_break_before_table(
    out: &mut String,
    scope: ExportStyleScope,
    ctx: &mut StoryCtx<'_>,
) -> Result<(), IoError> {
    if ctx.pending_master_page.is_none() && ctx.pending_page_number.is_none() {
        return Ok(());
    }
    let (mp, pg) = ctx.take_pending_section_attrs();
    let mut p_spec = OdfParaStyleSpec {
        page_number: pg,
        ..OdfParaStyleSpec::default()
    };
    let mut inner = String::new();
    p_spec.write_xml(&mut inner, ctx.warnings)?;
    let (auto, _) = ctx.styles.auto_scope_mut(scope);
    let style_name = auto.register(
        "paragraph",
        "P",
        Some("Standard"),
        mp.as_deref(),
        None,
        inner,
    )?;
    p_spec.page_number = None;
    let esc_st = esc_attr(&style_name, ctx.warnings)?;
    let _ = write!(out, r#"<text:p text:style-name="{esc_st}"/>"#);
    Ok(())
}

pub(super) fn emit_block_insertion(
    block: &OoxmlElement,
    out: &mut String,
    scope: ExportStyleScope,
    list_emitter: &mut ListStreamEmitter,
    ctx: &mut StoryCtx<'_>,
) -> Result<(), IoError> {
    if block.is_wml("moveTo") {
        warn_loss(
            ctx.warnings,
            Some(ctx.owner_part.as_str()),
            "tracked block moveTo degraded to insertion in ODT export",
        );
    }
    let cid = ctx.revisions.register_insertion(block);
    let esc_cid = esc_attr(&cid, ctx.warnings)?;
    list_emitter.close_all(out);
    let _ = write!(out, r#"<text:change-start text:change-id="{esc_cid}"/>"#);
    let inner: Vec<(&OoxmlElement, MceScope)> = MceContext::standard()
        .logical_children(&block.children, &ctx.mce_scope, 0, MAX_MCE_DEPTH)
        .iter(&ctx.mce_scope)
        .filter_map(|item| {
            item.node
                .as_element()
                .map(|el| (el.as_ref(), item.scope.clone()))
        })
        .collect();
    emit_blocks_inner(&inner, out, scope, list_emitter, ctx)?;
    list_emitter.close_all(out);
    let _ = write!(out, r#"<text:change-end text:change-id="{esc_cid}"/>"#);
    Ok(())
}

pub(super) fn emit_block_deletion(
    block: &OoxmlElement,
    out: &mut String,
    scope: ExportStyleScope,
    list_emitter: &mut ListStreamEmitter,
    ctx: &mut StoryCtx<'_>,
) -> Result<(), IoError> {
    if block.is_wml("moveFrom") {
        warn_loss(
            ctx.warnings,
            Some(ctx.owner_part.as_str()),
            "tracked block moveFrom degraded to deletion in ODT export",
        );
    }
    let inner: Vec<(&OoxmlElement, MceScope)> = MceContext::standard()
        .logical_children(&block.children, &ctx.mce_scope, 0, MAX_MCE_DEPTH)
        .iter(&ctx.mce_scope)
        .filter_map(|item| {
            item.node
                .as_element()
                .map(|el| (el.as_ref(), item.scope.clone()))
        })
        .collect();
    let mut del_buf = String::new();
    let mut del_emitter = ListStreamEmitter::new(scope);
    emit_blocks_inner(&inner, &mut del_buf, scope, &mut del_emitter, ctx)?;
    del_emitter.close_all(&mut del_buf);
    if del_buf.is_empty() {
        let txt = collect_element_text(block);
        if !txt.is_empty() {
            let mut txt_xml = String::new();
            write_odf_text_with_ws(&txt, &mut txt_xml, ctx.warnings)?;
            let _ = write!(del_buf, "<text:p>{txt_xml}</text:p>");
        }
    }
    let cid = ctx.revisions.register_deletion(block, del_buf);
    let esc_cid = esc_attr(&cid, ctx.warnings)?;
    list_emitter.close_all(out);
    let _ = write!(out, r#"<text:change text:change-id="{esc_cid}"/>"#);
    Ok(())
}

pub(super) fn try_emit_drop_cap_pair(
    blocks: &[(&OoxmlElement, MceScope)],
    idx: usize,
    out: &mut String,
    scope: ExportStyleScope,
    list_emitter: &mut ListStreamEmitter,
    ctx: &mut StoryCtx<'_>,
) -> Result<usize, IoError> {
    let frame_p = blocks[idx].0;
    let Some(frame_ppr) = find_wml_child(frame_p, "pPr") else {
        return Ok(0);
    };
    let mut frame_spec = OdfParaStyleSpec::from_ppr_elem(frame_ppr, &ctx.styles.theme, true);
    let Some(mut dc) = frame_spec.drop_cap.take() else {
        return Ok(0);
    };
    let frame_text = collect_element_text(frame_p);
    let char_count = count_graphemes(&frame_text);
    if !(1..=10).contains(&char_count) {
        return Ok(0);
    }
    let Some((body_p, body_scope)) = blocks.get(idx + 1).map(|(el, sc)| (*el, sc)) else {
        return Ok(0);
    };
    if !body_p.is_wml("p") || has_drop_cap_or_page_break(body_p) {
        return Ok(0);
    }
    let break_after = ctx.owner_part.as_str() != "word/comments.xml"
        && blocks
            .get(idx + 2)
            .is_some_and(|(n, _)| is_standalone_page_break_para(n));

    dc.char_count = char_count as u8;
    if dc.mode == OdtDropCapMode::InMargin {
        warn_loss(
            ctx.warnings,
            Some(ctx.owner_part.as_str()),
            "drop cap 'in margin' placement exported as standard drop cap in ODT",
        );
    }
    dc.style_name = register_drop_cap_text_style(frame_p, scope, ctx)?;

    let (pending_mp, pending_pg) = ctx.take_pending_section_attrs();
    let body_ppr = find_wml_child(body_p, "pPr");
    let p_style_id = body_ppr
        .and_then(|pr| find_wml_child(pr, "pStyle"))
        .and_then(|e| e.wml_attr("val"));
    let mut direct_spec = body_ppr
        .map(|pr| OdfParaStyleSpec::from_ppr_elem(pr, &ctx.styles.theme, true))
        .unwrap_or_default();
    direct_spec.drop_cap = Some(dc);
    direct_spec.break_before_page = direct_spec
        .break_before_page
        .or(frame_spec.break_before_page);
    direct_spec.suppress_line_numbers = direct_spec
        .suppress_line_numbers
        .or(frame_spec.suppress_line_numbers);
    direct_spec.suppress_auto_hyphens = direct_spec
        .suppress_auto_hyphens
        .or(frame_spec.suppress_auto_hyphens);

    let para_text_spec = extract_para_text_spec(body_p, body_ppr, &ctx.styles.theme);
    let list_info = resolve_para_list_info(&direct_spec, p_style_id, ctx);
    let outline_level = resolve_para_outline_level(&direct_spec, p_style_id, ctx);
    let list_ref = list_info
        .as_ref()
        .map(|(nid, ilvl, start)| (nid.as_str(), *ilvl, *start));
    let _in_list = list_emitter.enter_paragraph(
        out,
        list_ref,
        ctx.list_shared,
        ctx.numbering,
        ctx.warnings,
    )?;

    let frame_inline = emit_drop_cap_frame_inline(frame_p, ctx)?;
    let prev_pts = std::mem::replace(&mut ctx.para_text_spec, para_text_spec.clone());
    let prev_mce = std::mem::replace(
        &mut ctx.mce_scope,
        body_scope.push_element(body_p).into_owned(),
    );
    let seg_res = emit_para_inline_segments(body_p, scope, ctx);
    ctx.mce_scope = prev_mce;
    ctx.para_text_spec = prev_pts;
    let mut segments = seg_res?;
    if segments.is_empty() {
        segments.push((false, frame_inline));
    } else {
        segments[0].1 = format!("{frame_inline}{}", segments[0].1);
    }

    emit_para_segments_xml(
        &segments,
        &direct_spec,
        ParaEmitMeta {
            p_style_id,
            para_text_spec: &para_text_spec,
            outline_level,
            pending: (pending_mp, pending_pg),
            leading_comments: String::new(),
            ppr_change_id: None,
            break_after_page: break_after,
        },
        out,
        scope,
        ctx,
    )?;
    Ok(if break_after { 3 } else { 2 })
}

pub(super) fn emit_drop_cap_frame_inline(
    frame_p: &OoxmlElement,
    ctx: &mut StoryCtx<'_>,
) -> Result<String, IoError> {
    let mut out = String::new();
    for ch in child_elements(frame_p) {
        if ch.is_wml("pPr") {
            continue;
        }
        if ch.is_wml("bookmarkStart") || ch.is_wml("bookmarkEnd") {
            emit_bookmark_elem(ch, &mut out, ctx)?;
        } else {
            let txt = collect_element_text(ch);
            if !txt.is_empty() {
                write_odf_text_with_ws(&txt, &mut out, ctx.warnings)?;
            }
        }
    }
    Ok(out)
}

pub(super) fn has_drop_cap_or_page_break(p: &OoxmlElement) -> bool {
    let Some(ppr) = find_wml_child(p, "pPr") else {
        return false;
    };
    if let Some(frame_pr) = find_wml_child(ppr, "framePr")
        && matches!(frame_pr.wml_attr("dropCap"), Some("drop" | "margin"))
    {
        return true;
    }
    find_wml_child(ppr, "pageBreakBefore").is_some_and(wml_on_off)
}

pub(super) fn register_drop_cap_text_style(
    frame_p: &OoxmlElement,
    scope: ExportStyleScope,
    ctx: &mut StoryCtx<'_>,
) -> Result<Option<String>, IoError> {
    let Some(first_run) = child_elements(frame_p).find(|e| e.is_wml("r")) else {
        return Ok(None);
    };
    let Some(rpr) = find_wml_child(first_run, "rPr") else {
        return Ok(None);
    };
    let t_spec = OdfTextStyleSpec::from_rpr_elem(rpr, &ctx.styles.theme);
    if t_spec.is_empty() {
        return Ok(None);
    }
    let mut inner = String::new();
    let (auto, fonts) = ctx.styles.auto_scope_mut(scope);
    t_spec.write_xml(&mut inner, fonts, ctx.warnings)?;
    if inner.is_empty() {
        return Ok(None);
    }
    let name = auto.register("text", "T", None, None, None, inner)?;
    Ok(Some(name))
}

pub(super) fn emit_para_segments_xml(
    segments: &[(bool, String)],
    direct_spec: &OdfParaStyleSpec,
    meta: ParaEmitMeta<'_>,
    out: &mut String,
    scope: ExportStyleScope,
    ctx: &mut StoryCtx<'_>,
) -> Result<(), IoError> {
    if let Some(cid) = &meta.ppr_change_id {
        let esc_cid = esc_attr(cid, ctx.warnings)?;
        let _ = write!(out, r#"<text:change-start text:change-id="{esc_cid}"/>"#);
    }

    let (mut first_seg_mp, mut first_seg_pg) = meta.pending;
    let seg_count = segments.len();
    for (seg_idx, (has_page_break_before, inline_xml)) in segments.iter().enumerate() {
        let mut spec = build_effective_para_spec(direct_spec, meta.p_style_id, ctx);
        if *has_page_break_before {
            spec.break_before_page = Some(true);
        }
        if meta.break_after_page && seg_idx + 1 == seg_count {
            spec.break_after_page = Some(true);
        }
        if let Some(pnum) = first_seg_pg.take() {
            spec.page_number = Some(pnum);
        }
        let mp_for_seg = first_seg_mp.take();
        let parent_odf = meta
            .p_style_id
            .map(|id| ctx.styles.odf_para_style_name(id).to_owned());

        let style_name = register_para_auto_style(
            &spec,
            meta.para_text_spec,
            parent_odf.as_deref(),
            mp_for_seg.as_deref(),
            scope,
            ctx,
        )?;
        let style_attr = match style_name.as_deref() {
            Some(sname) => {
                let esc = esc_attr(sname, ctx.warnings)?;
                format!(r#" text:style-name="{esc}""#)
            }
            None => String::new(),
        };
        let (open_tag, close_tag) = if let Some(lvl) = meta.outline_level.filter(|_| seg_idx == 0) {
            (
                format!(r#"<text:h{style_attr} text:outline-level="{lvl}">"#),
                "</text:h>",
            )
        } else {
            (format!("<text:p{style_attr}>"), "</text:p>")
        };
        out.push_str(&open_tag);
        if seg_idx == 0 {
            out.push_str(&meta.leading_comments);
        }
        out.push_str(inline_xml);
        out.push_str(close_tag);
    }

    if let Some(cid) = meta.ppr_change_id {
        let esc_cid = esc_attr(&cid, ctx.warnings)?;
        let _ = write!(out, r#"<text:change-end text:change-id="{esc_cid}"/>"#);
    }
    Ok(())
}

pub(super) fn emit_paragraph_block(
    p: &OoxmlElement,
    out: &mut String,
    scope: ExportStyleScope,
    list_emitter: &mut ListStreamEmitter,
    break_after_page: bool,
    ctx: &mut StoryCtx<'_>,
) -> Result<(), IoError> {
    let (pending_mp, pending_pg) = ctx.take_pending_section_attrs();
    let ppr = find_wml_child(p, "pPr");
    let p_style_id = ppr
        .and_then(|pr| find_wml_child(pr, "pStyle"))
        .and_then(|e| e.wml_attr("val"));

    let mut direct_spec = ppr
        .map(|pr| OdfParaStyleSpec::from_ppr_elem(pr, &ctx.styles.theme, true))
        .unwrap_or_default();
    if let Some(dc) = &mut direct_spec.drop_cap {
        let g = count_graphemes(&collect_element_text(p));
        if (1..=10).contains(&g) {
            dc.char_count = g as u8;
        }
        if dc.mode == OdtDropCapMode::InMargin {
            warn_loss(
                ctx.warnings,
                Some(ctx.owner_part.as_str()),
                "drop cap 'in margin' placement exported as standard drop cap in ODT",
            );
        }
        dc.style_name = register_drop_cap_text_style(p, scope, ctx)?;
    }

    if let Some(rpr) = ppr.and_then(|pr| find_wml_child(pr, "rPr"))
        && (find_wml_child(rpr, "ins").is_some()
            || find_wml_child(rpr, "del").is_some()
            || find_wml_child(rpr, "moveFrom").is_some()
            || find_wml_child(rpr, "moveTo").is_some())
    {
        warn_loss(
            ctx.warnings,
            Some(ctx.owner_part.as_str()),
            "tracked paragraph mark insertion/deletion/move omitted in ODT export",
        );
    }

    let ppr_change_id = ppr
        .and_then(|pr| find_wml_child(pr, "pPrChange"))
        .map(|pc| ctx.revisions.register_format_change(pc));

    let para_text_spec = extract_para_text_spec(p, ppr, &ctx.styles.theme);
    let list_info = resolve_para_list_info(&direct_spec, p_style_id, ctx);
    let outline_level = resolve_para_outline_level(&direct_spec, p_style_id, ctx);

    let list_ref = list_info
        .as_ref()
        .map(|(nid, ilvl, start)| (nid.as_str(), *ilvl, *start));
    let _in_list = list_emitter.enter_paragraph(
        out,
        list_ref,
        ctx.list_shared,
        ctx.numbering,
        ctx.warnings,
    )?;

    let prev_pts = std::mem::replace(&mut ctx.para_text_spec, para_text_spec.clone());
    let mut segments = emit_para_inline_segments(p, scope, ctx)?;
    ctx.para_text_spec = prev_pts;
    if segments.is_empty() {
        segments.push((false, String::new()));
    }

    let mut leading_comments = String::new();
    if scope == ExportStyleScope::Content && !ctx.unanchored_root_comments.is_empty() {
        let roots = std::mem::take(&mut ctx.unanchored_root_comments);
        for cid in roots {
            emit_comment_tree(&cid, &mut leading_comments, scope, ctx)?;
        }
    }

    emit_para_segments_xml(
        &segments,
        &direct_spec,
        ParaEmitMeta {
            p_style_id,
            para_text_spec: &para_text_spec,
            outline_level,
            pending: (pending_mp, pending_pg),
            leading_comments,
            ppr_change_id,
            break_after_page,
        },
        out,
        scope,
        ctx,
    )?;
    direct_spec.outline_lvl = None;
    Ok(())
}

pub(super) fn extract_para_text_spec(
    p: &OoxmlElement,
    ppr: Option<&OoxmlElement>,
    theme: &ThemeCatalog,
) -> OdfTextStyleSpec {
    let Some(rpr) = ppr.and_then(|pr| find_wml_child(pr, "rPr")) else {
        return OdfTextStyleSpec::default();
    };
    let mut spec = OdfTextStyleSpec::from_rpr_elem(rpr, theme);
    if spec.is_empty() {
        return spec;
    }
    filter_spec_by_text_runs(p, &mut spec, theme);
    spec
}

pub(super) fn filter_spec_by_text_runs(
    el: &OoxmlElement,
    spec: &mut OdfTextStyleSpec,
    theme: &ThemeCatalog,
) {
    let mut after_note_marker = false;
    for child in child_elements(el) {
        if child.namespace != XmlNamespace::Wml {
            continue;
        }
        match child.local_name.as_ref() {
            "pPr" | "del" | "moveFrom" | "bookmarkStart" | "bookmarkEnd" | "commentRangeStart"
            | "commentRangeEnd" => {}
            "r" => {
                let has_note_marker = child_elements(child)
                    .any(|c| c.is_wml("footnoteRef") || c.is_wml("endnoteRef"));
                if has_note_marker {
                    after_note_marker = true;
                    continue;
                }
                if after_note_marker {
                    after_note_marker = false;
                    if is_synthetic_note_spacer_run(child) {
                        continue;
                    }
                }
                if is_text_bearing_run(child) {
                    let r_spec = find_wml_child(child, "rPr")
                        .map(|pr| OdfTextStyleSpec::from_rpr_elem(pr, theme))
                        .unwrap_or_default();
                    spec.retain_defined_in(&r_spec);
                }
            }
            "sdt" => {
                after_note_marker = false;
                if let Some(content) = find_wml_child(child, "sdtContent") {
                    filter_spec_by_text_runs(content, spec, theme);
                }
            }
            "hyperlink" | "ins" | "moveTo" | "smartTag" | "customXml" | "fldSimple" => {
                after_note_marker = false;
                filter_spec_by_text_runs(child, spec, theme);
            }
            _ => after_note_marker = false,
        }
    }
}
