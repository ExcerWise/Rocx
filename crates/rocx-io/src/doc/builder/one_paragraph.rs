use super::*;

pub(crate) fn build_ooxml_from_doc(
    input: &DocBuildInput<'_>,
    warnings: &mut WarningCollector,
) -> Result<OoxmlPackage, IoError> {
    let fib = input.fib;
    let table = input.table;
    let fmt = input.fmt;
    let mut ctx = DocBuilderCtx {
        text: input.text,
        fmt,
        data_stream: input.data_stream,
        limits: input.limits,
        cancel: input.cancel,
        warnings,
        doc_rels: Vec::new(),
        part_rels: BTreeMap::new(),
        active_part: "document.xml",
        media_files: Vec::new(),
        media_exts: BTreeSet::new(),
        extracted_pics: BTreeMap::new(),
        next_rel_id: 0,
        next_img_id: 0,
        footnote_cps: BTreeMap::new(),
        endnote_cps: BTreeMap::new(),
        comment_cps: BTreeMap::new(),
        note_seq: 0,
    };

    let footnotes_xml = extract_notes_xml(&mut ctx, fib, table, false)?;
    let endnotes_xml = extract_notes_xml(&mut ctx, fib, table, true)?;
    let comments_xml = extract_comments_xml(&mut ctx, fib, table)?;
    let (header_xml, footer_xml) = extract_header_footer_xml(&mut ctx, fib, table)?;

    let body_paras = collect_story_paragraphs(&mut ctx, 0, fib.ccp_text, true)?;

    let header_rid = header_xml
        .as_ref()
        .map(|_| ctx.alloc_rel(REL_TYPE_HEADER, "header1.xml".to_owned(), false));
    let footer_rid = footer_xml
        .as_ref()
        .map(|_| ctx.alloc_rel(REL_TYPE_FOOTER, "footer1.xml".to_owned(), false));

    let mut sec_hdr_ftr = SectionHdrFtr {
        header_rid: header_rid.as_deref(),
        footer_rid: footer_rid.as_deref(),
        consumed: false,
    };
    let body_inner = render_story_blocks_with_sections(
        &body_paras,
        &ctx.fmt.styles,
        ctx.fmt,
        Some(&mut sec_hdr_ftr),
        ctx.warnings,
    )?;
    let (final_hdr, final_ftr) = if sec_hdr_ftr.consumed {
        (None, None)
    } else {
        (header_rid.as_deref(), footer_rid.as_deref())
    };
    let final_section = fmt.sections.last().map(|s| s.props).unwrap_or(fmt.section);

    let doc_xml = wrap_document_xml(&body_inner, &final_section, final_hdr, final_ftr);
    let styles_xml = build_styles_xml(fmt, ctx.warnings)?;
    let settings_xml = build_settings_xml(fmt.dop);
    let numbering_xml = build_numbering_xml(fmt, ctx.warnings)?;
    let core_xml = build_core_xml(input.meta, ctx.warnings)?;

    ctx.alloc_rel(REL_TYPE_STYLES, "styles.xml".to_owned(), false);
    ctx.alloc_rel(REL_TYPE_SETTINGS, "settings.xml".to_owned(), false);
    if numbering_xml.is_some() {
        ctx.alloc_rel(REL_TYPE_NUMBERING, "numbering.xml".to_owned(), false);
    }
    if footnotes_xml.is_some() {
        ctx.alloc_rel(REL_TYPE_FOOTNOTES, "footnotes.xml".to_owned(), false);
    }
    if endnotes_xml.is_some() {
        ctx.alloc_rel(REL_TYPE_ENDNOTES, "endnotes.xml".to_owned(), false);
    }
    if comments_xml.is_some() {
        ctx.alloc_rel(REL_TYPE_COMMENTS, "comments.xml".to_owned(), false);
    }

    let doc_rels_xml = build_doc_rels_xml(&ctx.doc_rels, ctx.warnings)?;
    let root_rels_xml = build_root_rels_xml(core_xml.is_some());
    let ct_xml = build_content_types_xml(
        &ctx.media_exts,
        ContentTypesFlags {
            has_num: numbering_xml.is_some(),
            has_ftn: footnotes_xml.is_some(),
            has_edn: endnotes_xml.is_some(),
            has_cmt: comments_xml.is_some(),
            has_hdr: header_xml.is_some(),
            has_ftr: footer_xml.is_some(),
            has_core: core_xml.is_some(),
        },
    );

    let mut entries: Vec<(String, Vec<u8>)> = vec![
        ("[Content_Types].xml".to_owned(), ct_xml.into_bytes()),
        ("_rels/.rels".to_owned(), root_rels_xml.into_bytes()),
        (
            "word/_rels/document.xml.rels".to_owned(),
            doc_rels_xml.into_bytes(),
        ),
        ("word/document.xml".to_owned(), doc_xml.into_bytes()),
        ("word/styles.xml".to_owned(), styles_xml.into_bytes()),
        ("word/settings.xml".to_owned(), settings_xml.into_bytes()),
    ];
    if let Some(num) = numbering_xml {
        entries.push(("word/numbering.xml".to_owned(), num.into_bytes()));
    }
    if let Some(ftn) = footnotes_xml {
        entries.push(("word/footnotes.xml".to_owned(), ftn.into_bytes()));
    }
    if let Some(edn) = endnotes_xml {
        entries.push(("word/endnotes.xml".to_owned(), edn.into_bytes()));
    }
    if let Some(cmt) = comments_xml {
        entries.push(("word/comments.xml".to_owned(), cmt.into_bytes()));
    }
    if let Some(hdr) = header_xml {
        entries.push(("word/header1.xml".to_owned(), hdr.into_bytes()));
    }
    if let Some(ftr) = footer_xml {
        entries.push(("word/footer1.xml".to_owned(), ftr.into_bytes()));
    }
    for (part_file, rels) in &ctx.part_rels {
        if !rels.is_empty() {
            let rels_xml = build_doc_rels_xml(rels, ctx.warnings)?;
            entries.push((
                format!("word/_rels/{part_file}.rels"),
                rels_xml.into_bytes(),
            ));
        }
    }
    if let Some(core) = core_xml {
        entries.push(("docProps/core.xml".to_owned(), core.into_bytes()));
    }
    for (part, bytes) in ctx.media_files {
        entries.push((part, bytes));
    }

    let zip_bytes = {
        let borrowed: Vec<(String, &[u8])> = entries
            .iter()
            .map(|(k, v)| (k.clone(), v.as_slice()))
            .collect();
        write_zip_deterministic(&borrowed)?
    };
    // Release raw uncompressed XML/media buffers before parsing the ZIP back into OoxmlPackage
    // so peak sandbox memory does not hold two uncompressed copies simultaneously.
    drop(entries);
    let (pkg, store_warnings) = OoxmlPackage::from_bytes(&zip_bytes, input.limits)?;
    for w in store_warnings {
        ctx.warnings.push(w);
    }
    Ok(pkg)
}

pub(super) fn extract_notes_xml(
    ctx: &mut DocBuilderCtx<'_>,
    fib: &WordFib,
    table: &[u8],
    is_endnote: bool,
) -> Result<Option<String>, IoError> {
    let (base_cp, len_cp, ref_lcb, txt_lcb) = if is_endnote {
        (
            fib.ccp_text
                .saturating_add(fib.ccp_ftn)
                .saturating_add(fib.ccp_hdd)
                .saturating_add(fib.ccp_atn),
            fib.ccp_edn,
            fib.plcfend_ref,
            fib.plcfend_txt,
        )
    } else {
        (fib.ccp_text, fib.ccp_ftn, fib.plcffnd_ref, fib.plcffnd_txt)
    };
    if len_cp == 0 {
        return Ok(None);
    }
    let Some(ref_slice) = fib.slice_table(table, ref_lcb) else {
        return Ok(None);
    };
    let Some(txt_slice) = fib.slice_table(table, txt_lcb) else {
        return Ok(None);
    };
    let Some((ref_cps, _)) = parse_plcf(ref_slice, 2) else {
        return Ok(None);
    };
    let Some(txt_cps) = parse_u32_array(txt_slice) else {
        return Ok(None);
    };
    let count = (ref_cps.len().saturating_sub(1)).min(txt_cps.len().saturating_sub(1));
    if count == 0 {
        return Ok(None);
    }
    let root_tag = if is_endnote { "endnotes" } else { "footnotes" };
    let item_tag = if is_endnote { "endnote" } else { "footnote" };
    let part_name = if is_endnote {
        "endnotes.xml"
    } else {
        "footnotes.xml"
    };
    let mut out = format!(r#"{XML_HEADER}<w:{root_tag} xmlns:w="{WML_NS}" xmlns:r="{RELS_NS}">"#);
    for i in 0..count {
        let ref_cp = ref_cps[i];
        let start_cp = base_cp.saturating_add(txt_cps[i]);
        let end_cp = base_cp.saturating_add(txt_cps[i + 1]);
        if end_cp <= start_cp {
            continue;
        }
        ctx.note_seq = ctx.note_seq.saturating_add(1);
        let id = ctx.note_seq;
        if is_endnote {
            ctx.endnote_cps.insert(ref_cp, id.to_string());
        } else {
            ctx.footnote_cps.insert(ref_cp, id.to_string());
        }
        let paras = collect_story_paragraphs_in_part(ctx, part_name, start_cp, end_cp, false)?;
        let inner = render_story_blocks(&paras, &ctx.fmt.styles, ctx.fmt, ctx.warnings)?;
        let _ = write!(out, r#"<w:{item_tag} w:id="{id}">{inner}</w:{item_tag}>"#);
    }
    let _ = write!(out, "</w:{root_tag}>");
    Ok(Some(out))
}

pub(super) fn extract_comments_xml(
    ctx: &mut DocBuilderCtx<'_>,
    fib: &WordFib,
    table: &[u8],
) -> Result<Option<String>, IoError> {
    if fib.ccp_atn == 0 {
        return Ok(None);
    }
    let base_cp = fib
        .ccp_text
        .saturating_add(fib.ccp_ftn)
        .saturating_add(fib.ccp_hdd);
    let Some(ref_slice) = fib.slice_table(table, fib.plcfand_ref) else {
        return Ok(None);
    };
    let Some(txt_slice) = fib.slice_table(table, fib.plcfand_txt) else {
        return Ok(None);
    };
    let Some((ref_cps, _)) = parse_plcf(ref_slice, 30) else {
        return Ok(None);
    };
    let Some(txt_cps) = parse_u32_array(txt_slice) else {
        return Ok(None);
    };
    let count = (ref_cps.len().saturating_sub(1)).min(txt_cps.len().saturating_sub(1));
    if count == 0 {
        return Ok(None);
    }
    let mut out = format!(r#"{XML_HEADER}<w:comments xmlns:w="{WML_NS}" xmlns:r="{RELS_NS}">"#);
    for i in 0..count {
        let start_cp = base_cp.saturating_add(txt_cps[i]);
        let end_cp = base_cp.saturating_add(txt_cps[i + 1]);
        if end_cp <= start_cp {
            continue;
        }
        ctx.note_seq = ctx.note_seq.saturating_add(1);
        let id = ctx.note_seq;
        ctx.comment_cps.insert(ref_cps[i], id.to_string());
        let paras = collect_story_paragraphs_in_part(ctx, "comments.xml", start_cp, end_cp, false)?;
        let inner = render_story_blocks(&paras, &ctx.fmt.styles, ctx.fmt, ctx.warnings)?;
        let _ = write!(
            out,
            r#"<w:comment w:id="{id}" w:author="Word User">{inner}</w:comment>"#
        );
    }
    out.push_str("</w:comments>");
    Ok(Some(out))
}

pub(super) fn extract_header_footer_xml(
    ctx: &mut DocBuilderCtx<'_>,
    fib: &WordFib,
    table: &[u8],
) -> Result<(Option<String>, Option<String>), IoError> {
    if fib.ccp_hdd == 0 {
        return Ok((None, None));
    }
    let Some(hdd_slice) = fib.slice_table(table, fib.plcfhdd) else {
        return Ok((None, None));
    };
    let Some(hdd_cps) = parse_u32_array(hdd_slice) else {
        return Ok((None, None));
    };
    let base = fib.ccp_text.saturating_add(fib.ccp_ftn);
    // In Plcfhdd for section 1: index 6 = odd header, index 8 = odd footer (plus even/first variants).
    let odd_hdr = read_hdd_story(ctx, base, &hdd_cps, 6, "hdr")?;
    let odd_ftr = read_hdd_story(ctx, base, &hdd_cps, 8, "ftr")?;
    Ok((odd_hdr, odd_ftr))
}

pub(super) fn read_hdd_story(
    ctx: &mut DocBuilderCtx<'_>,
    base_cp: u32,
    hdd_cps: &[u32],
    idx: usize,
    tag: &str,
) -> Result<Option<String>, IoError> {
    let (Some(&s), Some(&e)) = (hdd_cps.get(idx), hdd_cps.get(idx + 1)) else {
        return Ok(None);
    };
    if e <= s {
        return Ok(None);
    }
    let part_name = if tag == "hdr" {
        "header1.xml"
    } else {
        "footer1.xml"
    };
    let paras = collect_story_paragraphs_in_part(ctx, part_name, base_cp + s, base_cp + e, false)?;
    let has_text = paras.iter().any(|p| !p.runs.is_empty());
    if !has_text {
        return Ok(None);
    }
    let inner = render_story_blocks(&paras, &ctx.fmt.styles, ctx.fmt, ctx.warnings)?;
    Ok(Some(format!(
        r#"{XML_HEADER}<w:{tag} xmlns:w="{WML_NS}" xmlns:r="{RELS_NS}">{inner}</w:{tag}>"#
    )))
}

pub(super) fn parse_u32_array(bytes: &[u8]) -> Option<Vec<u32>> {
    if bytes.len() < 4 || !bytes.len().is_multiple_of(4) {
        return None;
    }
    Some(
        bytes
            .as_chunks::<4>()
            .0
            .iter()
            .map(|c| u32::from_le_bytes(*c))
            .collect(),
    )
}

pub(super) fn collect_story_paragraphs_in_part(
    ctx: &mut DocBuilderCtx<'_>,
    part_name: &'static str,
    start_cp: u32,
    end_cp: u32,
    allow_notes: bool,
) -> Result<Vec<DocParagraph>, IoError> {
    ctx.active_part = part_name;
    let res = collect_story_paragraphs(ctx, start_cp, end_cp, allow_notes);
    ctx.active_part = "document.xml";
    res
}

pub(super) fn collect_story_paragraphs(
    ctx: &mut DocBuilderCtx<'_>,
    start_cp: u32,
    end_cp: u32,
    allow_notes: bool,
) -> Result<Vec<DocParagraph>, IoError> {
    let mut out = Vec::new();
    let max_cp = end_cp.min(u32::try_from(ctx.text.units.len()).unwrap_or(u32::MAX));
    let mut section_breaks = BTreeMap::new();
    if allow_notes && ctx.fmt.sections.len() > 1 {
        for sec in &ctx.fmt.sections[..ctx.fmt.sections.len() - 1] {
            if sec.end_cp > 0 && sec.end_cp <= max_cp {
                section_breaks.insert(sec.end_cp - 1, sec.props);
            }
        }
    }
    let mut para_start = start_cp;
    let mut cp = start_cp;
    while cp < max_cp {
        ctx.cancel.check()?;
        let u = ctx.text.units[cp as usize];
        if allow_notes
            && (u == 0x000C || u == 0x000D)
            && let Some(&sec_props) = section_breaks.get(&cp)
        {
            let mut para = build_one_paragraph(ctx, para_start, cp, false, allow_notes)?;
            para.para_props.in_table = false;
            para.sect_pr = Some(sec_props);
            out.push(para);
            para_start = cp + 1;
        } else if u == 0x000D || u == 0x0007 {
            let para = build_one_paragraph(ctx, para_start, cp, u == 0x0007, allow_notes)?;
            out.push(para);
            para_start = cp + 1;
        }
        cp += 1;
    }
    if para_start < max_cp {
        out.push(build_one_paragraph(
            ctx,
            para_start,
            max_cp,
            false,
            allow_notes,
        )?);
    }
    if out.is_empty() {
        out.push(DocParagraph {
            para_props: DocParaProps::default(),
            mark_chp: None,
            ends_cell: false,
            sect_pr: None,
            runs: Vec::new(),
        });
    }
    Ok(out)
}

pub(super) fn build_one_paragraph(
    ctx: &mut DocBuilderCtx<'_>,
    start_cp: u32,
    end_cp: u32,
    is_cell_or_row_mark: bool,
    allow_notes: bool,
) -> Result<DocParagraph, IoError> {
    let mark_fc = ctx
        .text
        .fc_at_cp(end_cp)
        .or_else(|| ctx.text.fc_at_cp(start_cp));
    let mut para_props = mark_fc
        .and_then(|fc| ctx.fmt.papx_at_fc(fc))
        .cloned()
        .unwrap_or_default();
    let mark_chp = mark_fc.and_then(|fc| ctx.fmt.chpx_at_fc(fc)).cloned();
    if is_cell_or_row_mark && !para_props.in_table {
        para_props.in_table = true;
    }

    let mut items = Vec::new();
    let mut field_stack: Vec<FieldState> = Vec::new();
    let mut text_buf = String::new();
    let mut cur_chp: Option<DocCharProps> = None;

    for cp in start_cp..end_cp {
        let u = ctx.text.units[cp as usize];
        let chp = ctx
            .text
            .fc_at_cp(cp)
            .and_then(|fc| ctx.fmt.chpx_at_fc(fc))
            .cloned()
            .unwrap_or_default();

        match u {
            0x0013 => {
                flush_text_buf(&mut text_buf, &mut cur_chp, &mut items, &mut field_stack);
                field_stack.push(FieldState {
                    in_instr: true,
                    instr: String::new(),
                    display_runs: Vec::new(),
                });
            }
            0x0014 => {
                flush_text_buf(&mut text_buf, &mut cur_chp, &mut items, &mut field_stack);
                if let Some(top) = field_stack.last_mut() {
                    top.in_instr = false;
                }
            }
            0x0015 => {
                flush_text_buf(&mut text_buf, &mut cur_chp, &mut items, &mut field_stack);
                if let Some(finished) = field_stack.pop() {
                    finalize_field(finished, &mut items, &mut field_stack, ctx);
                }
            }
            0x0001 if chp.is_special => {
                flush_text_buf(&mut text_buf, &mut cur_chp, &mut items, &mut field_stack);
                if let Some(pic_off) = chp.pic_offset {
                    if let Some((file, width_emu, height_emu)) =
                        ctx.extracted_pics.get(&pic_off).cloned()
                    {
                        ctx.next_img_id = ctx.next_img_id.saturating_add(1);
                        let pic_id = ctx.next_img_id;
                        let rel_id =
                            ctx.alloc_story_rel(REL_TYPE_IMAGE, format!("media/{file}"), false);
                        items.push(DocInlineItem::Image {
                            rel_id,
                            width_emu,
                            height_emu,
                            pic_id,
                        });
                    } else if let Some(img) = extract_inline_image(
                        ctx.data_stream,
                        pic_off,
                        ctx.limits,
                        ctx.media_files.len(),
                        ctx.cancel,
                        ctx.warnings,
                    )? {
                        ctx.next_img_id = ctx.next_img_id.saturating_add(1);
                        let pic_id = ctx.next_img_id;
                        let file = format!("img_{pic_id}.{}", img.ext);
                        let part = format!("word/media/{file}");
                        let rel_id =
                            ctx.alloc_story_rel(REL_TYPE_IMAGE, format!("media/{file}"), false);
                        ctx.media_exts.insert((img.ext, img.mime));
                        ctx.media_files.push((part, img.bytes));
                        ctx.extracted_pics
                            .insert(pic_off, (file, img.width_emu, img.height_emu));
                        items.push(DocInlineItem::Image {
                            rel_id,
                            width_emu: img.width_emu,
                            height_emu: img.height_emu,
                            pic_id,
                        });
                    }
                }
            }
            0x0002 if chp.is_special && allow_notes => {
                flush_text_buf(&mut text_buf, &mut cur_chp, &mut items, &mut field_stack);
                if let Some(id) = ctx
                    .footnote_cps
                    .get(&cp)
                    .and_then(|s| s.parse::<u32>().ok())
                {
                    items.push(DocInlineItem::NoteRef {
                        is_endnote: false,
                        id,
                    });
                } else if let Some(id) =
                    ctx.endnote_cps.get(&cp).and_then(|s| s.parse::<u32>().ok())
                {
                    items.push(DocInlineItem::NoteRef {
                        is_endnote: true,
                        id,
                    });
                }
            }
            0x0005 if chp.is_special && allow_notes => {
                flush_text_buf(&mut text_buf, &mut cur_chp, &mut items, &mut field_stack);
                if let Some(id) = ctx.comment_cps.get(&cp).and_then(|s| s.parse::<u32>().ok()) {
                    items.push(DocInlineItem::CommentRef { id });
                }
            }
            0x0009 => {
                flush_text_buf(&mut text_buf, &mut cur_chp, &mut items, &mut field_stack);
                items.push(DocInlineItem::Tab { chp });
            }
            0x000B => {
                flush_text_buf(&mut text_buf, &mut cur_chp, &mut items, &mut field_stack);
                items.push(DocInlineItem::Break(DocBreakKind::Line));
            }
            0x000C => {
                flush_text_buf(&mut text_buf, &mut cur_chp, &mut items, &mut field_stack);
                items.push(DocInlineItem::Break(DocBreakKind::Page));
            }
            0x000E => {
                flush_text_buf(&mut text_buf, &mut cur_chp, &mut items, &mut field_stack);
                items.push(DocInlineItem::Break(DocBreakKind::Column));
            }
            0x0000..=0x001F => {}
            other => {
                let decoded = decode_utf16_slice(&[other]);
                if let Some(top) = field_stack.last_mut()
                    && top.in_instr
                {
                    top.instr.push_str(&decoded);
                } else {
                    if cur_chp.as_ref() != Some(&chp) {
                        flush_text_buf(&mut text_buf, &mut cur_chp, &mut items, &mut field_stack);
                        cur_chp = Some(chp);
                    }
                    text_buf.push_str(&decoded);
                }
            }
        }
    }
    flush_text_buf(&mut text_buf, &mut cur_chp, &mut items, &mut field_stack);
    while let Some(dangling) = field_stack.pop() {
        finalize_field(dangling, &mut items, &mut field_stack, ctx);
    }

    Ok(DocParagraph {
        para_props,
        mark_chp,
        ends_cell: is_cell_or_row_mark,
        sect_pr: None,
        runs: items,
    })
}

pub(super) fn flush_text_buf(
    buf: &mut String,
    cur_chp: &mut Option<DocCharProps>,
    items: &mut Vec<DocInlineItem>,
    field_stack: &mut [FieldState],
) {
    if buf.is_empty() {
        return;
    }
    let chp = cur_chp.take().unwrap_or_default();
    let text = std::mem::take(buf);
    if let Some(top) = field_stack.last_mut() {
        top.display_runs.push((text, chp));
    } else {
        items.push(DocInlineItem::Text { text, chp });
    }
}

pub(super) fn finalize_field(
    field: FieldState,
    items: &mut Vec<DocInlineItem>,
    field_stack: &mut [FieldState],
    ctx: &mut DocBuilderCtx<'_>,
) {
    let trimmed = field.instr.trim();
    let upper = trimmed.to_ascii_uppercase();
    if upper.starts_with("DDE") || upper.starts_with("MACROBUTTON") {
        ctx.warnings.push(ImportWarning {
            kind: ImportWarningKind::Loss,
            part: Some("word/document.xml".to_owned()),
            message: "omitted active DDE/MACROBUTTON field in binary DOC".to_owned(),
        });
        return;
    }
    if upper.starts_with("HYPERLINK")
        && let Some(raw_url) = extract_hyperlink_arg(trimmed)
    {
        if let Some(clean_url) = sanitize_hyperlink_url(&raw_url) {
            let runs = if field.display_runs.is_empty() {
                vec![(clean_url.clone(), DocCharProps::default())]
            } else {
                field.display_runs
            };
            if let Some(parent) = field_stack.last_mut() {
                parent.display_runs.extend(runs);
            } else {
                let rel_id = ctx.alloc_story_rel(REL_TYPE_HYPERLINK, clean_url, true);
                items.push(DocInlineItem::Hyperlink { rel_id, runs });
            }
            return;
        }
        ctx.warnings.push(ImportWarning {
            kind: ImportWarningKind::Loss,
            part: Some("word/document.xml".to_owned()),
            message: format!("stripped unsafe hyperlink URL `{raw_url}` in binary DOC"),
        });
    }

    if let Some(parent) = field_stack.last_mut() {
        parent.display_runs.extend(field.display_runs);
    } else {
        for (text, chp) in field.display_runs {
            items.push(DocInlineItem::Text { text, chp });
        }
    }
}

pub(super) fn extract_hyperlink_arg(instr: &str) -> Option<String> {
    let rest = instr.trim_start();
    let after = rest
        .strip_prefix("HYPERLINK")
        .or_else(|| rest.get(9..))?
        .trim_start();
    if let Some(quoted) = after.strip_prefix('"') {
        let end = quoted.find('"')?;
        return Some(quoted[..end].to_owned());
    }
    after.split_whitespace().next().map(str::to_owned)
}

pub(super) fn render_story_blocks(
    paras: &[DocParagraph],
    styles: &BTreeMap<u16, crate::doc::sprm::DocStyleEntry>,
    fmt: &DocFormattingCatalog,
    warnings: &mut WarningCollector,
) -> Result<String, IoError> {
    render_story_blocks_with_sections(paras, styles, fmt, None, warnings)
}

pub(super) fn para_table_depth(p: &DocParagraph) -> u32 {
    if p.para_props.in_table {
        p.para_props.itap.max(1)
    } else {
        0
    }
}

pub(super) fn render_story_blocks_with_sections(
    paras: &[DocParagraph],
    styles: &BTreeMap<u16, crate::doc::sprm::DocStyleEntry>,
    fmt: &DocFormattingCatalog,
    mut sec_hdr_ftr: Option<&mut SectionHdrFtr<'_>>,
    warnings: &mut WarningCollector,
) -> Result<String, IoError> {
    let style_ids = build_style_id_map(styles);
    let mut out = String::new();
    let mut i = 0usize;
    while i < paras.len() {
        if para_table_depth(&paras[i]) > 0 {
            let start = i;
            while i < paras.len() && para_table_depth(&paras[i]) > 0 {
                i += 1;
            }
            let para_refs: Vec<&DocParagraph> = paras[start..i].iter().collect();
            let ctx = TableRenderCtx {
                style_ids: &style_ids,
                fmt,
                depth: 1,
            };
            render_table_group_at_depth(&para_refs, &ctx, &mut out, warnings)?;
        } else {
            render_paragraph(
                &paras[i],
                &style_ids,
                fmt,
                sec_hdr_ftr.as_deref_mut(),
                &mut out,
                warnings,
            )?;
            i += 1;
        }
    }
    Ok(out)
}
