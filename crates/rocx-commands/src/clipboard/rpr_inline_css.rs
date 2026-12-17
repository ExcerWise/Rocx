use super::*;

pub(super) fn extract_drawing_image(
    pkg: &OoxmlPackage,
    part_id: &PartId,
    drawing: &OoxmlElement,
) -> Result<Option<ClipImage>, CommandError> {
    let Some(blip_rid) = find_blip_embed_rid(drawing, 0) else {
        return Ok(None);
    };
    let Some(rel) = pkg.relationships().find_by_id(Some(part_id), &blip_rid) else {
        return Ok(None);
    };
    if rel.target_mode != TargetMode::Internal {
        return Ok(None);
    }
    let Ok(target_part) = resolve_internal_target(Some(part_id), &rel.raw_target) else {
        return Ok(None);
    };
    let Some(raw) = pkg.raw_part(&target_part) else {
        return Ok(None);
    };
    if raw.len() > MAX_CLIPBOARD_IMAGE_BYTES {
        return Err(CommandError::PayloadTooLarge(format!(
            "clipboard image exceeds {MAX_CLIPBOARD_IMAGE_BYTES} bytes"
        )));
    }
    let Some(content_type) = detect_raster_mime(raw) else {
        return Ok(None);
    };
    if decode_raster_image(raw).is_err() {
        return Ok(None);
    }
    let (width_emu, height_emu, name, alt_text) = extract_drawing_geometry_and_meta(drawing);
    Ok(Some(ClipImage {
        bytes: raw.to_vec(),
        content_type: content_type.to_owned(),
        width_emu,
        height_emu,
        name,
        alt_text,
    }))
}

pub(super) fn find_blip_embed_rid(elem: &OoxmlElement, depth: usize) -> Option<String> {
    if depth > 16 {
        return None;
    }
    if elem.local_name.as_ref() == "blip"
        && let Some(rid) = elem.attr(&XmlNamespace::Rels, "embed")
    {
        return Some(rid.to_owned());
    }
    elem.children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find_map(|c| find_blip_embed_rid(c, depth + 1))
}

pub(super) fn extract_drawing_geometry_and_meta(
    drawing: &OoxmlElement,
) -> (i64, i64, String, Option<String>) {
    let mut width = 914_400_i64;
    let mut height = 914_400_i64;
    let mut name = "Picture".to_owned();
    let mut alt_text = None;
    walk_drawing_meta(
        drawing,
        0,
        &mut width,
        &mut height,
        &mut name,
        &mut alt_text,
    );
    (width.max(9_525), height.max(9_525), name, alt_text)
}

pub(super) fn walk_drawing_meta(
    elem: &OoxmlElement,
    depth: usize,
    width: &mut i64,
    height: &mut i64,
    name: &mut String,
    alt_text: &mut Option<String>,
) {
    if depth > 12 {
        return;
    }
    if elem.local_name.as_ref() == "extent" {
        if let Some(cx) = elem
            .attr(&XmlNamespace::None, "cx")
            .and_then(|v| v.parse::<i64>().ok())
        {
            *width = cx;
        }
        if let Some(cy) = elem
            .attr(&XmlNamespace::None, "cy")
            .and_then(|v| v.parse::<i64>().ok())
        {
            *height = cy;
        }
    } else if elem.local_name.as_ref() == "docPr" {
        if let Some(n) = elem.attr(&XmlNamespace::None, "name")
            && !n.is_empty()
            && is_valid_xml_text(n)
        {
            n.clone_into(name);
        }
        if let Some(d) = elem.attr(&XmlNamespace::None, "descr")
            && !d.is_empty()
            && is_valid_xml_text(d)
        {
            *alt_text = Some(d.to_owned());
        }
    }
    for child in &elem.children {
        if let Some(ce) = child.as_element() {
            walk_drawing_meta(ce, depth + 1, width, height, name, alt_text);
        }
    }
}

pub(super) fn detect_raster_mime(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]) {
        Some("image/png")
    } else if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        Some("image/jpeg")
    } else if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        Some("image/gif")
    } else if bytes.len() >= 12 && bytes.starts_with(b"RIFF") && &bytes[8..12] == b"WEBP" {
        Some("image/webp")
    } else if bytes.starts_with(&[0xFF, 0x0A])
        || bytes.starts_with(&[
            0x00, 0x00, 0x00, 0x0C, b'J', b'X', b'L', b' ', 0x0D, 0x0A, 0x87, 0x0A,
        ])
    {
        Some("image/jxl")
    } else {
        None
    }
}

pub(super) fn build_payload_from_clip_doc(
    doc: &ClipDocument,
    png_bytes: Option<Vec<u8>>,
) -> Result<ClipboardPayload, CommandError> {
    let plain_text = render_plain_text(doc)?;
    let word_html = render_word_html(doc)?;
    let ooxml_fragment = render_ooxml_fragment(doc)?;
    Ok(ClipboardPayload {
        plain_text: Some(plain_text),
        word_html: Some(word_html),
        ooxml_fragment: Some(ooxml_fragment),
        png_bytes,
    })
}

pub(super) fn push_bounded_str(dst: &mut String, chunk: &str) -> Result<(), CommandError> {
    if dst.len().saturating_add(chunk.len()) > MAX_CLIPBOARD_BYTES {
        return Err(CommandError::PayloadTooLarge(format!(
            "clipboard payload exceeds {MAX_CLIPBOARD_BYTES} bytes"
        )));
    }
    dst.push_str(chunk);
    Ok(())
}

pub(super) fn render_plain_text(doc: &ClipDocument) -> Result<String, CommandError> {
    let mut out = String::new();
    for (idx, block) in doc.blocks.iter().enumerate() {
        if idx > 0 {
            push_bounded_str(&mut out, "\n")?;
        }
        match block {
            ClipBlock::Paragraph(p) => append_para_plain(p, &mut out)?,
            ClipBlock::Table(tbl) => {
                for (r_idx, row) in tbl.rows.iter().enumerate() {
                    if r_idx > 0 {
                        push_bounded_str(&mut out, "\n")?;
                    }
                    for (c_idx, cell) in row.iter().enumerate() {
                        if c_idx > 0 {
                            push_bounded_str(&mut out, "\t")?;
                        }
                        for (p_idx, p) in cell.paragraphs.iter().enumerate() {
                            if p_idx > 0 {
                                push_bounded_str(&mut out, " ")?;
                            }
                            append_para_plain(p, &mut out)?;
                        }
                    }
                }
            }
        }
    }
    Ok(out)
}

pub(super) fn append_para_plain(p: &ClipParagraph, out: &mut String) -> Result<(), CommandError> {
    for item in &p.items {
        match item {
            ClipInline::Run { text, .. } => push_bounded_str(out, text)?,
            ClipInline::Tab { .. } => push_bounded_str(out, "\t")?,
            ClipInline::Break { .. } => push_bounded_str(out, "\n")?,
            ClipInline::Image(_) => {}
        }
    }
    Ok(())
}

pub(super) fn render_word_html(doc: &ClipDocument) -> Result<String, CommandError> {
    let mut out = String::from(
        "<!DOCTYPE html><html><head><meta charset=\"utf-8\"></head><body><!--StartFragment-->",
    );
    for block in &doc.blocks {
        match block {
            ClipBlock::Paragraph(p) => render_html_para(p, &mut out)?,
            ClipBlock::Table(tbl) => render_html_table(tbl, &mut out)?,
        }
    }
    push_bounded_str(&mut out, "<!--EndFragment--></body></html>")?;
    Ok(out)
}

pub(super) fn render_html_para(p: &ClipParagraph, out: &mut String) -> Result<(), CommandError> {
    let mut style = String::new();
    for prop in &p.ppr {
        if prop.local_name == "jc"
            && let Some(val) = prop.attributes.get("val")
        {
            let align = match val.as_str() {
                "center" => "center",
                "right" | "end" => "right",
                "both" | "distribute" => "justify",
                _ => "left",
            };
            let _ = write!(style, "text-align:{align};");
        } else if prop.local_name == "shd"
            && let Some(fill) = prop
                .attributes
                .get("fill")
                .and_then(|f| normalize_hex_color(f))
        {
            let _ = write!(style, "background-color:#{fill};");
        }
    }
    if style.is_empty() {
        push_bounded_str(out, "<p>")?;
    } else {
        push_bounded_str(out, "<p style=\"")?;
        push_bounded_str(out, &style)?;
        push_bounded_str(out, "\">")?;
    }

    for item in &p.items {
        render_html_inline(item, out)?;
    }
    push_bounded_str(out, "</p>")
}

pub(super) fn render_html_inline(item: &ClipInline, out: &mut String) -> Result<(), CommandError> {
    match item {
        ClipInline::Run { text, rpr, link } => render_html_linked_run(
            link.as_ref(),
            rpr,
            |dst| push_bounded_str(dst, &escape_html_text(text)?),
            out,
        ),
        ClipInline::Tab { rpr, link } => {
            render_html_linked_run(link.as_ref(), rpr, |dst| push_bounded_str(dst, "&#9;"), out)
        }
        ClipInline::Break { rpr, link } => render_html_linked_run(
            link.as_ref(),
            rpr,
            |dst| push_bounded_str(dst, "<br/>"),
            out,
        ),
        ClipInline::Image(img) => {
            let est_b64 = img.bytes.len().div_ceil(3).saturating_mul(4);
            if out.len().saturating_add(est_b64) > MAX_CLIPBOARD_BYTES {
                return Err(CommandError::PayloadTooLarge(format!(
                    "clipboard payload exceeds {MAX_CLIPBOARD_BYTES} bytes"
                )));
            }
            let b64 = BASE64_STANDARD.encode(&img.bytes);
            let px_w = (img.width_emu / EMU_PER_PX).max(1);
            let px_h = (img.height_emu / EMU_PER_PX).max(1);
            let alt = escape_html_attr(img.alt_text.as_deref().unwrap_or(&img.name))?;
            let tag = format!(
                "<img src=\"data:{};base64,{}\" width=\"{}\" height=\"{}\" alt=\"{}\"/>",
                img.content_type, b64, px_w, px_h, alt
            );
            push_bounded_str(out, &tag)
        }
    }
}

pub(super) fn render_html_linked_run<F>(
    link: Option<&ClipLink>,
    rpr: &[OoxmlProperty],
    write_inner: F,
    out: &mut String,
) -> Result<(), CommandError>
where
    F: FnOnce(&mut String) -> Result<(), CommandError>,
{
    let safe_url = link
        .and_then(|l| l.url.as_deref())
        .and_then(sanitize_hyperlink_url);
    if let Some(url) = &safe_url {
        push_bounded_str(out, "<a href=\"")?;
        push_bounded_str(out, &escape_html_attr(url)?)?;
        push_bounded_str(out, "\">")?;
    }
    let style = rpr_to_inline_css(rpr);
    let has_span = !style.is_empty();
    if has_span {
        push_bounded_str(out, "<span style=\"")?;
        push_bounded_str(out, &style)?;
        push_bounded_str(out, "\">")?;
    }
    write_inner(out)?;
    if has_span {
        push_bounded_str(out, "</span>")?;
    }
    if safe_url.is_some() {
        push_bounded_str(out, "</a>")?;
    }
    Ok(())
}

pub(super) fn rpr_to_inline_css(rpr: &[OoxmlProperty]) -> String {
    let mut style = String::new();
    for p in rpr {
        match p.local_name.as_str() {
            "b" if is_toggle_on(p) => style.push_str("font-weight:bold;"),
            "i" if is_toggle_on(p) => style.push_str("font-style:italic;"),
            "u" if p.attributes.get("val").map(String::as_str) != Some("none") => {
                style.push_str("text-decoration:underline;");
            }
            "strike" | "dstrike" if is_toggle_on(p) => {
                style.push_str("text-decoration:line-through;")
            }
            "color" => {
                if let Some(c) = p.attributes.get("val").and_then(|v| normalize_hex_color(v)) {
                    let _ = write!(style, "color:#{c};");
                }
            }
            "highlight" => {
                if let Some(val) = p.attributes.get("val")
                    && let Some(hex) = highlight_name_to_hex(val)
                {
                    let _ = write!(style, "background-color:#{hex};");
                }
            }
            "sz" => {
                if let Some(hp) = p.attributes.get("val").and_then(|v| v.parse::<u32>().ok()) {
                    let whole = hp / 2;
                    let half = (hp % 2) * 5;
                    let _ = write!(style, "font-size:{whole}.{half}pt;");
                }
            }
            "rFonts" => {
                if let Some(fam) = p
                    .attributes
                    .get("ascii")
                    .or_else(|| p.attributes.get("hAnsi"))
                    .and_then(|f| sanitize_css_font_family(f))
                {
                    let _ = write!(style, "font-family:'{fam}';");
                }
            }
            "vertAlign" => {
                if let Some(v) = p.attributes.get("val") {
                    if v == "superscript" {
                        style.push_str("vertical-align:super;");
                    } else if v == "subscript" {
                        style.push_str("vertical-align:sub;");
                    }
                }
            }
            _ => {}
        }
    }
    style
}

pub(super) fn render_html_table(tbl: &ClipTable, out: &mut String) -> Result<(), CommandError> {
    push_bounded_str(out, "<table><tbody>")?;
    for row in &tbl.rows {
        push_bounded_str(out, "<tr>")?;
        for cell in row {
            push_bounded_str(out, "<td")?;
            if cell.colspan > 1 {
                let _ = write!(out, " colspan=\"{}\"", cell.colspan);
            }
            if cell.rowspan > 1 {
                let _ = write!(out, " rowspan=\"{}\"", cell.rowspan);
            }
            if let Some(hex) = cell.fill_hex.as_deref().and_then(normalize_hex_color) {
                let _ = write!(out, " style=\"background-color:#{hex};\"");
            }
            push_bounded_str(out, ">")?;
            for p in &cell.paragraphs {
                render_html_para(p, out)?;
            }
            push_bounded_str(out, "</td>")?;
        }
        push_bounded_str(out, "</tr>")?;
    }
    push_bounded_str(out, "</tbody></table>")
}

pub(super) fn render_ooxml_fragment(doc: &ClipDocument) -> Result<String, CommandError> {
    let mut body = String::new();
    let mut rels = OoxmlExportRels::new();
    for block in &doc.blocks {
        match block {
            ClipBlock::Paragraph(p) => render_wml_para(p, &mut rels, &mut body)?,
            ClipBlock::Table(tbl) => render_wml_table(tbl, &mut rels, &mut body)?,
        }
    }

    let mut out = String::with_capacity(
        body.len()
            .saturating_add(rels.rels_xml.len())
            .saturating_add(rels.media_parts_xml.len())
            .saturating_add(512),
    );
    let _ = write!(
        out,
        "<pkg:package xmlns:pkg=\"{PKG_NS}\"><pkg:part pkg:name=\"/word/document.xml\" pkg:contentType=\"application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml\"><pkg:xmlData><w:document xmlns:w=\"{WML_NS}\" xmlns:r=\"{R_NS}\"><w:body>"
    );
    push_bounded_str(&mut out, &body)?;
    push_bounded_str(&mut out, "</w:body></w:document></pkg:xmlData></pkg:part>")?;
    if !rels.rels_xml.is_empty() {
        push_bounded_str(
            &mut out,
            "<pkg:part pkg:name=\"/word/_rels/document.xml.rels\" pkg:contentType=\"application/vnd.openxmlformats-package.relationships+xml\"><pkg:xmlData><Relationships xmlns=\"",
        )?;
        push_bounded_str(&mut out, RELS_NS)?;
        push_bounded_str(&mut out, "\">")?;
        push_bounded_str(&mut out, &rels.rels_xml)?;
        push_bounded_str(&mut out, "</Relationships></pkg:xmlData></pkg:part>")?;
    }
    push_bounded_str(&mut out, &rels.media_parts_xml)?;
    push_bounded_str(&mut out, "</pkg:package>")?;
    Ok(out)
}

pub(super) fn render_wml_para(
    p: &ClipParagraph,
    rels: &mut OoxmlExportRels,
    out: &mut String,
) -> Result<(), CommandError> {
    push_bounded_str(out, "<w:p>")?;
    if !p.ppr.is_empty() {
        push_bounded_str(out, "<w:pPr>")?;
        for prop in &p.ppr {
            render_wml_prop(prop, out)?;
        }
        push_bounded_str(out, "</w:pPr>")?;
    }

    for item in &p.items {
        render_wml_inline(item, rels, out)?;
    }
    push_bounded_str(out, "</w:p>")
}

pub(super) fn render_wml_prop(prop: &OoxmlProperty, out: &mut String) -> Result<(), CommandError> {
    push_bounded_str(out, "<w:")?;
    push_bounded_str(out, &prop.local_name)?;
    for (k, v) in &prop.attributes {
        let escaped = escape_html_attr(v)?;
        let _ = write!(out, " w:{k}=\"{escaped}\"");
    }
    push_bounded_str(out, "/>")
}

pub(super) fn render_wml_inline(
    item: &ClipInline,
    rels: &mut OoxmlExportRels,
    out: &mut String,
) -> Result<(), CommandError> {
    match item {
        ClipInline::Run { text, rpr, link } => {
            render_wml_in_optional_link(link.as_ref(), rels, out, |dst| {
                push_bounded_str(dst, "<w:r>")?;
                render_wml_rpr(rpr, dst)?;
                push_bounded_str(dst, "<w:t xml:space=\"preserve\">")?;
                push_bounded_str(dst, &escape_html_text(text)?)?;
                push_bounded_str(dst, "</w:t></w:r>")
            })
        }
        ClipInline::Tab { rpr, link } => {
            render_wml_in_optional_link(link.as_ref(), rels, out, |dst| {
                push_bounded_str(dst, "<w:r>")?;
                render_wml_rpr(rpr, dst)?;
                push_bounded_str(dst, "<w:tab/></w:r>")
            })
        }
        ClipInline::Break { rpr, link } => {
            render_wml_in_optional_link(link.as_ref(), rels, out, |dst| {
                push_bounded_str(dst, "<w:r>")?;
                render_wml_rpr(rpr, dst)?;
                push_bounded_str(dst, "<w:br/></w:r>")
            })
        }
        ClipInline::Image(img) => {
            let rid = rels.alloc_image(img, out.len())?;
            let name_attr = escape_html_attr(&img.name)?;
            let descr_attr = match img.alt_text.as_deref() {
                Some(d) => format!(" descr=\"{}\"", escape_html_attr(d)?),
                None => String::new(),
            };
            let xml = format!(
                "<w:r><w:drawing><wp:inline xmlns:wp=\"http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing\"><wp:extent cx=\"{}\" cy=\"{}\"/><wp:docPr id=\"1\" name=\"{name_attr}\"{descr_attr}/><a:graphic xmlns:a=\"http://schemas.openxmlformats.org/drawingml/2006/main\"><a:graphicData uri=\"http://schemas.openxmlformats.org/drawingml/2006/picture\"><pic:pic xmlns:pic=\"http://schemas.openxmlformats.org/drawingml/2006/picture\"><pic:nvPicPr><pic:cNvPr id=\"1\" name=\"{name_attr}\"/><pic:cNvPicPr/></pic:nvPicPr><pic:blipFill><a:blip r:embed=\"{rid}\"/><a:stretch><a:fillRect/></a:stretch></pic:blipFill><pic:spPr><a:xfrm><a:off x=\"0\" y=\"0\"/><a:ext cx=\"{}\" cy=\"{}\"/></a:xfrm></pic:spPr></pic:pic></a:graphicData></a:graphic></wp:inline></w:drawing></w:r>",
                img.width_emu, img.height_emu, img.width_emu, img.height_emu
            );
            push_bounded_str(out, &xml)
        }
    }
}

pub(super) fn render_wml_rpr(rpr: &[OoxmlProperty], out: &mut String) -> Result<(), CommandError> {
    if rpr.is_empty() {
        return Ok(());
    }
    push_bounded_str(out, "<w:rPr>")?;
    for p in rpr {
        render_wml_prop(p, out)?;
    }
    push_bounded_str(out, "</w:rPr>")
}

pub(super) fn render_wml_in_optional_link<F>(
    link: Option<&ClipLink>,
    rels: &mut OoxmlExportRels,
    out: &mut String,
    write_run: F,
) -> Result<(), CommandError>
where
    F: FnOnce(&mut String) -> Result<(), CommandError>,
{
    let open = if let Some(l) = link {
        let mut attrs = String::new();
        if let Some(safe) = l.url.as_deref().and_then(sanitize_hyperlink_url) {
            let rid = rels.alloc_hyperlink(&safe)?;
            let _ = write!(attrs, " r:id=\"{rid}\"");
        }
        if let Some(a) = &l.anchor {
            let _ = write!(attrs, " w:anchor=\"{}\"", escape_html_attr(a)?);
        }
        if let Some(t) = &l.tooltip {
            let _ = write!(attrs, " w:tooltip=\"{}\"", escape_html_attr(t)?);
        }
        if attrs.is_empty() {
            false
        } else {
            push_bounded_str(out, "<w:hyperlink")?;
            push_bounded_str(out, &attrs)?;
            push_bounded_str(out, ">")?;
            true
        }
    } else {
        false
    };
    write_run(out)?;
    if open {
        push_bounded_str(out, "</w:hyperlink>")?;
    }
    Ok(())
}

pub(super) fn render_wml_table(
    tbl: &ClipTable,
    rels: &mut OoxmlExportRels,
    out: &mut String,
) -> Result<(), CommandError> {
    push_bounded_str(out, "<w:tbl><w:tblGrid>")?;
    for w in &tbl.column_widths_twips {
        let _ = write!(out, "<w:gridCol w:w=\"{w}\"/>");
    }
    push_bounded_str(out, "</w:tblGrid>")?;
    for row in &tbl.rows {
        push_bounded_str(out, "<w:tr>")?;
        for cell in row {
            push_bounded_str(out, "<w:tc><w:tcPr>")?;
            if cell.colspan > 1 {
                let _ = write!(out, "<w:gridSpan w:val=\"{}\"/>", cell.colspan);
            }
            if let Some(fill) = cell.fill_hex.as_deref().and_then(normalize_hex_color) {
                let _ = write!(
                    out,
                    "<w:shd w:val=\"clear\" w:color=\"auto\" w:fill=\"{fill}\"/>"
                );
            }
            if let Some(va) = cell.v_align {
                let s = match va {
                    TableCellVerticalAlignment::Top => "top",
                    TableCellVerticalAlignment::Center => "center",
                    TableCellVerticalAlignment::Bottom => "bottom",
                };
                let _ = write!(out, "<w:vAlign w:val=\"{s}\"/>");
            }
            push_bounded_str(out, "</w:tcPr>")?;
            for p in &cell.paragraphs {
                render_wml_para(p, rels, out)?;
            }
            push_bounded_str(out, "</w:tc>")?;
        }
        push_bounded_str(out, "</w:tr>")?;
    }
    push_bounded_str(out, "</w:tbl>")
}

pub(super) fn enforce_payload_pre_bounds(payload: &ClipboardPayload) -> Result<(), CommandError> {
    if let Some(s) = &payload.plain_text
        && s.len() > MAX_CLIPBOARD_BYTES
    {
        return Err(CommandError::PayloadTooLarge(format!(
            "plainText clipboard payload exceeds {MAX_CLIPBOARD_BYTES} bytes"
        )));
    }
    if let Some(s) = &payload.word_html
        && s.len() > MAX_CLIPBOARD_BYTES
    {
        return Err(CommandError::PayloadTooLarge(format!(
            "wordHtml clipboard payload exceeds {MAX_CLIPBOARD_BYTES} bytes"
        )));
    }
    if let Some(s) = &payload.ooxml_fragment
        && s.len() > MAX_CLIPBOARD_BYTES
    {
        return Err(CommandError::PayloadTooLarge(format!(
            "ooxmlFragment clipboard payload exceeds {MAX_CLIPBOARD_BYTES} bytes"
        )));
    }
    if let Some(b) = &payload.png_bytes
        && b.len() > MAX_CLIPBOARD_IMAGE_BYTES
    {
        return Err(CommandError::PayloadTooLarge(format!(
            "pngBytes clipboard payload exceeds {MAX_CLIPBOARD_IMAGE_BYTES} bytes"
        )));
    }
    Ok(())
}

pub(super) fn ensure_paste_editable(session: &EditorSession) -> Result<(), CommandError> {
    let prot = read_document_protection(session.package());
    if prot.enforced
        && matches!(
            prot.edit,
            rocx_store::DocumentProtectionEdit::ReadOnly
                | rocx_store::DocumentProtectionEdit::Comments
        )
    {
        return Err(CommandError::Rejected(StoreRejection::DocumentProtected));
    }
    if let Some(key) = check_selection_editable(session) {
        if key == "disabledReason.contentLocked" {
            return Err(CommandError::Rejected(StoreRejection::ContentControlLocked));
        }
        return Err(CommandError::Rejected(StoreRejection::DocumentProtected));
    }
    Ok(())
}

pub(super) fn parse_payload_by_priority(
    payload: &ClipboardPayload,
    mode: PasteMode,
    limits: &ResourceLimits,
) -> Result<ClipDocument, CommandError> {
    if mode == PasteMode::KeepTextOnly
        && let Some(plain) = payload.plain_text.as_deref()
        && !plain.is_empty()
    {
        return Ok(parse_plain_text(plain));
    }

    if let Some(xml) = payload.ooxml_fragment.as_deref()
        && !xml.trim().is_empty()
    {
        return parse_ooxml_fragment(xml, limits);
    }
    if let Some(html) = payload.word_html.as_deref()
        && !html.trim().is_empty()
    {
        return parse_word_html(html);
    }
    if let Some(png) = payload.png_bytes.as_deref()
        && !png.is_empty()
    {
        return parse_png_bytes(png);
    }
    if let Some(plain) = payload.plain_text.as_deref()
        && !plain.is_empty()
    {
        return Ok(parse_plain_text(plain));
    }
    Ok(ClipDocument::default())
}

pub(super) fn parse_ooxml_fragment(
    xml: &str,
    base_limits: &ResourceLimits,
) -> Result<ClipDocument, CommandError> {
    let mut limits = *base_limits;
    limits.max_part_bytes = limits.max_part_bytes.min(MAX_CLIPBOARD_BYTES);
    limits.max_xml_nodes = limits.max_xml_nodes.min(MAX_CLIPBOARD_NODES);
    limits.max_xml_depth = limits.max_xml_depth.min(MAX_CLIPBOARD_HTML_DEPTH);

    let root = read_xml_bounded(xml.as_bytes(), &limits)
        .map_err(|e| CommandError::BadRequest(format!("invalid OOXML clipboard fragment: {e}")))?;

    let mut rels = FragmentRels::default();
    let mut blocks = Vec::new();

    if root.local_name.as_ref() == "package" {
        parse_xml_package_parts(&root, &mut rels, &mut blocks)?;
    } else if root.local_name.as_ref() == "document" {
        for child in &root.children {
            if let RawXmlNode::Element(body) = child
                && body.local_name.as_ref() == "body"
            {
                parse_raw_wml_blocks(&body.children, &rels, &mut blocks, 0)?;
            }
        }
    } else if root.local_name.as_ref() == "body" {
        parse_raw_wml_blocks(&root.children, &rels, &mut blocks, 0)?;
    } else if root.local_name.as_ref() == "p" {
        blocks.push(ClipBlock::Paragraph(parse_raw_wml_para(&root, &rels, 0)?));
    } else if root.local_name.as_ref() == "tbl" {
        blocks.push(ClipBlock::Table(parse_raw_wml_table(&root, &rels, 0)?));
    } else {
        return Err(CommandError::BadRequest(format!(
            "unsupported OOXML fragment root `<{}>`",
            root.local_name
        )));
    }

    Ok(ClipDocument { blocks })
}
