use super::*;

pub(super) fn collect_inline_bookmark(
    ctx: &mut OdtImportContext<'_>,
    state: &mut StoryStreamState,
    collector: &mut ParaCollector,
    ce: &RawXmlElement,
    local: &str,
) -> Result<(), IoError> {
    let mut xml = String::new();
    emit_block_bookmark(ctx, &mut xml, state, ce, local)?;
    if !xml.is_empty() {
        collector.items.push(ParaItem::RawInlineXml(xml));
    }
    Ok(())
}

pub(super) fn collect_inline_annotation(
    ctx: &mut OdtImportContext<'_>,
    state: &mut StoryStreamState,
    collector: &mut ParaCollector,
    ce: &RawXmlElement,
    local: &str,
) -> Result<(), IoError> {
    if local == "annotation" {
        let Some(idx) = ctx.lookup_annotation_idx(ce) else {
            return Ok(());
        };
        let entry = ctx.comments.entries[idx].clone();
        if entry.is_resolved_reply {
            return Ok(());
        }
        let cid = entry.cid;
        if let Some(name) = odf_attr(ce, ODF_OFFICE_NS, "name").filter(|s| !s.is_empty())
            && entry.has_end_marker
        {
            state.open_comment_anchors.insert(name.to_owned(), cid);
            collector.items.push(ParaItem::RawInlineXml(format!(
                r#"<w:commentRangeStart w:id="{cid}"/>"#
            )));
        } else {
            collector.items.push(ParaItem::RawInlineXml(format!(
                r#"<w:commentRangeStart w:id="{cid}"/><w:commentRangeEnd w:id="{cid}"/><w:r><w:commentReference w:id="{cid}"/></w:r>"#
            )));
        }
    } else if let Some(name) = odf_attr(ce, ODF_OFFICE_NS, "name").filter(|s| !s.is_empty())
        && let Some(cid) = state.open_comment_anchors.remove(name)
    {
        collector.items.push(ParaItem::RawInlineXml(format!(
            r#"<w:commentRangeEnd w:id="{cid}"/><w:r><w:commentReference w:id="{cid}"/></w:r>"#
        )));
    }
    Ok(())
}

pub(super) fn collect_inline_field(
    _ctx: &mut OdtImportContext<'_>,
    collector: &mut ParaCollector,
    ce: &RawXmlElement,
    local: &str,
    fmt: &RunFormat,
) -> Result<(), IoError> {
    let instr = match local {
        "page-number" => "PAGE".to_owned(),
        "page-count" => "NUMPAGES".to_owned(),
        "date" => "DATE".to_owned(),
        "time" => "TIME".to_owned(),
        "title" => "TITLE".to_owned(),
        "creator" | "initial-creator" => "AUTHOR".to_owned(),
        "subject" => "SUBJECT".to_owned(),
        "description" => "COMMENTS".to_owned(),
        "keywords" => "KEYWORDS".to_owned(),
        "file-name" => "FILENAME".to_owned(),
        "bookmark-ref" => {
            let ref_name = odf_attr(ce, ODF_TEXT_NS, "ref-name").unwrap_or("");
            if ref_name.is_empty() {
                "REF".to_owned()
            } else {
                let kind = if odf_attr(ce, ODF_TEXT_NS, "reference-format") == Some("page") {
                    "PAGEREF"
                } else {
                    "REF"
                };
                if ref_name.chars().any(char::is_whitespace) {
                    format!(r#"{kind} "{ref_name}""#)
                } else {
                    format!("{kind} {ref_name}")
                }
            }
        }
        _ => return Ok(()),
    };
    let display = collect_plain_text_forward(ce);
    let fallback = if display.is_empty() {
        match local {
            "page-number" | "page-count" => "1",
            _ => "",
        }
    } else {
        display.as_str()
    };

    let esc_instr = escape_xml_attr(&instr).map_err(map_store_error)?;
    let mut inner_run = String::new();
    let mut rpr = String::new();
    write_rpr_inner_xml(&mut rpr, &fmt.text_props, fmt.r_style_id.as_deref())?;
    inner_run.push_str("<w:r>");
    if !rpr.is_empty() {
        let _ = write!(inner_run, "<w:rPr>{rpr}</w:rPr>");
    }
    write_w_t(&mut inner_run, fallback)?;
    inner_run.push_str("</w:r>");

    collector.push_non_text_visual(ParaItem::RawInlineXml(format!(
        r#"<w:fldSimple w:instr="{esc_instr}">{inner_run}</w:fldSimple>"#
    )));
    Ok(())
}

pub(super) fn collect_ruby_fallback(
    ctx: &mut OdtImportContext<'_>,
    state: &mut StoryStreamState,
    collector: &mut ParaCollector,
    ce: &RawXmlElement,
    fmt: &RunFormat,
    story: StoryKind,
    depth: usize,
) -> Result<(), IoError> {
    if let Some(base) = element_children(ce)
        .find(|c| c.namespace.as_str() == ODF_TEXT_NS && c.local_name.as_ref() == "ruby-base")
    {
        collect_inline_children(ctx, state, collector, base, fmt, story, depth + 1)?;
    }
    Ok(())
}

pub(super) fn handle_change_boundary(
    ctx: &OdtImportContext<'_>,
    state: &mut StoryStreamState,
    ce: &RawXmlElement,
    is_start: bool,
    at_para_start: bool,
) {
    let Some(cid) = odf_attr(ce, ODF_TEXT_NS, "change-id").filter(|s| !s.is_empty()) else {
        return;
    };
    let Some(region) = ctx.changed_regions.get(cid) else {
        return;
    };
    match region.kind {
        ChangedKind::Insertion => {
            if is_start {
                state.active_rev_ins.push(region.clone());
            } else if let Some(pos) = state
                .active_rev_ins
                .iter()
                .rposition(|r| r.region_id == region.region_id)
            {
                state.active_rev_ins.remove(pos);
            }
        }
        ChangedKind::FormatChange => {
            if is_start {
                if at_para_start && state.para_started_rev_fmt.is_none() {
                    state.para_started_rev_fmt = Some(region.clone());
                }
                state.active_rev_fmt.push(region.clone());
            } else {
                if at_para_start
                    && state
                        .para_started_rev_fmt
                        .as_ref()
                        .is_some_and(|r| r.region_id == region.region_id)
                {
                    state.para_started_rev_fmt = None;
                }
                if let Some(pos) = state
                    .active_rev_fmt
                    .iter()
                    .rposition(|r| r.region_id == region.region_id)
                {
                    state.active_rev_fmt.remove(pos);
                }
            }
        }
        ChangedKind::Deletion(_) => {}
    }
}

pub(super) fn collect_inline_deletion(
    ctx: &mut OdtImportContext<'_>,
    state: &mut StoryStreamState,
    collector: &mut ParaCollector,
    ce: &RawXmlElement,
    story: StoryKind,
) -> Result<(), IoError> {
    let Some(cid) = odf_attr(ce, ODF_TEXT_NS, "change-id").filter(|s| !s.is_empty()) else {
        return Ok(());
    };
    let Some(region) = ctx.changed_regions.get(cid).cloned() else {
        return Ok(());
    };
    let ChangedKind::Deletion(nodes) = &region.kind else {
        return Ok(());
    };
    let mut del_xml = String::new();
    emit_deletion_nodes(ctx, &mut del_xml, state, nodes, &region, story)?;
    if !del_xml.is_empty() {
        collector.push_non_text_visual(ParaItem::RawInlineXml(del_xml));
    }
    Ok(())
}

pub(super) fn emit_deletion_nodes(
    ctx: &mut OdtImportContext<'_>,
    out: &mut String,
    _state: &mut StoryStreamState,
    nodes: &[RawXmlNode],
    region: &ChangedRegion,
    story: StoryKind,
) -> Result<(), IoError> {
    let base_fmt = RunFormat::default();
    let mut del_state = StoryStreamState::default();
    let mut sub = ParaCollector::new();
    collect_inline_nodes(ctx, &mut del_state, &mut sub, nodes, &base_fmt, story, 1)?;
    sub.items.retain(is_kept_del_item);
    coalesce_adjacent_text_items(&mut sub.items);
    let mut inner_runs = String::new();
    serialize_del_items(ctx, &sub.items, &mut inner_runs)?;
    if inner_runs.is_empty() {
        return Ok(());
    }
    write_rev_wrapper_open(ctx, out, "w:del", region)?;
    out.push_str(&inner_runs);
    out.push_str("</w:del>");
    Ok(())
}

pub(super) fn is_kept_del_item(item: &ParaItem) -> bool {
    match item {
        ParaItem::RawInlineXml(raw) => {
            raw.contains("<w:drawing>")
                || raw.contains("<w:footnoteReference")
                || raw.contains("<w:endnoteReference")
        }
        _ => true,
    }
}

pub(super) fn serialize_del_items(
    ctx: &mut OdtImportContext<'_>,
    items: &[ParaItem],
    out: &mut String,
) -> Result<(), IoError> {
    for item in items {
        match item {
            ParaItem::Text { text, fmt, .. } => {
                write_run_xml(ctx, out, fmt, None, |buf| write_w_del_text(buf, text))?;
            }
            ParaItem::Tab { fmt, .. } => {
                write_run_xml(ctx, out, fmt, None, |buf| {
                    buf.push_str("<w:tab/>");
                    Ok(())
                })?;
            }
            ParaItem::LineBreak { fmt, .. } => {
                write_run_xml(ctx, out, fmt, None, |buf| {
                    buf.push_str("<w:br/>");
                    Ok(())
                })?;
            }
            ParaItem::Hyperlink { target, items: sub } => match target {
                HyperlinkEmitTarget::External(rel_id) => {
                    let esc_id = escape_xml_attr(rel_id).map_err(map_store_error)?;
                    let _ = write!(out, r#"<w:hyperlink r:id="{esc_id}">"#);
                    serialize_del_items(ctx, sub, out)?;
                    out.push_str("</w:hyperlink>");
                }
                HyperlinkEmitTarget::Anchor(anchor) => {
                    let esc_anchor = escape_xml_attr(anchor).map_err(map_store_error)?;
                    let _ = write!(out, r#"<w:hyperlink w:anchor="{esc_anchor}">"#);
                    serialize_del_items(ctx, sub, out)?;
                    out.push_str("</w:hyperlink>");
                }
                HyperlinkEmitTarget::Stripped => serialize_del_items(ctx, sub, out)?,
            },
            ParaItem::RawInlineXml(raw) => {
                if raw.contains("<w:drawing>")
                    || raw.contains("<w:footnoteReference")
                    || raw.contains("<w:endnoteReference")
                {
                    out.push_str(raw);
                }
            }
        }
    }
    Ok(())
}

pub(super) fn serialize_para_items(
    ctx: &mut OdtImportContext<'_>,
    items: &[ParaItem],
    out: &mut String,
) -> Result<(), IoError> {
    for item in items {
        match item {
            ParaItem::Text {
                text,
                fmt,
                rev_ins,
                rev_fmt,
                ..
            } => {
                let mut run = String::new();
                write_run_xml(ctx, &mut run, fmt, rev_fmt.as_ref(), |buf| {
                    write_w_t(buf, text)
                })?;
                if let Some(ins) = rev_ins {
                    write_rev_wrapper_open(ctx, out, "w:ins", ins)?;
                    out.push_str(&run);
                    out.push_str("</w:ins>");
                } else {
                    out.push_str(&run);
                }
            }
            ParaItem::Tab { fmt, rev_ins } => {
                let mut run = String::new();
                write_run_xml(ctx, &mut run, fmt, None, |buf| {
                    buf.push_str("<w:tab/>");
                    Ok(())
                })?;
                if let Some(ins) = rev_ins {
                    write_rev_wrapper_open(ctx, out, "w:ins", ins)?;
                    out.push_str(&run);
                    out.push_str("</w:ins>");
                } else {
                    out.push_str(&run);
                }
            }
            ParaItem::LineBreak { fmt, rev_ins } => {
                let mut run = String::new();
                write_run_xml(ctx, &mut run, fmt, None, |buf| {
                    buf.push_str("<w:br/>");
                    Ok(())
                })?;
                if let Some(ins) = rev_ins {
                    write_rev_wrapper_open(ctx, out, "w:ins", ins)?;
                    out.push_str(&run);
                    out.push_str("</w:ins>");
                } else {
                    out.push_str(&run);
                }
            }
            ParaItem::Hyperlink { target, items: sub } => match target {
                HyperlinkEmitTarget::External(rel_id) => {
                    let esc_id = escape_xml_attr(rel_id).map_err(map_store_error)?;
                    let _ = write!(out, r#"<w:hyperlink r:id="{esc_id}">"#);
                    serialize_para_items(ctx, sub, out)?;
                    out.push_str("</w:hyperlink>");
                }
                HyperlinkEmitTarget::Anchor(anchor) => {
                    let esc_anchor = escape_xml_attr(anchor).map_err(map_store_error)?;
                    let _ = write!(out, r#"<w:hyperlink w:anchor="{esc_anchor}">"#);
                    serialize_para_items(ctx, sub, out)?;
                    out.push_str("</w:hyperlink>");
                }
                HyperlinkEmitTarget::Stripped => serialize_para_items(ctx, sub, out)?,
            },
            ParaItem::RawInlineXml(raw) => out.push_str(raw),
        }
    }
    Ok(())
}

pub(super) fn write_run_xml<F>(
    ctx: &mut OdtImportContext<'_>,
    out: &mut String,
    fmt: &RunFormat,
    rev_fmt: Option<&ChangedRegion>,
    write_inner: F,
) -> Result<(), IoError>
where
    F: FnOnce(&mut String) -> Result<(), IoError>,
{
    let mut rpr = String::new();
    write_rpr_inner_xml(&mut rpr, &fmt.text_props, fmt.r_style_id.as_deref())?;
    if let Some(rev) = rev_fmt {
        write_rpr_change_xml(ctx, &mut rpr, rev)?;
    }
    out.push_str("<w:r>");
    if !rpr.is_empty() {
        let _ = write!(out, "<w:rPr>{rpr}</w:rPr>");
    }
    write_inner(out)?;
    out.push_str("</w:r>");
    Ok(())
}

pub(super) fn write_rev_wrapper_open(
    ctx: &mut OdtImportContext<'_>,
    out: &mut String,
    tag: &str,
    rev: &ChangedRegion,
) -> Result<(), IoError> {
    let rev_id = ctx.alloc_or_get_rev_id(&rev.region_id);
    let _ = write!(out, r#"<{tag} w:id="{rev_id}""#);
    if let Some(author) = rev.author.as_deref() {
        let esc = escape_xml_attr(author).map_err(map_store_error)?;
        let _ = write!(out, r#" w:author="{esc}""#);
    }
    if let Some(date) = rev.date.as_deref() {
        let esc = escape_xml_attr(date).map_err(map_store_error)?;
        let _ = write!(out, r#" w:date="{esc}""#);
    }
    out.push('>');
    Ok(())
}

pub(super) fn write_rpr_change_xml(
    ctx: &mut OdtImportContext<'_>,
    out: &mut String,
    rev: &ChangedRegion,
) -> Result<(), IoError> {
    write_rev_wrapper_open(ctx, out, "w:rPrChange", rev)?;
    out.push_str("<w:rPr/></w:rPrChange>");
    Ok(())
}

pub(super) fn write_ppr_change_xml(
    ctx: &mut OdtImportContext<'_>,
    out: &mut String,
    rev: &ChangedRegion,
) -> Result<(), IoError> {
    write_rev_wrapper_open(ctx, out, "w:pPrChange", rev)?;
    out.push_str("<w:pPr/></w:pPrChange>");
    Ok(())
}

pub(super) fn write_w_t(out: &mut String, text: &str) -> Result<(), IoError> {
    write_text_tag(out, "w:t", text)
}

pub(super) fn write_w_del_text(out: &mut String, text: &str) -> Result<(), IoError> {
    write_text_tag(out, "w:delText", text)
}

pub(super) fn write_text_tag(out: &mut String, tag: &str, text: &str) -> Result<(), IoError> {
    let esc = escape_xml(text).map_err(map_store_error)?;
    let needs_preserve = text.starts_with(char::is_whitespace)
        || text.ends_with(char::is_whitespace)
        || text.contains("  ")
        || text.contains('\t');
    if needs_preserve {
        let _ = write!(out, r#"<{tag} xml:space="preserve">{esc}</{tag}>"#);
    } else {
        let _ = write!(out, "<{tag}>{esc}</{tag}>");
    }
    Ok(())
}

pub(super) fn emit_list_block(
    ctx: &mut OdtImportContext<'_>,
    out: &mut String,
    state: &mut StoryStreamState,
    list_elem: &RawXmlElement,
    story: StoryKind,
    parent_list: Option<&ActiveListCtx>,
    depth: usize,
) -> Result<(), IoError> {
    if depth > MAX_ODT_NESTING_DEPTH {
        return Err(IoError::LimitExceeded(format!(
            "ODT list nesting depth exceeds {MAX_ODT_NESTING_DEPTH}"
        )));
    }
    if parent_list.is_none() && !list_has_item_paragraph(list_elem, 0) {
        return emit_header_only_list_children(ctx, out, state, list_elem, story, depth);
    }
    let scope = story.style_scope();
    let mut active = resolve_active_list_ctx(ctx, list_elem, scope, parent_list)?;
    if active.level == 8 && parent_list.is_some_and(|p| p.level >= 8) {
        ctx.warn(
            ImportWarningKind::Loss,
            None,
            "clamped ODT list level beyond OOXML max level 9",
        );
    }

    let mut emitted_any_item = false;
    for child in element_children(list_elem) {
        if child.namespace.as_str() != ODF_TEXT_NS {
            continue;
        }
        match child.local_name.as_ref() {
            "list-item" => {
                let spec = ListItemSpec {
                    item_elem: child,
                    story,
                    is_header: false,
                    depth: depth + 1,
                    is_first_item: !emitted_any_item,
                };
                emit_list_item(ctx, out, state, &mut active, spec)?;
                emitted_any_item = true;
            }
            "list-header" => {
                let spec = ListItemSpec {
                    item_elem: child,
                    story,
                    is_header: true,
                    depth: depth + 1,
                    is_first_item: !emitted_any_item,
                };
                emit_list_item(ctx, out, state, &mut active, spec)?;
            }
            _ => {}
        }
    }
    Ok(())
}

pub(super) fn list_has_item_paragraph(list_elem: &RawXmlElement, depth: usize) -> bool {
    if depth > MAX_ODT_NESTING_DEPTH {
        return false;
    }
    element_children(list_elem).any(|child| {
        if child.namespace.as_str() != ODF_TEXT_NS {
            return false;
        }
        match child.local_name.as_ref() {
            "list-item" => element_children(child).any(|grand| {
                grand.namespace.as_str() == ODF_TEXT_NS
                    && match grand.local_name.as_ref() {
                        "p" | "h" => true,
                        "list" => list_has_item_paragraph(grand, depth + 1),
                        _ => false,
                    }
            }),
            "list-header" => element_children(child).any(|grand| {
                grand.namespace.as_str() == ODF_TEXT_NS
                    && grand.local_name.as_ref() == "list"
                    && list_has_item_paragraph(grand, depth + 1)
            }),
            _ => false,
        }
    })
}

pub(super) fn emit_header_only_list_children(
    ctx: &mut OdtImportContext<'_>,
    out: &mut String,
    state: &mut StoryStreamState,
    list_elem: &RawXmlElement,
    story: StoryKind,
    depth: usize,
) -> Result<(), IoError> {
    if depth > MAX_ODT_NESTING_DEPTH {
        return Err(IoError::LimitExceeded(format!(
            "ODT list nesting depth exceeds {MAX_ODT_NESTING_DEPTH}"
        )));
    }
    for item in element_children(list_elem) {
        if item.namespace.as_str() != ODF_TEXT_NS
            || !matches!(item.local_name.as_ref(), "list-item" | "list-header")
        {
            continue;
        }
        for child in element_children(item) {
            ctx.cancel.check()?;
            match (child.namespace.as_str(), child.local_name.as_ref()) {
                (ODF_TEXT_NS, "p" | "h") => emit_paragraph(ctx, out, state, child, story, None)?,
                (ODF_TEXT_NS, "list") => {
                    emit_header_only_list_children(ctx, out, state, child, story, depth + 1)?;
                }
                _ => emit_one_block_element(ctx, out, state, child, story, depth + 1)?,
            }
        }
    }
    Ok(())
}

pub(super) fn resolve_active_list_ctx(
    ctx: &mut OdtImportContext<'_>,
    list_elem: &RawXmlElement,
    scope: OdtStyleScope,
    parent_list: Option<&ActiveListCtx>,
) -> Result<ActiveListCtx, IoError> {
    let explicit_style = odf_attr(list_elem, ODF_TEXT_NS, "style-name")
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    let xml_id = attr_xml_id(list_elem).map(str::to_owned);

    if let Some(parent) = parent_list {
        return Ok(resolve_nested_list_ctx(
            ctx,
            scope,
            parent,
            explicit_style,
            xml_id,
        ));
    }

    let first_para_style = find_first_item_list_style(list_elem, ctx.catalog, scope);
    let style_name = explicit_style.or(first_para_style);
    let list_def: Option<&OdtListStyle> = style_name
        .as_deref()
        .and_then(|s| ctx.catalog.resolve_list_style(scope, s));
    let abstract_num_id = list_def.map_or(1, |ls| ls.abstract_num_id);

    if let Some(prev_num) = find_continued_list_num_id(ctx, list_elem, style_name.as_deref()) {
        let resolved_abs = if list_def.is_some() {
            abstract_num_id
        } else {
            ctx.list_mgr
                .abstract_num_id_for(prev_num)
                .unwrap_or(abstract_num_id)
        };
        let resolved_style =
            style_name.or_else(|| ctx.list_mgr.style_key_for(prev_num).map(str::to_owned));
        ctx.list_mgr.last_top_num_id = Some(prev_num);
        if let Some(sk) = resolved_style.as_deref() {
            ctx.list_mgr.last_by_style.insert(sk.to_owned(), prev_num);
        }
        if let Some(xid) = xml_id.as_deref() {
            ctx.list_mgr.last_by_xml_id.insert(xid.to_owned(), prev_num);
        }
        return Ok(ActiveListCtx {
            num_id: prev_num,
            abstract_num_id: resolved_abs,
            style_name: resolved_style,
            xml_id,
            level: 0,
            was_continued: true,
        });
    }

    let start_overrides = list_def
        .and_then(|ls| ls.levels.get(&0))
        .filter(|lvl| lvl.start_value != 1)
        .map(|lvl| vec![(0u8, lvl.start_value)])
        .unwrap_or_default();
    let num_id = ctx.list_mgr.alloc_instance(
        abstract_num_id,
        start_overrides,
        style_name.as_deref(),
        xml_id.as_deref(),
        true,
    );
    Ok(ActiveListCtx {
        num_id,
        abstract_num_id,
        style_name,
        xml_id,
        level: 0,
        was_continued: false,
    })
}

pub(super) fn resolve_nested_list_ctx(
    ctx: &mut OdtImportContext<'_>,
    scope: OdtStyleScope,
    parent: &ActiveListCtx,
    explicit_style: Option<String>,
    xml_id: Option<String>,
) -> ActiveListCtx {
    let level = parent.level.saturating_add(1).min(8);
    let style_name = explicit_style.or_else(|| parent.style_name.clone());
    let resolved_abs = style_name
        .as_deref()
        .and_then(|s| ctx.catalog.resolve_list_style(scope, s))
        .map_or(parent.abstract_num_id, |ls| ls.abstract_num_id);
    let num_id = if style_name.as_deref() == parent.style_name.as_deref()
        || resolved_abs == parent.abstract_num_id
    {
        parent.num_id
    } else {
        ctx.list_mgr.alloc_instance(
            resolved_abs,
            Vec::new(),
            style_name.as_deref(),
            xml_id.as_deref(),
            false,
        )
    };
    ActiveListCtx {
        num_id,
        abstract_num_id: resolved_abs,
        style_name,
        xml_id,
        level,
        was_continued: false,
    }
}

pub(super) fn find_continued_list_num_id(
    ctx: &OdtImportContext<'_>,
    list_elem: &RawXmlElement,
    style_name: Option<&str>,
) -> Option<u32> {
    if let Some(cid) = odf_attr(list_elem, ODF_TEXT_NS, "continue-list")
        && let Some(&prev_num) = ctx.list_mgr.last_by_xml_id.get(cid)
    {
        return Some(prev_num);
    }
    let continue_num = odf_attr(list_elem, ODF_TEXT_NS, "continue-numbering")
        .is_some_and(|v| v.trim().eq_ignore_ascii_case("true"));
    if continue_num {
        return style_name
            .and_then(|sk| ctx.list_mgr.last_by_style.get(sk).copied())
            .or(ctx.list_mgr.last_top_num_id);
    }
    None
}

pub(super) fn find_first_item_list_style(
    list_elem: &RawXmlElement,
    catalog: &OdtStyleCatalog,
    scope: OdtStyleScope,
) -> Option<String> {
    let first_item = element_children(list_elem)
        .find(|e| e.namespace.as_str() == ODF_TEXT_NS && e.local_name.as_ref() == "list-item")?;
    let first_para = element_children(first_item).find(|e| {
        e.namespace.as_str() == ODF_TEXT_NS && matches!(e.local_name.as_ref(), "p" | "h")
    })?;
    let pstyle = odf_attr(first_para, ODF_TEXT_NS, "style-name");
    catalog.resolve_paragraph(scope, pstyle).list_style_name
}

pub(super) fn emit_list_item(
    ctx: &mut OdtImportContext<'_>,
    out: &mut String,
    state: &mut StoryStreamState,
    active: &mut ActiveListCtx,
    spec: ListItemSpec<'_>,
) -> Result<(), IoError> {
    let has_direct_para = element_children(spec.item_elem)
        .any(|c| c.namespace.as_str() == ODF_TEXT_NS && matches!(c.local_name.as_ref(), "p" | "h"));
    if !spec.is_header
        && has_direct_para
        && let Some(start_val) = odf_attr(spec.item_elem, ODF_TEXT_NS, "start-value")
            .and_then(|v| v.trim().parse::<u32>().ok())
            .filter(|&v| v >= 1)
    {
        if spec.is_first_item && !active.was_continued && active.level == 0 {
            ctx.list_mgr
                .set_start_override(active.num_id, active.level, start_val);
        } else {
            active.num_id = ctx.list_mgr.alloc_instance(
                active.abstract_num_id,
                vec![(active.level, start_val)],
                active.style_name.as_deref(),
                active.xml_id.as_deref(),
                active.level == 0,
            );
        }
    }

    let mut marker_emitted = spec.is_header;
    for child in element_children(spec.item_elem) {
        ctx.cancel.check()?;
        let ns = child.namespace.as_str();
        let local = child.local_name.as_ref();
        match (ns, local) {
            (ODF_TEXT_NS, "p" | "h") => {
                let num_pr = if !marker_emitted {
                    marker_emitted = true;
                    Some((active.num_id, active.level))
                } else {
                    None
                };
                emit_paragraph(ctx, out, state, child, spec.story, num_pr)?;
            }
            (ODF_TEXT_NS, "list") => {
                emit_list_block(ctx, out, state, child, spec.story, Some(active), spec.depth)?;
            }
            _ => emit_one_block_element(ctx, out, state, child, spec.story, spec.depth)?,
        }
    }
    Ok(())
}
