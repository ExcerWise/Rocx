use super::{
    BASE64_STANDARD, CaretPosition, ClipBlock, ClipCell, ClipDocument, ClipImage, ClipImageProps,
    ClipInline, ClipParagraph, ClipTable, CommandError, Cow, DocumentSelection, EMU_PER_PX,
    EditorSession, HtmlParseState, MAX_CLIPBOARD_IMAGE_BYTES, MAX_PASTED_IMAGE_HEIGHT_EMU,
    MAX_PASTED_IMAGE_WIDTH_EMU, MAX_TABLE_COLS, MAX_TABLE_ROWS, MaterializeConfig, OoxmlProperty,
    PasteMode, SelectionMark, StoreRejection, TableCellVerticalAlignment, XmlVersion,
    decode_raster_image, detect_raster_mime, escape_xml, escape_xml_attr, flatten_doc_to_plain,
    is_valid_xml_text, materialize_inner, snapshot_dest_run_props,
};

pub(super) fn tag_default_rpr(tag: &str) -> Vec<OoxmlProperty> {
    match tag {
        "b" | "strong" => vec![OoxmlProperty::flag("b")],
        "i" | "em" => vec![OoxmlProperty::flag("i")],
        "u" | "ins" => vec![OoxmlProperty::val("u", "single")],
        "s" | "del" | "strike" => vec![OoxmlProperty::flag("strike")],
        "sup" => vec![OoxmlProperty::val("vertAlign", "superscript")],
        "sub" => vec![OoxmlProperty::val("vertAlign", "subscript")],
        "h1" => vec![OoxmlProperty::flag("b"), OoxmlProperty::val("sz", "32")],
        "h2" => vec![OoxmlProperty::flag("b"), OoxmlProperty::val("sz", "26")],
        "h3" => vec![OoxmlProperty::flag("b"), OoxmlProperty::val("sz", "24")],
        "th" => vec![OoxmlProperty::flag("b")],
        _ => Vec::new(),
    }
}

pub(super) fn extract_html_block_ppr(
    tag: &str,
    e: &quick_xml::events::BytesStart<'_>,
) -> Vec<OoxmlProperty> {
    let mut ppr = Vec::new();
    for attr in e.attributes().flatten() {
        let key = attr.key.as_ref().to_ascii_lowercase();
        if key == "align" {
            let val = attr
                .normalized_value(XmlVersion::Implicit1_0)
                .unwrap_or_default()
                .to_ascii_lowercase();
            if let Some(jc) = map_css_align(&val) {
                upsert_prop(&mut ppr, OoxmlProperty::val("jc", jc));
            }
        } else if key == "style" {
            let val = attr
                .normalized_value(XmlVersion::Implicit1_0)
                .unwrap_or_default();
            for (k, v) in parse_css_decls(&val) {
                if k == "text-align"
                    && let Some(jc) = map_css_align(&v.to_ascii_lowercase())
                {
                    upsert_prop(&mut ppr, OoxmlProperty::val("jc", jc));
                } else if (k == "background-color" || k == "background")
                    && let Some(hex) = parse_css_color(&v)
                {
                    upsert_prop(
                        &mut ppr,
                        OoxmlProperty::with_attrs(
                            "shd",
                            [("val", "clear"), ("color", "auto"), ("fill", hex.as_str())],
                        ),
                    );
                }
            }
        }
    }
    let _ = tag;
    ppr
}

pub(super) fn parse_html_img(
    e: &quick_xml::events::BytesStart<'_>,
    total_image_bytes: &mut usize,
) -> Result<Option<ClipImage>, CommandError> {
    let mut src: Option<String> = None;
    let mut alt: Option<String> = None;
    let mut px_w: Option<i64> = None;
    let mut px_h: Option<i64> = None;

    for attr in e.attributes().flatten() {
        let key = attr.key.as_ref().to_ascii_lowercase();
        if key.starts_with("on") {
            continue;
        }
        let val = attr
            .normalized_value(XmlVersion::Implicit1_0)
            .unwrap_or_default();
        match key.as_str() {
            "src" => src = Some(val.into_owned()),
            "alt" if is_valid_xml_text(&val) && !val.is_empty() => alt = Some(val.into_owned()),
            "width" => px_w = val.trim().trim_end_matches("px").parse::<i64>().ok(),
            "height" => px_h = val.trim().trim_end_matches("px").parse::<i64>().ok(),
            _ => {}
        }
    }

    let Some(raw_src) = src else {
        return Ok(None);
    };
    let trimmed = raw_src.trim();
    let Some((mime, b64)) = parse_allowed_data_image_uri(trimmed) else {
        // Strictly block http://, https://, file://, \\UNC, javascript:, data:image/svg+xml, etc.
        return Ok(None);
    };
    let remaining = MAX_CLIPBOARD_IMAGE_BYTES.saturating_sub(*total_image_bytes);
    let bytes = match decode_bounded_base64(b64, remaining) {
        Ok(b) => b,
        Err(CommandError::BadRequest(_)) => return Ok(None),
        Err(err) => return Err(err),
    };
    *total_image_bytes = total_image_bytes.saturating_add(bytes.len());
    if *total_image_bytes > MAX_CLIPBOARD_IMAGE_BYTES {
        return Err(CommandError::PayloadTooLarge(format!(
            "clipboard HTML images exceed {MAX_CLIPBOARD_IMAGE_BYTES} bytes"
        )));
    }
    let Ok(decoded) = decode_raster_image(&bytes) else {
        return Ok(None);
    };
    if detect_raster_mime(&bytes) != Some(mime) {
        return Ok(None);
    }
    let (width_emu, height_emu) = scale_image_dims(
        px_w.unwrap_or(i64::from(decoded.width_px)),
        px_h.unwrap_or(i64::from(decoded.height_px)),
    );
    Ok(Some(ClipImage {
        bytes,
        content_type: mime.to_owned(),
        width_emu,
        height_emu,
        name: "Pasted Image".to_owned(),
        alt_text: alt,
        props: ClipImageProps::default(),
    }))
}

pub(super) fn parse_allowed_data_image_uri(uri: &str) -> Option<(&'static str, &str)> {
    let scheme = uri.get(..5)?;
    if !scheme.eq_ignore_ascii_case("data:") {
        return None;
    }
    let rest = uri[5..].trim_start();
    let (header, data) = rest.split_once(',')?;
    let mut parts = header.split(';');
    let mime_raw = parts.next()?.trim().to_ascii_lowercase();
    let mime = match mime_raw.as_str() {
        "image/png" => "image/png",
        "image/jpeg" => "image/jpeg",
        "image/gif" => "image/gif",
        "image/webp" => "image/webp",
        "image/jxl" => "image/jxl",
        _ => return None,
    };
    let has_base64 = parts.any(|p| p.trim().eq_ignore_ascii_case("base64"));
    has_base64.then_some((mime, data))
}

pub(super) fn handle_html_text(text: &str, state: &mut HtmlParseState) {
    if state
        .active_table
        .as_ref()
        .is_some_and(|t| t.current_cell.is_none())
    {
        return;
    }
    let clean: Cow<'_, str> =
        if text.bytes().all(|b| b >= 0x20 && b != 0x7F) && is_valid_xml_text(text) {
            Cow::Borrowed(text)
        } else {
            let mut buf = String::with_capacity(text.len());
            let mut char_buf = [0u8; 4];
            for c in text.chars() {
                if c != '\r' && c != '\n' && is_valid_xml_text(c.encode_utf8(&mut char_buf)) {
                    buf.push(c);
                }
            }
            Cow::Owned(buf)
        };
    if clean.is_empty() {
        return;
    }
    if state.active_para.is_none() && clean.chars().all(char::is_whitespace) {
        return;
    }
    let rpr = state.effective_rpr();
    let link = state.effective_link();
    for (idx, chunk) in clean.split('\t').enumerate() {
        if idx > 0 {
            state.push_inline(ClipInline::Tab {
                rpr: rpr.clone(),
                link: link.clone(),
            });
        }
        if !chunk.is_empty() {
            state.push_inline(ClipInline::Run {
                text: chunk.to_owned(),
                rpr: rpr.clone(),
                link: link.clone(),
            });
        }
    }
}

pub(super) fn start_html_table_row(state: &mut HtmlParseState) {
    let Some(tbl) = &mut state.active_table else {
        return;
    };
    if tbl.rows.len() < MAX_TABLE_ROWS && !tbl.in_row {
        tbl.rows.push(Vec::new());
        tbl.in_row = true;
    }
}

pub(super) fn start_html_table_cell(
    e: &quick_xml::events::BytesStart<'_>,
    state: &mut HtmlParseState,
) {
    state.flush_active_para(false);
    let Some(tbl) = &mut state.active_table else {
        return;
    };
    if !tbl.in_row {
        if tbl.rows.len() >= MAX_TABLE_ROWS {
            return;
        }
        tbl.rows.push(Vec::new());
        tbl.in_row = true;
    }
    let mut cell = ClipCell {
        colspan: 1,
        rowspan: 1,
        ..Default::default()
    };
    for attr in e.attributes().flatten() {
        let key = attr.key.as_ref().to_ascii_lowercase();
        let val = attr
            .normalized_value(XmlVersion::Implicit1_0)
            .unwrap_or_default();
        if key == "colspan"
            && let Ok(n) = val.trim().parse::<usize>()
        {
            cell.colspan = n.clamp(1, MAX_TABLE_COLS);
        } else if key == "rowspan"
            && let Ok(n) = val.trim().parse::<usize>()
        {
            cell.rowspan = n.clamp(1, MAX_TABLE_ROWS);
        } else if key == "style" {
            for (ck, cv) in parse_css_decls(&val) {
                if (ck == "background-color" || ck == "background")
                    && let Some(hex) = parse_css_color(&cv)
                {
                    cell.fill_hex = Some(hex);
                } else if ck == "vertical-align" {
                    cell.v_align = match cv.to_ascii_lowercase().as_str() {
                        "top" => Some(TableCellVerticalAlignment::Top),
                        "middle" | "center" => Some(TableCellVerticalAlignment::Center),
                        "bottom" => Some(TableCellVerticalAlignment::Bottom),
                        _ => None,
                    };
                }
            }
        }
    }
    tbl.current_cell = Some(cell);
}

pub(super) fn finish_html_table_cell(state: &mut HtmlParseState) {
    state.flush_active_para(false);
    let Some(tbl) = &mut state.active_table else {
        return;
    };
    let Some(mut cell) = tbl.current_cell.take() else {
        return;
    };
    if cell.paragraphs.is_empty() {
        cell.paragraphs.push(ClipParagraph::default());
    }
    if let Some(row) = tbl.rows.last_mut()
        && row.len() < MAX_TABLE_COLS
    {
        row.push(cell);
    }
}

pub(super) fn finish_html_table_row(state: &mut HtmlParseState) {
    finish_html_table_cell(state);
    if let Some(tbl) = &mut state.active_table {
        tbl.in_row = false;
    }
}

pub(super) fn finish_html_table(state: &mut HtmlParseState) {
    finish_html_table_row(state);
    let Some(tbl) = state.active_table.take() else {
        return;
    };
    if !tbl.rows.is_empty() {
        state.blocks.push(ClipBlock::Table(ClipTable {
            column_widths_twips: Vec::new(),
            rows: tbl.rows,
        }));
    }
}

pub(super) fn resolve_html_entity(name: &str) -> Result<String, CommandError> {
    if let Some(hex) = name.strip_prefix("#x").or_else(|| name.strip_prefix("#X")) {
        let code = u32::from_str_radix(hex, 16)
            .map_err(|_| CommandError::BadRequest("invalid HTML numeric entity".to_owned()))?;
        return char::from_u32(code)
            .map(|c| c.to_string())
            .ok_or_else(|| CommandError::BadRequest("invalid HTML codepoint".to_owned()));
    }
    if let Some(dec) = name.strip_prefix('#') {
        let code = dec
            .parse::<u32>()
            .map_err(|_| CommandError::BadRequest("invalid HTML numeric entity".to_owned()))?;
        return char::from_u32(code)
            .map(|c| c.to_string())
            .ok_or_else(|| CommandError::BadRequest("invalid HTML codepoint".to_owned()));
    }
    let ch = match name {
        "amp" => "&",
        "lt" => "<",
        "gt" => ">",
        "quot" => "\"",
        "apos" => "'",
        "nbsp" => "\u{00A0}",
        "ndash" => "\u{2013}",
        "mdash" => "\u{2014}",
        "lsquo" => "\u{2018}",
        "rsquo" => "\u{2019}",
        "ldquo" => "\u{201C}",
        "rdquo" => "\u{201D}",
        "hellip" => "\u{2026}",
        "copy" => "\u{00A9}",
        "reg" => "\u{00AE}",
        "trade" => "\u{2122}",
        _ => {
            return Err(CommandError::BadRequest(format!(
                "blocked custom HTML entity `&{name};`"
            )));
        }
    };
    Ok(ch.to_owned())
}

// ---------- 3. PNG & Plain Text Parsers ----------

pub(super) fn parse_png_bytes(bytes: &[u8]) -> Result<ClipDocument, CommandError> {
    if bytes.len() > MAX_CLIPBOARD_IMAGE_BYTES {
        return Err(CommandError::PayloadTooLarge(format!(
            "PNG clipboard payload exceeds {MAX_CLIPBOARD_IMAGE_BYTES} bytes"
        )));
    }
    let decoded = decode_raster_image(bytes)
        .map_err(|e| CommandError::BadRequest(format!("invalid clipboard raster image: {e}")))?;
    let mime = detect_raster_mime(bytes).unwrap_or("image/png");
    let (width_emu, height_emu) =
        scale_image_dims(i64::from(decoded.width_px), i64::from(decoded.height_px));
    Ok(ClipDocument {
        blocks: vec![ClipBlock::Paragraph(ClipParagraph {
            ppr: Vec::new(),
            items: vec![ClipInline::Image(Box::new(ClipImage {
                bytes: bytes.to_vec(),
                content_type: mime.to_owned(),
                width_emu,
                height_emu,
                name: "Pasted Image".to_owned(),
                alt_text: None,
                props: ClipImageProps::default(),
            }))],
        })],
    })
}

pub(super) fn parse_plain_text(text: &str) -> ClipDocument {
    let normalized = text.replace("\r\n", "\n").replace('\r', "\n");
    let mut blocks = Vec::new();
    for line in normalized.split('\n') {
        let mut items = Vec::new();
        for (idx, chunk) in line.split('\t').enumerate() {
            if idx > 0 {
                items.push(ClipInline::Tab {
                    rpr: Vec::new(),
                    link: None,
                });
            }
            let safe: String = chunk
                .chars()
                .filter(|c| {
                    let mut buf = [0u8; 4];
                    is_valid_xml_text(c.encode_utf8(&mut buf))
                })
                .collect();
            if !safe.is_empty() {
                items.push(ClipInline::Run {
                    text: safe,
                    rpr: Vec::new(),
                    link: None,
                });
            }
        }
        blocks.push(ClipBlock::Paragraph(ClipParagraph {
            ppr: Vec::new(),
            items,
        }));
    }
    ClipDocument { blocks }
}

// ---------- 4. CSS / Property Sanitizers ----------

pub(super) fn parse_css_decls(style: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for decl in style.split(';') {
        let Some((k, v)) = decl.split_once(':') else {
            continue;
        };
        let key = k.trim().to_ascii_lowercase();
        let val = v.trim();
        let val_lower = val.to_ascii_lowercase();
        if val_lower.contains("url(")
            || val_lower.contains("expression(")
            || val_lower.contains("@import")
        {
            continue;
        }
        if !key.is_empty() && !val.is_empty() {
            out.push((key, val.to_owned()));
        }
    }
    out
}

pub(super) fn parse_inline_css_into_rpr(style: &str, rpr: &mut Vec<OoxmlProperty>) {
    for (k, v) in parse_css_decls(style) {
        let low = v.to_ascii_lowercase();
        match k.as_str() {
            "font-weight" if low == "bold" || low.parse::<u32>().is_ok_and(|n| n >= 600) => {
                upsert_prop(rpr, OoxmlProperty::flag("b"));
            }
            "font-style" if low == "italic" || low == "oblique" => {
                upsert_prop(rpr, OoxmlProperty::flag("i"));
            }
            "text-decoration" | "text-decoration-line" => {
                if low.contains("underline") {
                    upsert_prop(rpr, OoxmlProperty::val("u", "single"));
                }
                if low.contains("line-through") {
                    upsert_prop(rpr, OoxmlProperty::flag("strike"));
                }
            }
            "vertical-align" if low == "super" => {
                upsert_prop(rpr, OoxmlProperty::val("vertAlign", "superscript"));
            }
            "vertical-align" if low == "sub" => {
                upsert_prop(rpr, OoxmlProperty::val("vertAlign", "subscript"));
            }
            "color" => {
                if let Some(hex) = parse_css_color(&v) {
                    upsert_prop(rpr, OoxmlProperty::val("color", hex));
                }
            }
            "font-size" => {
                if let Some(hp) = parse_css_font_size_half_pt(&low) {
                    upsert_prop(rpr, OoxmlProperty::val("sz", hp.to_string()));
                }
            }
            "font-family" => {
                if let Some(fam) = sanitize_css_font_family(&v) {
                    upsert_prop(
                        rpr,
                        OoxmlProperty::with_attrs(
                            "rFonts",
                            [("ascii", fam.as_str()), ("hAnsi", fam.as_str())],
                        ),
                    );
                }
            }
            _ => {}
        }
    }
}

pub(super) fn map_css_align(val: &str) -> Option<&'static str> {
    match val.trim() {
        "left" | "start" => Some("left"),
        "center" => Some("center"),
        "right" | "end" => Some("right"),
        "justify" => Some("both"),
        _ => None,
    }
}

pub(super) fn sanitize_css_font_family(raw: &str) -> Option<String> {
    let first = raw.split(',').next()?.trim();
    let unquoted = first.trim_matches(|c| c == '\'' || c == '"').trim();
    if unquoted.is_empty() || unquoted.len() > 64 {
        return None;
    }
    if unquoted
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, ' ' | '-' | '_' | '.'))
    {
        Some(unquoted.to_owned())
    } else {
        None
    }
}

pub(super) fn parse_css_font_size_half_pt(val: &str) -> Option<u32> {
    if let Some(pt_str) = val.strip_suffix("pt") {
        let pt: f64 = pt_str.trim().parse().ok()?;
        if pt.is_finite() && (1.0..=1638.0).contains(&pt) {
            return Some((pt * 2.0).round() as u32);
        }
    } else if let Some(px_str) = val.strip_suffix("px") {
        let px: f64 = px_str.trim().parse().ok()?;
        let pt = px * 0.75;
        if pt.is_finite() && (1.0..=1638.0).contains(&pt) {
            return Some((pt * 2.0).round() as u32);
        }
    }
    None
}

pub(super) fn parse_css_color(raw: &str) -> Option<String> {
    let s = raw.trim();
    if let Some(hex) = s.strip_prefix('#') {
        return normalize_hex_color(hex);
    }
    if let Some(inner) = s
        .strip_prefix("rgb(")
        .or_else(|| s.strip_prefix("RGB("))
        .and_then(|r| r.strip_suffix(')'))
    {
        let mut parts = inner.split(',');
        let r: u8 = parts.next()?.trim().parse().ok()?;
        let g: u8 = parts.next()?.trim().parse().ok()?;
        let b: u8 = parts.next()?.trim().parse().ok()?;
        if parts.next().is_some() {
            return None;
        }
        return Some(format!("{r:02X}{g:02X}{b:02X}"));
    }
    None
}

pub(super) fn normalize_hex_color(raw: &str) -> Option<String> {
    let s = raw.trim();
    if s.len() == 6 && s.chars().all(|c| c.is_ascii_hexdigit()) {
        return Some(s.to_ascii_uppercase());
    }
    if s.len() == 3 && s.chars().all(|c| c.is_ascii_hexdigit()) {
        let b = s.as_bytes();
        return Some(
            format!(
                "{0}{0}{1}{1}{2}{2}",
                b[0] as char, b[1] as char, b[2] as char
            )
            .to_ascii_uppercase(),
        );
    }
    None
}

pub(super) fn highlight_name_to_hex(name: &str) -> Option<&'static str> {
    match name {
        "yellow" => Some("FFFF00"),
        "green" => Some("00FF00"),
        "cyan" => Some("00FFFF"),
        "magenta" => Some("FF00FF"),
        "blue" => Some("0000FF"),
        "red" => Some("FF0000"),
        "darkBlue" => Some("000080"),
        "darkCyan" => Some("008080"),
        "darkGreen" => Some("008000"),
        "darkMagenta" => Some("800080"),
        "darkRed" => Some("800000"),
        "darkYellow" => Some("808000"),
        "darkGray" => Some("808080"),
        "lightGray" => Some("C0C0C0"),
        "black" => Some("000000"),
        _ => None,
    }
}

pub(super) fn scale_image_dims(w_px: i64, h_px: i64) -> (i64, i64) {
    let mut w = w_px.max(1).saturating_mul(EMU_PER_PX);
    let mut h = h_px.max(1).saturating_mul(EMU_PER_PX);
    if w > MAX_PASTED_IMAGE_WIDTH_EMU {
        let ratio = (h as f64) / (w as f64);
        w = MAX_PASTED_IMAGE_WIDTH_EMU;
        h = ((w as f64) * ratio).round() as i64;
    }
    if h > MAX_PASTED_IMAGE_HEIGHT_EMU {
        let ratio = (w as f64) / (h as f64);
        h = MAX_PASTED_IMAGE_HEIGHT_EMU;
        w = ((h as f64) * ratio).round() as i64;
    }
    (
        w.clamp(9_525, MAX_PASTED_IMAGE_WIDTH_EMU),
        h.clamp(9_525, MAX_PASTED_IMAGE_HEIGHT_EMU),
    )
}

pub(crate) fn decode_bounded_base64_labeled(
    input: &str,
    max_bytes: usize,
    label: &str,
) -> Result<Vec<u8>, CommandError> {
    let max_encoded = max_bytes.div_ceil(3).saturating_mul(4);
    let mut non_ws = 0usize;
    for b in input.bytes() {
        if !b.is_ascii_whitespace() {
            non_ws += 1;
            if non_ws > max_encoded {
                return Err(CommandError::PayloadTooLarge(format!(
                    "{label} exceeds {max_bytes} bytes"
                )));
            }
        }
    }
    let mut compact = Vec::with_capacity(non_ws);
    for b in input.bytes() {
        if !b.is_ascii_whitespace() {
            compact.push(b);
        }
    }
    let decoded = BASE64_STANDARD
        .decode(&compact)
        .map_err(|_| CommandError::BadRequest(format!("invalid {label} data")))?;
    if decoded.len() > max_bytes {
        return Err(CommandError::PayloadTooLarge(format!(
            "decoded {label} exceeds {max_bytes} bytes"
        )));
    }
    Ok(decoded)
}

pub(super) fn decode_bounded_base64(
    input: &str,
    max_bytes: usize,
) -> Result<Vec<u8>, CommandError> {
    decode_bounded_base64_labeled(input, max_bytes, "clipboard base64 image")
}

pub(super) fn upsert_prop(list: &mut Vec<OoxmlProperty>, prop: OoxmlProperty) {
    if let Some(existing) = list.iter_mut().find(|p| p.local_name == prop.local_name) {
        *existing = prop;
    } else {
        list.push(prop);
    }
}

pub(super) fn is_toggle_on(prop: &OoxmlProperty) -> bool {
    prop.attributes
        .get("val")
        .is_none_or(|v| !matches!(v.as_str(), "0" | "false" | "off"))
}

pub(super) fn escape_html_text(s: &str) -> Result<Cow<'_, str>, CommandError> {
    escape_xml(s).map_err(|e| CommandError::BadRequest(format!("invalid clipboard text: {e}")))
}

pub(super) fn escape_html_attr(s: &str) -> Result<Cow<'_, str>, CommandError> {
    escape_xml_attr(s)
        .map_err(|e| CommandError::BadRequest(format!("invalid clipboard attribute: {e}")))
}

// ---------- 5. Atomic Single-Undo Materializer ----------

pub(super) fn doc_is_tracked_compatible(doc: &ClipDocument) -> bool {
    doc.blocks.iter().all(|blk| match blk {
        ClipBlock::Paragraph(p) => p
            .items
            .iter()
            .all(|item| matches!(item, ClipInline::Run { link: None, .. })),
        ClipBlock::Table(_) => false,
    })
}

pub(super) fn materialize_clip_document(
    session: &mut EditorSession,
    doc: &ClipDocument,
    mode: PasteMode,
) -> Result<bool, CommandError> {
    let effective_doc = if mode == PasteMode::KeepTextOnly {
        flatten_doc_to_plain(doc)?
    } else {
        doc.clone()
    };

    session.run_protected_op("import_clipboard_payload", |session| {
        if session.ime().active().is_some() {
            let _ = session.commit_ime_composition(None)?;
        }
        let story = session.selection().story().clone();
        let sel = session.selection().clone();
        let ordered = session.ordered_selection();
        let dest_rpr = snapshot_dest_run_props(session, &story);
        let tracked = session.tracked_authoring_config_opt();
        if tracked.is_some()
            && (sel.selected_drawing().is_some() || !doc_is_tracked_compatible(&effective_doc))
        {
            return Err(CommandError::Rejected(
                StoreRejection::TrackedChangesUnsupported,
            ));
        }
        let markup_mode = session.markup_mode();
        let markup_filter = session.markup_filter().clone();
        let selection_before = Some(session.final_selection_mark());

        let (changed, cursor_para, cursor_final_off) =
            session.with_atomic_package_undo(story.clone(), selection_before, |store| {
                let res = materialize_inner(
                    store,
                    &story,
                    &sel,
                    &ordered,
                    &effective_doc,
                    &dest_rpr,
                    MaterializeConfig {
                        paste_mode: mode,
                        markup_mode,
                        markup_filter: &markup_filter,
                        tracked: tracked.as_ref(),
                    },
                )?;
                let mark = SelectionMark {
                    paragraph_id: res.1,
                    start: res.2,
                    end: res.2,
                };
                Ok((res, Some(mark)))
            })?;
        let proj_off = session.final_to_projected_offset(&story, cursor_para, cursor_final_off);
        let next_sel = DocumentSelection::collapsed(
            story,
            CaretPosition {
                part_id: ordered.start.part_id,
                paragraph_id: cursor_para,
                utf16_offset: proj_off,
            },
        );
        session.set_selection(next_sel)?;
        Ok(changed)
    })
}
