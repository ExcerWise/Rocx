use super::*;

/// Decodes UTF-8 Markdown `bytes` into a validated canonical [`ImportResult`].
///
/// # Errors
///
/// Returns [`IoError::Cancelled`] on cancellation, [`IoError::LimitExceeded`] when any
/// resource budget is exceeded, [`IoError::Markdown`] on invalid UTF-8, or [`IoError::Store`]
/// if package validation fails.
pub fn import_markdown_to_package(
    bytes: &[u8],
    opts: &ImportOptions,
) -> Result<ImportResult, IoError> {
    opts.cancel.check()?;
    let text = preflight_markdown_input(bytes, &opts.limits)?;

    let md_options = Options::ENABLE_TABLES
        | Options::ENABLE_STRIKETHROUGH
        | Options::ENABLE_TASKLISTS
        | Options::ENABLE_FOOTNOTES;

    let mut state = MdBuildState::new(opts);
    for event in Parser::new_ext(text, md_options) {
        opts.cancel.check()?;
        state.handle_event(event)?;
    }

    state.finalize()?;
    opts.cancel.check()?;

    let zip_bytes = state.build_zip_bytes()?;
    opts.cancel.check()?;

    let (package, pkg_warnings) = match OoxmlPackage::from_bytes(&zip_bytes, &opts.limits) {
        Ok(ok) => ok,
        Err(StoreError::Contract(EngineError::ResourceLimitExceeded(msg))) => {
            return Err(IoError::LimitExceeded(msg));
        }
        Err(err) => return Err(IoError::Store(err)),
    };

    for warning in pkg_warnings {
        state.warnings.push(warning);
    }
    opts.cancel.check()?;

    Ok(ImportResult {
        package,
        format: FormatId::Markdown,
        warnings: state.warnings.into_warnings(),
        lossy_source: true,
    })
}

pub(super) fn preflight_markdown_input<'a>(
    bytes: &'a [u8],
    limits: &ResourceLimits,
) -> Result<&'a str, IoError> {
    if bytes.len() > MAX_MARKDOWN_BYTES {
        return Err(IoError::LimitExceeded(format!(
            "markdown input size {} bytes exceeds MAX_MARKDOWN_BYTES {MAX_MARKDOWN_BYTES}",
            bytes.len()
        )));
    }

    let text = std::str::from_utf8(bytes)
        .map_err(|err| IoError::Markdown(format!("invalid UTF-8 Markdown input: {err}")))?;

    let char_count = text.chars().count();
    if char_count > limits.max_text_chars {
        return Err(IoError::LimitExceeded(format!(
            "markdown text length {char_count} chars exceeds max_text_chars {}",
            limits.max_text_chars
        )));
    }

    Ok(text)
}

pub(super) fn append_to_paragraph_target(
    para: &mut ActiveParagraph,
    xml: &str,
) -> Result<(), IoError> {
    if let Some(Some(link)) = para.link_stack.iter_mut().rev().find(|l| l.is_some()) {
        link.runs.push_xml(xml)
    } else {
        para.runs.push_xml(xml)
    }
}

pub(super) fn append_text_to_paragraph_target(
    para: &mut ActiveParagraph,
    style: RunStyleKey,
    text: &str,
) -> Result<(), IoError> {
    if let Some(Some(link)) = para.link_stack.iter_mut().rev().find(|l| l.is_some()) {
        link.runs.push_text(style, text)
    } else {
        para.runs.push_text(style, text)
    }
}

pub(super) fn heading_level_num(level: HeadingLevel) -> u8 {
    match level {
        HeadingLevel::H1 => 1,
        HeadingLevel::H2 => 2,
        HeadingLevel::H3 => 3,
        HeadingLevel::H4 => 4,
        HeadingLevel::H5 => 5,
        HeadingLevel::H6 => 6,
    }
}

pub(super) fn sanitize_xml_10_text(raw: &str) -> (Cow<'_, str>, bool) {
    if is_valid_xml_text(raw) {
        return (Cow::Borrowed(raw), false);
    }
    let cleaned: String = raw
        .chars()
        .map(|c| {
            if matches!(
                c as u32,
                0x09 | 0x0A | 0x0D | 0x20..=0xD7FF | 0xE000..=0xFFFD | 0x10000..=0x10FFFF
            ) {
                c
            } else {
                '\u{FFFD}'
            }
        })
        .collect();
    (Cow::Owned(cleaned), true)
}

pub(super) fn needs_xml_space_preserve(text: &str) -> bool {
    let bytes = text.as_bytes();
    matches!(bytes.first(), Some(b' ' | b'\t' | b'\r' | b'\n'))
        || matches!(bytes.last(), Some(b' ' | b'\t' | b'\r' | b'\n'))
        || bytes.contains(&b'\t')
}

pub(super) fn build_run_properties_xml(style: RunStyleKey) -> String {
    let mut inner = String::new();
    if style.in_link {
        inner.push_str(r#"<w:rStyle w:val="Hyperlink"/>"#);
    }
    if style.is_code {
        inner.push_str(
            r#"<w:rFonts w:ascii="Courier New" w:eastAsia="Courier New" w:hAnsi="Courier New" w:cs="Courier New"/>"#,
        );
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
    if style.is_code {
        inner.push_str(r#"<w:shd w:val="clear" w:color="auto" w:fill="F2F2F2"/>"#);
    }
    if inner.is_empty() {
        String::new()
    } else {
        format!("<w:rPr>{inner}</w:rPr>")
    }
}

pub(super) fn build_paragraph_xml(para: &ActiveParagraph) -> String {
    let mut ppr = String::new();
    if let Some(level) = para.heading_level {
        let _ = write!(ppr, r#"<w:pStyle w:val="Heading{level}"/>"#);
    } else if para.blockquote_depth > 0 {
        ppr.push_str(r#"<w:pStyle w:val="Quote"/>"#);
    }

    if let Some((num_id, ilvl)) = para.num_pr {
        let _ = write!(
            ppr,
            r#"<w:numPr><w:ilvl w:val="{ilvl}"/><w:numId w:val="{num_id}"/></w:numPr>"#
        );
    }

    if para.heading_level.is_some() && para.blockquote_depth > 0 {
        ppr.push_str(
            r#"<w:pBdr><w:left w:val="single" w:sz="18" w:space="8" w:color="CCCCCC"/></w:pBdr>"#,
        );
    }

    if let Some(level) = para.list_indent_level {
        let left = u32::from(level).saturating_add(1).saturating_mul(720);
        let _ = write!(ppr, r#"<w:ind w:left="{left}"/>"#);
    } else if para.blockquote_depth > 1
        || (para.heading_level.is_some() && para.blockquote_depth > 0)
    {
        let left = para.blockquote_depth.saturating_mul(360);
        let _ = write!(ppr, r#"<w:ind w:left="{left}"/>"#);
    }

    if let Some(align) = para.table_align
        && let Some(jc_val) = alignment_wml_str(align)
    {
        let _ = write!(ppr, r#"<w:jc w:val="{jc_val}"/>"#);
    }

    let ppr_xml = if ppr.is_empty() {
        String::new()
    } else {
        format!("<w:pPr>{ppr}</w:pPr>")
    };

    let prefix = if para.prepend_footnote_ref {
        if para.runs.is_empty() {
            r#"<w:r><w:rPr><w:vertAlign w:val="superscript"/></w:rPr><w:footnoteRef/></w:r>"#
        } else {
            r#"<w:r><w:rPr><w:vertAlign w:val="superscript"/></w:rPr><w:footnoteRef/></w:r><w:r><w:t xml:space="preserve"> </w:t></w:r>"#
        }
    } else {
        ""
    };

    format!("<w:p>{ppr_xml}{prefix}{}</w:p>", para.runs.runs_xml)
}

pub(super) const fn alignment_wml_str(align: Alignment) -> Option<&'static str> {
    match align {
        Alignment::None => None,
        Alignment::Left => Some("left"),
        Alignment::Center => Some("center"),
        Alignment::Right => Some("right"),
    }
}

pub(super) fn empty_aligned_paragraph(align: Option<Alignment>) -> String {
    match align.and_then(alignment_wml_str) {
        Some(jc) => format!(r#"<w:p><w:pPr><w:jc w:val="{jc}"/></w:pPr></w:p>"#),
        None => "<w:p/>".to_owned(),
    }
}

pub(super) fn footnote_ref_only_paragraph() -> String {
    r#"<w:p><w:r><w:rPr><w:vertAlign w:val="superscript"/></w:rPr><w:footnoteRef/></w:r></w:p>"#
        .to_owned()
}

pub(super) fn parse_data_image_uri(raw: &str) -> Option<(&'static str, &'static str, &str)> {
    let trimmed = raw.trim();
    let after_scheme = strip_ascii_prefix_ignore_case(trimmed, "data:")?;
    let (meta, payload) = after_scheme.split_once(',')?;
    let mut parts = meta.split(';');
    let mime_raw = parts.next()?.trim();
    let (mime, ext) = if mime_raw.eq_ignore_ascii_case("image/png") {
        ("image/png", "png")
    } else if mime_raw.eq_ignore_ascii_case("image/jpeg")
        || mime_raw.eq_ignore_ascii_case("image/jpg")
    {
        ("image/jpeg", "jpeg")
    } else if mime_raw.eq_ignore_ascii_case("image/gif") {
        ("image/gif", "gif")
    } else if mime_raw.eq_ignore_ascii_case("image/webp") {
        ("image/webp", "webp")
    } else if mime_raw.eq_ignore_ascii_case("image/jxl") {
        ("image/jxl", "jxl")
    } else {
        return None;
    };
    if !parts.any(|p| p.trim().eq_ignore_ascii_case("base64")) {
        return None;
    }
    let payload_trimmed = payload.trim();
    if payload_trimmed.is_empty() {
        return None;
    }
    Some((mime, ext, payload_trimmed))
}

pub(super) fn matches_declared_image_magic(ext: &str, bytes: &[u8]) -> bool {
    match ext {
        "png" => bytes.starts_with(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]),
        "jpeg" => bytes.starts_with(&[0xFF, 0xD8, 0xFF]),
        "gif" => bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a"),
        "webp" => bytes.len() >= 12 && bytes.starts_with(b"RIFF") && &bytes[8..12] == b"WEBP",
        "jxl" => {
            bytes.starts_with(&[0xFF, 0x0A])
                || bytes.starts_with(&[
                    0x00, 0x00, 0x00, 0x0C, b'J', b'X', b'L', b' ', 0x0D, 0x0A, 0x87, 0x0A,
                ])
        }
        _ => false,
    }
}

pub(super) fn strip_ascii_prefix_ignore_case<'a>(input: &'a str, prefix: &str) -> Option<&'a str> {
    let head = input.get(..prefix.len())?;
    head.eq_ignore_ascii_case(prefix)
        .then_some(&input[prefix.len()..])
}

pub(super) fn compute_drawing_emu(width_px: u32, height_px: u32) -> (i64, i64) {
    let mut w = i64::from(width_px.max(1)).saturating_mul(EMU_PER_PX_96DPI);
    let mut h = i64::from(height_px.max(1)).saturating_mul(EMU_PER_PX_96DPI);
    if w > MAX_INLINE_WIDTH_EMU || h > MAX_INLINE_HEIGHT_EMU {
        let scale_w = MAX_INLINE_WIDTH_EMU as f64 / w as f64;
        let scale_h = MAX_INLINE_HEIGHT_EMU as f64 / h as f64;
        let scale = scale_w.min(scale_h);
        w = ((w as f64) * scale).round().max(1.0) as i64;
        h = ((h as f64) * scale).round().max(1.0) as i64;
    }
    (w.max(1), h.max(1))
}

pub(super) fn build_inline_drawing_run(
    doc_pr_id: u32,
    name: &str,
    alt_text: Option<&str>,
    cx: i64,
    cy: i64,
    rel_id: &str,
) -> Result<String, IoError> {
    let esc_name = escape_xml_attr(name)?;
    let esc_rel = escape_xml_attr(rel_id)?;
    let descr_attr = match alt_text {
        Some(alt) if !alt.is_empty() => format!(r#" descr="{}""#, escape_xml_attr(alt)?),
        _ => String::new(),
    };

    Ok(format!(
        r#"<w:r><w:drawing xmlns:wp="{WP_NS}" xmlns:a="{DRAWINGML_NS}" xmlns:pic="{PIC_NS}"><wp:inline distT="0" distB="0" distL="0" distR="0"><wp:extent cx="{cx}" cy="{cy}"/><wp:docPr id="{doc_pr_id}" name="{esc_name}"{descr_attr}/><a:graphic><a:graphicData uri="{PIC_NS}"><pic:pic><pic:nvPicPr><pic:cNvPr id="{doc_pr_id}" name="{esc_name}"{descr_attr}/><pic:cNvPicPr/></pic:nvPicPr><pic:blipFill><a:blip r:embed="{esc_rel}"/><a:stretch><a:fillRect/></a:stretch></pic:blipFill><pic:spPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="{cx}" cy="{cy}"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom></pic:spPr></pic:pic></a:graphicData></a:graphic></wp:inline></w:drawing></w:r>"#
    ))
}

pub(super) fn build_content_types_xml(
    media_extensions: &BTreeMap<String, &'static str>,
    has_footnotes: bool,
) -> String {
    let mut xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/>"#
    );
    for (ext, mime) in media_extensions {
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
    xml.push_str("</Types>");
    xml
}

pub(super) fn build_root_rels_xml() -> String {
    format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    )
}

pub(super) fn build_doc_rels_xml(
    body_rels: &StoryRels,
    has_footnotes: bool,
) -> Result<String, IoError> {
    let mut rels = vec![
        StoryRel {
            id: "rId1".to_owned(),
            rel_type: REL_TYPE_STYLES,
            target: "styles.xml".to_owned(),
            external: false,
        },
        StoryRel {
            id: "rId2".to_owned(),
            rel_type: REL_TYPE_SETTINGS,
            target: "settings.xml".to_owned(),
            external: false,
        },
        StoryRel {
            id: "rId3".to_owned(),
            rel_type: REL_TYPE_NUMBERING,
            target: "numbering.xml".to_owned(),
            external: false,
        },
    ];
    if has_footnotes {
        rels.push(StoryRel {
            id: "rId4".to_owned(),
            rel_type: REL_TYPE_FOOTNOTES,
            target: "footnotes.xml".to_owned(),
            external: false,
        });
    }
    rels.extend(body_rels.rels.iter().cloned());
    build_rels_xml(&rels)
}

pub(super) fn build_rels_xml(rels: &[StoryRel]) -> Result<String, IoError> {
    let mut xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}">"#
    );
    for rel in rels {
        let esc_id = escape_xml_attr(&rel.id)?;
        let esc_target = escape_xml_attr(&rel.target)?;
        let mode = if rel.external {
            r#" TargetMode="External""#
        } else {
            ""
        };
        let _ = write!(
            xml,
            r#"<Relationship Id="{esc_id}" Type="{}" Target="{esc_target}"{mode}/>"#,
            rel.rel_type
        );
    }
    xml.push_str("</Relationships>");
    Ok(xml)
}

pub(super) fn build_document_xml(body_xml: &str) -> String {
    format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:document xmlns:w="{WML_NS}" xmlns:r="{RELS_NS}"><w:body>{body_xml}<w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440" w:header="720" w:footer="720" w:gutter="0"/></w:sectPr></w:body></w:document>"#
    )
}

pub(super) fn build_settings_xml() -> String {
    format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:settings xmlns:w="{WML_NS}"><w:defaultTabStop w:val="720"/></w:settings>"#
    )
}

pub(super) fn build_styles_xml() -> String {
    let mut xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:styles xmlns:w="{WML_NS}"><w:docDefaults><w:rPrDefault><w:rPr><w:rFonts w:ascii="Calibri" w:eastAsia="Calibri" w:hAnsi="Calibri" w:cs="Calibri"/><w:sz w:val="22"/><w:szCs w:val="22"/></w:rPr></w:rPrDefault><w:pPrDefault><w:pPr><w:spacing w:after="120" w:line="259" w:lineRule="auto"/></w:pPr></w:pPrDefault></w:docDefaults><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/><w:qFormat/></w:style><w:style w:type="character" w:default="1" w:styleId="DefaultParagraphFont"><w:name w:val="Default Paragraph Font"/><w:uiPriority w:val="1"/><w:semiHidden/><w:unhideWhenUsed/></w:style><w:style w:type="table" w:default="1" w:styleId="TableNormal"><w:name w:val="Normal Table"/><w:uiPriority w:val="99"/><w:semiHidden/><w:unhideWhenUsed/></w:style>"#
    );

    const HEADING_SPECS: [(u8, u32, u32); 6] = [
        (1, 40, 240),
        (2, 32, 200),
        (3, 28, 160),
        (4, 26, 120),
        (5, 24, 100),
        (6, 22, 80),
    ];
    for (level, sz_hp, before_twips) in HEADING_SPECS {
        let outline_lvl = level - 1;
        let _ = write!(
            xml,
            r#"<w:style w:type="paragraph" w:styleId="Heading{level}"><w:name w:val="heading {level}"/><w:basedOn w:val="Normal"/><w:next w:val="Normal"/><w:qFormat/><w:pPr><w:keepNext/><w:keepLines/><w:spacing w:before="{before_twips}" w:after="80"/><w:outlineLvl w:val="{outline_lvl}"/></w:pPr><w:rPr><w:b/><w:bCs/><w:sz w:val="{sz_hp}"/><w:szCs w:val="{sz_hp}"/></w:rPr></w:style>"#
        );
    }

    xml.push_str(
        r#"<w:style w:type="paragraph" w:styleId="Quote"><w:name w:val="Quote"/><w:basedOn w:val="Normal"/><w:next w:val="Normal"/><w:qFormat/><w:pPr><w:pBdr><w:left w:val="single" w:sz="18" w:space="8" w:color="CCCCCC"/></w:pBdr><w:spacing w:before="80" w:after="80"/><w:ind w:left="360"/></w:pPr><w:rPr><w:i/><w:iCs/><w:color w:val="444444"/></w:rPr></w:style>"#,
    );
    xml.push_str(
        r#"<w:style w:type="paragraph" w:styleId="CodeBlock"><w:name w:val="CodeBlock"/><w:basedOn w:val="Normal"/><w:next w:val="Normal"/><w:pPr><w:shd w:val="clear" w:color="auto" w:fill="F4F4F4"/><w:spacing w:before="80" w:after="80" w:line="240" w:lineRule="auto"/><w:ind w:left="180" w:right="180"/></w:pPr><w:rPr><w:rFonts w:ascii="Courier New" w:eastAsia="Courier New" w:hAnsi="Courier New" w:cs="Courier New"/><w:sz w:val="20"/><w:szCs w:val="20"/></w:rPr></w:style>"#,
    );
    xml.push_str(
        r#"<w:style w:type="character" w:styleId="Hyperlink"><w:name w:val="Hyperlink"/><w:basedOn w:val="DefaultParagraphFont"/><w:rPr><w:color w:val="0563C1"/><w:u w:val="single"/></w:rPr></w:style>"#,
    );
    xml.push_str("</w:styles>");
    xml
}

pub(super) fn build_numbering_xml(num_defs: &[NumListDef]) -> String {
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
    xml.push_str("</w:abstractNum>");

    xml.push_str(
        r#"<w:abstractNum w:abstractNumId="2"><w:multiLevelType w:val="hybridMultilevel"/>"#,
    );
    for lvl in 0..=MAX_WORD_LIST_LEVEL {
        let left = (u32::from(lvl) + 1) * 720;
        let placeholder = usize::from(lvl) + 1;
        let _ = write!(
            xml,
            r#"<w:lvl w:ilvl="{lvl}"><w:start w:val="1"/><w:numFmt w:val="decimal"/><w:lvlText w:val="%{placeholder}."/><w:lvlJc w:val="left"/><w:pPr><w:ind w:left="{left}" w:hanging="360"/></w:pPr></w:lvl>"#
        );
    }
    xml.push_str("</w:abstractNum>");

    xml.push_str(r#"<w:num w:numId="1"><w:abstractNumId w:val="1"/></w:num>"#);
    xml.push_str(r#"<w:num w:numId="2"><w:abstractNumId w:val="2"/></w:num>"#);

    let mut seen_ids = BTreeSet::new();
    seen_ids.insert(1);
    seen_ids.insert(2);
    for def in num_defs {
        if !seen_ids.insert(def.num_id) {
            continue;
        }
        let _ = write!(
            xml,
            r#"<w:num w:numId="{}"><w:abstractNumId w:val="{}"/>"#,
            def.num_id, def.abstract_num_id
        );
        if let Some((lvl, start)) = def.start {
            let _ = write!(
                xml,
                r#"<w:lvlOverride w:ilvl="{lvl}"><w:startOverride w:val="{start}"/></w:lvlOverride>"#
            );
        }
        xml.push_str("</w:num>");
    }

    xml.push_str("</w:numbering>");
    xml
}

pub(super) fn build_footnotes_xml(footnotes: &BTreeMap<i32, String>) -> String {
    let mut xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:footnotes xmlns:w="{WML_NS}" xmlns:r="{RELS_NS}">"#
    );
    xml.push_str(
        r#"<w:footnote w:type="separator" w:id="-1"><w:p><w:r><w:separator/></w:r></w:p></w:footnote>"#,
    );
    xml.push_str(
        r#"<w:footnote w:type="continuationSeparator" w:id="0"><w:p><w:r><w:continuationSeparator/></w:r></w:p></w:footnote>"#,
    );
    for (id, body_xml) in footnotes {
        let _ = write!(xml, r#"<w:footnote w:id="{id}">{body_xml}</w:footnote>"#);
    }
    xml.push_str("</w:footnotes>");
    xml
}
