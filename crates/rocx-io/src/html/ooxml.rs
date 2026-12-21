use super::*;

pub(crate) fn build_ooxml_zip_from_html_ast(ast: &HtmlDocAst) -> Result<Vec<u8>, IoError> {
    let has_footnotes = !ast.footnotes.is_empty();
    let has_core = ast.title.is_some() || ast.author.is_some();
    let first_rel_id = 4 + u32::from(has_footnotes);
    let mut ctx = OoxmlHtmlEmitCtx::new(first_rel_id);

    let mut body_xml = String::new();
    for block in &ast.blocks {
        emit_ooxml_block(block, &mut body_xml, &mut ctx, true)?;
    }
    if !matches!(ast.blocks.last(), Some(HtmlBlock::Paragraph(_))) {
        body_xml.push_str("<w:p/>");
    }

    let doc_xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:document xmlns:w="{WML_NS}" xmlns:r="{RELS_NS}"><w:body>{body_xml}<w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440" w:header="720" w:footer="720" w:gutter="0"/></w:sectPr></w:body></w:document>"#
    );
    let styles_xml = build_ooxml_styles_xml();
    let settings_xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:settings xmlns:w="{WML_NS}"><w:defaultTabStop w:val="720"/></w:settings>"#
    );
    let numbering_xml = build_ooxml_numbering_xml(&ast.lists);
    let footnotes_xml = has_footnotes
        .then(|| build_ooxml_footnotes_xml(&ast.footnotes, &mut ctx))
        .transpose()?;
    let core_xml = has_core.then(|| build_ooxml_core_xml(ast)).transpose()?;

    let ct_xml = build_ooxml_content_types(&ctx.media_exts, has_footnotes, has_core);
    let root_rels = build_ooxml_root_rels(has_core);
    let doc_rels = build_ooxml_doc_rels(&ctx.doc_rels, has_footnotes)?;

    let mut entries: Vec<(String, Vec<u8>)> = vec![
        ("[Content_Types].xml".to_owned(), ct_xml.into_bytes()),
        ("_rels/.rels".to_owned(), root_rels.into_bytes()),
        (
            "word/_rels/document.xml.rels".to_owned(),
            doc_rels.into_bytes(),
        ),
        ("word/document.xml".to_owned(), doc_xml.into_bytes()),
        ("word/styles.xml".to_owned(), styles_xml.into_bytes()),
        ("word/settings.xml".to_owned(), settings_xml.into_bytes()),
        ("word/numbering.xml".to_owned(), numbering_xml.into_bytes()),
    ];
    if let Some(fn_xml) = footnotes_xml {
        entries.push(("word/footnotes.xml".to_owned(), fn_xml.into_bytes()));
    }
    if let Some(c_xml) = core_xml {
        entries.push(("docProps/core.xml".to_owned(), c_xml.into_bytes()));
    }

    let mut refs: Vec<(String, &[u8])> = entries
        .iter()
        .map(|(p, b)| (p.clone(), b.as_slice()))
        .collect();
    for (p, b) in &ctx.media_parts {
        refs.push((p.clone(), b.as_ref()));
    }
    Ok(write_zip_deterministic(&refs)?)
}

pub(super) fn emit_ooxml_block(
    block: &HtmlBlock,
    out: &mut String,
    ctx: &mut OoxmlHtmlEmitCtx,
    allow_media_rels: bool,
) -> Result<(), IoError> {
    match block {
        HtmlBlock::Paragraph(para) => emit_ooxml_paragraph(para, out, ctx, allow_media_rels),
        HtmlBlock::Table(rows) => emit_ooxml_table(rows, out, ctx, allow_media_rels),
    }
}

pub(super) fn emit_ooxml_paragraph(
    para: &HtmlPara,
    out: &mut String,
    ctx: &mut OoxmlHtmlEmitCtx,
    allow_media_rels: bool,
) -> Result<(), IoError> {
    out.push_str("<w:p>");
    emit_ooxml_ppr(&para.style, para.is_hr, out);
    for inline in &para.inlines {
        emit_ooxml_inline(inline, out, ctx, allow_media_rels)?;
    }
    out.push_str("</w:p>");
    Ok(())
}

pub(super) fn emit_ooxml_ppr(style: &HtmlParaStyle, is_hr: bool, out: &mut String) {
    let mut inner = String::new();
    if let Some(lvl) = style.outline_lvl {
        let h_num = (lvl + 1).min(6);
        let _ = write!(
            inner,
            r#"<w:pStyle w:val="Heading{h_num}"/><w:outlineLvl w:val="{lvl}"/>"#
        );
    } else if style.code_block {
        inner.push_str(r#"<w:pStyle w:val="CodeBlock"/>"#);
    }
    if style.page_break_before {
        inner.push_str("<w:pageBreakBefore/>");
    }
    if let Some(num_id) = style.num_id {
        let _ = write!(
            inner,
            r#"<w:numPr><w:ilvl w:val="{}"/><w:numId w:val="{num_id}"/></w:numPr>"#,
            style.ilvl.min(MAX_WORD_LIST_LEVEL)
        );
    }
    if is_hr {
        inner.push_str(
            r#"<w:pBdr><w:bottom w:val="single" w:sz="6" w:space="1" w:color="CCCCCC"/></w:pBdr><w:spacing w:before="120" w:after="120"/>"#,
        );
    }
    if let Some(left) = style.margin_left_twips.filter(|&v| v > 0) {
        let _ = write!(inner, r#"<w:ind w:left="{left}"/>"#);
    }
    if style.align != HtmlAlign::Left {
        let _ = write!(inner, r#"<w:jc w:val="{}"/>"#, style.align.as_wml());
    }
    if !inner.is_empty() {
        let _ = write!(out, "<w:pPr>{inner}</w:pPr>");
    }
}

pub(super) fn emit_ooxml_inline(
    inline: &HtmlInline,
    out: &mut String,
    ctx: &mut OoxmlHtmlEmitCtx,
    allow_media_rels: bool,
) -> Result<(), IoError> {
    match inline {
        HtmlInline::Text { text, style } => {
            let escaped = escape_clean_xml(text)?;
            out.push_str("<w:r>");
            emit_ooxml_rpr(style, out);
            let _ = write!(out, r#"<w:t xml:space="preserve">{escaped}</w:t></w:r>"#);
        }
        HtmlInline::Break { page } => {
            if *page {
                out.push_str(r#"<w:r><w:br w:type="page"/></w:r>"#);
            } else {
                out.push_str("<w:r><w:br/></w:r>");
            }
        }
        HtmlInline::FootnoteRef { id } => {
            let _ = write!(
                out,
                r#"<w:r><w:rPr><w:rStyle w:val="FootnoteReference"/></w:rPr><w:footnoteReference w:id="{id}"/></w:r>"#
            );
        }
        HtmlInline::Hyperlink { target, inlines } => match target {
            HtmlLinkTarget::External(url) if allow_media_rels => {
                let rel_id = ctx.alloc_rel(REL_TYPE_HYPERLINK, url.clone(), true);
                let _ = write!(out, r#"<w:hyperlink r:id="{rel_id}">"#);
                for child in inlines {
                    emit_ooxml_inline(child, out, ctx, allow_media_rels)?;
                }
                out.push_str("</w:hyperlink>");
            }
            HtmlLinkTarget::Anchor(anchor) => {
                let esc_anchor = escape_clean_xml_attr(anchor)?;
                let _ = write!(out, r#"<w:hyperlink w:anchor="{esc_anchor}">"#);
                for child in inlines {
                    emit_ooxml_inline(child, out, ctx, allow_media_rels)?;
                }
                out.push_str("</w:hyperlink>");
            }
            _ => {
                for child in inlines {
                    emit_ooxml_inline(child, out, ctx, false)?;
                }
            }
        },
        HtmlInline::Image(img) if allow_media_rels => {
            let rel_id = ctx.alloc_image(img.ext, img.mime, img.digest, Arc::clone(&img.bytes));
            let doc_pr_id = ctx.next_doc_pr_id;
            ctx.next_doc_pr_id = ctx.next_doc_pr_id.saturating_add(1);
            let esc_alt = escape_clean_xml_attr(&img.alt)?;
            let _ = write!(
                out,
                r#"<w:r><w:drawing xmlns:wp="{WP_NS}" xmlns:a="{DRAWINGML_NS}" xmlns:pic="{PIC_NS}"><wp:inline distT="0" distB="0" distL="0" distR="0"><wp:extent cx="{}" cy="{}"/><wp:docPr id="{doc_pr_id}" name="Picture {doc_pr_id}" descr="{esc_alt}"/><a:graphic><a:graphicData uri="{PIC_NS}"><pic:pic><pic:nvPicPr><pic:cNvPr id="{doc_pr_id}" name="Picture {doc_pr_id}" descr="{esc_alt}"/><pic:cNvPicPr/></pic:nvPicPr><pic:blipFill><a:blip r:embed="{rel_id}"/><a:stretch><a:fillRect/></a:stretch></pic:blipFill><pic:spPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="{}" cy="{}"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom></pic:spPr></pic:pic></a:graphicData></a:graphic></wp:inline></w:drawing></w:r>"#,
                img.cx_emu, img.cy_emu, img.cx_emu, img.cy_emu
            );
        }
        HtmlInline::Image(_) => {}
    }
    Ok(())
}

pub(super) fn emit_ooxml_rpr(style: &HtmlRunStyle, out: &mut String) {
    let mut inner = String::new();
    if style.monospace {
        inner.push_str(r#"<w:rFonts w:ascii="Consolas" w:hAnsi="Consolas" w:cs="Consolas"/>"#);
    }
    if style.bold {
        inner.push_str("<w:b/><w:bCs/>");
    }
    if style.italic {
        inner.push_str("<w:i/><w:iCs/>");
    }
    if style.strike {
        inner.push_str("<w:strike/>");
    }
    if let Some(hex) = &style.color_hex {
        let _ = write!(inner, r#"<w:color w:val="{hex}"/>"#);
    }
    if let Some(sz) = style.font_size_hp {
        let _ = write!(inner, r#"<w:sz w:val="{sz}"/><w:szCs w:val="{sz}"/>"#);
    }
    if style.underline {
        inner.push_str(r#"<w:u w:val="single"/>"#);
    }
    if let Some(bg) = &style.bg_hex {
        let _ = write!(
            inner,
            r#"<w:shd w:val="clear" w:color="auto" w:fill="{bg}"/>"#
        );
    }
    if let Some(va) = style.vert_align {
        let v = match va {
            HtmlVertAlign::Superscript => "superscript",
            HtmlVertAlign::Subscript => "subscript",
        };
        let _ = write!(inner, r#"<w:vertAlign w:val="{v}"/>"#);
    }
    if !inner.is_empty() {
        let _ = write!(out, "<w:rPr>{inner}</w:rPr>");
    }
}

pub(super) fn emit_ooxml_table(
    rows: &[HtmlTableRow],
    out: &mut String,
    ctx: &mut OoxmlHtmlEmitCtx,
    allow_media_rels: bool,
) -> Result<(), IoError> {
    let num_cols = rows
        .iter()
        .map(|r| r.cells.iter().map(|c| c.grid_span.max(1)).sum::<usize>())
        .max()
        .unwrap_or(1)
        .clamp(1, MAX_HTML_TABLE_COLS);
    let col_w =
        (TABLE_TOTAL_WIDTH_TWIPS / i32::try_from(num_cols).unwrap_or(1)).max(MIN_TABLE_COL_TWIPS);
    let total_w = col_w.saturating_mul(i32::try_from(num_cols).unwrap_or(1));

    let _ = write!(
        out,
        r#"<w:tbl><w:tblPr><w:tblStyle w:val="TableGrid"/><w:tblW w:w="{total_w}" w:type="dxa"/><w:tblBorders><w:top w:val="single" w:sz="4" w:space="0" w:color="D0D0D0"/><w:left w:val="single" w:sz="4" w:space="0" w:color="D0D0D0"/><w:bottom w:val="single" w:sz="4" w:space="0" w:color="D0D0D0"/><w:right w:val="single" w:sz="4" w:space="0" w:color="D0D0D0"/><w:insideH w:val="single" w:sz="4" w:space="0" w:color="D0D0D0"/><w:insideV w:val="single" w:sz="4" w:space="0" w:color="D0D0D0"/></w:tblBorders></w:tblPr><w:tblGrid>"#
    );
    for _ in 0..num_cols {
        let _ = write!(out, r#"<w:gridCol w:w="{col_w}"/>"#);
    }
    out.push_str("</w:tblGrid>");

    for row in rows {
        out.push_str("<w:tr>");
        if row.is_header {
            out.push_str("<w:trPr><w:tblHeader/></w:trPr>");
        }
        for cell in &row.cells {
            let cell_w = col_w.saturating_mul(i32::try_from(cell.grid_span.max(1)).unwrap_or(1));
            let _ = write!(out, r#"<w:tc><w:tcPr><w:tcW w:w="{cell_w}" w:type="dxa"/>"#);
            if cell.grid_span > 1 {
                let _ = write!(out, r#"<w:gridSpan w:val="{}"/>"#, cell.grid_span);
            }
            match cell.vmerge {
                Some(HtmlVMerge::Restart) => out.push_str(r#"<w:vMerge w:val="restart"/>"#),
                Some(HtmlVMerge::Continue) => out.push_str("<w:vMerge/>"),
                None => {}
            }
            if let Some(bg) = &cell.bg_hex {
                let _ = write!(
                    out,
                    r#"<w:shd w:val="clear" w:color="auto" w:fill="{bg}"/>"#
                );
            }
            out.push_str("</w:tcPr>");
            for b in &cell.blocks {
                emit_ooxml_block(b, out, ctx, allow_media_rels)?;
            }
            if !matches!(cell.blocks.last(), Some(HtmlBlock::Paragraph(_))) {
                out.push_str("<w:p/>");
            }
            out.push_str("</w:tc>");
        }
        out.push_str("</w:tr>");
    }
    out.push_str("</w:tbl>");
    Ok(())
}

pub(super) fn build_ooxml_styles_xml() -> String {
    let mut xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:styles xmlns:w="{WML_NS}"><w:docDefaults><w:rPrDefault><w:rPr><w:rFonts w:ascii="Calibri" w:eastAsia="Calibri" w:hAnsi="Calibri" w:cs="Calibri"/><w:sz w:val="22"/><w:szCs w:val="22"/></w:rPr></w:rPrDefault><w:pPrDefault><w:pPr><w:spacing w:after="120" w:line="259" w:lineRule="auto"/></w:pPr></w:pPrDefault></w:docDefaults><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/><w:qFormat/></w:style><w:style w:type="character" w:default="1" w:styleId="DefaultParagraphFont"><w:name w:val="Default Paragraph Font"/><w:uiPriority w:val="1"/><w:semiHidden/><w:unhideWhenUsed/></w:style><w:style w:type="table" w:default="1" w:styleId="TableNormal"><w:name w:val="Normal Table"/><w:uiPriority w:val="99"/><w:semiHidden/><w:unhideWhenUsed/></w:style><w:style w:type="table" w:styleId="TableGrid"><w:name w:val="Table Grid"/><w:basedOn w:val="TableNormal"/></w:style><w:style w:type="paragraph" w:styleId="CodeBlock"><w:name w:val="Code Block"/><w:basedOn w:val="Normal"/><w:pPr><w:shd w:val="clear" w:color="auto" w:fill="F3F4F6"/></w:pPr><w:rPr><w:rFonts w:ascii="Consolas" w:hAnsi="Consolas" w:cs="Consolas"/><w:sz w:val="{CODE_BLOCK_FONT_SIZE_HP}"/><w:szCs w:val="{CODE_BLOCK_FONT_SIZE_HP}"/></w:rPr></w:style>"#
    );
    for (lvl, sz_hp, before) in [
        (1u8, HEADING_FONT_SIZES_HP[0], 240u32),
        (2, HEADING_FONT_SIZES_HP[1], 200),
        (3, HEADING_FONT_SIZES_HP[2], 160),
        (4, HEADING_FONT_SIZES_HP[3], 120),
        (5, HEADING_FONT_SIZES_HP[4], 100),
        (6, HEADING_FONT_SIZES_HP[5], 80),
    ] {
        let ol = lvl - 1;
        let _ = write!(
            xml,
            r#"<w:style w:type="paragraph" w:styleId="Heading{lvl}"><w:name w:val="heading {lvl}"/><w:basedOn w:val="Normal"/><w:next w:val="Normal"/><w:qFormat/><w:pPr><w:keepNext/><w:keepLines/><w:spacing w:before="{before}" w:after="80"/><w:outlineLvl w:val="{ol}"/></w:pPr><w:rPr><w:b/><w:bCs/><w:sz w:val="{sz_hp}"/><w:szCs w:val="{sz_hp}"/></w:rPr></w:style>"#
        );
    }
    xml.push_str(
        r#"<w:style w:type="character" w:styleId="FootnoteReference"><w:name w:val="footnote reference"/><w:basedOn w:val="DefaultParagraphFont"/><w:rPr><w:vertAlign w:val="superscript"/></w:rPr></w:style></w:styles>"#,
    );
    xml
}

pub(super) fn build_ooxml_numbering_xml(lists: &[HtmlListDef]) -> String {
    let mut xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:numbering xmlns:w="{WML_NS}">"#
    );
    const BULLETS: [&str; 3] = ["\u{2022}", "o", "\u{25AA}"];
    xml.push_str(
        r#"<w:abstractNum w:abstractNumId="1"><w:multiLevelType w:val="hybridMultilevel"/>"#,
    );
    for lvl in 0..=MAX_WORD_LIST_LEVEL {
        let left = (u32::from(lvl) + 1) * 720;
        let glyph = BULLETS[usize::from(lvl) % BULLETS.len()];
        let _ = write!(
            xml,
            r#"<w:lvl w:ilvl="{lvl}"><w:start w:val="1"/><w:numFmt w:val="bullet"/><w:lvlText w:val="{glyph}"/><w:lvlJc w:val="left"/><w:pPr><w:ind w:left="{left}" w:hanging="360"/></w:pPr></w:lvl>"#
        );
    }
    xml.push_str(
        r#"</w:abstractNum><w:abstractNum w:abstractNumId="2"><w:multiLevelType w:val="hybridMultilevel"/>"#,
    );
    for lvl in 0..=MAX_WORD_LIST_LEVEL {
        let left = (u32::from(lvl) + 1) * 720;
        let ph = usize::from(lvl) + 1;
        let _ = write!(
            xml,
            r#"<w:lvl w:ilvl="{lvl}"><w:start w:val="1"/><w:numFmt w:val="decimal"/><w:lvlText w:val="%{ph}."/><w:lvlJc w:val="left"/><w:pPr><w:ind w:left="{left}" w:hanging="360"/></w:pPr></w:lvl>"#
        );
    }
    xml.push_str("</w:abstractNum>");
    for def in lists {
        let abs = if def.ordered { 2 } else { 1 };
        let _ = write!(
            xml,
            r#"<w:num w:numId="{}"><w:abstractNumId w:val="{abs}"/>"#,
            def.id
        );
        if def.ordered && def.start != 1 {
            let _ = write!(
                xml,
                r#"<w:lvlOverride w:ilvl="0"><w:startOverride w:val="{}"/></w:lvlOverride>"#,
                def.start
            );
        }
        xml.push_str("</w:num>");
    }
    xml.push_str("</w:numbering>");
    xml
}

pub(super) fn build_ooxml_footnotes_xml(
    footnotes: &BTreeMap<i32, Vec<HtmlPara>>,
    ctx: &mut OoxmlHtmlEmitCtx,
) -> Result<String, IoError> {
    let mut xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:footnotes xmlns:w="{WML_NS}" xmlns:r="{RELS_NS}"><w:footnote w:type="separator" w:id="-1"><w:p><w:r><w:separator/></w:r></w:p></w:footnote><w:footnote w:type="continuationSeparator" w:id="0"><w:p><w:r><w:continuationSeparator/></w:r></w:p></w:footnote>"#
    );
    for (id, paras) in footnotes {
        let _ = write!(xml, r#"<w:footnote w:id="{id}">"#);
        for p in paras {
            emit_ooxml_paragraph(p, &mut xml, ctx, false)?;
        }
        xml.push_str("</w:footnote>");
    }
    xml.push_str("</w:footnotes>");
    Ok(xml)
}

pub(super) fn build_ooxml_core_xml(ast: &HtmlDocAst) -> Result<String, IoError> {
    let mut xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><cp:coreProperties xmlns:cp="{CP_NS}" xmlns:dc="{DC_NS}" xmlns:dcterms="{DCTERMS_NS}" xmlns:xsi="{XSI_NS}">"#
    );
    if let Some(title) = &ast.title {
        let _ = write!(xml, "<dc:title>{}</dc:title>", escape_clean_xml(title)?);
    }
    if let Some(author) = &ast.author {
        let _ = write!(
            xml,
            "<dc:creator>{}</dc:creator>",
            escape_clean_xml(author)?
        );
    }
    xml.push_str("</cp:coreProperties>");
    Ok(xml)
}

pub(super) fn build_ooxml_content_types(
    media_exts: &BTreeMap<String, &'static str>,
    has_footnotes: bool,
    has_core: bool,
) -> String {
    let mut xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/>"#
    );
    for (ext, mime) in media_exts {
        let _ = write!(xml, r#"<Default Extension="{ext}" ContentType="{mime}"/>"#);
    }
    let _ = write!(
        xml,
        r#"<Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/><Override PartName="/word/numbering.xml" ContentType="{CONTENT_TYPE_NUMBERING}"/>"#
    );
    if has_footnotes {
        let _ = write!(
            xml,
            r#"<Override PartName="/word/footnotes.xml" ContentType="{CONTENT_TYPE_FOOTNOTES}"/>"#
        );
    }
    if has_core {
        let _ = write!(
            xml,
            r#"<Override PartName="/docProps/core.xml" ContentType="{CONTENT_TYPE_CORE_PROPERTIES}"/>"#
        );
    }
    xml.push_str("</Types>");
    xml
}

pub(super) fn build_ooxml_root_rels(has_core: bool) -> String {
    let mut xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/>"#
    );
    if has_core {
        let _ = write!(
            xml,
            r#"<Relationship Id="rId2" Type="{REL_TYPE_CORE_PROPERTIES}" Target="docProps/core.xml"/>"#
        );
    }
    xml.push_str("</Relationships>");
    xml
}

pub(super) fn build_ooxml_doc_rels(
    dynamic: &[(String, &'static str, String, bool)],
    has_footnotes: bool,
) -> Result<String, IoError> {
    let mut xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="rId2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/><Relationship Id="rId3" Type="{REL_TYPE_NUMBERING}" Target="numbering.xml"/>"#
    );
    if has_footnotes {
        let _ = write!(
            xml,
            r#"<Relationship Id="rId4" Type="{REL_TYPE_FOOTNOTES}" Target="footnotes.xml"/>"#
        );
    }
    for (id, rel_type, target, external) in dynamic {
        let esc_t = escape_clean_xml_attr(target)?;
        let mode = if *external {
            r#" TargetMode="External""#
        } else {
            ""
        };
        let _ = write!(
            xml,
            r#"<Relationship Id="{id}" Type="{rel_type}" Target="{esc_t}"{mode}/>"#
        );
    }
    xml.push_str("</Relationships>");
    Ok(xml)
}

pub(crate) fn export_package_to_html_bundle(
    pkg: &OoxmlPackage,
    split_chapters: bool,
    cancel: &CancellationToken,
    warnings: &mut WarningCollector,
) -> Result<HtmlExportBundle, IoError> {
    let meta = PackageMetadata::from_package(pkg);
    let mut ctx = HtmlExportCtx::new(pkg, split_chapters, cancel, warnings);
    if let Some(body) = find_wml_child(&pkg.main_part().root, "body") {
        let mut list_sequence = Vec::new();
        collect_body_list_sequence(
            &body.children,
            0,
            &ctx.styles,
            ctx.default_para_id.as_deref(),
            &mut list_sequence,
        );
        ctx.list_sequence = list_sequence;
        let mut out = String::new();
        emit_html_blocks(&body.children, 0, &mut ctx, &mut out)?;
        ctx.current_body.push_str(&out);
    }
    ctx.finish_chapters();

    Ok(HtmlExportBundle {
        title: meta.title,
        author: meta.author,
        lang: detect_package_lang(pkg),
        chapters: ctx.chapters,
        images: ctx.images,
    })
}

pub(super) fn detect_package_lang(pkg: &OoxmlPackage) -> Option<String> {
    let body = find_wml_child(&pkg.main_part().root, "body")?;
    for node in &body.children {
        if let Some(p) = node.as_element()
            && p.is_wml("p")
            && let Some(r) = find_wml_child(p, "r")
            && let Some(r_pr) = find_wml_child(r, "rPr")
            && let Some(lang) = find_wml_child(r_pr, "lang").and_then(|l| l.wml_attr("val"))
        {
            return Some(lang.trim().to_owned());
        }
    }
    None
}

pub(super) fn render_standalone_html5(bundle: &HtmlExportBundle) -> Result<String, IoError> {
    let lang = bundle.lang.as_deref().unwrap_or("en");
    let title = bundle.title.as_deref().unwrap_or("");
    let esc_lang = escape_clean_xml_attr(lang)?;
    let esc_title = escape_clean_xml(title)?;
    let mut out = format!(
        "<!DOCTYPE html>\n<html lang=\"{esc_lang}\">\n<head>\n<meta charset=\"utf-8\"/>\n<title>{esc_title}</title>\n"
    );
    if let Some(author) = bundle.author.as_deref().filter(|s| !s.is_empty()) {
        let _ = writeln!(
            out,
            "<meta name=\"author\" content=\"{}\"/>",
            escape_clean_xml_attr(author)?
        );
    }
    let _ = writeln!(
        out,
        "<style>{}</style>\n</head>\n<body>",
        shared_css_rules()
    );
    for ch in &bundle.chapters {
        out.push_str(&ch.body_xhtml);
        out.push_str(&ch.footnotes_xhtml);
    }
    out.push_str("</body>\n</html>\n");
    Ok(out)
}

pub(crate) fn shared_css_rules() -> &'static str {
    "body{font-family:system-ui,-apple-system,sans-serif;line-height:1.5;max-width:52rem;margin:2rem auto;padding:0 1rem;color:#111}h1,h2,h3,h4,h5,h6{margin:1.2em 0 .4em;line-height:1.25}p{margin:.5em 0}pre{background:#f3f4f6;padding:.75rem;border-radius:4px;overflow-x:auto}code{font-family:Consolas,monospace;background:#f3f4f6;padding:.1em .25em}table{border-collapse:collapse;width:100%;margin:.75rem 0}th,td{border:1px solid #d0d0d0;padding:.4rem .6rem;vertical-align:top}th{background:#f2f2f2;font-weight:bold}img{max-width:100%;height:auto}hr.page-break{border:0;border-top:1px dashed #ccc;margin:1.5rem 0}.footnotes{margin-top:2rem;font-size:.9em}"
}

pub(super) fn emit_html_blocks(
    children: &[OoxmlNode],
    depth: usize,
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
        if is_deleted_elem(elem) || elem.is_wml("sectPr") {
            continue;
        }
        if elem.kind == NodeKind::Paragraph || elem.is_wml("p") {
            emit_html_paragraph(elem, ctx, out)?;
        } else if elem.kind == NodeKind::Table || elem.is_wml("tbl") {
            flush_finished_lists(ctx, None, out);
            emit_html_table(elem, depth + 1, ctx, out)?;
        } else if elem.kind == NodeKind::ContentControl || elem.is_wml("sdt") {
            if let Some(content) = elem
                .children
                .iter()
                .filter_map(OoxmlNode::as_element)
                .find(|c| c.kind == NodeKind::ContentControlContent || c.is_wml("sdtContent"))
            {
                emit_html_blocks(&content.children, depth + 1, ctx, out)?;
            }
        } else if is_inserted_wrapper(elem) {
            emit_html_blocks(&elem.children, depth + 1, ctx, out)?;
        }
    }
    Ok(())
}

pub(super) fn emit_html_paragraph(
    para: &OoxmlElement,
    ctx: &mut HtmlExportCtx<'_>,
    out: &mut String,
) -> Result<(), IoError> {
    let p_pr = find_wml_child(para, "pPr");
    let style_id = p_pr
        .and_then(|p| find_wml_child(p, "pStyle"))
        .and_then(|s| s.wml_attr("val"))
        .map(str::to_owned)
        .or_else(|| ctx.default_para_id.clone());
    let chain = style_id
        .as_deref()
        .map(|id| ctx.resolve_style_chain(id))
        .unwrap_or_default();

    let outline_lvl = resolve_outline_lvl(p_pr, &chain);
    let has_page_break = p_pr.is_some_and(|p| find_wml_child(p, "pageBreakBefore").is_some())
        || para_contains_page_break(para);
    if !ctx.in_table_cell && (outline_lvl == Some(0) || has_page_break) {
        ctx.current_body.push_str(out);
        out.clear();
        ctx.start_new_chapter_if_needed();
    }

    let mut base_run = HtmlRunStyle::default();
    for def in chain.iter().rev() {
        apply_props_to_run_style(&def.r_pr, ctx, &mut base_run);
    }
    let is_code_block = style_id
        .as_deref()
        .is_some_and(|s| s.eq_ignore_ascii_case("CodeBlock"));
    let list_item = resolve_num_pr(p_pr, &chain);
    strip_block_implied_run_style(&mut base_run, outline_lvl, is_code_block);

    let mut inline_buf = String::new();
    emit_html_inlines(
        &para.children,
        0,
        ctx.pkg.main_part_id(),
        &base_run,
        ctx,
        &mut inline_buf,
    )?;

    if let Some((num_id, ilvl)) = list_item {
        if !ctx.in_table_cell {
            ctx.list_cursor = ctx.list_cursor.saturating_add(1);
        }
        let css = build_para_inline_css(p_pr, 0);
        let style_attr = format_style_attr(&css);
        let li_body = if let Some(lvl) = outline_lvl {
            record_and_format_heading(para, lvl, &inline_buf, "", ctx)
        } else if is_code_block {
            format!("<pre><code>{inline_buf}</code></pre>")
        } else {
            inline_buf
        };
        emit_html_list_item(&num_id, ilvl, &style_attr, &li_body, ctx, out);
        return Ok(());
    }

    let is_hr = p_pr.is_some_and(has_bottom_p_bdr) && inline_buf.is_empty();
    let max_keep_depth = (!is_hr).then(|| {
        let left = para_left_indent_twips(p_pr).unwrap_or(0);
        usize::try_from((left / 720).max(0)).unwrap_or(0)
    });
    flush_finished_lists(ctx, max_keep_depth, out);
    let keep_in_li = !ctx.list_stack.is_empty() && ctx.list_stack.last().is_some_and(|t| t.li_open);
    let list_offset_twips = if keep_in_li && !is_hr {
        i32::try_from(ctx.list_stack.len()).unwrap_or(8) * 720
    } else {
        0
    };

    let css = build_para_inline_css(p_pr, list_offset_twips);
    let style_attr = format_style_attr(&css);

    if is_hr {
        let _ = writeln!(out, "<hr{style_attr}/>");
        return Ok(());
    }
    if !ctx.split_chapters && has_page_break && inline_buf.is_empty() {
        out.push_str("<hr class=\"page-break\"/>\n");
        return Ok(());
    }
    if !ctx.split_chapters && p_pr.is_some_and(|p| find_wml_child(p, "pageBreakBefore").is_some()) {
        out.push_str("<hr class=\"page-break\"/>\n");
    }

    if let Some(lvl) = outline_lvl {
        let h_html = record_and_format_heading(para, lvl, &inline_buf, &style_attr, ctx);
        let _ = writeln!(out, "{h_html}");
    } else if is_code_block {
        let _ = writeln!(out, "<pre{style_attr}><code>{inline_buf}</code></pre>");
    } else {
        let _ = writeln!(out, "<p{style_attr}>{inline_buf}</p>");
    }
    Ok(())
}

pub(super) fn format_style_attr(css: &str) -> String {
    if css.is_empty() {
        String::new()
    } else {
        format!(" style=\"{css}\"")
    }
}

pub(super) fn record_and_format_heading(
    para: &OoxmlElement,
    lvl: u8,
    inline_buf: &str,
    style_attr: &str,
    ctx: &mut HtmlExportCtx<'_>,
) -> String {
    let h_num = (lvl + 1).min(6);
    let hid = format!("h-{}", ctx.next_heading_seq);
    ctx.next_heading_seq = ctx.next_heading_seq.saturating_add(1);
    let plain = extract_plain_para_text(para);
    if ctx.current_title.is_none() && h_num == 1 && !plain.trim().is_empty() {
        ctx.current_title = Some(plain.trim().to_owned());
    }
    ctx.current_headings.push(HtmlHeadingEntry {
        id: hid.clone(),
        text: plain.trim().to_owned(),
    });
    format!("<h{h_num} id=\"{hid}\"{style_attr}>{inline_buf}</h{h_num}>")
}
