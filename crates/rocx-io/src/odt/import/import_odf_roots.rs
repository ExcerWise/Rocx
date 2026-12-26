use super::*;

/// Decodes OpenDocument Text (`.odt`) `bytes` into a canonical [`OoxmlPackage`].
///
/// # Errors
///
/// Returns [`IoError::Cancelled`] on cancellation, [`IoError::InvalidInput`] on empty input or
/// malformed package structure, [`IoError::UnsupportedFormat`] when the package is not a valid ODT
/// text document (`content.xml` / `<office:text>` missing), [`IoError::LimitExceeded`] when ODT
/// resource limits are exceeded, or [`IoError::Store`] / [`IoError::Engine`] when generated OPC
/// XML fails validation.
pub fn import_odt_to_package(bytes: &[u8], opts: &ImportOptions) -> Result<ImportResult, IoError> {
    opts.cancel.check()?;
    if bytes.is_empty() {
        return Err(IoError::InvalidInput(
            "ODT input bytes are empty".to_owned(),
        ));
    }
    let archive = read_odt_package(bytes, &opts.limits, &opts.cancel)?;

    let content_bytes = archive.entries.get("content.xml").ok_or_else(|| {
        IoError::UnsupportedFormat("missing content.xml in ODT archive".to_owned())
    })?;
    let content_root = read_xml_bounded(content_bytes, &opts.limits).map_err(map_store_error)?;
    validate_content_root(&content_root)?;

    opts.cancel.check()?;
    let mut warnings = WarningCollector::new(opts.limits.max_warnings);
    let styles_root = parse_optional_styles_xml(&archive, &opts.limits, &opts.cancel)?;
    let meta_xml = parse_optional_meta_xml(&archive, &opts.limits, &mut warnings, &opts.cancel)?;

    import_odf_roots(
        &content_root,
        styles_root.as_ref(),
        meta_xml,
        &archive,
        FormatId::Odt,
        opts,
        warnings,
    )
}

pub(crate) fn import_odf_roots(
    content_root: &RawXmlElement,
    styles_root: Option<&RawXmlElement>,
    meta_xml: Option<String>,
    archive: &OdtRawArchive,
    format: FormatId,
    opts: &ImportOptions,
    warnings: WarningCollector,
) -> Result<ImportResult, IoError> {
    let office_text = find_office_text(content_root).ok_or_else(|| {
        IoError::UnsupportedFormat("ODF document missing <office:body><office:text>".to_owned())
    })?;
    let catalog = OdtStyleCatalog::parse(styles_root, content_root)?;
    let mut ctx = OdtImportContext::new(archive, &catalog, opts, warnings);
    for w in catalog.warnings() {
        ctx.warnings.push(w.clone());
    }

    ctx.prescan_office_text(office_text)?;
    let body_xml = emit_main_body(&mut ctx, office_text)?;

    let doc_xml = wrap_document_xml(&body_xml, catalog.page_background_color())?;
    let styles_xml = catalog.build_styles_xml()?;
    let comments_parts = build_comments_parts(&mut ctx)?;
    let numbering_xml = catalog.build_numbering_xml(&ctx.list_mgr.instances)?;
    let settings_xml = build_settings_xml(&ctx, &catalog);

    let custom_xml = archive
        .entries
        .get("meta.xml")
        .and_then(|b| {
            crate::odt::zotero::build_zotero_custom_xml_from_odf_meta_bytes(b, &opts.limits)
        })
        .or_else(|| crate::odt::zotero::build_zotero_custom_xml_from_root(content_root));

    let package_bytes = assemble_opc_zip(
        &mut ctx,
        OpcStaticParts {
            doc_xml: &doc_xml,
            styles_xml: &styles_xml,
            numbering_xml: &numbering_xml,
            settings_xml: &settings_xml,
            core_xml: meta_xml.as_deref(),
            custom_xml: custom_xml.as_deref(),
            comments_parts: comments_parts.as_ref(),
        },
    )?;

    opts.cancel.check()?;
    let (package, store_warnings) =
        OoxmlPackage::from_bytes(&package_bytes, &opts.limits).map_err(map_store_error)?;
    for warning in store_warnings {
        ctx.warnings.push(warning);
    }
    Ok(ImportResult {
        package,
        format,
        warnings: ctx.warnings.into_warnings(),
        lossy_source: true,
    })
}

pub(super) fn validate_content_root(root: &RawXmlElement) -> Result<(), IoError> {
    if root.namespace.as_str() == ODF_OFFICE_NS
        && matches!(root.local_name.as_ref(), "document-content" | "document")
    {
        Ok(())
    } else {
        Err(IoError::UnsupportedFormat(format!(
            "unexpected ODT content root <{}>",
            root.local_name
        )))
    }
}

pub(super) fn find_office_text(content_root: &RawXmlElement) -> Option<&RawXmlElement> {
    let body = element_children(content_root)
        .find(|e| e.namespace.as_str() == ODF_OFFICE_NS && e.local_name.as_ref() == "body")?;
    element_children(body)
        .find(|e| e.namespace.as_str() == ODF_OFFICE_NS && e.local_name.as_ref() == "text")
}

pub(super) fn parse_optional_styles_xml(
    archive: &OdtRawArchive,
    limits: &ResourceLimits,
    cancel: &CancellationToken,
) -> Result<Option<RawXmlElement>, IoError> {
    cancel.check()?;
    let Some(bytes) = archive.entries.get("styles.xml") else {
        return Ok(None);
    };
    let root = read_xml_bounded(bytes, limits).map_err(map_store_error)?;
    if root.namespace.as_str() != ODF_OFFICE_NS || root.local_name.as_ref() != "document-styles" {
        return Err(IoError::InvalidInput(
            "styles.xml root is not <office:document-styles>".to_owned(),
        ));
    }
    Ok(Some(root))
}

pub(super) fn parse_optional_meta_xml(
    archive: &OdtRawArchive,
    limits: &ResourceLimits,
    warnings: &mut WarningCollector,
    cancel: &CancellationToken,
) -> Result<Option<String>, IoError> {
    cancel.check()?;
    let Some(bytes) = archive.entries.get("meta.xml") else {
        return Ok(None);
    };
    let root = match read_xml_bounded(bytes, limits) {
        Ok(el) => el,
        Err(err) => {
            let mapped = map_store_error(err);
            if matches!(mapped, IoError::LimitExceeded(_)) {
                return Err(mapped);
            }
            push_warn(
                warnings,
                ImportWarningKind::UnreadablePart,
                Some("meta.xml"),
                format!("skipped malformed ODT metadata: {mapped}"),
            );
            return Ok(None);
        }
    };
    let Some(meta_elem) = element_children(&root)
        .find(|e| e.namespace.as_str() == ODF_OFFICE_NS && e.local_name.as_ref() == "meta")
    else {
        return Ok(None);
    };
    build_core_properties_xml(meta_elem)
}

pub(crate) fn build_core_properties_xml_from_doc_root(
    root: &RawXmlElement,
) -> Result<Option<String>, IoError> {
    let Some(meta_elem) = element_children(root)
        .find(|e| e.namespace.as_str() == ODF_OFFICE_NS && e.local_name.as_ref() == "meta")
    else {
        return Ok(None);
    };
    build_core_properties_xml(meta_elem)
}

pub(super) fn build_core_properties_xml(meta: &RawXmlElement) -> Result<Option<String>, IoError> {
    let props = parse_meta_fields(meta);
    if props.is_empty() {
        return Ok(None);
    }
    let mut xml = String::with_capacity(512);
    let _ = write!(
        xml,
        r#"{XML_HEADER}<cp:coreProperties xmlns:cp="{CP_NS}" xmlns:dc="{DC_NS}" xmlns:dcterms="{DCTERMS_NS}" xmlns:dcmitype="{DCMITYPE_NS}" xmlns:xsi="{XSI_NS}">"#
    );
    write_opt_xml_elem(&mut xml, "dc:title", props.title.as_deref())?;
    write_opt_xml_elem(&mut xml, "dc:subject", props.subject.as_deref())?;
    write_opt_xml_elem(&mut xml, "dc:creator", props.creator.as_deref())?;
    if !props.keywords.is_empty() {
        let joined = props.keywords.join(", ");
        write_opt_xml_elem(&mut xml, "cp:keywords", Some(&joined))?;
    }
    write_opt_xml_elem(&mut xml, "dc:description", props.description.as_deref())?;
    write_opt_xml_elem(&mut xml, "dc:language", props.language.as_deref())?;
    if let Some(created) = props.created.as_deref() {
        let esc = escape_xml(created).map_err(map_store_error)?;
        let _ = write!(
            xml,
            r#"<dcterms:created xsi:type="dcterms:W3CDTF">{esc}</dcterms:created>"#
        );
    }
    if let Some(modified) = props.modified.as_deref() {
        let esc = escape_xml(modified).map_err(map_store_error)?;
        let _ = write!(
            xml,
            r#"<dcterms:modified xsi:type="dcterms:W3CDTF">{esc}</dcterms:modified>"#
        );
    }
    xml.push_str("</cp:coreProperties>");
    Ok(Some(xml))
}

pub(super) fn parse_meta_fields(meta: &RawXmlElement) -> OdtMetaFields {
    let mut out = OdtMetaFields::default();
    for child in element_children(meta) {
        let ns = child.namespace.as_str();
        let local = child.local_name.as_ref();
        let text = collect_plain_text(child);
        let trimmed = text.trim();
        if trimmed.is_empty() {
            continue;
        }
        match (ns, local) {
            (ODF_DC_NS, "title") => out.title = Some(trimmed.to_owned()),
            (ODF_DC_NS, "subject") => out.subject = Some(trimmed.to_owned()),
            (ODF_DC_NS, "creator") => out.creator = Some(trimmed.to_owned()),
            (ODF_DC_NS, "description") => out.description = Some(trimmed.to_owned()),
            (ODF_DC_NS, "language") => out.language = Some(trimmed.to_owned()),
            (ODF_DC_NS, "date") => out.modified = Some(trimmed.to_owned()),
            (ODF_META_NS, "initial-creator") if out.creator.is_none() => {
                out.creator = Some(trimmed.to_owned());
            }
            (ODF_META_NS, "keyword") => out.keywords.push(trimmed.to_owned()),
            (ODF_META_NS, "creation-date") => out.created = Some(trimmed.to_owned()),
            _ => {}
        }
    }
    out
}

pub(super) fn write_opt_xml_elem(
    out: &mut String,
    tag: &str,
    val: Option<&str>,
) -> Result<(), IoError> {
    let Some(v) = val.filter(|s| !s.is_empty()) else {
        return Ok(());
    };
    let esc = escape_xml(v).map_err(map_store_error)?;
    let _ = write!(out, "<{tag}>{esc}</{tag}>");
    Ok(())
}

pub(super) fn push_warn(
    collector: &mut WarningCollector,
    kind: ImportWarningKind,
    part: Option<&str>,
    message: String,
) {
    collector.push(ImportWarning {
        kind,
        part: part.map(str::to_owned),
        message,
    });
}

pub(super) fn parse_changed_region(
    region: &RawXmlElement,
    region_id: &str,
) -> Option<ChangedRegion> {
    for child in element_children(region) {
        if child.namespace.as_str() != ODF_TEXT_NS {
            continue;
        }
        let local = child.local_name.as_ref();
        let (author, date) = parse_change_info(child);
        let kind = match local {
            "insertion" => ChangedKind::Insertion,
            "format-change" => ChangedKind::FormatChange,
            "deletion" => ChangedKind::Deletion(extract_deletion_nodes(child)),
            _ => continue,
        };
        return Some(ChangedRegion {
            region_id: region_id.to_owned(),
            kind,
            author,
            date,
        });
    }
    None
}

pub(super) fn attr_xml_id(elem: &RawXmlElement) -> Option<&str> {
    elem.attributes
        .iter()
        .find(|a| {
            a.local_name.as_ref() == "id"
                && matches!(
                    a.namespace.as_str(),
                    "http://www.w3.org/XML/1998/namespace" | ODF_TEXT_NS
                )
        })
        .map(|a| a.value.as_ref())
        .filter(|s| !s.is_empty())
}

pub(super) fn parse_change_info(action: &RawXmlElement) -> (Option<String>, Option<String>) {
    let Some(info) = element_children(action)
        .find(|e| e.namespace.as_str() == ODF_OFFICE_NS && e.local_name.as_ref() == "change-info")
    else {
        return (None, None);
    };
    let mut author = None;
    let mut date = None;
    for child in element_children(info) {
        match (child.namespace.as_str(), child.local_name.as_ref()) {
            (ODF_DC_NS, "creator") => {
                let s = collect_plain_text(child);
                if !s.trim().is_empty() {
                    author = Some(s.trim().to_owned());
                }
            }
            (ODF_DC_NS, "date") => {
                let s = collect_plain_text(child);
                if !s.trim().is_empty() {
                    date = Some(s.trim().to_owned());
                }
            }
            _ => {}
        }
    }
    (author, date)
}

pub(super) fn extract_deletion_nodes(deletion: &RawXmlElement) -> Vec<RawXmlNode> {
    let mut out = Vec::new();
    for child in &deletion.children {
        match child {
            RawXmlNode::Element(el) => {
                if el.namespace.as_str() == ODF_OFFICE_NS && el.local_name.as_ref() == "change-info"
                {
                    continue;
                }
                if el.namespace.as_str() == ODF_TEXT_NS
                    && matches!(el.local_name.as_ref(), "p" | "h")
                {
                    out.extend(el.children.iter().cloned());
                } else {
                    out.push(child.clone());
                }
            }
            RawXmlNode::Text(_) => out.push(child.clone()),
        }
    }
    out
}

pub(super) fn collect_plain_text(elem: &RawXmlElement) -> String {
    let mut out = String::new();
    let mut stack = vec![elem];
    while let Some(cur) = stack.pop() {
        for child in cur.children.iter().rev() {
            match child {
                RawXmlNode::Text(t) => out.push_str(t),
                RawXmlNode::Element(ce) => stack.push(ce),
            }
        }
    }
    out
}

pub(super) fn collect_plain_text_forward(elem: &RawXmlElement) -> String {
    let mut out = String::new();
    collect_plain_text_rec(elem, &mut out, 0);
    out
}

pub(super) fn collect_plain_text_rec(elem: &RawXmlElement, out: &mut String, depth: usize) {
    if depth > MAX_ODT_NESTING_DEPTH {
        return;
    }
    for child in &elem.children {
        match child {
            RawXmlNode::Text(t) => out.push_str(t),
            RawXmlNode::Element(ce) => {
                if ce.namespace.as_str() == ODF_TEXT_NS && ce.local_name.as_ref() == "s" {
                    let c = odf_attr(ce, ODF_TEXT_NS, "c")
                        .and_then(|v| v.trim().parse::<usize>().ok())
                        .unwrap_or(1)
                        .min(MAX_ODT_SPACE_COUNT);
                    for _ in 0..c {
                        out.push(' ');
                    }
                } else {
                    collect_plain_text_rec(ce, out, depth + 1);
                }
            }
        }
    }
}

pub(super) fn emit_main_body(
    ctx: &mut OdtImportContext<'_>,
    office_text: &RawXmlElement,
) -> Result<String, IoError> {
    let mut body = String::with_capacity(4096);
    let mut state = StoryStreamState::default();
    emit_block_children(
        ctx,
        &mut body,
        &mut state,
        office_text,
        StoryKind::MainBody,
        0,
    )?;
    flush_unclosed_story_markers(ctx, &mut body, &mut state);
    ctx.emit_final_sect_pr(&mut body)?;
    Ok(body)
}

pub(super) fn flush_unclosed_story_markers(
    ctx: &mut OdtImportContext<'_>,
    out: &mut String,
    state: &mut StoryStreamState,
) {
    let open_bms = std::mem::take(&mut state.open_bookmarks);
    for (name, ids) in open_bms {
        for id in ids {
            let _ = write!(out, r#"<w:bookmarkEnd w:id="{id}"/>"#);
            ctx.warn(
                ImportWarningKind::Repair,
                None,
                format!("auto-closed unclosed ODT bookmark `{name}`"),
            );
        }
    }
    let open_comments = std::mem::take(&mut state.open_comment_anchors);
    for (name, cid) in open_comments {
        let _ = write!(
            out,
            r#"<w:commentRangeEnd w:id="{cid}"/><w:p><w:r><w:commentReference w:id="{cid}"/></w:r></w:p>"#
        );
        ctx.warn(
            ImportWarningKind::Repair,
            None,
            format!("auto-closed unclosed ODT annotation `{name}`"),
        );
    }
}

pub(super) fn emit_block_children(
    ctx: &mut OdtImportContext<'_>,
    out: &mut String,
    state: &mut StoryStreamState,
    container: &RawXmlElement,
    story: StoryKind,
    depth: usize,
) -> Result<(), IoError> {
    if depth > MAX_ODT_NESTING_DEPTH {
        return Err(IoError::LimitExceeded(format!(
            "ODT block nesting depth exceeds {MAX_ODT_NESTING_DEPTH}"
        )));
    }
    for child in element_children(container) {
        ctx.cancel.check()?;
        emit_one_block_element(ctx, out, state, child, story, depth)?;
    }
    Ok(())
}

pub(super) fn emit_one_block_element(
    ctx: &mut OdtImportContext<'_>,
    out: &mut String,
    state: &mut StoryStreamState,
    elem: &RawXmlElement,
    story: StoryKind,
    depth: usize,
) -> Result<(), IoError> {
    let ns = elem.namespace.as_str();
    let local = elem.local_name.as_ref();
    match (ns, local) {
        (ODF_TEXT_NS, "p" | "h") => emit_paragraph(ctx, out, state, elem, story, None),
        (ODF_TEXT_NS, "list") => emit_list_block(ctx, out, state, elem, story, None, depth),
        (ODF_TABLE_NS, "table") => emit_table_block(ctx, out, state, elem, story, depth),
        (
            ODF_TEXT_NS,
            "section" | "table-of-content" | "alphabetical-index" | "illustration-index"
            | "table-index" | "object-index" | "user-index" | "bibliography" | "index-body",
        ) => emit_block_children(ctx, out, state, elem, story, depth + 1),
        (ODF_TEXT_NS, "index-title") => {
            emit_block_children(ctx, out, state, elem, story, depth + 1)
        }
        (
            ODF_TEXT_NS,
            "soft-page-break" | "tracked-changes" | "sequence-decls" | "variable-decls"
            | "user-field-decls" | "database-display",
        ) => Ok(()),
        (ODF_OFFICE_NS, "forms") => Ok(()),
        (ODF_TEXT_NS, "bookmark" | "bookmark-start" | "bookmark-end") => {
            emit_block_bookmark(ctx, out, state, elem, local)
        }
        (ODF_TEXT_NS, "change-start" | "change-end") => {
            handle_change_boundary(ctx, state, elem, local == "change-start", true);
            Ok(())
        }
        (ODF_TEXT_NS, "change") => emit_block_deletion_change(ctx, out, state, elem, story),
        (ODF_OFFICE_NS, "annotation" | "annotation-end") => {
            emit_block_annotation(ctx, out, state, elem, local)
        }
        (ODF_DRAW_NS, "frame" | "custom-shape" | "rect" | "ellipse" | "line" | "g") => {
            emit_block_drawing(ctx, out, elem, story)
        }
        _ => Ok(()),
    }
}

pub(super) fn emit_block_bookmark(
    ctx: &mut OdtImportContext<'_>,
    out: &mut String,
    state: &mut StoryStreamState,
    elem: &RawXmlElement,
    local: &str,
) -> Result<(), IoError> {
    let mut tmp = String::new();
    let Some(name) = odf_attr(elem, ODF_TEXT_NS, "name").filter(|s| !s.is_empty()) else {
        return Ok(());
    };
    if local == "bookmark-start" && crate::odt::zotero::is_zotero_marker_name(name) {
        ctx.warn(
            ImportWarningKind::Loss,
            None,
            "legacy LibreOffice Bookmark-encoded Zotero citation preserved as visible text",
        );
    }
    let esc_name = escape_xml_attr(name).map_err(map_store_error)?;
    match local {
        "bookmark" => {
            let id = ctx.alloc_bookmark_id();
            let _ = write!(
                tmp,
                r#"<w:bookmarkStart w:id="{id}" w:name="{esc_name}"/><w:bookmarkEnd w:id="{id}"/>"#
            );
        }
        "bookmark-start" => {
            let id = ctx.alloc_bookmark_id();
            state
                .open_bookmarks
                .entry(name.to_owned())
                .or_default()
                .push(id);
            let _ = write!(tmp, r#"<w:bookmarkStart w:id="{id}" w:name="{esc_name}"/>"#);
        }
        "bookmark-end" => {
            if let Some(ids) = state.open_bookmarks.get_mut(name)
                && let Some(id) = ids.pop()
            {
                if ids.is_empty() {
                    state.open_bookmarks.remove(name);
                }
                let _ = write!(tmp, r#"<w:bookmarkEnd w:id="{id}"/>"#);
            }
        }
        _ => {}
    }
    out.push_str(&tmp);
    Ok(())
}

pub(super) fn emit_block_annotation(
    ctx: &mut OdtImportContext<'_>,
    out: &mut String,
    state: &mut StoryStreamState,
    elem: &RawXmlElement,
    local: &str,
) -> Result<(), IoError> {
    if local == "annotation" {
        let Some(idx) = ctx.lookup_annotation_idx(elem) else {
            return Ok(());
        };
        let entry = ctx.comments.entries[idx].clone();
        if entry.is_resolved_reply {
            return Ok(());
        }
        let cid = entry.cid;
        if let Some(name) = odf_attr(elem, ODF_OFFICE_NS, "name").filter(|s| !s.is_empty())
            && entry.has_end_marker
        {
            state.open_comment_anchors.insert(name.to_owned(), cid);
            let _ = write!(out, r#"<w:commentRangeStart w:id="{cid}"/>"#);
        } else {
            let _ = write!(
                out,
                r#"<w:p><w:commentRangeStart w:id="{cid}"/><w:commentRangeEnd w:id="{cid}"/><w:r><w:commentReference w:id="{cid}"/></w:r></w:p>"#
            );
        }
    } else if let Some(name) = odf_attr(elem, ODF_OFFICE_NS, "name").filter(|s| !s.is_empty())
        && let Some(cid) = state.open_comment_anchors.remove(name)
    {
        let _ = write!(
            out,
            r#"<w:commentRangeEnd w:id="{cid}"/><w:p><w:r><w:commentReference w:id="{cid}"/></w:r></w:p>"#
        );
    }
    Ok(())
}

pub(super) fn emit_block_deletion_change(
    ctx: &mut OdtImportContext<'_>,
    out: &mut String,
    state: &mut StoryStreamState,
    elem: &RawXmlElement,
    story: StoryKind,
) -> Result<(), IoError> {
    let Some(cid) = odf_attr(elem, ODF_TEXT_NS, "change-id").filter(|s| !s.is_empty()) else {
        return Ok(());
    };
    let Some(region) = ctx.changed_regions.get(cid).cloned() else {
        return Ok(());
    };
    let ChangedKind::Deletion(nodes) = &region.kind else {
        return Ok(());
    };
    if nodes.is_empty() {
        return Ok(());
    }
    if story == StoryKind::MainBody {
        ctx.sections.section_has_content = true;
    }
    out.push_str("<w:p>");
    let mut del_xml = String::new();
    emit_deletion_nodes(ctx, &mut del_xml, state, nodes, &region, story)?;
    out.push_str(&del_xml);
    out.push_str("</w:p>");
    Ok(())
}

pub(super) fn emit_block_drawing(
    ctx: &mut OdtImportContext<'_>,
    out: &mut String,
    elem: &RawXmlElement,
    story: StoryKind,
) -> Result<(), IoError> {
    if story == StoryKind::MainBody {
        ctx.sections.section_has_content = true;
    }
    out.push_str("<w:p>");
    if elem.local_name.as_ref() == "frame" {
        if let Some(drawing_xml) = convert_draw_frame(ctx, elem, story)? {
            let _ = write!(out, "<w:r>{drawing_xml}</w:r>");
        }
    } else {
        ctx.warn(
            ImportWarningKind::Loss,
            None,
            format!(
                "skipped unsupported ODT drawing element <draw:{}>",
                elem.local_name
            ),
        );
    }
    out.push_str("</w:p>");
    Ok(())
}

pub(super) fn trim_items_trailing_raw_whitespace(items: &mut Vec<ParaItem>) -> bool {
    let mut stopped_at_visual = false;
    for item in items.iter_mut().rev() {
        match item {
            ParaItem::Text {
                text,
                is_explicit_ws: false,
                ..
            } => {
                while text.ends_with(' ') {
                    text.pop();
                }
                if !text.is_empty() {
                    stopped_at_visual = true;
                    break;
                }
            }
            ParaItem::Text {
                is_explicit_ws: true,
                ..
            }
            | ParaItem::Tab { .. }
            | ParaItem::LineBreak { .. } => {
                stopped_at_visual = true;
                break;
            }
            ParaItem::Hyperlink { items: sub, .. } => {
                if trim_items_trailing_raw_whitespace(sub) {
                    stopped_at_visual = true;
                    break;
                }
            }
            ParaItem::RawInlineXml(raw) if is_visual_inline_xml(raw) => {
                stopped_at_visual = true;
                break;
            }
            ParaItem::RawInlineXml(_) => {}
        }
    }
    items.retain(|it| match it {
        ParaItem::Text {
            text,
            is_explicit_ws: false,
            ..
        } => !text.is_empty(),
        ParaItem::Hyperlink { items: sub, .. } => !sub.is_empty(),
        _ => true,
    });
    stopped_at_visual
}

pub(super) fn same_changed_region(a: Option<&ChangedRegion>, b: Option<&ChangedRegion>) -> bool {
    match (a, b) {
        (None, None) => true,
        (Some(x), Some(y)) => {
            x.region_id == y.region_id && x.author == y.author && x.date == y.date
        }
        _ => false,
    }
}

pub(super) fn same_emitted_run_format(a: &RunFormat, b: &RunFormat) -> bool {
    if a == b {
        return true;
    }
    let (mut ra, mut rb) = (String::new(), String::new());
    write_rpr_inner_xml(&mut ra, &a.text_props, a.r_style_id.as_deref()).is_ok()
        && write_rpr_inner_xml(&mut rb, &b.text_props, b.r_style_id.as_deref()).is_ok()
        && ra == rb
}
