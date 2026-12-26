use super::*;

pub(super) fn resolve_field_to_odf(
    instr: &str,
    result_xml: &str,
    result_plain: &str,
    first_rpr: Option<&OdfTextStyleSpec>,
    first_r_style: Option<&str>,
    scope: ExportStyleScope,
    ctx: &mut StoryCtx<'_>,
) -> Result<String, IoError> {
    let trimmed = instr.trim();
    let Some(cmd) = trimmed.split_whitespace().next() else {
        return Ok(result_xml.to_owned());
    };
    let esc_plain = esc_text(result_plain, ctx.warnings)?;
    let upper = cmd.to_ascii_uppercase();

    let field_xml = match upper.as_str() {
        "PAGE" => format!(
            r#"<text:page-number text:select-page="current">{esc_plain}</text:page-number>"#
        ),
        "NUMPAGES" => format!("<text:page-count>{esc_plain}</text:page-count>"),
        "DATE" => format!("<text:date>{esc_plain}</text:date>"),
        "TIME" => format!("<text:time>{esc_plain}</text:time>"),
        "TITLE" => format!("<text:title>{esc_plain}</text:title>"),
        "AUTHOR" => format!("<text:initial-creator>{esc_plain}</text:initial-creator>"),
        "SUBJECT" => format!("<text:subject>{esc_plain}</text:subject>"),
        "FILENAME" => format!("<text:file-name>{esc_plain}</text:file-name>"),
        "REF" | "PAGEREF" => {
            let rest = trimmed.get(cmd.len()..).map(str::trim).unwrap_or_default();
            let target = extract_ref_target(rest);
            if !target.is_empty() {
                let is_page = upper == "PAGEREF" || trimmed.contains("\\p");
                let fmt = if is_page { "page" } else { "text" };
                let esc_ref = esc_attr(target, ctx.warnings)?;
                format!(
                    r#"<text:bookmark-ref text:reference-format="{fmt}" text:ref-name="{esc_ref}">{esc_plain}</text:bookmark-ref>"#
                )
            } else {
                result_xml.to_owned()
            }
        }
        "HYPERLINK" => {
            if let Some(href) = parse_hyperlink_field_target(trimmed) {
                ctx.styles.need_hyperlink_style = true;
                let esc_href = esc_attr(&href, ctx.warnings)?;
                return Ok(format!(
                    r#"<text:a xlink:type="simple" xlink:href="{esc_href}" text:style-name="Internet_20_link">{result_xml}</text:a>"#
                ));
            }
            warn_loss(
                ctx.warnings,
                Some(ctx.owner_part.as_str()),
                "unsafe or unparsed HYPERLINK field target degraded to plain display text",
            );
            return Ok(result_xml.to_owned());
        }
        "ADDIN" => {
            if let Some(ref_name) =
                crate::odt::zotero::addin_instr_to_odt_ref_mark_name(trimmed, ctx.zotero_seq + 1)
            {
                ctx.zotero_seq += 1;
                let esc_name = esc_attr(&ref_name, ctx.warnings)?;
                return Ok(format!(
                    r#"<text:reference-mark-start text:name="{esc_name}"/>{result_xml}<text:reference-mark-end text:name="{esc_name}"/>"#
                ));
            }
            warn_loss(
                ctx.warnings,
                Some(ctx.owner_part.as_str()),
                format!("unsupported OOXML field `{upper}` degraded to cached display text in ODT"),
            );
            return Ok(result_xml.to_owned());
        }
        _ => {
            warn_loss(
                ctx.warnings,
                Some(ctx.owner_part.as_str()),
                format!("unsupported OOXML field `{upper}` degraded to cached display text in ODT"),
            );
            return Ok(result_xml.to_owned());
        }
    };

    wrap_with_text_spec(first_r_style, first_rpr, field_xml, scope, ctx)
}

pub(super) fn extract_ref_target(rest: &str) -> &str {
    let trimmed = rest.trim();
    if trimmed.starts_with('"') {
        return unquote_token(trimmed);
    }
    if let Some((before_switch, _)) = trimmed.split_once(" \\") {
        before_switch.trim()
    } else {
        trimmed
    }
}

pub(super) fn parse_hyperlink_field_target(instr: &str) -> Option<String> {
    let rest = instr
        .trim()
        .strip_prefix("HYPERLINK")
        .or_else(|| instr.trim().get(9..))?
        .trim();
    if let Some(after_l) = rest.strip_prefix("\\l") {
        let anchor = unquote_token(after_l.trim());
        if anchor.is_empty() {
            None
        } else {
            Some(format!("#{anchor}"))
        }
    } else {
        let url_raw = unquote_token(rest);
        sanitize_hyperlink_url(url_raw)
    }
}

pub(super) fn unquote_token(raw: &str) -> &str {
    let trimmed = raw.trim();
    if let Some(after_q) = trimmed.strip_prefix('"')
        && let Some(end) = after_q.find('"')
    {
        return &after_q[..end];
    }
    trimmed.split_whitespace().next().unwrap_or_default()
}

pub(super) fn emit_bookmark_elem(
    bm: &OoxmlElement,
    out: &mut String,
    ctx: &mut StoryCtx<'_>,
) -> Result<(), IoError> {
    let Some(id) = bm.wml_attr("id") else {
        return Ok(());
    };
    if bm.is_wml("bookmarkStart") {
        let Some(name) = bm.wml_attr("name").filter(|n| !n.is_empty()) else {
            return Ok(());
        };
        let esc_name = esc_attr(name, ctx.warnings)?;
        let _ = write!(out, r#"<text:bookmark-start text:name="{esc_name}"/>"#);
    } else if bm.is_wml("bookmarkEnd")
        && let Some(name) = ctx.bookmarks_by_id.get(id)
    {
        let esc_name = esc_attr(name, ctx.warnings)?;
        let _ = write!(out, r#"<text:bookmark-end text:name="{esc_name}"/>"#);
    }
    Ok(())
}

pub(super) fn emit_comment_range_marker(
    el: &OoxmlElement,
    out: &mut String,
    scope: ExportStyleScope,
    ctx: &mut StoryCtx<'_>,
) -> Result<(), IoError> {
    let Some(id) = el.wml_attr("id") else {
        return Ok(());
    };
    if el.is_wml("commentRangeStart") {
        emit_comment_tree(id, out, scope, ctx)?;
    } else if el.is_wml("commentRangeEnd")
        && ctx.emitted_comments.contains(id)
        && ctx.emitted_comment_ends.insert(id.to_owned())
        && let Some(entry) = ctx.comments.by_id.get(id)
    {
        let esc_name = esc_attr(&entry.odf_name, ctx.warnings)?;
        let _ = write!(out, r#"<office:annotation-end office:name="{esc_name}"/>"#);
    }
    Ok(())
}

pub(super) fn emit_comment_tree(
    id: &str,
    out: &mut String,
    scope: ExportStyleScope,
    ctx: &mut StoryCtx<'_>,
) -> Result<(), IoError> {
    if !ctx.emitted_comments.insert(id.to_owned()) {
        return Ok(());
    }
    let Some(entry) = ctx.comments.by_id.get(id) else {
        return Ok(());
    };
    let esc_name = esc_attr(&entry.odf_name, ctx.warnings)?;
    let resolved = if entry.summary.done { "true" } else { "false" };
    let _ = write!(
        out,
        r#"<office:annotation office:name="{esc_name}" loext:resolved="{resolved}""#
    );
    if let Some(parent_name) = &entry.parent_odf_name {
        let esc_parent = esc_attr(parent_name, ctx.warnings)?;
        let _ = write!(out, r#" loext:parent-name="{esc_parent}""#);
    }
    out.push('>');

    if !entry.summary.author.is_empty() {
        let esc_a = esc_text(&entry.summary.author, ctx.warnings)?;
        let _ = write!(out, "<dc:creator>{esc_a}</dc:creator>");
    }
    if let Some(date) = entry.summary.date.as_deref().filter(|s| !s.is_empty()) {
        let esc_d = esc_text(date, ctx.warnings)?;
        let _ = write!(out, "<dc:date>{esc_d}</dc:date>");
    }
    if let Some(initials) = entry.summary.initials.as_deref().filter(|s| !s.is_empty()) {
        let esc_i = esc_text(initials, ctx.warnings)?;
        let _ = write!(
            out,
            "<meta:creator-initials>{esc_i}</meta:creator-initials>"
        );
    }

    if let Some(cmt_elem) = entry.elem {
        let blocks: Vec<&OoxmlElement> = child_elements(cmt_elem).collect();
        if blocks.is_empty() {
            let esc_t = esc_text(&entry.summary.text, ctx.warnings)?;
            let _ = write!(out, "<text:p>{esc_t}</text:p>");
        } else {
            let prev_owner =
                std::mem::replace(&mut ctx.owner_part, ctx.comments.comments_part.clone());
            let prev_mce = std::mem::replace(
                &mut ctx.mce_scope,
                MceScope::from_part_and_container(
                    ctx.pkg.part(&ctx.comments.comments_part),
                    cmt_elem,
                ),
            );
            let prev_ov = ctx.cell_overrides.take();
            let prev_pts = std::mem::take(&mut ctx.para_text_spec);
            let prev_mp = ctx.pending_master_page.take();
            let prev_pg = ctx.pending_page_number.take();
            let prev_unc = std::mem::take(&mut ctx.unanchored_root_comments);
            let res = emit_story_block_slice(&blocks, out, scope, ctx);
            ctx.mce_scope = prev_mce;
            ctx.owner_part = prev_owner;
            ctx.cell_overrides = prev_ov;
            ctx.para_text_spec = prev_pts;
            ctx.pending_master_page = prev_mp;
            ctx.pending_page_number = prev_pg;
            ctx.unanchored_root_comments = prev_unc;
            res?;
        }
    } else {
        let esc_t = esc_text(&entry.summary.text, ctx.warnings)?;
        let _ = write!(out, "<text:p>{esc_t}</text:p>");
    }
    out.push_str("</office:annotation>");

    if let Some(reply_ids) = ctx.comments.children_by_parent.get(id) {
        for reply_id in reply_ids {
            emit_comment_tree(reply_id, out, scope, ctx)?;
        }
    }
    Ok(())
}

pub(super) fn emit_note_ref(
    id: &str,
    is_endnote: bool,
    out: &mut String,
    ctx: &mut StoryCtx<'_>,
) -> Result<(), IoError> {
    let (note_elem, note_part) = if is_endnote {
        (
            ctx.notes.endnotes.get(id).copied(),
            &ctx.notes.endnotes_part,
        )
    } else {
        (
            ctx.notes.footnotes.get(id).copied(),
            &ctx.notes.footnotes_part,
        )
    };
    let Some(elem) = note_elem else {
        return Ok(());
    };
    if ctx.note_depth >= 2 {
        warn_loss(
            ctx.warnings,
            Some(ctx.owner_part.as_str()),
            "nested footnote/endnote reference omitted in ODT export",
        );
        return Ok(());
    }

    let (class_str, prefix, seq) = if is_endnote {
        ctx.styles.need_endnote_ref_style = true;
        ctx.revisions.next_en_num = ctx.revisions.next_en_num.saturating_add(1);
        ("endnote", "end", ctx.revisions.next_en_num)
    } else {
        ctx.styles.need_footnote_ref_style = true;
        ctx.revisions.next_fn_num = ctx.revisions.next_fn_num.saturating_add(1);
        ("footnote", "ftn", ctx.revisions.next_fn_num)
    };
    let esc_nid = esc_attr(
        &format!("{prefix}{}", sanitize_odf_ncname(id, "n")),
        ctx.warnings,
    )?;
    let _ = write!(
        out,
        r#"<text:note text:id="{esc_nid}" text:note-class="{class_str}"><text:note-citation>{seq}</text:note-citation><text:note-body>"#
    );

    let blocks: Vec<&OoxmlElement> = child_elements(elem).collect();
    let prev_owner = std::mem::replace(&mut ctx.owner_part, note_part.clone());
    let prev_mce = std::mem::replace(
        &mut ctx.mce_scope,
        MceScope::from_part_and_container(ctx.pkg.part(note_part), elem),
    );
    let prev_ov = ctx.cell_overrides.take();
    let prev_pts = std::mem::take(&mut ctx.para_text_spec);
    let prev_mp = ctx.pending_master_page.take();
    let prev_pg = ctx.pending_page_number.take();
    let prev_unc = std::mem::take(&mut ctx.unanchored_root_comments);
    ctx.note_depth += 1;
    let res = if blocks.is_empty() {
        out.push_str("<text:p/>");
        Ok(())
    } else {
        emit_story_block_slice(&blocks, out, ExportStyleScope::Content, ctx)
    };
    ctx.note_depth -= 1;
    ctx.mce_scope = prev_mce;
    ctx.owner_part = prev_owner;
    ctx.cell_overrides = prev_ov;
    ctx.para_text_spec = prev_pts;
    ctx.pending_master_page = prev_mp;
    ctx.pending_page_number = prev_pg;
    ctx.unanchored_root_comments = prev_unc;
    res?;

    out.push_str("</text:note-body></text:note>");
    Ok(())
}

/// Encodes plain text for ODF `<text:p>`/`<text:span>`, preserving leading, trailing, and multi-spaces per ODF §6.1.2.
pub(in super::super) fn write_odf_text_with_ws(
    text: &str,
    out: &mut String,
    warnings: &mut WarningCollector,
) -> Result<(), IoError> {
    let mut chunk = String::new();
    let mut chars = text.chars().peekable();
    let mut is_start = true;

    while let Some(ch) = chars.next() {
        match ch {
            '\t' => {
                flush_escaped_chunk(&mut chunk, out, warnings)?;
                out.push_str("<text:tab/>");
                is_start = true;
            }
            '\n' => {
                flush_escaped_chunk(&mut chunk, out, warnings)?;
                out.push_str("<text:line-break/>");
                is_start = true;
            }
            '\r' => {}
            ' ' => {
                let mut count = 1usize;
                while chars.peek() == Some(&' ') {
                    chars.next();
                    count += 1;
                }
                let at_end = chars.peek().is_none();
                flush_escaped_chunk(&mut chunk, out, warnings)?;
                if is_start || at_end {
                    emit_odf_spaces(count, out);
                } else if count == 1 {
                    out.push(' ');
                } else {
                    out.push(' ');
                    emit_odf_spaces(count - 1, out);
                }
                is_start = false;
            }
            other => {
                chunk.push(other);
                is_start = false;
            }
        }
    }
    flush_escaped_chunk(&mut chunk, out, warnings)?;
    let _ = attr_any_ns;
    Ok(())
}

pub(super) fn flush_escaped_chunk(
    chunk: &mut String,
    out: &mut String,
    warnings: &mut WarningCollector,
) -> Result<(), IoError> {
    if !chunk.is_empty() {
        let esc = esc_text(chunk, warnings)?;
        out.push_str(&esc);
        chunk.clear();
    }
    Ok(())
}

pub(super) fn emit_odf_spaces(mut remaining: usize, out: &mut String) {
    while remaining > 0 {
        let step = remaining.min(MAX_ODT_SPACE_COUNT);
        if step == 1 {
            out.push_str("<text:s/>");
        } else {
            let _ = write!(out, r#"<text:s text:c="{step}"/>"#);
        }
        remaining -= step;
    }
}
