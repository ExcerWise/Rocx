use super::*;

pub(super) fn write_sect_layout_children(
    out: &mut String,
    layout: &OdtPageLayout,
    page_num_start: Option<u32>,
    title_pg: bool,
    line_numbering: Option<OdtLineNumbering>,
) -> Result<(), IoError> {
    let (raw_w, raw_h) = if layout.landscape && layout.height_twips > layout.width_twips {
        (layout.height_twips, layout.width_twips)
    } else {
        (layout.width_twips, layout.height_twips)
    };
    let orient_attr = if layout.landscape {
        r#" w:orient="landscape""#
    } else {
        ""
    };
    let _ = write!(
        out,
        r#"<w:pgSz w:w="{}" w:h="{}"{orient_attr}/>"#,
        raw_w.max(1440),
        raw_h.max(1440)
    );
    let _ = write!(
        out,
        r#"<w:pgMar w:top="{}" w:right="{}" w:bottom="{}" w:left="{}" w:header="{}" w:footer="{}" w:gutter="0"/>"#,
        layout.margin_top_twips.max(0),
        layout.margin_right_twips.max(0),
        layout.margin_bottom_twips.max(0),
        layout.margin_left_twips.max(0),
        layout.header_dist_twips.max(0),
        layout.footer_dist_twips.max(0)
    );

    write_pg_borders_xml(out, &layout.borders)?;
    write_line_numbering_xml(out, line_numbering);

    let effective_start = page_num_start.or(layout.first_page_number);
    if layout.page_num_fmt.is_some() || effective_start.is_some() {
        out.push_str("<w:pgNumType");
        if let Some(fmt) = layout.page_num_fmt {
            let _ = write!(out, r#" w:fmt="{fmt}""#);
        }
        if let Some(st) = effective_start {
            let _ = write!(out, r#" w:start="{}""#, st.max(1));
        }
        out.push_str("/>");
    }

    if layout.col_count > 1 {
        let sep_attr = if layout.col_sep { r#" w:sep="1""# } else { "" };
        let _ = write!(
            out,
            r#"<w:cols w:num="{}" w:space="{}"{sep_attr}/>"#,
            layout.col_count,
            layout.col_space_twips.max(0)
        );
    }
    if title_pg {
        out.push_str("<w:titlePg/>");
    }
    if layout.bidi_rtl {
        out.push_str("<w:bidi/>");
    }
    Ok(())
}

pub(super) fn write_line_numbering_xml(out: &mut String, line_numbering: Option<OdtLineNumbering>) {
    let Some(ln) = line_numbering else {
        return;
    };
    let count_by = ln.count_by.clamp(
        LineNumberingSpec::MIN_COUNT_BY,
        LineNumberingSpec::MAX_COUNT_BY,
    );
    let restart = if ln.restart_on_page {
        "newPage"
    } else {
        "continuous"
    };
    let _ = write!(out, r#"<w:lnNumType w:countBy="{count_by}" w:start="1""#);
    if let Some(dist) = ln.distance_twips {
        let clamped = dist.clamp(0, LineNumberingSpec::MAX_DISTANCE_TWIPS);
        let _ = write!(out, r#" w:distance="{clamped}""#);
    }
    let _ = write!(out, r#" w:restart="{restart}"/>"#);
}

// ============================================================================
// Comments, Settings, and Final OPC ZIP Assembly
// ============================================================================

pub(super) fn build_comments_parts(
    ctx: &mut OdtImportContext<'_>,
) -> Result<Option<(String, String)>, IoError> {
    if ctx.comments.entries.is_empty() {
        return Ok(None);
    }
    let entries = ctx.comments.entries.clone();
    let mut comments_xml = String::with_capacity(1024);
    let _ = write!(
        comments_xml,
        r#"{XML_HEADER}<w:comments xmlns:w="{WML_NS}" xmlns:w14="{W14_NS}" xmlns:r="{RELS_NS}" xmlns:wp="{WP_NS}" xmlns:a="{DRAWINGML_NS}" xmlns:pic="{PIC_NS}">"#
    );

    let mut ext_xml = String::with_capacity(512);
    let _ = write!(
        ext_xml,
        r#"{XML_HEADER}<w15:commentsEx xmlns:w15="{W15_NS}">"#
    );

    for entry in &entries {
        let esc_author = escape_xml_attr(&entry.author).map_err(map_store_error)?;
        let _ = write!(
            comments_xml,
            r#"<w:comment w:id="{}" w:author="{esc_author}""#,
            entry.cid
        );
        if let Some(date) = &entry.date {
            let esc_date = escape_xml_attr(date).map_err(map_store_error)?;
            let _ = write!(comments_xml, r#" w:date="{esc_date}""#);
        }
        if let Some(initials) = &entry.initials {
            let esc_init = escape_xml_attr(initials).map_err(map_store_error)?;
            let _ = write!(comments_xml, r#" w:initials="{esc_init}""#);
        }
        comments_xml.push('>');

        let body_blocks = render_comment_paragraphs(ctx, &entry.paragraphs, &entry.para_id)?;
        comments_xml.push_str(&body_blocks);
        comments_xml.push_str("</w:comment>");

        let done_val = if entry.done { "1" } else { "0" };
        let _ = write!(ext_xml, r#"<w15:commentEx w15:paraId="{}""#, entry.para_id);
        if let Some(ppid) = &entry.parent_para_id {
            let _ = write!(ext_xml, r#" w15:paraIdParent="{ppid}""#);
        }
        let _ = write!(ext_xml, r#" w15:done="{done_val}"/>"#);
    }

    comments_xml.push_str("</w:comments>");
    ext_xml.push_str("</w15:commentsEx>");
    Ok(Some((comments_xml, ext_xml)))
}

pub(super) fn render_comment_paragraphs(
    ctx: &mut OdtImportContext<'_>,
    paragraphs: &[RawXmlElement],
    para_id: &str,
) -> Result<String, IoError> {
    let mut rendered = Vec::new();
    let mut state = StoryStreamState::default();
    for el in paragraphs {
        let mut buf = String::new();
        emit_block_children_or_self(ctx, &mut buf, &mut state, el)?;
        if !buf.is_empty() {
            rendered.push(buf);
        }
    }
    if rendered.is_empty() {
        return Ok(format!(r#"<w:p w14:paraId="{para_id}"/>"#));
    }
    let mut joined = rendered.concat();
    if let Some(last_p) = joined.rfind("<w:p>") {
        joined.replace_range(
            last_p..last_p + 5,
            &format!(r#"<w:p w14:paraId="{para_id}">"#),
        );
    } else if let Some(last_p) = joined.rfind("<w:p/>") {
        joined.replace_range(
            last_p..last_p + 6,
            &format!(r#"<w:p w14:paraId="{para_id}"/>"#),
        );
    } else {
        let _ = write!(joined, r#"<w:p w14:paraId="{para_id}"/>"#);
    }
    Ok(joined)
}

pub(super) fn emit_block_children_or_self(
    ctx: &mut OdtImportContext<'_>,
    out: &mut String,
    state: &mut StoryStreamState,
    el: &RawXmlElement,
) -> Result<(), IoError> {
    match (el.namespace.as_str(), el.local_name.as_ref()) {
        (ODF_TEXT_NS, "p" | "h") => emit_paragraph(ctx, out, state, el, StoryKind::Comment, None),
        (ODF_TEXT_NS, "list") => emit_list_block(ctx, out, state, el, StoryKind::Comment, None, 0),
        _ => Ok(()),
    }
}

pub(super) fn build_settings_xml(ctx: &OdtImportContext<'_>, catalog: &OdtStyleCatalog) -> String {
    let mut xml = String::with_capacity(512);
    let _ = write!(xml, r#"{XML_HEADER}<w:settings xmlns:w="{WML_NS}">"#);
    if catalog.page_background_color().is_some() {
        xml.push_str("<w:displayBackgroundShape/>");
    }
    if ctx.track_revisions {
        xml.push_str("<w:trackRevisions/>");
    }
    if let Some(tab_twips) = catalog.default_tab_stop_twips() {
        let _ = write!(xml, r#"<w:defaultTabStop w:val="{}"/>"#, tab_twips.max(0));
    }
    let hs = catalog.hyphenation_settings();
    write_hyphenation_settings_xml(&mut xml, hs);
    if ctx.sections.needs_even_and_odd_headers {
        xml.push_str("<w:evenAndOddHeaders/>");
    }
    if let Some(fn_cfg) = catalog.footnote_config() {
        write_note_pr_xml(&mut xml, "w:footnotePr", fn_cfg);
    }
    if let Some(en_cfg) = catalog.endnote_config() {
        write_note_pr_xml(&mut xml, "w:endnotePr", en_cfg);
    }
    write_hyphenation_compat_xml(&mut xml, hs);
    xml.push_str("</w:settings>");
    xml
}

pub(super) fn write_hyphenation_settings_xml(out: &mut String, hs: HyphenationSettings) {
    if hs.auto_hyphenation {
        out.push_str("<w:autoHyphenation/>");
    }
    if hs.consecutive_hyphen_limit > 0 {
        let _ = write!(
            out,
            r#"<w:consecutiveHyphenLimit w:val="{}"/>"#,
            hs.consecutive_hyphen_limit
                .min(HyphenationSettings::MAX_CONSECUTIVE_LIMIT)
        );
    }
}

pub(super) fn write_hyphenation_compat_xml(out: &mut String, hs: HyphenationSettings) {
    let def = HyphenationSettings::default();
    let mut compat = String::new();
    if hs.min_word_length != def.min_word_length {
        let _ = write!(
            compat,
            r#"<w:compatSetting w:name="rocxHyphenationMinWordLength" w:uri="{ROCX_EXT_NS}" w:val="{}"/>"#,
            hs.min_word_length
        );
    }
    if hs.min_leading_chars != def.min_leading_chars {
        let _ = write!(
            compat,
            r#"<w:compatSetting w:name="rocxHyphenationMinLeadingChars" w:uri="{ROCX_EXT_NS}" w:val="{}"/>"#,
            hs.min_leading_chars
        );
    }
    if hs.min_trailing_chars != def.min_trailing_chars {
        let _ = write!(
            compat,
            r#"<w:compatSetting w:name="rocxHyphenationMinTrailingChars" w:uri="{ROCX_EXT_NS}" w:val="{}"/>"#,
            hs.min_trailing_chars
        );
    }
    if !compat.is_empty() {
        let _ = write!(out, "<w:compat>{compat}</w:compat>");
    }
}

pub(super) fn write_note_pr_xml(out: &mut String, tag: &str, cfg: &OdtNoteConfig) {
    let mut inner = String::new();
    if let Some(pos) = cfg.position {
        let _ = write!(inner, r#"<w:pos w:val="{pos}"/>"#);
    }
    if let Some(fmt) = cfg.num_fmt {
        let _ = write!(inner, r#"<w:numFmt w:val="{fmt}"/>"#);
    }
    if let Some(st) = cfg.start_at {
        let _ = write!(inner, r#"<w:numStart w:val="{st}"/>"#);
    }
    if let Some(rst) = cfg.restart {
        let _ = write!(inner, r#"<w:numRestart w:val="{rst}"/>"#);
    }
    if !inner.is_empty() {
        let _ = write!(out, "<{tag}>{inner}</{tag}>");
    }
}

pub(super) fn wrap_document_xml(
    body_xml: &str,
    page_bg_hex: Option<&str>,
) -> Result<String, IoError> {
    let mut bg_xml = String::new();
    if let Some(hex) = page_bg_hex {
        let esc = escape_xml_attr(hex).map_err(map_store_error)?;
        let _ = write!(bg_xml, r#"<w:background w:color="{esc}"/>"#);
    }
    Ok(format!(
        r#"{XML_HEADER}<w:document xmlns:w="{WML_NS}" xmlns:r="{RELS_NS}" xmlns:wp="{WP_NS}" xmlns:a="{DRAWINGML_NS}" xmlns:pic="{PIC_NS}" xmlns:w14="{W14_NS}" xmlns:w15="{W15_NS}">{bg_xml}<w:body>{body_xml}</w:body></w:document>"#
    ))
}

pub(super) fn assemble_opc_zip(
    ctx: &mut OdtImportContext<'_>,
    static_parts: OpcStaticParts<'_>,
) -> Result<Vec<u8>, IoError> {
    let mut parts: BTreeMap<String, Vec<u8>> = BTreeMap::new();
    let mut overrides: Vec<(&str, &str)> = vec![
        ("/word/document.xml", CONTENT_TYPE_DOCUMENT_MAIN),
        ("/word/styles.xml", CONTENT_TYPE_STYLES),
        ("/word/settings.xml", CONTENT_TYPE_SETTINGS),
        ("/word/numbering.xml", CONTENT_TYPE_NUMBERING),
    ];
    let mut dyn_overrides: Vec<(String, &'static str)> = Vec::new();

    ctx.doc_rels
        .alloc_rel(REL_TYPE_STYLES, "styles.xml".to_owned(), false);
    ctx.doc_rels
        .alloc_rel(REL_TYPE_SETTINGS, "settings.xml".to_owned(), false);
    ctx.doc_rels
        .alloc_rel(REL_TYPE_NUMBERING, "numbering.xml".to_owned(), false);

    let mut root_rels = PartRelAlloc::default();
    root_rels.alloc_rel(
        REL_TYPE_OFFICE_DOCUMENT,
        "word/document.xml".to_owned(),
        false,
    );
    if let Some(core) = static_parts.core_xml {
        parts.insert("docProps/core.xml".to_owned(), core.as_bytes().to_vec());
        overrides.push(("/docProps/core.xml", CONTENT_TYPE_CORE_PROPERTIES));
        root_rels.alloc_rel(
            REL_TYPE_CORE_PROPERTIES,
            "docProps/core.xml".to_owned(),
            false,
        );
    }
    if let Some(custom) = static_parts.custom_xml {
        parts.insert("docProps/custom.xml".to_owned(), custom.as_bytes().to_vec());
        overrides.push((
            "/docProps/custom.xml",
            rocx_store::CONTENT_TYPE_CUSTOM_PROPERTIES,
        ));
        root_rels.alloc_rel(
            rocx_store::REL_TYPE_CUSTOM_PROPERTIES,
            "docProps/custom.xml".to_owned(),
            false,
        );
    }

    append_auxiliary_opc_parts(
        ctx,
        static_parts.comments_parts,
        &mut parts,
        &mut overrides,
        &mut dyn_overrides,
    )?;

    parts.insert("_rels/.rels".to_owned(), root_rels.to_xml()?.into_bytes());
    parts.insert(
        "word/document.xml".to_owned(),
        static_parts.doc_xml.as_bytes().to_vec(),
    );
    parts.insert(
        "word/styles.xml".to_owned(),
        static_parts.styles_xml.as_bytes().to_vec(),
    );
    parts.insert(
        "word/settings.xml".to_owned(),
        static_parts.settings_xml.as_bytes().to_vec(),
    );
    parts.insert(
        "word/numbering.xml".to_owned(),
        static_parts.numbering_xml.as_bytes().to_vec(),
    );
    parts.insert(
        "word/_rels/document.xml.rels".to_owned(),
        ctx.doc_rels.to_xml()?.into_bytes(),
    );

    let ct_xml = build_content_types_xml(&ctx.media.used_exts, &overrides, &dyn_overrides);
    parts.insert("[Content_Types].xml".to_owned(), ct_xml.into_bytes());

    let entries: Vec<(String, &[u8])> = parts
        .iter()
        .map(|(k, v)| (k.clone(), v.as_slice()))
        .collect();
    write_zip_deterministic(&entries).map_err(map_store_error)
}

pub(super) fn append_auxiliary_opc_parts(
    ctx: &mut OdtImportContext<'_>,
    comments_parts: Option<&(String, String)>,
    parts: &mut BTreeMap<String, Vec<u8>>,
    overrides: &mut Vec<(&str, &str)>,
    dyn_overrides: &mut Vec<(String, &'static str)>,
) -> Result<(), IoError> {
    if !ctx.footnotes.is_empty() {
        let fn_xml = build_notes_part_xml(&ctx.footnotes, false);
        parts.insert("word/footnotes.xml".to_owned(), fn_xml.into_bytes());
        overrides.push(("/word/footnotes.xml", CONTENT_TYPE_FOOTNOTES));
        ctx.doc_rels
            .alloc_rel(REL_TYPE_FOOTNOTES, "footnotes.xml".to_owned(), false);
    }
    if !ctx.endnotes.is_empty() {
        let en_xml = build_notes_part_xml(&ctx.endnotes, true);
        parts.insert("word/endnotes.xml".to_owned(), en_xml.into_bytes());
        overrides.push(("/word/endnotes.xml", CONTENT_TYPE_ENDNOTES));
        ctx.doc_rels
            .alloc_rel(REL_TYPE_ENDNOTES, "endnotes.xml".to_owned(), false);
    }
    if let Some((comments_xml, comments_ex_xml)) = comments_parts {
        parts.insert(
            "word/comments.xml".to_owned(),
            comments_xml.as_bytes().to_vec(),
        );
        parts.insert(
            "word/commentsExtended.xml".to_owned(),
            comments_ex_xml.as_bytes().to_vec(),
        );
        overrides.push(("/word/comments.xml", CONTENT_TYPE_COMMENTS));
        overrides.push(("/word/commentsExtended.xml", CONTENT_TYPE_COMMENTS_EXTENDED));
        ctx.doc_rels
            .alloc_rel(REL_TYPE_COMMENTS, "comments.xml".to_owned(), false);
        ctx.doc_rels.alloc_rel(
            REL_TYPE_COMMENTS_EXTENDED,
            "commentsExtended.xml".to_owned(),
            false,
        );
    }

    for (path, xml) in &ctx.sections.header_parts {
        parts.insert(path.clone(), xml.as_bytes().to_vec());
        dyn_overrides.push((format!("/{path}"), CONTENT_TYPE_HEADER));
    }
    for (path, xml) in &ctx.sections.footer_parts {
        parts.insert(path.clone(), xml.as_bytes().to_vec());
        dyn_overrides.push((format!("/{path}"), CONTENT_TYPE_FOOTER));
    }
    for (path, alloc) in &ctx.sections.part_rels {
        parts.insert(path.clone(), alloc.to_xml()?.into_bytes());
    }
    for (path, bytes) in &ctx.media.files {
        parts.insert(path.clone(), bytes.clone());
    }
    for (rels_path, alloc) in [
        ("word/_rels/footnotes.xml.rels", &ctx.footnote_rels),
        ("word/_rels/endnotes.xml.rels", &ctx.endnote_rels),
        ("word/_rels/comments.xml.rels", &ctx.comment_rels),
    ] {
        if !alloc.is_empty() {
            parts.insert(rels_path.to_owned(), alloc.to_xml()?.into_bytes());
        }
    }
    Ok(())
}

pub(super) fn build_content_types_xml(
    media_exts: &BTreeSet<(&'static str, &'static str)>,
    overrides: &[(&str, &str)],
    dyn_overrides: &[(String, &'static str)],
) -> String {
    let mut xml = String::with_capacity(1024);
    let _ = write!(
        xml,
        r#"{XML_HEADER}<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="{CONTENT_TYPE_XML}"/>"#
    );
    for (ext, mime) in media_exts {
        let _ = write!(xml, r#"<Default Extension="{ext}" ContentType="{mime}"/>"#);
    }
    for (part, ct) in overrides {
        let _ = write!(xml, r#"<Override PartName="{part}" ContentType="{ct}"/>"#);
    }
    for (part, ct) in dyn_overrides {
        let _ = write!(xml, r#"<Override PartName="{part}" ContentType="{ct}"/>"#);
    }
    xml.push_str("</Types>");
    xml
}

pub(super) fn element_children(elem: &RawXmlElement) -> impl Iterator<Item = &RawXmlElement> {
    elem.children.iter().filter_map(|n| match n {
        RawXmlNode::Element(ce) => Some(ce),
        RawXmlNode::Text(_) => None,
    })
}

pub(super) fn odf_attr<'a>(elem: &'a RawXmlElement, ns: &str, local: &str) -> Option<&'a str> {
    elem.attributes
        .iter()
        .find(|a| a.local_name.as_ref() == local && a.namespace.as_str() == ns)
        .map(|a| a.value.as_ref())
}
