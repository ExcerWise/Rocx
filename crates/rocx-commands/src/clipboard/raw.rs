use super::{
    ACCEPTED_RUN_PROPERTIES, ClipBlock, ClipCell, ClipDocument, ClipImage, ClipInline, ClipLink,
    ClipParagraph, ClipTable, CommandError, Event, FragmentRels, HtmlParseState, HtmlStyleFrame,
    HtmlTableBuilder, MAX_CLIPBOARD_HTML_DEPTH, MAX_CLIPBOARD_IMAGE_BYTES, MAX_CLIPBOARD_NODES,
    MAX_DRAWING_EXTENT_EMU, MAX_TABLE_COLS, MAX_TABLE_ROWS, OoxmlProperty, REL_HYPERLINK_SUFFIX,
    REL_IMAGE_SUFFIX, RawXmlElement, RawXmlNode, Reader, TableCellVerticalAlignment, XmlNamespace,
    XmlVersion, decode_bounded_base64, decode_raster_image, detect_raster_mime,
    extract_html_block_ppr, extract_raw_drawing_props, finish_html_table, finish_html_table_cell,
    finish_html_table_row,
    handle_html_text, is_valid_xml_text, normalize_hex_color, parse_css_color, parse_html_img,
    parse_inline_css_into_rpr, resolve_html_entity, sanitize_css_font_family,
    sanitize_hyperlink_url, start_html_table_cell, start_html_table_row, tag_default_rpr,
    upsert_prop,
};

pub(super) fn parse_xml_package_parts(
    pkg_elem: &RawXmlElement,
    rels: &mut FragmentRels,
    blocks: &mut Vec<ClipBlock>,
) -> Result<(), CommandError> {
    let mut total_media = 0usize;
    let mut doc_elem: Option<&RawXmlElement> = None;

    for child in &pkg_elem.children {
        let RawXmlNode::Element(part) = child else {
            continue;
        };
        if part.local_name.as_ref() != "part" {
            continue;
        }
        let Some(name) = raw_attr(part, "name") else {
            continue;
        };
        if name == "/word/_rels/document.xml.rels" {
            collect_pkg_rels(part, rels);
        } else if name.starts_with("/word/media/") {
            collect_pkg_media(part, name, rels, &mut total_media)?;
        } else if name == "/word/document.xml" {
            doc_elem = find_pkg_xml_child(part, "document");
        }
    }

    if let Some(doc) = doc_elem {
        for child in &doc.children {
            if let RawXmlNode::Element(body) = child
                && body.local_name.as_ref() == "body"
            {
                parse_raw_wml_blocks(&body.children, rels, blocks, 0)?;
            }
        }
    }
    Ok(())
}

pub(super) fn find_pkg_xml_child<'a>(
    part: &'a RawXmlElement,
    local: &str,
) -> Option<&'a RawXmlElement> {
    part.children.iter().find_map(|c| match c {
        RawXmlNode::Element(xd) if xd.local_name.as_ref() == "xmlData" => {
            xd.children.iter().find_map(|inner| match inner {
                RawXmlNode::Element(el) if el.local_name.as_ref() == local => Some(el),
                _ => None,
            })
        }
        _ => None,
    })
}

pub(super) fn collect_pkg_rels(part: &RawXmlElement, rels: &mut FragmentRels) {
    let Some(root) = find_pkg_xml_child(part, "Relationships") else {
        return;
    };
    for child in &root.children {
        let RawXmlNode::Element(rel) = child else {
            continue;
        };
        if rel.local_name.as_ref() != "Relationship" {
            continue;
        }
        let Some(id) = raw_attr(rel, "Id") else {
            continue;
        };
        let Some(rel_type) = raw_attr(rel, "Type") else {
            continue;
        };
        let Some(target) = raw_attr(rel, "Target") else {
            continue;
        };
        let mode = raw_attr(rel, "TargetMode");
        if rel_type.ends_with(REL_HYPERLINK_SUFFIX) && mode == Some("External") {
            if let Some(clean) = sanitize_hyperlink_url(target) {
                rels.links.insert(id.to_owned(), clean);
            }
        } else if rel_type.ends_with(REL_IMAGE_SUFFIX) && mode != Some("External") {
            let norm = target.trim_start_matches('/');
            let full = if norm.starts_with("word/") {
                format!("/{norm}")
            } else {
                format!("/word/{norm}")
            };
            rels.image_targets.insert(id.to_owned(), full);
        }
    }
}

pub(super) fn collect_pkg_media(
    part: &RawXmlElement,
    name: &str,
    rels: &mut FragmentRels,
    total_media: &mut usize,
) -> Result<(), CommandError> {
    let Some(bin_node) = part.children.iter().find_map(|c| match c {
        RawXmlNode::Element(e) if e.local_name.as_ref() == "binaryData" => Some(e),
        _ => None,
    }) else {
        return Ok(());
    };
    let mut b64 = String::new();
    for c in &bin_node.children {
        if let RawXmlNode::Text(t) = c {
            b64.push_str(t.trim());
        }
    }
    let remaining = MAX_CLIPBOARD_IMAGE_BYTES.saturating_sub(*total_media);
    let bytes = decode_bounded_base64(&b64, remaining)?;
    *total_media = total_media.saturating_add(bytes.len());
    if *total_media > MAX_CLIPBOARD_IMAGE_BYTES {
        return Err(CommandError::PayloadTooLarge(format!(
            "clipboard embedded images exceed {MAX_CLIPBOARD_IMAGE_BYTES} bytes"
        )));
    }
    let Some(mime) = detect_raster_mime(&bytes) else {
        return Ok(());
    };
    if decode_raster_image(&bytes).is_ok() {
        rels.media.insert(name.to_owned(), (bytes, mime.to_owned()));
    }
    Ok(())
}

pub(super) fn parse_raw_wml_blocks(
    nodes: &[RawXmlNode],
    rels: &FragmentRels,
    blocks: &mut Vec<ClipBlock>,
    depth: usize,
) -> Result<(), CommandError> {
    if depth > 16 {
        return Err(CommandError::PayloadTooLarge(
            "OOXML fragment nesting too deep".to_owned(),
        ));
    }
    for node in nodes {
        let RawXmlNode::Element(el) = node else {
            continue;
        };
        if el.namespace != XmlNamespace::Wml {
            continue;
        }
        match el.local_name.as_ref() {
            "p" => blocks.push(ClipBlock::Paragraph(parse_raw_wml_para(
                el,
                rels,
                depth + 1,
            )?)),
            "tbl" => blocks.push(ClipBlock::Table(parse_raw_wml_table(el, rels, depth + 1)?)),
            "sdt" => {
                if let Some(RawXmlNode::Element(content)) = el.children.iter().find(|c| {
                    matches!(c, RawXmlNode::Element(e) if e.local_name.as_ref() == "sdtContent")
                }) {
                    parse_raw_wml_blocks(&content.children, rels, blocks, depth + 1)?;
                }
            }
            _ => {}
        }
    }
    Ok(())
}

pub(super) fn parse_raw_wml_para(
    p: &RawXmlElement,
    rels: &FragmentRels,
    depth: usize,
) -> Result<ClipParagraph, CommandError> {
    if depth > 32 {
        return Err(CommandError::PayloadTooLarge(
            "OOXML paragraph nesting too deep".to_owned(),
        ));
    }
    let mut ppr = Vec::new();
    let mut items = Vec::new();
    for child in &p.children {
        let RawXmlNode::Element(el) = child else {
            continue;
        };
        if el.namespace != XmlNamespace::Wml {
            continue;
        }
        match el.local_name.as_ref() {
            "pPr" => ppr = extract_raw_ppr(el),
            "r" => parse_raw_wml_run(el, None, rels, &mut items)?,
            "hyperlink" => {
                let link = resolve_raw_hyperlink(el, rels);
                for inner in &el.children {
                    if let RawXmlNode::Element(re) = inner
                        && re.namespace == XmlNamespace::Wml
                        && re.local_name.as_ref() == "r"
                    {
                        parse_raw_wml_run(re, link.clone(), rels, &mut items)?;
                    }
                }
            }
            "ins" => {
                for inner in &el.children {
                    if let RawXmlNode::Element(re) = inner
                        && re.namespace == XmlNamespace::Wml
                        && re.local_name.as_ref() == "r"
                    {
                        parse_raw_wml_run(re, None, rels, &mut items)?;
                    }
                }
            }
            _ => {}
        }
    }
    Ok(ClipParagraph { ppr, items })
}

pub(super) fn parse_raw_wml_run(
    r: &RawXmlElement,
    link: Option<ClipLink>,
    rels: &FragmentRels,
    items: &mut Vec<ClipInline>,
) -> Result<(), CommandError> {
    let mut rpr = Vec::new();
    for child in &r.children {
        let RawXmlNode::Element(el) = child else {
            continue;
        };
        if el.namespace != XmlNamespace::Wml {
            continue;
        }
        match el.local_name.as_ref() {
            "rPr" => rpr = extract_raw_rpr(el),
            "t" => {
                let mut text = String::new();
                for tchild in &el.children {
                    if let RawXmlNode::Text(t) = tchild
                        && is_valid_xml_text(t)
                    {
                        text.push_str(&t.replace(['\r', '\n'], ""));
                    }
                }
                if !text.is_empty() {
                    items.push(ClipInline::Run {
                        text,
                        rpr: rpr.clone(),
                        link: link.clone(),
                    });
                }
            }
            "tab" => items.push(ClipInline::Tab {
                rpr: rpr.clone(),
                link: link.clone(),
            }),
            "br" | "cr" => items.push(ClipInline::Break {
                rpr: rpr.clone(),
                link: link.clone(),
            }),
            "drawing" => {
                if let Some(img) = extract_raw_drawing(el, rels)? {
                    items.push(ClipInline::Image(Box::new(img)));
                }
            }
            _ => {}
        }
    }
    Ok(())
}

pub(super) fn extract_raw_ppr(ppr: &RawXmlElement) -> Vec<OoxmlProperty> {
    let mut out = Vec::new();
    for child in &ppr.children {
        let RawXmlNode::Element(el) = child else {
            continue;
        };
        if el.namespace != XmlNamespace::Wml {
            continue;
        }
        if rocx_store::ACCEPTED_PARAGRAPH_PROPERTIES.contains(&el.local_name.as_ref()) {
            upsert_prop(&mut out, raw_elem_to_ooxml_prop(el));
        }
    }
    out
}

pub(super) fn extract_raw_rpr(rpr: &RawXmlElement) -> Vec<OoxmlProperty> {
    let mut out = Vec::new();
    for child in &rpr.children {
        let RawXmlNode::Element(el) = child else {
            continue;
        };
        if el.namespace != XmlNamespace::Wml {
            continue;
        }
        if ACCEPTED_RUN_PROPERTIES.contains(&el.local_name.as_ref()) {
            upsert_prop(&mut out, raw_elem_to_ooxml_prop(el));
        }
    }
    out
}

pub(super) fn raw_elem_to_ooxml_prop(el: &RawXmlElement) -> OoxmlProperty {
    let attrs = el
        .attributes
        .iter()
        .filter(|a| a.namespace == XmlNamespace::Wml || a.namespace == XmlNamespace::None)
        .filter(|a| is_valid_xml_text(&a.value))
        .map(|a| (a.local_name.as_ref(), a.value.as_ref()));
    OoxmlProperty::with_attrs(el.local_name.as_ref(), attrs)
}

pub(super) fn resolve_raw_hyperlink(el: &RawXmlElement, rels: &FragmentRels) -> Option<ClipLink> {
    let url = el
        .attributes
        .iter()
        .find(|a| a.namespace == XmlNamespace::Rels && a.local_name.as_ref() == "id")
        .and_then(|a| rels.links.get(a.value.as_ref()).cloned());
    let anchor = raw_wml_attr(el, "anchor")
        .filter(|a| !a.is_empty() && is_valid_xml_text(a))
        .map(ToOwned::to_owned);
    let tooltip = raw_wml_attr(el, "tooltip")
        .filter(|t| is_valid_xml_text(t))
        .map(ToOwned::to_owned);
    if url.is_none() && anchor.is_none() {
        return None;
    }
    Some(ClipLink {
        url,
        anchor,
        tooltip,
    })
}

pub(super) fn extract_raw_drawing(
    el: &RawXmlElement,
    rels: &FragmentRels,
) -> Result<Option<ClipImage>, CommandError> {
    let Some(rid) = find_raw_blip_embed(el, 0) else {
        return Ok(None);
    };
    let Some(target) = rels.image_targets.get(&rid) else {
        return Ok(None);
    };
    let Some((bytes, mime)) = rels.media.get(target) else {
        return Ok(None);
    };
    let (mut w, mut h, mut name, mut alt) = (914_400_i64, 914_400_i64, "Picture".to_owned(), None);
    walk_raw_drawing_meta(el, 0, &mut w, &mut h, &mut name, &mut alt);
    let props = extract_raw_drawing_props(el, rels);
    Ok(Some(ClipImage {
        bytes: bytes.clone(),
        content_type: mime.clone(),
        width_emu: w.clamp(9_525, MAX_DRAWING_EXTENT_EMU),
        height_emu: h.clamp(9_525, MAX_DRAWING_EXTENT_EMU),
        name,
        alt_text: alt,
        props,
    }))
}

pub(super) fn find_raw_blip_embed(el: &RawXmlElement, depth: usize) -> Option<String> {
    if depth > 16 {
        return None;
    }
    if el.local_name.as_ref() == "blip"
        && let Some(a) = el
            .attributes
            .iter()
            .find(|a| a.namespace == XmlNamespace::Rels && a.local_name.as_ref() == "embed")
    {
        return Some(a.value.to_string());
    }
    el.children.iter().find_map(|c| match c {
        RawXmlNode::Element(ce) => find_raw_blip_embed(ce, depth + 1),
        _ => None,
    })
}

pub(super) fn walk_raw_drawing_meta(
    el: &RawXmlElement,
    depth: usize,
    width: &mut i64,
    height: &mut i64,
    name: &mut String,
    alt: &mut Option<String>,
) {
    if depth > 12 {
        return;
    }
    if el.local_name.as_ref() == "extent" {
        if let Some(cx) = raw_attr(el, "cx").and_then(|v| v.parse::<i64>().ok()) {
            *width = cx;
        }
        if let Some(cy) = raw_attr(el, "cy").and_then(|v| v.parse::<i64>().ok()) {
            *height = cy;
        }
    } else if el.local_name.as_ref() == "docPr" {
        if let Some(n) = raw_attr(el, "name").filter(|s| !s.is_empty() && is_valid_xml_text(s)) {
            n.clone_into(name);
        }
        if let Some(d) = raw_attr(el, "descr").filter(|s| !s.is_empty() && is_valid_xml_text(s)) {
            *alt = Some(d.to_owned());
        }
    }
    for c in &el.children {
        if let RawXmlNode::Element(ce) = c {
            walk_raw_drawing_meta(ce, depth + 1, width, height, name, alt);
        }
    }
}

pub(super) fn parse_raw_wml_table(
    tbl: &RawXmlElement,
    rels: &FragmentRels,
    depth: usize,
) -> Result<ClipTable, CommandError> {
    let mut column_widths_twips = Vec::new();
    let mut rows = Vec::new();
    for child in &tbl.children {
        let RawXmlNode::Element(el) = child else {
            continue;
        };
        if el.namespace != XmlNamespace::Wml {
            continue;
        }
        if el.local_name.as_ref() == "tblGrid" {
            for gc in &el.children {
                if let RawXmlNode::Element(gce) = gc
                    && gce.local_name.as_ref() == "gridCol"
                    && let Some(w) = raw_wml_attr(gce, "w").and_then(|s| s.parse::<i32>().ok())
                {
                    column_widths_twips.push(w);
                }
            }
        } else if el.local_name.as_ref() == "tr" && rows.len() < MAX_TABLE_ROWS {
            let mut cells = Vec::new();
            for tc_node in &el.children {
                if let RawXmlNode::Element(tc) = tc_node
                    && tc.namespace == XmlNamespace::Wml
                    && tc.local_name.as_ref() == "tc"
                    && cells.len() < MAX_TABLE_COLS
                {
                    cells.push(parse_raw_wml_cell(tc, rels, depth + 1)?);
                }
            }
            if !cells.is_empty() {
                rows.push(cells);
            }
        }
    }
    Ok(ClipTable {
        column_widths_twips,
        rows,
    })
}

pub(super) fn parse_raw_wml_cell(
    tc: &RawXmlElement,
    rels: &FragmentRels,
    depth: usize,
) -> Result<ClipCell, CommandError> {
    let mut cell = ClipCell {
        colspan: 1,
        rowspan: 1,
        ..Default::default()
    };
    for child in &tc.children {
        let RawXmlNode::Element(el) = child else {
            continue;
        };
        if el.namespace != XmlNamespace::Wml {
            continue;
        }
        if el.local_name.as_ref() == "tcPr" {
            for pr in &el.children {
                let RawXmlNode::Element(pre) = pr else {
                    continue;
                };
                if pre.local_name.as_ref() == "gridSpan"
                    && let Some(gs) = raw_wml_attr(pre, "val").and_then(|v| v.parse::<usize>().ok())
                {
                    cell.colspan = gs.clamp(1, MAX_TABLE_COLS);
                } else if pre.local_name.as_ref() == "shd" {
                    cell.fill_hex = raw_wml_attr(pre, "fill").and_then(normalize_hex_color);
                } else if pre.local_name.as_ref() == "vAlign" {
                    cell.v_align = raw_wml_attr(pre, "val").and_then(|v| match v {
                        "top" => Some(TableCellVerticalAlignment::Top),
                        "center" => Some(TableCellVerticalAlignment::Center),
                        "bottom" => Some(TableCellVerticalAlignment::Bottom),
                        _ => None,
                    });
                }
            }
        } else if el.local_name.as_ref() == "p" {
            cell.paragraphs
                .push(parse_raw_wml_para(el, rels, depth + 1)?);
        }
    }
    if cell.paragraphs.is_empty() {
        cell.paragraphs.push(ClipParagraph::default());
    }
    Ok(cell)
}

pub(super) fn raw_attr<'a>(el: &'a RawXmlElement, name: &str) -> Option<&'a str> {
    el.attributes
        .iter()
        .find(|a| a.local_name.as_ref() == name)
        .map(|a| a.value.as_ref())
}

pub(super) fn raw_wml_attr<'a>(el: &'a RawXmlElement, name: &str) -> Option<&'a str> {
    el.attributes
        .iter()
        .find(|a| {
            a.local_name.as_ref() == name
                && (a.namespace == XmlNamespace::Wml || a.namespace == XmlNamespace::None)
        })
        .map(|a| a.value.as_ref())
}

pub(super) fn parse_word_html(html: &str) -> Result<ClipDocument, CommandError> {
    reject_suspicious_doctype_or_entity(html)?;
    let fragment = extract_cf_html_fragment(html);

    let mut reader = Reader::from_str(fragment);
    reader.config_mut().check_end_names = false;
    reader.config_mut().allow_unmatched_ends = true;

    let mut state = HtmlParseState {
        stack: Vec::new(),
        node_count: 0,
        total_image_bytes: 0,
        blocks: Vec::new(),
        active_para: None,
        active_table: None,
        table_depth: 0,
    };

    loop {
        let event = reader
            .read_event()
            .map_err(|e| CommandError::BadRequest(format!("malformed clipboard HTML: {e}")))?;
        match event {
            Event::Eof => break,
            Event::DocType(d) => validate_html_doctype_str(d.as_ref())?,
            Event::Start(e) => handle_html_start(&e, false, &mut state)?,
            Event::Empty(e) => handle_html_start(&e, true, &mut state)?,
            Event::End(e) => handle_html_end(e.name().as_ref(), &mut state),
            Event::Text(t) => {
                if !state.is_ignored() {
                    let text = t.xml10_content();
                    handle_html_text(&text, &mut state);
                }
            }
            Event::CData(c) => {
                if !state.is_ignored() {
                    handle_html_text(c.as_ref(), &mut state);
                }
            }
            Event::GeneralRef(r) => {
                if !state.is_ignored() {
                    let resolved = resolve_html_entity(r.as_ref())?;
                    handle_html_text(&resolved, &mut state);
                }
            }
            Event::Comment(_) | Event::Decl(_) | Event::PI(_) => {}
        }
    }

    state.flush_active_para(false);
    finish_html_table(&mut state);
    Ok(ClipDocument {
        blocks: state.blocks,
    })
}

pub(super) fn reject_suspicious_doctype_or_entity(html: &str) -> Result<(), CommandError> {
    let prefix_end = html.floor_char_boundary(html.len().min(4096));
    let lower = html[..prefix_end].to_ascii_lowercase();
    if lower.contains("<!entity")
        || (lower.contains("<!doctype") && (lower.contains('[') || lower.contains("system ")))
    {
        return Err(CommandError::BadRequest(
            "blocked DTD/ENTITY declaration in clipboard HTML".to_owned(),
        ));
    }
    Ok(())
}

pub(super) fn validate_html_doctype_str(text: &str) -> Result<(), CommandError> {
    let lower = text.to_ascii_lowercase();
    if lower.contains('[')
        || lower.contains("<!entity")
        || lower.contains("system")
        || lower.contains("element")
        || lower.contains("attlist")
        || lower.contains("notation")
    {
        return Err(CommandError::BadRequest(
            "blocked unsafe DOCTYPE subset in clipboard HTML".to_owned(),
        ));
    }
    Ok(())
}

pub(super) fn extract_cf_html_fragment(html: &str) -> &str {
    const START: &str = "<!--StartFragment-->";
    const END: &str = "<!--EndFragment-->";
    if let Some(s) = html.find(START)
        && let Some(rel_e) = html[s + START.len()..].find(END)
    {
        return &html[s + START.len()..s + START.len() + rel_e];
    }
    html
}

pub(super) fn is_void_html_tag(tag: &str) -> bool {
    matches!(
        tag,
        "area"
            | "base"
            | "br"
            | "col"
            | "embed"
            | "hr"
            | "img"
            | "input"
            | "link"
            | "meta"
            | "param"
            | "source"
            | "track"
            | "wbr"
    )
}

pub(super) fn is_ignored_html_tag(tag: &str) -> bool {
    matches!(
        tag,
        "script"
            | "style"
            | "iframe"
            | "frame"
            | "frameset"
            | "object"
            | "embed"
            | "applet"
            | "noscript"
            | "template"
            | "head"
            | "title"
            | "svg"
            | "math"
            | "textarea"
            | "select"
            | "option"
    )
}

pub(super) fn handle_html_start(
    e: &quick_xml::events::BytesStart<'_>,
    empty_tag: bool,
    state: &mut HtmlParseState,
) -> Result<(), CommandError> {
    state.node_count += 1;
    if state.node_count > MAX_CLIPBOARD_NODES {
        return Err(CommandError::PayloadTooLarge(format!(
            "clipboard HTML node count exceeds {MAX_CLIPBOARD_NODES}"
        )));
    }

    let tag = e.name().as_ref().to_ascii_lowercase();
    let is_void = empty_tag || is_void_html_tag(&tag);
    if !is_void && state.stack.len() >= MAX_CLIPBOARD_HTML_DEPTH {
        return Err(CommandError::PayloadTooLarge(format!(
            "clipboard HTML nesting exceeds {MAX_CLIPBOARD_HTML_DEPTH}"
        )));
    }

    let ignored = state.is_ignored() || is_ignored_html_tag(&tag);
    if ignored {
        if !is_void {
            state.stack.push(HtmlStyleFrame {
                tag,
                rpr: Vec::new(),
                link: None,
                ignored: true,
            });
        }
        return Ok(());
    }

    let frame = build_html_frame(&tag, e, state)?;
    if tag == "br" {
        let rpr = state.effective_rpr();
        let link = state.effective_link();
        state.push_inline(ClipInline::Break { rpr, link });
    } else if tag == "img" {
        if let Some(img) = parse_html_img(e, &mut state.total_image_bytes)? {
            state.push_inline(ClipInline::Image(Box::new(img)));
        }
    } else if matches!(
        tag.as_str(),
        "p" | "div" | "li" | "blockquote" | "h1" | "h2" | "h3" | "h4" | "h5" | "h6"
    ) {
        state.flush_active_para(false);
        let ppr = extract_html_block_ppr(&tag, e);
        state.active_para = Some(ClipParagraph {
            ppr,
            items: Vec::new(),
        });
    } else if tag == "table" {
        if !is_void {
            state.table_depth += 1;
            if state.table_depth == 1 && state.active_table.is_none() {
                state.flush_active_para(false);
                state.active_table = Some(HtmlTableBuilder {
                    rows: Vec::new(),
                    in_row: false,
                    current_cell: None,
                });
            }
        }
    } else if tag == "tr" {
        if state.table_depth == 1 {
            start_html_table_row(state);
        }
    } else if (tag == "td" || tag == "th") && state.table_depth == 1 {
        start_html_table_cell(e, state);
    }

    if !is_void {
        state.stack.push(frame);
    }
    Ok(())
}

pub(super) fn handle_html_end(raw_name: &str, state: &mut HtmlParseState) {
    let tag = raw_name.to_ascii_lowercase();
    if let Some(pos) = state.stack.iter().rposition(|f| f.tag == tag) {
        let popped: Vec<_> = state.stack.drain(pos..).collect();
        for f in popped.into_iter().rev() {
            if f.ignored {
                continue;
            }
            if matches!(
                f.tag.as_str(),
                "p" | "div" | "li" | "blockquote" | "h1" | "h2" | "h3" | "h4" | "h5" | "h6"
            ) {
                state.flush_active_para(true);
            } else if f.tag == "td" || f.tag == "th" {
                if state.table_depth == 1 {
                    finish_html_table_cell(state);
                }
            } else if f.tag == "tr" {
                if state.table_depth == 1 {
                    finish_html_table_row(state);
                }
            } else if f.tag == "table" {
                if state.table_depth == 1 {
                    finish_html_table(state);
                }
                state.table_depth = state.table_depth.saturating_sub(1);
            }
        }
    }
}

pub(super) fn build_html_frame(
    tag: &str,
    e: &quick_xml::events::BytesStart<'_>,
    _state: &mut HtmlParseState,
) -> Result<HtmlStyleFrame, CommandError> {
    let mut rpr = tag_default_rpr(tag);
    let mut link = None;
    for attr in e.attributes().flatten() {
        let key = attr.key.as_ref().to_ascii_lowercase();
        if key.starts_with("on") || matches!(key.as_str(), "srcdoc" | "formaction") {
            continue;
        }
        let val = attr
            .normalized_value(XmlVersion::Implicit1_0)
            .unwrap_or_default();
        if key == "style" {
            parse_inline_css_into_rpr(&val, &mut rpr);
        } else if key == "href" && tag == "a" {
            if let Some(safe) = sanitize_hyperlink_url(&val) {
                link = Some(ClipLink {
                    url: Some(safe),
                    anchor: None,
                    tooltip: None,
                });
            }
        } else if tag == "font" && key == "face" {
            if let Some(fam) = sanitize_css_font_family(&val) {
                upsert_prop(
                    &mut rpr,
                    OoxmlProperty::with_attrs(
                        "rFonts",
                        [("ascii", fam.as_str()), ("hAnsi", fam.as_str())],
                    ),
                );
            }
        } else if tag == "font"
            && key == "color"
            && let Some(hex) = parse_css_color(&val)
        {
            upsert_prop(&mut rpr, OoxmlProperty::val("color", hex));
        }
    }
    Ok(HtmlStyleFrame {
        tag: tag.to_owned(),
        rpr,
        link,
        ignored: false,
    })
}
