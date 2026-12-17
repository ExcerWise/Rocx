use super::*;

pub(super) fn coalesce_segments(segments: Vec<StyledSegment>) -> Vec<StyledSegment> {
    let mut out: Vec<StyledSegment> = Vec::with_capacity(segments.len());
    for seg in segments {
        if let Some(prev) = out.last_mut()
            && prev.hyperlink == seg.hyperlink
            && let (
                SegmentPayload::Text {
                    text: prev_text,
                    bold: pb,
                    italic: pi,
                    strike: ps,
                    code: pc,
                },
                SegmentPayload::Text {
                    text: cur_text,
                    bold: cb,
                    italic: ci,
                    strike: cs,
                    code: cc,
                },
            ) = (&mut prev.payload, &seg.payload)
            && (*pb, *pi, *ps, *pc) == (*cb, *ci, *cs, *cc)
        {
            prev_text.push_str(cur_text);
            continue;
        }
        out.push(seg);
    }
    out
}

pub(super) fn emit_segments(
    segments: &[StyledSegment],
    escape_md: bool,
    mode: InlineRenderMode,
) -> String {
    let mut out = String::new();
    let mut idx = 0;
    while idx < segments.len() {
        if let Some(url) = &segments[idx].hyperlink {
            let mut end = idx + 1;
            while end < segments.len() && segments[end].hyperlink.as_deref() == Some(url.as_str()) {
                end += 1;
            }
            let label = emit_plain_segment_slice(&segments[idx..end], escape_md, mode, true);
            let encoded_url = format_markdown_url(url);
            let _ = write!(out, "[{label}]({encoded_url})");
            idx = end;
        } else {
            let mut end = idx + 1;
            while end < segments.len() && segments[end].hyperlink.is_none() {
                end += 1;
            }
            out.push_str(&emit_plain_segment_slice(
                &segments[idx..end],
                escape_md,
                mode,
                false,
            ));
            idx = end;
        }
    }
    out
}

pub(super) fn emit_plain_segment_slice(
    segments: &[StyledSegment],
    escape_md: bool,
    mode: InlineRenderMode,
    inside_link: bool,
) -> String {
    let mut out = String::new();
    for seg in segments {
        match &seg.payload {
            SegmentPayload::RawMarkdown(raw) => out.push_str(raw),
            SegmentPayload::Text {
                text,
                bold,
                italic,
                strike,
                code,
            } => {
                if mode == InlineRenderMode::CodeBlock {
                    out.push_str(text);
                } else {
                    let formatted = format_styled_text(
                        text,
                        (*bold, *italic, *strike, *code),
                        escape_md,
                        mode == InlineRenderMode::TableCell,
                        inside_link,
                    );
                    out.push_str(&formatted);
                }
            }
        }
    }
    out
}

pub(super) fn format_styled_text(
    text: &str,
    style: (bool, bool, bool, bool),
    escape_md: bool,
    in_table_cell: bool,
    inside_link: bool,
) -> String {
    let (bold, italic, strike, code) = style;
    let has_wrapping = bold || italic || strike || code;
    if !has_wrapping {
        return escape_inline_text(text, escape_md, in_table_cell, inside_link);
    }

    let trimmed = text.trim();
    if trimmed.is_empty() {
        return text.to_owned();
    }

    let lead_len = text.len() - text.trim_start().len();
    let trail_start = text.trim_end().len();
    let leading = &text[..lead_len];
    let core = &text[lead_len..trail_start];
    let trailing = &text[trail_start..];

    let mut inner = if code {
        wrap_inline_code_for_mode(core, in_table_cell)
    } else {
        escape_inline_text(core, escape_md, in_table_cell, inside_link)
    };

    if strike {
        inner = format!("~~{inner}~~");
    }
    if italic {
        inner = format!("*{inner}*");
    }
    if bold {
        inner = format!("**{inner}**");
    }

    format!("{leading}{inner}{trailing}")
}

pub(super) fn wrap_inline_code_for_mode(code: &str, in_table_cell: bool) -> String {
    let wrapped = wrap_inline_code(code);
    if in_table_cell {
        wrapped.replace('|', "\\|")
    } else {
        wrapped
    }
}

pub(super) fn wrap_inline_code(code: &str) -> String {
    let max_run = max_consecutive_backticks(code);
    let fence = "`".repeat(max_run + 1);
    let needs_pad = code.starts_with('`')
        || code.ends_with('`')
        || (code.starts_with(' ') && code.ends_with(' ') && !code.trim().is_empty());
    if needs_pad {
        format!("{fence} {code} {fence}")
    } else {
        format!("{fence}{code}{fence}")
    }
}

pub(super) fn max_consecutive_backticks(s: &str) -> usize {
    let mut max_run = 0usize;
    let mut cur = 0usize;
    for ch in s.chars() {
        if ch == '`' {
            cur += 1;
            max_run = max_run.max(cur);
        } else {
            cur = 0;
        }
    }
    max_run
}

pub(super) fn escape_inline_text(
    text: &str,
    escape_md: bool,
    in_table_cell: bool,
    inside_link: bool,
) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        if ch == '|' && in_table_cell {
            out.push_str("\\|");
            continue;
        }
        if inside_link && matches!(ch, '[' | ']') {
            out.push('\\');
            out.push(ch);
            continue;
        }
        if escape_md && matches!(ch, '\\' | '`' | '*' | '_' | '[' | ']' | '~' | '<') {
            out.push('\\');
            out.push(ch);
            continue;
        }
        out.push(ch);
    }
    out
}

pub(super) fn escape_line_start_syntax(line: &str) -> String {
    let indent_len = line.bytes().take_while(|&b| b == b' ').count();
    if indent_len > 3 {
        return line.to_owned();
    }
    let indent = &line[..indent_len];
    let rest = &line[indent_len..];
    if let Some(after_hash) = rest.strip_prefix('#')
        && (after_hash.is_empty() || after_hash.starts_with(' ') || after_hash.starts_with('#'))
    {
        return format!("{indent}\\{rest}");
    }
    if rest.starts_with('>') || rest.starts_with("---") || rest.starts_with("===") {
        return format!("{indent}\\{rest}");
    }
    if let Some(after_dash) = rest.strip_prefix("- ") {
        return format!("{indent}\\- {after_dash}");
    }
    if let Some(after_plus) = rest.strip_prefix("+ ") {
        return format!("{indent}\\+ {after_plus}");
    }
    let digits_len = rest.bytes().take_while(u8::is_ascii_digit).count();
    if digits_len > 0 && digits_len <= 9 {
        let tail = &rest[digits_len..];
        if let Some(after_dot) = tail.strip_prefix(". ") {
            return format!("{indent}{}\\. {after_dot}", &rest[..digits_len]);
        }
        if let Some(after_paren) = tail.strip_prefix(") ") {
            return format!("{indent}{}\\) {after_paren}", &rest[..digits_len]);
        }
    }
    line.to_owned()
}

pub(super) fn format_markdown_url(url: &str) -> String {
    let mut out = String::with_capacity(url.len());
    for ch in url.chars() {
        match ch {
            ' ' => out.push_str("%20"),
            '(' => out.push_str("%28"),
            ')' => out.push_str("%29"),
            _ => out.push(ch),
        }
    }
    out
}

// ---------------------------------------------------------------------------
// Drawings & OMML Fallbacks
// ---------------------------------------------------------------------------

pub(super) fn render_drawing_element(
    session: &mut ExportSession<'_>,
    part_id: &PartId,
    elem: &OoxmlElement,
    mode: InlineRenderMode,
) -> Result<String, IoError> {
    let alt_opt = extract_drawing_alt_text(elem);
    if let Some(blip) = find_descendant_local(elem, "blip") {
        let svg_rid = find_svg_blip_rel_id(blip);
        let raster_rid = attr_any_ns(blip, "embed");
        let link_rid = attr_any_ns(blip, "link");

        let chosen_rid = svg_rid.as_deref().or(raster_rid);
        if let Some(rel_id) = chosen_rid {
            let extract_media = session.md_opts().extract_media;
            let limits = *session.limits();
            match session.media.resolve_image_rel(
                session.pkg,
                part_id,
                rel_id,
                extract_media,
                &limits,
            )? {
                Ok(media_path) => {
                    let alt_text = alt_opt.as_deref().unwrap_or("");
                    let escaped_alt = escape_inline_text(
                        alt_text,
                        session.md_opts().escape_markdown,
                        mode == InlineRenderMode::TableCell,
                        true,
                    );
                    let encoded_path = format_markdown_url(&media_path);
                    return Ok(format!("![{escaped_alt}]({encoded_path})"));
                }
                Err(reason) => {
                    session.warn_loss(part_id, reason);
                    let fallback = alt_opt
                        .or_else(|| extract_drawing_name(elem))
                        .unwrap_or_else(|| "[image]".to_owned());
                    return Ok(escape_inline_text(
                        &fallback,
                        session.md_opts().escape_markdown,
                        mode == InlineRenderMode::TableCell,
                        false,
                    ));
                }
            }
        }

        if link_rid.is_some() {
            session.warn_loss(part_id, "external linked drawing image cannot be extracted");
            let fallback = alt_opt
                .or_else(|| extract_drawing_name(elem))
                .unwrap_or_else(|| "[image]".to_owned());
            return Ok(escape_inline_text(
                &fallback,
                session.md_opts().escape_markdown,
                mode == InlineRenderMode::TableCell,
                false,
            ));
        }
    }

    session.warn_loss(
        part_id,
        "unsupported vector shape or drawing element converted to fallback",
    );
    let tbx_text = extract_textbox_fallback_text(session, part_id, elem, mode)?;
    if !tbx_text.is_empty() {
        return Ok(tbx_text);
    }
    if let Some(alt) = alt_opt {
        return Ok(escape_inline_text(
            &alt,
            session.md_opts().escape_markdown,
            mode == InlineRenderMode::TableCell,
            false,
        ));
    }
    Ok(String::new())
}

pub(super) fn extract_textbox_fallback_text(
    session: &mut ExportSession<'_>,
    part_id: &PartId,
    elem: &OoxmlElement,
    mode: InlineRenderMode,
) -> Result<String, IoError> {
    let Some(txbx) = find_descendant_wml(elem, "txbxContent") else {
        return Ok(String::new());
    };
    let mut parts = Vec::new();
    for child in &txbx.children {
        if let Some(p) = child.as_element()
            && p.kind == NodeKind::Paragraph
        {
            let p_pr = find_wml_child(p, "pPr").map(Arc::as_ref);
            let meta = session.styles.resolve_paragraph_meta(p_pr);
            let mut collector =
                InlineCollector::from_session(session, part_id, meta.base_run, false);
            collector.walk_children(&p.children, 0, None);
            let atoms = collector.atoms;
            let rendered = render_inline_atoms(
                session,
                &atoms,
                InlineRenderContext {
                    part_id,
                    mode,
                    page_fields: None,
                    page_note_refs: None,
                },
            )?;
            let trimmed = rendered.trim();
            if !trimmed.is_empty() {
                parts.push(trimmed.to_owned());
            }
        }
    }
    Ok(parts.join(" "))
}

pub(super) fn extract_drawing_alt_text(elem: &OoxmlElement) -> Option<String> {
    for tag in ["docPr", "cNvPr"] {
        if let Some(pr) = find_descendant_local(elem, tag) {
            if let Some(descr) = pr
                .attributes
                .iter()
                .find(|a| a.local_name.as_ref() == "descr")
                .map(|a| a.value.trim())
                .filter(|s| !s.is_empty())
            {
                return Some(descr.to_owned());
            }
            if let Some(title) = pr
                .attributes
                .iter()
                .find(|a| a.local_name.as_ref() == "title")
                .map(|a| a.value.trim())
                .filter(|s| !s.is_empty())
            {
                return Some(title.to_owned());
            }
        }
    }
    None
}

pub(super) fn extract_drawing_name(elem: &OoxmlElement) -> Option<String> {
    for tag in ["docPr", "cNvPr"] {
        if let Some(pr) = find_descendant_local(elem, tag)
            && let Some(name) = pr
                .attributes
                .iter()
                .find(|a| a.local_name.as_ref() == "name")
                .map(|a| a.value.trim())
                .filter(|s| !s.is_empty())
        {
            return Some(name.to_owned());
        }
    }
    None
}

pub(super) fn find_svg_blip_rel_id(blip: &OoxmlElement) -> Option<String> {
    let mut stack = vec![blip];
    let mut visited = 0usize;
    while let Some(el) = stack.pop() {
        visited += 1;
        if visited > 128 {
            break;
        }
        if el.local_name.as_ref() == "svgBlip"
            && el.namespace.as_str() == ASVG_NS
            && let Some(rid) = attr_any_ns(el, "embed")
        {
            return Some(rid.to_owned());
        }
        for child in &el.children {
            if let Some(ce) = child.as_element() {
                stack.push(ce);
            }
        }
    }
    None
}

pub(super) fn extract_omml_linear_text(elem: &OoxmlElement) -> String {
    let mut out = String::new();
    append_omml_text(elem, 0, &mut out);
    out.trim().to_owned()
}

pub(super) fn append_omml_text(elem: &OoxmlElement, depth: usize, out: &mut String) {
    if depth > MAX_WALK_DEPTH {
        return;
    }
    if elem.namespace == XmlNamespace::Omml {
        match elem.local_name.as_ref() {
            "t" => {
                for child in &elem.children {
                    if let Some(t) = child.as_text() {
                        out.push_str(&t.value);
                    }
                }
                return;
            }
            "f" => {
                append_omml_child_named(elem, "num", depth + 1, out);
                out.push('/');
                append_omml_child_named(elem, "den", depth + 1, out);
                return;
            }
            "sSup" => {
                append_omml_child_named(elem, "e", depth + 1, out);
                out.push('^');
                append_omml_child_named(elem, "sup", depth + 1, out);
                return;
            }
            "sSub" => {
                append_omml_child_named(elem, "e", depth + 1, out);
                out.push('_');
                append_omml_child_named(elem, "sub", depth + 1, out);
                return;
            }
            "sSubSup" => {
                append_omml_child_named(elem, "e", depth + 1, out);
                out.push('_');
                append_omml_child_named(elem, "sub", depth + 1, out);
                out.push('^');
                append_omml_child_named(elem, "sup", depth + 1, out);
                return;
            }
            "rad" => {
                out.push_str("sqrt(");
                append_omml_child_named(elem, "e", depth + 1, out);
                out.push(')');
                return;
            }
            _ => {}
        }
    }
    for child in &elem.children {
        if let Some(ce) = child.as_element() {
            append_omml_text(ce, depth + 1, out);
        }
    }
}

pub(super) fn append_omml_child_named(
    parent: &OoxmlElement,
    local: &str,
    depth: usize,
    out: &mut String,
) {
    for child in &parent.children {
        if let Some(ce) = child.as_element()
            && ce.namespace == XmlNamespace::Omml
            && ce.local_name.as_ref() == local
        {
            append_omml_text(ce, depth + 1, out);
        }
    }
}

pub(super) fn walk_logical_block_container(
    session: &mut ExportSession<'_>,
    part_id: &PartId,
    children: &[OoxmlNode],
    mce_scope: &MceScope,
    depth: usize,
    counters: &mut ListCounters,
    builder: &mut MarkdownDocumentBuilder,
) -> Result<(), IoError> {
    if depth > MAX_WALK_DEPTH {
        return Ok(());
    }
    let mce = MceContext::standard();
    let logical = mce.logical_children(children, mce_scope, depth, MAX_WALK_DEPTH);
    for item in logical.iter(mce_scope) {
        session.cancel().check()?;
        let Some(elem) = item.node.as_element() else {
            continue;
        };
        if is_skipped_block(elem) || elem.is_wml("sectPr") {
            continue;
        }
        let elem_scope = item.scope.push_element(elem);
        match elem.kind {
            NodeKind::Paragraph => {
                render_logical_paragraph(
                    session,
                    part_id,
                    elem,
                    elem_scope.as_ref(),
                    counters,
                    builder,
                )?;
            }
            NodeKind::Table => {
                let table_md =
                    render_logical_table(session, part_id, elem, elem_scope.as_ref(), 0)?;
                if !table_md.is_empty() {
                    builder.push_block(PrevBlockKind::Normal, &table_md);
                }
            }
            NodeKind::ContentControl => {
                if let Some(content) = find_sdt_content(elem) {
                    let c_scope = elem_scope.push_element(content);
                    walk_logical_block_container(
                        session,
                        part_id,
                        &content.children,
                        c_scope.as_ref(),
                        depth + 1,
                        counters,
                        builder,
                    )?;
                }
            }
            NodeKind::RevisionInsert | NodeKind::RevisionMoveTo => {
                walk_logical_block_container(
                    session,
                    part_id,
                    &elem.children,
                    elem_scope.as_ref(),
                    depth + 1,
                    counters,
                    builder,
                )?;
            }
            NodeKind::Generic if is_transparent_block_wrapper(elem) => {
                walk_logical_block_container(
                    session,
                    part_id,
                    &elem.children,
                    elem_scope.as_ref(),
                    depth + 1,
                    counters,
                    builder,
                )?;
            }
            _ => {}
        }
    }
    Ok(())
}

pub(super) fn render_logical_paragraph(
    session: &mut ExportSession<'_>,
    part_id: &PartId,
    para: &OoxmlElement,
    mce_scope: &MceScope,
    counters: &mut ListCounters,
    builder: &mut MarkdownDocumentBuilder,
) -> Result<(), IoError> {
    let p_pr = find_wml_child(para, "pPr").map(Arc::as_ref);
    let meta = session.styles.resolve_paragraph_meta(p_pr);

    let mut collector = InlineCollector::from_session_in_scope(
        session,
        part_id,
        mce_scope.clone(),
        meta.base_run,
        false,
    );
    collector.walk_children(&para.children, 0, None);
    let atoms = collector.atoms;

    emit_styled_paragraph(
        session,
        ParagraphEmitInput {
            part_id,
            meta: &meta,
            atoms: &atoms,
            is_first_fragment: true,
            page_fields: None,
            page_note_refs: None,
        },
        counters,
        builder,
    )
}

pub(super) fn emit_styled_paragraph(
    session: &mut ExportSession<'_>,
    input: ParagraphEmitInput<'_, '_>,
    counters: &mut ListCounters,
    builder: &mut MarkdownDocumentBuilder,
) -> Result<(), IoError> {
    let ParagraphEmitInput {
        part_id,
        meta,
        atoms,
        is_first_fragment,
        page_fields,
        page_note_refs,
    } = input;

    let mode = if meta.is_code_block {
        InlineRenderMode::CodeBlock
    } else if meta.heading_level.is_some() {
        InlineRenderMode::Heading
    } else {
        InlineRenderMode::Normal
    };

    let raw_text = render_inline_atoms(
        session,
        atoms,
        InlineRenderContext {
            part_id,
            mode,
            page_fields,
            page_note_refs,
        },
    )?;

    if meta.is_code_block {
        let code_body = raw_text.trim_matches('\n');
        builder.push_block(PrevBlockKind::CodeBlock, code_body);
        return Ok(());
    }

    let trimmed = raw_text.trim();
    if trimmed.is_empty() {
        if meta.has_bottom_rule && is_first_fragment {
            builder.push_block(PrevBlockKind::Normal, "---");
        }
        return Ok(());
    }

    if let Some(level) = meta.heading_level
        && is_first_fragment
    {
        let hashes = "#".repeat(usize::from(level));
        builder.push_block(PrevBlockKind::Normal, &format!("{hashes} {trimmed}"));
        return Ok(());
    }

    if let Some((num_id, ilvl)) = &meta.num_pr
        && is_first_fragment
    {
        let (marker, indent) = counters.advance(session.numbering, num_id, *ilvl);
        let pad = " ".repeat(indent);
        let (is_ordered, prefix) = match marker {
            ListMarker::Bullet => (false, "- ".to_owned()),
            ListMarker::Ordered(n) => (true, format!("{n}. ")),
        };
        let body = if !is_ordered {
            format_task_prefix(trimmed)
        } else {
            trimmed.to_owned()
        };
        builder.push_block(
            PrevBlockKind::ListItem(is_ordered),
            &format!("{pad}{prefix}{body}"),
        );
        return Ok(());
    }

    if meta.is_quote {
        let quoted = trimmed
            .lines()
            .map(|l| {
                let clean = l.trim_end();
                if clean.is_empty() {
                    ">".to_owned()
                } else {
                    format!("> {clean}")
                }
            })
            .collect::<Vec<_>>()
            .join("\n");
        builder.push_block(PrevBlockKind::Quote, &quoted);
        return Ok(());
    }

    let safe_body = if session.md_opts().escape_markdown && meta.num_pr.is_none() {
        trimmed
            .lines()
            .map(escape_line_start_syntax)
            .collect::<Vec<_>>()
            .join("\n")
    } else {
        trimmed.to_owned()
    };

    builder.push_block(PrevBlockKind::Normal, &safe_body);
    Ok(())
}
