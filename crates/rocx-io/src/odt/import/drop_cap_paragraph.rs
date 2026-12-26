use super::*;

/// Coalesces adjacent text items (e.g. raw text + `<text:s/>`) sharing identical run formatting
/// and revision markers so round-tripped whitespace escaping does not split `<w:r>` runs.
pub(super) fn coalesce_adjacent_text_items(items: &mut Vec<ParaItem>) {
    let prev = std::mem::take(items);
    let mut out: Vec<ParaItem> = Vec::with_capacity(prev.len());
    for item in prev {
        match item {
            ParaItem::Hyperlink {
                target,
                items: mut sub,
            } => {
                coalesce_adjacent_text_items(&mut sub);
                out.push(ParaItem::Hyperlink { target, items: sub });
            }
            ParaItem::Text {
                text,
                is_explicit_ws,
                fmt,
                rev_ins,
                rev_fmt,
            } => {
                if let Some(ParaItem::Text {
                    text: last_text,
                    is_explicit_ws: last_ws,
                    fmt: last_fmt,
                    rev_ins: last_ins,
                    rev_fmt: last_rev_fmt,
                }) = out.last_mut()
                    && same_emitted_run_format(last_fmt, &fmt)
                    && same_changed_region(last_ins.as_ref(), rev_ins.as_ref())
                    && same_changed_region(last_rev_fmt.as_ref(), rev_fmt.as_ref())
                {
                    last_text.push_str(&text);
                    *last_ws |= is_explicit_ws;
                } else {
                    out.push(ParaItem::Text {
                        text,
                        is_explicit_ws,
                        fmt,
                        rev_ins,
                        rev_fmt,
                    });
                }
            }
            other => out.push(other),
        }
    }
    *items = out;
}

pub(super) fn is_visual_inline_xml(raw: &str) -> bool {
    !raw.starts_with("<w:bookmarkStart ")
        && !raw.starts_with("<w:bookmarkEnd ")
        && !raw.starts_with("<w:commentRangeStart ")
        && !raw.starts_with("<w:commentRangeEnd ")
}

pub(super) fn emit_paragraph(
    ctx: &mut OdtImportContext<'_>,
    out: &mut String,
    state: &mut StoryStreamState,
    elem: &RawXmlElement,
    story: StoryKind,
    num_pr: Option<(u32, u8)>,
) -> Result<(), IoError> {
    let scope = story.style_scope();
    let style_name = odf_attr(elem, ODF_TEXT_NS, "style-name");
    let resolved = ctx.catalog.resolve_paragraph(scope, style_name);

    let mut direct_para = resolved.direct_para_props.clone();
    if elem.local_name.as_ref() == "h"
        && let Some(lvl) = odf_attr(elem, ODF_TEXT_NS, "outline-level")
            .and_then(|v| v.trim().parse::<u8>().ok())
            .filter(|&v| v >= 1)
    {
        let zero_based = lvl.saturating_sub(1).min(8);
        if direct_para.outline_lvl.is_some() || resolved.named_outline_lvl != Some(zero_based) {
            direct_para.outline_lvl = Some(zero_based);
        }
    }

    if story == StoryKind::MainBody {
        ctx.before_body_block_master(
            out,
            resolved.master_page_name.as_deref(),
            direct_para.page_number_start,
        )?;
        ctx.sections.section_has_content = true;
    }

    let base_fmt = RunFormat {
        r_style_id: None,
        text_props: resolved.direct_text_props.clone(),
        effective_hp: resolved.effective_font_size_hp,
    };

    let mut para_rev_fmt = state
        .para_started_rev_fmt
        .take()
        .or_else(|| state.active_rev_fmt.last().cloned());
    state.para_started_rev_fmt = None;
    let mut collector = ParaCollector::new();
    collect_inline_children(ctx, state, &mut collector, elem, &base_fmt, story, 0)?;
    collector.trim_trailing_raw_whitespace();
    coalesce_adjacent_text_items(&mut collector.items);
    let inline_para_rev = state.para_started_rev_fmt.take();
    if para_rev_fmt.is_none() {
        para_rev_fmt = inline_para_rev;
    }

    if story != StoryKind::Comment
        && let Some(dc) = resolved.effective_drop_cap.as_ref()
        && try_emit_drop_cap_paragraph(
            ctx,
            out,
            &DropCapEmitInput {
                dc,
                scope,
                direct_para: &direct_para,
                resolved: &resolved,
                num_pr,
                para_rev_fmt: para_rev_fmt.as_ref(),
                items: &collector.items,
            },
        )?
    {
        return Ok(());
    }
    direct_para.drop_cap = None;

    write_single_paragraph_xml(
        ctx,
        out,
        &ParaXmlHeader {
            para_props: &direct_para,
            p_style_id: resolved.p_style_id.as_deref(),
            num_pr,
            direct_text_props: &resolved.direct_text_props,
            para_rev_fmt: para_rev_fmt.as_ref(),
        },
        &collector.items,
    )?;

    if direct_para.break_after_page == Some(true) && story != StoryKind::Comment {
        out.push_str(r#"<w:p><w:r><w:br w:type="page"/></w:r></w:p>"#);
    }
    Ok(())
}

pub(super) fn write_single_paragraph_xml(
    ctx: &mut OdtImportContext<'_>,
    out: &mut String,
    hdr: &ParaXmlHeader<'_>,
    items: &[ParaItem],
) -> Result<(), IoError> {
    let mut ppr_inner = String::new();
    write_ppr_inner_xml(&mut ppr_inner, hdr.para_props, hdr.p_style_id, hdr.num_pr)?;
    if !hdr.direct_text_props.is_empty() {
        let mut rpr = String::new();
        write_rpr_inner_xml(&mut rpr, hdr.direct_text_props, None)?;
        if !rpr.is_empty() {
            let _ = write!(ppr_inner, "<w:rPr>{rpr}</w:rPr>");
        }
    }
    if let Some(p_rev) = hdr.para_rev_fmt {
        write_ppr_change_xml(ctx, &mut ppr_inner, p_rev)?;
    }
    out.push_str("<w:p>");
    if !ppr_inner.is_empty() {
        let _ = write!(out, "<w:pPr>{ppr_inner}</w:pPr>");
    }
    serialize_para_items(ctx, items, out)?;
    out.push_str("</w:p>");
    Ok(())
}

pub(super) fn try_emit_drop_cap_paragraph(
    ctx: &mut OdtImportContext<'_>,
    out: &mut String,
    input: &DropCapEmitInput<'_>,
) -> Result<bool, IoError> {
    let target_chars = if input.dc.whole_word {
        let w = leading_word_grapheme_count(input.items);
        if w == 0 {
            return Ok(false);
        }
        w
    } else {
        usize::from(
            input
                .dc
                .char_count
                .clamp(DropCapSpec::MIN_CHARS, DropCapSpec::MAX_CHARS),
        )
    };

    let (mut frame_items, body_items, _) = split_para_items_at_graphemes(input.items, target_chars);
    if !has_non_ws_text(&frame_items) {
        return Ok(false);
    }

    let dc_style = input.dc.style_name.as_deref().map(|s| {
        ctx.catalog
            .resolve_text(input.scope, Some(s), input.resolved.effective_font_size_hp)
    });
    if dc_style.is_some() || input.dc.font_family.is_some() {
        apply_drop_cap_style(
            &mut frame_items,
            dc_style.as_ref(),
            input.dc.font_family.as_deref(),
            input.resolved.effective_font_size_hp,
        );
    }

    if body_items.is_empty() {
        let mut sole_para = input.direct_para.clone();
        sole_para.drop_cap = Some(input.dc.clone());
        write_single_paragraph_xml(
            ctx,
            out,
            &ParaXmlHeader {
                para_props: &sole_para,
                p_style_id: input.resolved.p_style_id.as_deref(),
                num_pr: input.num_pr,
                direct_text_props: &input.resolved.direct_text_props,
                para_rev_fmt: input.para_rev_fmt,
            },
            &frame_items,
        )?;
    } else {
        let frame_para = OdtParaProps {
            drop_cap: Some(input.dc.clone()),
            break_before_page: input.direct_para.break_before_page,
            suppress_line_numbers: input.direct_para.suppress_line_numbers,
            hyphenate: input.direct_para.hyphenate,
            ..OdtParaProps::default()
        };
        let empty_text = OdtTextProps::default();
        write_single_paragraph_xml(
            ctx,
            out,
            &ParaXmlHeader {
                para_props: &frame_para,
                p_style_id: None,
                num_pr: None,
                direct_text_props: &empty_text,
                para_rev_fmt: None,
            },
            &frame_items,
        )?;

        let mut body_para = input.direct_para.clone();
        body_para.drop_cap = None;
        body_para.break_before_page = None;
        write_single_paragraph_xml(
            ctx,
            out,
            &ParaXmlHeader {
                para_props: &body_para,
                p_style_id: input.resolved.p_style_id.as_deref(),
                num_pr: input.num_pr,
                direct_text_props: &input.resolved.direct_text_props,
                para_rev_fmt: input.para_rev_fmt,
            },
            &body_items,
        )?;
    }

    if input.direct_para.break_after_page == Some(true) {
        out.push_str(r#"<w:p><w:r><w:br w:type="page"/></w:r></w:p>"#);
    }
    Ok(true)
}

pub(super) fn leading_word_grapheme_count(items: &[ParaItem]) -> usize {
    let mut word = String::new();
    let mut started = false;
    collect_leading_word_chars(items, &mut word, &mut started);
    if !started {
        return 0;
    }
    count_graphemes(&word).clamp(
        usize::from(DropCapSpec::MIN_CHARS),
        usize::from(DropCapSpec::MAX_CHARS),
    )
}

pub(super) fn collect_leading_word_chars(
    items: &[ParaItem],
    buf: &mut String,
    started: &mut bool,
) -> bool {
    for item in items {
        match item {
            ParaItem::Text { text, .. } => {
                for ch in text.chars() {
                    if ch.is_whitespace() {
                        return true;
                    }
                    *started = true;
                    buf.push(ch);
                }
            }
            ParaItem::Hyperlink { items: sub, .. } => {
                if collect_leading_word_chars(sub, buf, started) {
                    return true;
                }
            }
            ParaItem::RawInlineXml(raw) if !is_visual_inline_xml(raw) => {}
            ParaItem::Tab { .. } | ParaItem::LineBreak { .. } | ParaItem::RawInlineXml(_) => {
                return true;
            }
        }
    }
    false
}

pub(super) fn split_para_items_at_graphemes(
    items: &[ParaItem],
    mut remaining: usize,
) -> (Vec<ParaItem>, Vec<ParaItem>, usize) {
    let mut head = Vec::new();
    let mut tail = Vec::new();
    for item in items {
        if remaining == 0 {
            tail.push(item.clone());
            continue;
        }
        match item {
            ParaItem::Text { .. } => {
                remaining = split_text_item(item, remaining, &mut head, &mut tail);
            }
            ParaItem::Hyperlink { target, items: sub } => {
                let (sh, st, rem) = split_para_items_at_graphemes(sub, remaining);
                remaining = rem;
                if !sh.is_empty() {
                    head.push(ParaItem::Hyperlink {
                        target: target.clone(),
                        items: sh,
                    });
                }
                if !st.is_empty() {
                    tail.push(ParaItem::Hyperlink {
                        target: target.clone(),
                        items: st,
                    });
                }
            }
            ParaItem::RawInlineXml(raw) if !is_visual_inline_xml(raw) => {
                head.push(item.clone());
            }
            ParaItem::Tab { .. } | ParaItem::LineBreak { .. } | ParaItem::RawInlineXml(_) => {
                remaining = 0;
                tail.push(item.clone());
            }
        }
    }
    (head, tail, remaining)
}

pub(super) fn split_text_item(
    item: &ParaItem,
    remaining: usize,
    head: &mut Vec<ParaItem>,
    tail: &mut Vec<ParaItem>,
) -> usize {
    let ParaItem::Text {
        text,
        is_explicit_ws,
        fmt,
        rev_ins,
        rev_fmt,
    } = item
    else {
        return remaining;
    };
    let g_len = count_graphemes(text);
    if g_len == 0 {
        head.push(item.clone());
        return remaining;
    }
    if g_len <= remaining {
        head.push(item.clone());
        return remaining - g_len;
    }
    let split_at = nth_grapheme_byte_offset(text, remaining);
    let (left, right) = text.split_at(split_at);
    if !left.is_empty() {
        head.push(ParaItem::Text {
            text: left.to_owned(),
            is_explicit_ws: *is_explicit_ws,
            fmt: fmt.clone(),
            rev_ins: rev_ins.clone(),
            rev_fmt: rev_fmt.clone(),
        });
    }
    if !right.is_empty() {
        tail.push(ParaItem::Text {
            text: right.to_owned(),
            is_explicit_ws: *is_explicit_ws,
            fmt: fmt.clone(),
            rev_ins: rev_ins.clone(),
            rev_fmt: rev_fmt.clone(),
        });
    }
    0
}

pub(super) fn has_non_ws_text(items: &[ParaItem]) -> bool {
    items.iter().any(|item| match item {
        ParaItem::Text { text, .. } => text.chars().any(|c| !c.is_whitespace()),
        ParaItem::Hyperlink { items: sub, .. } => has_non_ws_text(sub),
        _ => false,
    })
}

pub(super) fn apply_drop_cap_style(
    items: &mut [ParaItem],
    dc_style: Option<&ResolvedOdtTextStyle>,
    fallback_font_family: Option<&str>,
    base_hp: u32,
) {
    for item in items {
        match item {
            ParaItem::Text { fmt, .. }
            | ParaItem::Tab { fmt, .. }
            | ParaItem::LineBreak { fmt, .. } => {
                if let Some(st) = dc_style {
                    if fmt.r_style_id.is_none()
                        && let Some(sid) = &st.r_style_id
                    {
                        fmt.r_style_id = Some(sid.clone());
                    }
                    fmt.text_props.merge_from(&st.direct_text_props, base_hp);
                }
                if fmt.text_props.font_family.is_none()
                    && let Some(ff) = fallback_font_family
                {
                    fmt.text_props.font_family = Some(ff.to_owned());
                }
            }
            ParaItem::Hyperlink { items: sub, .. } => {
                apply_drop_cap_style(sub, dc_style, fallback_font_family, base_hp);
            }
            ParaItem::RawInlineXml(_) => {}
        }
    }
}

pub(super) fn collect_inline_children(
    ctx: &mut OdtImportContext<'_>,
    state: &mut StoryStreamState,
    collector: &mut ParaCollector,
    elem: &RawXmlElement,
    fmt: &RunFormat,
    story: StoryKind,
    depth: usize,
) -> Result<(), IoError> {
    collect_inline_nodes(ctx, state, collector, &elem.children, fmt, story, depth)
}

pub(super) fn collect_inline_nodes(
    ctx: &mut OdtImportContext<'_>,
    state: &mut StoryStreamState,
    collector: &mut ParaCollector,
    nodes: &[RawXmlNode],
    fmt: &RunFormat,
    story: StoryKind,
    depth: usize,
) -> Result<(), IoError> {
    if depth > MAX_ODT_NESTING_DEPTH {
        return Err(IoError::LimitExceeded(format!(
            "ODT inline nesting depth exceeds {MAX_ODT_NESTING_DEPTH}"
        )));
    }
    for child in nodes {
        ctx.cancel.check()?;
        match child {
            RawXmlNode::Text(raw) => {
                let rev_ins = state.active_rev_ins.last();
                let rev_fmt = state.active_rev_fmt.last();
                collector.push_raw_text(raw, fmt, rev_ins, rev_fmt);
            }
            RawXmlNode::Element(ce) => {
                collect_inline_element(ctx, state, collector, ce, fmt, story, depth)?;
            }
        }
    }
    Ok(())
}

pub(super) fn collect_inline_element(
    ctx: &mut OdtImportContext<'_>,
    state: &mut StoryStreamState,
    collector: &mut ParaCollector,
    ce: &RawXmlElement,
    fmt: &RunFormat,
    story: StoryKind,
    depth: usize,
) -> Result<(), IoError> {
    let ns = ce.namespace.as_str();
    let local = ce.local_name.as_ref();
    match (ns, local) {
        (ODF_TEXT_NS, "span") => collect_span_element(ctx, state, collector, ce, fmt, story, depth),
        (ODF_TEXT_NS, "s") => collect_space_element(ctx, state, collector, ce, fmt),
        (ODF_TEXT_NS, "tab") => {
            let rev_ins = state.active_rev_ins.last().cloned();
            collector.push_non_text_visual(ParaItem::Tab {
                fmt: fmt.clone(),
                rev_ins,
            });
            Ok(())
        }
        (ODF_TEXT_NS, "line-break") => {
            let rev_ins = state.active_rev_ins.last().cloned();
            collector.push_non_text_visual(ParaItem::LineBreak {
                fmt: fmt.clone(),
                rev_ins,
            });
            Ok(())
        }
        (ODF_TEXT_NS, "soft-page-break") => Ok(()),
        (ODF_TEXT_NS, "a") => {
            collect_hyperlink_element(ctx, state, collector, ce, fmt, story, depth)
        }
        (ODF_TEXT_NS, "bookmark" | "bookmark-start" | "bookmark-end") => {
            collect_inline_bookmark(ctx, state, collector, ce, local)
        }
        (ODF_TEXT_NS, "reference-mark-start" | "reference-mark-end") => {
            if let Some(name) = odf_attr(ce, ODF_TEXT_NS, "name")
                && crate::odt::zotero::is_zotero_marker_name(name)
            {
                if local == "reference-mark-start" {
                    let addin = crate::odt::zotero::odt_ref_mark_name_to_addin(name);
                    let esc = escape_xml(&addin).map_err(map_store_error)?;
                    state.open_zotero_ref_marks.insert(name.to_owned());
                    collector.items.push(ParaItem::RawInlineXml(format!(
                        r#"<w:r><w:fldChar w:fldCharType="begin"/></w:r><w:r><w:instrText xml:space="preserve">{esc}</w:instrText></w:r><w:r><w:fldChar w:fldCharType="separate"/></w:r>"#
                    )));
                } else if state.open_zotero_ref_marks.remove(name) {
                    collector.items.push(ParaItem::RawInlineXml(
                        r#"<w:r><w:fldChar w:fldCharType="end"/></w:r>"#.to_owned(),
                    ));
                }
            }
            Ok(())
        }
        (ODF_TEXT_NS, "note") => collect_inline_note(ctx, collector, ce, fmt, story),
        (
            ODF_TEXT_NS,
            "page-number" | "page-count" | "date" | "time" | "title" | "creator"
            | "initial-creator" | "subject" | "description" | "keywords" | "file-name"
            | "bookmark-ref",
        ) => collect_inline_field(ctx, collector, ce, local, fmt),
        (ODF_DRAW_NS, "frame") => collect_inline_frame(ctx, collector, ce, story),
        (ODF_DRAW_NS, "custom-shape" | "rect" | "ellipse" | "line" | "g") => {
            ctx.warn(
                ImportWarningKind::Loss,
                None,
                format!("skipped unsupported ODT drawing element <draw:{local}>"),
            );
            Ok(())
        }
        (ODF_OFFICE_NS, "annotation" | "annotation-end") => {
            collect_inline_annotation(ctx, state, collector, ce, local)
        }
        (ODF_TEXT_NS, "change-start" | "change-end") => {
            handle_change_boundary(
                ctx,
                state,
                ce,
                local == "change-start",
                !collector.has_visual_content,
            );
            Ok(())
        }
        (ODF_TEXT_NS, "change") => collect_inline_deletion(ctx, state, collector, ce, story),
        (ODF_TEXT_NS, "ruby") => {
            collect_ruby_fallback(ctx, state, collector, ce, fmt, story, depth)
        }
        _ => collect_inline_children(ctx, state, collector, ce, fmt, story, depth + 1),
    }
}

pub(super) fn collect_span_element(
    ctx: &mut OdtImportContext<'_>,
    state: &mut StoryStreamState,
    collector: &mut ParaCollector,
    ce: &RawXmlElement,
    outer_fmt: &RunFormat,
    story: StoryKind,
    depth: usize,
) -> Result<(), IoError> {
    let scope = story.style_scope();
    let style_name = odf_attr(ce, ODF_TEXT_NS, "style-name");
    let resolved = ctx
        .catalog
        .resolve_text(scope, style_name, outer_fmt.effective_hp);

    let mut next_props = outer_fmt.text_props.clone();
    let mut next_r_style = outer_fmt.r_style_id.clone();

    if let Some(new_id) = &resolved.r_style_id {
        if let Some(prev_id) = &next_r_style
            && prev_id != new_id
        {
            let prev_named =
                ctx.catalog
                    .resolve_named_text_props(scope, prev_id, outer_fmt.effective_hp);
            let mut merged_base = prev_named;
            merged_base.merge_from(&next_props, outer_fmt.effective_hp);
            next_props = merged_base;
        }
        next_r_style = Some(new_id.clone());
    }
    next_props.merge_from(&resolved.direct_text_props, outer_fmt.effective_hp);

    let child_fmt = RunFormat {
        r_style_id: next_r_style,
        text_props: next_props,
        effective_hp: resolved.effective_font_size_hp,
    };
    collect_inline_children(ctx, state, collector, ce, &child_fmt, story, depth + 1)
}

pub(super) fn collect_space_element(
    ctx: &mut OdtImportContext<'_>,
    state: &mut StoryStreamState,
    collector: &mut ParaCollector,
    ce: &RawXmlElement,
    fmt: &RunFormat,
) -> Result<(), IoError> {
    let count = match odf_attr(ce, ODF_TEXT_NS, "c") {
        Some(raw) => match raw.trim().parse::<usize>() {
            Ok(n) => {
                if n > MAX_ODT_SPACE_COUNT {
                    return Err(IoError::LimitExceeded(format!(
                        "<text:s text:c=\"{n}\"/> exceeds MAX_ODT_SPACE_COUNT ({MAX_ODT_SPACE_COUNT})"
                    )));
                }
                n
            }
            Err(_) => {
                ctx.warn(
                    ImportWarningKind::Repair,
                    None,
                    format!("invalid text:c value `{raw}` treated as 1 space"),
                );
                1
            }
        },
        None => 1,
    };
    let rev_ins = state.active_rev_ins.last();
    let rev_fmt = state.active_rev_fmt.last();
    collector.push_explicit_spaces(count, fmt, rev_ins, rev_fmt);
    Ok(())
}

pub(super) fn collect_hyperlink_element(
    ctx: &mut OdtImportContext<'_>,
    state: &mut StoryStreamState,
    collector: &mut ParaCollector,
    ce: &RawXmlElement,
    fmt: &RunFormat,
    story: StoryKind,
    depth: usize,
) -> Result<(), IoError> {
    let raw_href = odf_attr(ce, ODF_XLINK_NS, "href").unwrap_or("");
    let mut link_fmt = fmt.clone();
    if link_fmt.r_style_id.is_none() {
        link_fmt.r_style_id = Some("Hyperlink".to_owned());
    }

    let mut sub = ParaCollector {
        items: Vec::new(),
        last_raw_was_space: collector.last_raw_was_space,
        has_visual_content: collector.has_visual_content,
    };
    collect_inline_children(ctx, state, &mut sub, ce, &link_fmt, story, depth + 1)?;
    if sub.items.is_empty() && ce.children.is_empty() && !raw_href.is_empty() {
        sub.push_raw_text(raw_href, &link_fmt, None, None);
    }

    collector.last_raw_was_space = sub.last_raw_was_space;
    collector.has_visual_content |= sub.has_visual_content;
    if sub.items.is_empty() {
        return Ok(());
    }

    let target = match resolve_hyperlink_target(raw_href) {
        Some(HyperlinkTarget::External(url)) => {
            let rel_id = ctx.rels_for(story).alloc_rel(REL_TYPE_HYPERLINK, url, true);
            HyperlinkEmitTarget::External(rel_id)
        }
        Some(HyperlinkTarget::Anchor(anchor)) => HyperlinkEmitTarget::Anchor(anchor),
        None => {
            ctx.warn(
                ImportWarningKind::Loss,
                None,
                format!("stripped unsafe or invalid hyperlink URL `{raw_href}`"),
            );
            HyperlinkEmitTarget::Stripped
        }
    };
    collector.items.push(ParaItem::Hyperlink {
        target,
        items: sub.items,
    });
    Ok(())
}

pub(super) fn resolve_hyperlink_target(raw: &str) -> Option<HyperlinkTarget> {
    let trimmed = raw.trim();
    if let Some(anchor) = trimmed.strip_prefix('#')
        && !anchor.is_empty()
        && is_valid_xml_text(anchor)
    {
        return Some(HyperlinkTarget::Anchor(anchor.to_owned()));
    }
    sanitize_hyperlink_url(trimmed).map(HyperlinkTarget::External)
}
