use super::{
    ActiveRowSpan, Arc, AstBuildCtx, BASE64_STANDARD, CachedHtmlMedia, Digest, DomElem, DomNode,
    EMU_PER_PX_96DPI, HtmlAlign, HtmlBlock, HtmlPara, HtmlParaStyle, HtmlResolvedImage,
    HtmlRunStyle, HtmlTableCell, HtmlTableRow, HtmlVMerge, HtmlVertAlign, ImportWarningKind,
    IoError, MAX_HTML_TABLE_COLS, MAX_HTML_TABLE_ROWS, MAX_IMAGE_BYTES, MAX_INLINE_HEIGHT_EMU,
    MAX_INLINE_WIDTH_EMU, RawHtmlCell, ResourceLimits, Sha256, decode_raster_image,
    push_html_warning, walk_dom_children,
};

pub(super) fn charge_or_reuse_media(
    digest: [u8; 32],
    bytes: Arc<[u8]>,
    ctx: &mut AstBuildCtx<'_>,
) -> Option<(Arc<[u8]>, u32, u32)> {
    if let Some(cached) = ctx.budget.seen_media.get(&digest)
        && (Arc::ptr_eq(&cached.bytes, &bytes) || cached.bytes.as_ref() == bytes.as_ref())
    {
        return Some((Arc::clone(&cached.bytes), cached.width_px, cached.height_px));
    }
    let next_bytes = ctx.budget.media_bytes.saturating_add(bytes.len());
    if next_bytes > ctx.limits.max_memory_bytes || next_bytes > ctx.limits.max_package_bytes {
        return None;
    }
    let Ok(raster) = decode_raster_image(&bytes) else {
        return None;
    };
    ctx.budget.media_bytes = next_bytes;
    ctx.budget.seen_media.insert(
        digest,
        CachedHtmlMedia {
            bytes: Arc::clone(&bytes),
            width_px: raster.width_px,
            height_px: raster.height_px,
        },
    );
    Some((bytes, raster.width_px, raster.height_px))
}

pub(super) fn has_remote_or_unsafe_scheme(src: &str) -> bool {
    let cleaned: String = src.chars().filter(|c| !c.is_control()).collect();
    let trimmed = cleaned.trim();
    trimmed.starts_with("//") || trimmed.contains(':')
}

pub(super) fn decode_data_image_uri(
    uri: &str,
    limits: &ResourceLimits,
) -> Result<Option<HtmlResolvedImage>, IoError> {
    let Some(after_scheme) = uri.get(5..) else {
        return Ok(None);
    };
    let Some((meta, raw_payload)) = after_scheme.split_once(',') else {
        return Ok(None);
    };
    let mut parts = meta.split(';');
    let mime_raw = parts.next().map_or("", str::trim);
    let Some((mime, ext)) = map_data_image_mime(mime_raw) else {
        return Ok(None);
    };
    if !parts.any(|p| p.trim().eq_ignore_ascii_case("base64")) {
        return Ok(None);
    }
    let b64: String = raw_payload
        .chars()
        .filter(|c| !c.is_ascii_whitespace())
        .collect();
    let max_raw = MAX_IMAGE_BYTES
        .min(limits.max_part_bytes)
        .min(limits.max_memory_bytes);
    let max_b64 = max_raw.div_ceil(3).saturating_mul(4).saturating_add(16);
    if b64.is_empty() || b64.len() > max_b64 {
        return Ok(None);
    }
    let Ok(bytes) = BASE64_STANDARD.decode(b64.as_bytes()) else {
        return Ok(None);
    };
    if !matches_image_magic(ext, &bytes) {
        return Ok(None);
    }
    let digest: [u8; 32] = Sha256::digest(&bytes).into();
    Ok(Some(HtmlResolvedImage {
        ext,
        mime,
        bytes: Arc::from(bytes),
        digest,
    }))
}

pub(super) fn map_data_image_mime(mime: &str) -> Option<(&'static str, &'static str)> {
    if mime.eq_ignore_ascii_case("image/png") {
        Some(("image/png", "png"))
    } else if mime.eq_ignore_ascii_case("image/jpeg") || mime.eq_ignore_ascii_case("image/jpg") {
        Some(("image/jpeg", "jpeg"))
    } else if mime.eq_ignore_ascii_case("image/gif") {
        Some(("image/gif", "gif"))
    } else if mime.eq_ignore_ascii_case("image/webp") {
        Some(("image/webp", "webp"))
    } else if mime.eq_ignore_ascii_case("image/jxl") {
        Some(("image/jxl", "jxl"))
    } else {
        None
    }
}

pub(super) fn matches_image_magic(ext: &str, bytes: &[u8]) -> bool {
    match ext {
        "png" => bytes.starts_with(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]),
        "jpeg" | "jpg" => bytes.starts_with(&[0xFF, 0xD8, 0xFF]),
        "gif" => bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a"),
        "webp" => bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP",
        "jxl" => {
            bytes.starts_with(&[0xFF, 0x0A])
                || bytes.starts_with(&[
                    0x00, 0x00, 0x00, 0x0C, b'J', b'X', b'L', b' ', 0x0D, 0x0A, 0x87, 0x0A,
                ])
        }
        _ => false,
    }
}

pub(super) fn resolve_image_emu(elem: &DomElem, w_px: u32, h_px: u32) -> (i64, i64) {
    let mut w = elem
        .attrs
        .get("width")
        .and_then(|s| s.trim().trim_end_matches("px").parse::<u32>().ok())
        .filter(|&v| v > 0)
        .unwrap_or(w_px.max(1)) as f64;
    let mut h = elem
        .attrs
        .get("height")
        .and_then(|s| s.trim().trim_end_matches("px").parse::<u32>().ok())
        .filter(|&v| v > 0)
        .unwrap_or(h_px.max(1)) as f64;
    let max_w_px = (MAX_INLINE_WIDTH_EMU / EMU_PER_PX_96DPI) as f64;
    let max_h_px = (MAX_INLINE_HEIGHT_EMU / EMU_PER_PX_96DPI) as f64;
    if w > max_w_px {
        let scale = max_w_px / w;
        w = max_w_px;
        h = (h * scale).round().max(1.0);
    }
    if h > max_h_px {
        let scale = max_h_px / h;
        h = max_h_px;
        w = (w * scale).round().max(1.0);
    }
    let cx = (w.round() as i64).max(1).saturating_mul(EMU_PER_PX_96DPI);
    let cy = (h.round() as i64).max(1).saturating_mul(EMU_PER_PX_96DPI);
    (cx, cy)
}

pub(super) fn walk_inline_element(
    elem: &DomElem,
    depth: usize,
    parent_para: &HtmlParaStyle,
    parent_run: &HtmlRunStyle,
    ctx: &mut AstBuildCtx<'_>,
) -> Result<(), IoError> {
    let (p_style, r_style) = apply_element_styles(elem, parent_para, parent_run);
    walk_dom_children(&elem.children, depth, &p_style, &r_style, ctx)
}

pub(super) fn apply_element_styles(
    elem: &DomElem,
    parent_para: &HtmlParaStyle,
    parent_run: &HtmlRunStyle,
) -> (HtmlParaStyle, HtmlRunStyle) {
    let mut p_style = parent_para.clone();
    let mut r_style = parent_run.clone();
    match elem.tag.as_str() {
        "b" | "strong" | "th" => r_style.bold = true,
        "i" | "em" | "cite" | "var" => r_style.italic = true,
        "u" | "ins" => r_style.underline = true,
        "s" | "del" | "strike" => r_style.strike = true,
        "sup" => r_style.vert_align = Some(HtmlVertAlign::Superscript),
        "sub" => r_style.vert_align = Some(HtmlVertAlign::Subscript),
        "code" | "kbd" | "samp" | "tt" => {
            if !parent_para.code_block {
                r_style.monospace = true;
                if r_style.bg_hex.is_none() {
                    r_style.bg_hex = Some("F3F4F6".to_owned());
                }
            }
        }
        "mark" if r_style.bg_hex.is_none() => {
            r_style.bg_hex = Some("FFFF00".to_owned());
        }
        "font" => {
            if let Some(c) = elem.attrs.get("color").and_then(|v| parse_css_color(v)) {
                r_style.color_hex = Some(c);
            }
        }
        _ => {}
    }
    if let Some(align_attr) = elem.attrs.get("align")
        && let Some(al) = parse_css_align(align_attr)
    {
        p_style.align = al;
    }
    if let Some(style_str) = elem.attrs.get("style") {
        parse_inline_css(style_str, &mut p_style, &mut r_style);
    }
    (p_style, r_style)
}

pub(super) fn parse_inline_css(css: &str, p_style: &mut HtmlParaStyle, r_style: &mut HtmlRunStyle) {
    for decl in css.split(';') {
        let Some((raw_prop, raw_val)) = decl.split_once(':') else {
            continue;
        };
        let prop = raw_prop.trim().to_ascii_lowercase();
        let val = raw_val.trim();
        if val.is_empty() || has_dangerous_css_value(val) {
            continue;
        }
        apply_css_property(&prop, val, p_style, r_style);
    }
}

pub(super) fn has_dangerous_css_value(val: &str) -> bool {
    let lower = val.to_ascii_lowercase();
    lower.contains("url(")
        || lower.contains("expression(")
        || lower.contains("javascript:")
        || lower.contains("vbscript:")
        || val.contains(['<', '>', '\0'])
}

pub(super) fn apply_css_property(
    prop: &str,
    val: &str,
    p_style: &mut HtmlParaStyle,
    r_style: &mut HtmlRunStyle,
) {
    match prop {
        "font-weight" => apply_css_font_weight(val, r_style),
        "font-style" => {
            let lower = val.to_ascii_lowercase();
            if lower == "italic" || lower == "oblique" {
                r_style.italic = true;
            } else if lower == "normal" {
                r_style.italic = false;
            }
        }
        "text-decoration" | "text-decoration-line" => apply_css_text_decoration(val, r_style),
        "color" => {
            if let Some(hex) = parse_css_color(val) {
                r_style.color_hex = Some(hex);
            }
        }
        "background-color" => {
            if !val.eq_ignore_ascii_case("transparent")
                && let Some(hex) = parse_css_color(val)
            {
                r_style.bg_hex = Some(hex);
            }
        }
        "text-align" => {
            if let Some(al) = parse_css_align(val) {
                p_style.align = al;
            }
        }
        "font-size" => {
            if let Some(hp) = parse_css_font_size_hp(val) {
                r_style.font_size_hp = Some(hp);
            }
        }
        "margin-left" => {
            if let Some(tw) = parse_css_length_twips(val) {
                p_style.margin_left_twips = Some(tw);
            }
        }
        _ => {}
    }
}

pub(super) fn apply_css_font_weight(val: &str, r_style: &mut HtmlRunStyle) {
    let lower = val.trim().to_ascii_lowercase();
    if lower == "bold" || lower == "bolder" {
        r_style.bold = true;
    } else if lower == "normal" || lower == "lighter" {
        r_style.bold = false;
    } else if let Ok(num) = lower.parse::<u32>() {
        r_style.bold = num >= 600;
    }
}

pub(super) fn apply_css_text_decoration(val: &str, r_style: &mut HtmlRunStyle) {
    for tok in val.split_whitespace() {
        if tok.eq_ignore_ascii_case("underline") {
            r_style.underline = true;
        } else if tok.eq_ignore_ascii_case("line-through") {
            r_style.strike = true;
        } else if tok.eq_ignore_ascii_case("none") {
            r_style.underline = false;
            r_style.strike = false;
        }
    }
}

pub(super) fn parse_css_align(val: &str) -> Option<HtmlAlign> {
    match val.trim().to_ascii_lowercase().as_str() {
        "left" | "start" => Some(HtmlAlign::Left),
        "center" => Some(HtmlAlign::Center),
        "right" | "end" => Some(HtmlAlign::Right),
        "justify" => Some(HtmlAlign::Both),
        _ => None,
    }
}

pub(super) fn parse_css_font_size_hp(val: &str) -> Option<u32> {
    let lower = val.trim().to_ascii_lowercase();
    let pt = if let Some(n) = lower.strip_suffix("pt") {
        n.trim().parse::<f64>().ok()?
    } else if let Some(n) = lower.strip_suffix("px") {
        n.trim().parse::<f64>().ok()? * 0.75
    } else if let Some(n) = lower
        .strip_suffix("rem")
        .or_else(|| lower.strip_suffix("em"))
    {
        n.trim().parse::<f64>().ok()? * 12.0
    } else {
        let n = lower.strip_suffix('%')?;
        n.trim().parse::<f64>().ok()? * 0.12
    };
    if !pt.is_finite() || pt <= 0.0 {
        return None;
    }
    Some(((pt * 2.0).round() as u32).clamp(2, 1_638))
}

pub(super) fn parse_css_length_twips(val: &str) -> Option<i32> {
    let lower = val.trim().to_ascii_lowercase();
    let twips = if let Some(n) = lower.strip_suffix("pt") {
        n.trim().parse::<f64>().ok()? * 20.0
    } else if let Some(n) = lower.strip_suffix("px") {
        n.trim().parse::<f64>().ok()? * 15.0
    } else if let Some(n) = lower.strip_suffix("in") {
        n.trim().parse::<f64>().ok()? * 1_440.0
    } else if let Some(n) = lower.strip_suffix("cm") {
        n.trim().parse::<f64>().ok()? * 566.93
    } else if let Some(n) = lower.strip_suffix("mm") {
        n.trim().parse::<f64>().ok()? * 56.693
    } else {
        let n = lower
            .strip_suffix("rem")
            .or_else(|| lower.strip_suffix("em"))?;
        n.trim().parse::<f64>().ok()? * 240.0
    };
    if !twips.is_finite() || twips < 0.0 {
        return None;
    }
    Some((twips.round() as i32).clamp(0, 14_400))
}

pub(super) fn parse_css_color(val: &str) -> Option<String> {
    let trimmed = val.trim();
    if let Some(hex) = trimmed.strip_prefix('#') {
        if hex.len() == 6 && hex.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Some(hex.to_ascii_uppercase());
        }
        if hex.len() == 3 && hex.bytes().all(|b| b.is_ascii_hexdigit()) {
            let b = hex.as_bytes();
            let expanded = [b[0], b[0], b[1], b[1], b[2], b[2]];
            return std::str::from_utf8(&expanded)
                .ok()
                .map(|s| s.to_ascii_uppercase());
        }
        return None;
    }
    let lower = trimmed.to_ascii_lowercase();
    if let Some(inner) = lower
        .strip_prefix("rgb(")
        .or_else(|| lower.strip_prefix("rgba("))
        .and_then(|s| s.strip_suffix(')'))
    {
        let mut nums = inner.split(',').map(|p| p.trim().parse::<f64>().ok());
        let r = nums.next()??.round().clamp(0.0, 255.0) as u8;
        let g = nums.next()??.round().clamp(0.0, 255.0) as u8;
        let b = nums.next()??.round().clamp(0.0, 255.0) as u8;
        return Some(format!("{r:02X}{g:02X}{b:02X}"));
    }
    named_css_color(&lower).map(str::to_owned)
}

pub(super) fn named_css_color(name: &str) -> Option<&'static str> {
    match name {
        "black" => Some("000000"),
        "white" => Some("FFFFFF"),
        "red" => Some("FF0000"),
        "green" => Some("008000"),
        "blue" => Some("0000FF"),
        "navy" => Some("000080"),
        "gray" | "grey" => Some("808080"),
        "silver" => Some("C0C0C0"),
        "yellow" => Some("FFFF00"),
        "orange" => Some("FFA500"),
        "purple" => Some("800080"),
        "maroon" => Some("800000"),
        "teal" => Some("008080"),
        "aqua" | "cyan" => Some("00FFFF"),
        "fuchsia" | "magenta" => Some("FF00FF"),
        "lime" => Some("00FF00"),
        "olive" => Some("808000"),
        _ => None,
    }
}

pub(super) fn walk_table_element(
    table: &DomElem,
    depth: usize,
    ctx: &mut AstBuildCtx<'_>,
) -> Result<(), IoError> {
    ctx.flush_para();
    let mut raw_rows: Vec<(bool, Vec<RawHtmlCell<'_>>)> = Vec::new();
    collect_table_rows(&table.children, false, &mut raw_rows);
    if raw_rows.is_empty() {
        return Ok(());
    }
    if raw_rows.len() > MAX_HTML_TABLE_ROWS {
        raw_rows.truncate(MAX_HTML_TABLE_ROWS);
        push_html_warning(
            ctx.warnings,
            ImportWarningKind::Truncated,
            "truncated oversized HTML table rows",
        );
    }

    let mut active_spans: Vec<Option<ActiveRowSpan>> = Vec::new();
    let mut normalized_rows = Vec::with_capacity(raw_rows.len());
    let total_rows = raw_rows.len();

    for (row_idx, (in_thead, cells)) in raw_rows.into_iter().enumerate() {
        ctx.cancel.check()?;
        let row_is_header = in_thead || (!cells.is_empty() && cells.iter().all(|c| c.is_header));
        let max_rowspan = total_rows.saturating_sub(row_idx).max(1);
        let row = normalize_single_table_row(
            row_is_header,
            &cells,
            max_rowspan,
            &mut active_spans,
            depth,
            ctx,
        )?;
        normalized_rows.push(row);
    }

    if !normalized_rows.is_empty() {
        ctx.push_block(HtmlBlock::Table(normalized_rows));
    }
    Ok(())
}

pub(super) fn collect_table_rows<'a>(
    nodes: &'a [DomNode],
    in_thead: bool,
    out: &mut Vec<(bool, Vec<RawHtmlCell<'a>>)>,
) {
    for node in nodes {
        let DomNode::Element(ce) = node else {
            continue;
        };
        match ce.tag.as_str() {
            "thead" => collect_table_rows(&ce.children, true, out),
            "tbody" | "tfoot" => collect_table_rows(&ce.children, false, out),
            "tr" => {
                let mut cells = Vec::new();
                for cell_node in &ce.children {
                    if let DomNode::Element(cell_el) = cell_node
                        && matches!(cell_el.tag.as_str(), "td" | "th")
                        && cells.len() < MAX_HTML_TABLE_COLS
                    {
                        cells.push(parse_raw_html_cell(cell_el));
                    }
                }
                if !cells.is_empty() {
                    out.push((in_thead, cells));
                }
            }
            _ => {}
        }
    }
}

pub(super) fn parse_raw_html_cell(elem: &DomElem) -> RawHtmlCell<'_> {
    let colspan = elem
        .attrs
        .get("colspan")
        .and_then(|s| s.trim().parse::<usize>().ok())
        .unwrap_or(1)
        .clamp(1, MAX_HTML_TABLE_COLS);
    let rowspan = elem
        .attrs
        .get("rowspan")
        .and_then(|s| s.trim().parse::<usize>().ok())
        .unwrap_or(1)
        .clamp(1, MAX_HTML_TABLE_ROWS);
    let mut dummy_p = HtmlParaStyle::default();
    let mut dummy_r = HtmlRunStyle::default();
    if let Some(style) = elem.attrs.get("style") {
        parse_inline_css(style, &mut dummy_p, &mut dummy_r);
    }
    RawHtmlCell {
        elem,
        colspan,
        rowspan,
        is_header: elem.tag == "th",
        bg_hex: dummy_r.bg_hex,
    }
}

pub(super) fn emit_continued_row_span(
    col: usize,
    span: &ActiveRowSpan,
    active_spans: &[Option<ActiveRowSpan>],
    out_cells: &mut Vec<HtmlTableCell>,
    next_spans: &mut Vec<Option<ActiveRowSpan>>,
) -> usize {
    let cs = span
        .grid_span
        .min(MAX_HTML_TABLE_COLS.saturating_sub(col))
        .max(1);
    out_cells.push(HtmlTableCell {
        blocks: vec![HtmlBlock::Paragraph(HtmlPara::default())],
        grid_span: cs,
        vmerge: Some(HtmlVMerge::Continue),
        bg_hex: span.bg_hex.clone(),
    });
    for k in 0..cs {
        let rem = active_spans
            .get(col + k)
            .and_then(Option::as_ref)
            .map_or(0, |s| s.remaining_rows.saturating_sub(1));
        let entry = (rem > 0).then(|| ActiveRowSpan {
            remaining_rows: rem,
            grid_span: if k == 0 { cs } else { 1 },
            bg_hex: span.bg_hex.clone(),
        });
        set_span_slot(next_spans, col + k, entry);
    }
    cs
}

pub(super) fn fit_colspan_before_active(
    col: usize,
    requested: usize,
    active_spans: &[Option<ActiveRowSpan>],
) -> usize {
    let max_fit = MAX_HTML_TABLE_COLS.saturating_sub(col);
    let mut cs = requested.min(max_fit).max(1);
    for off in 1..cs {
        if active_spans.get(col + off).is_some_and(Option::is_some) {
            cs = off;
            break;
        }
    }
    cs
}

pub(super) fn normalize_single_table_row(
    row_is_header: bool,
    cells: &[RawHtmlCell<'_>],
    max_rowspan: usize,
    active_spans: &mut Vec<Option<ActiveRowSpan>>,
    depth: usize,
    ctx: &mut AstBuildCtx<'_>,
) -> Result<HtmlTableRow, IoError> {
    let mut out_cells = Vec::new();
    let mut next_spans: Vec<Option<ActiveRowSpan>> = Vec::with_capacity(active_spans.len());
    let mut col = 0usize;
    let mut cell_idx = 0usize;

    while col < active_spans.len() || cell_idx < cells.len() {
        if let Some(Some(span)) = active_spans.get(col) {
            col +=
                emit_continued_row_span(col, span, active_spans, &mut out_cells, &mut next_spans);
            continue;
        }
        let Some(raw) = cells.get(cell_idx) else {
            // Keep grid column indices aligned for any subsequent continued rowspan cell.
            out_cells.push(HtmlTableCell {
                blocks: vec![HtmlBlock::Paragraph(HtmlPara::default())],
                grid_span: 1,
                vmerge: None,
                bg_hex: None,
            });
            col += 1;
            continue;
        };
        cell_idx += 1;
        if col >= MAX_HTML_TABLE_COLS {
            break;
        }
        let cs = fit_colspan_before_active(col, raw.colspan, active_spans);
        let rs = raw.rowspan.min(max_rowspan).max(1);
        let blocks = build_cell_blocks(raw.elem, depth, ctx)?;
        let bg_hex = raw
            .bg_hex
            .clone()
            .or_else(|| (row_is_header || raw.is_header).then(|| "F2F2F2".to_owned()));
        out_cells.push(HtmlTableCell {
            blocks,
            grid_span: cs,
            vmerge: (rs > 1).then_some(HtmlVMerge::Restart),
            bg_hex: bg_hex.clone(),
        });
        for k in 0..cs {
            let entry = (rs > 1).then(|| ActiveRowSpan {
                remaining_rows: rs - 1,
                grid_span: if k == 0 { cs } else { 1 },
                bg_hex: bg_hex.clone(),
            });
            set_span_slot(&mut next_spans, col + k, entry);
        }
        col += cs;
    }

    while next_spans.last().is_some_and(Option::is_none) {
        next_spans.pop();
    }
    *active_spans = next_spans;

    Ok(HtmlTableRow {
        is_header: row_is_header,
        cells: out_cells,
    })
}

pub(super) fn set_span_slot(
    slots: &mut Vec<Option<ActiveRowSpan>>,
    idx: usize,
    val: Option<ActiveRowSpan>,
) {
    if idx >= slots.len() {
        slots.resize_with(idx + 1, || None);
    }
    slots[idx] = val;
}

pub(super) fn build_cell_blocks(
    cell_elem: &DomElem,
    depth: usize,
    ctx: &mut AstBuildCtx<'_>,
) -> Result<Vec<HtmlBlock>, IoError> {
    let saved_blocks = std::mem::take(&mut ctx.ast.blocks);
    let saved_para = ctx.active_para.take();
    let saved_fn = ctx.active_footnote_id.take();
    let saved_lists = std::mem::take(&mut ctx.list_stack);
    let saved_marker = ctx.pending_list_marker.take();
    let saved_in_pre = ctx.in_pre;
    ctx.in_pre = false;
    let (p_style, mut r_style) = apply_element_styles(
        cell_elem,
        &HtmlParaStyle::default(),
        &HtmlRunStyle::default(),
    );
    // Table cell background-color is stored on HtmlTableCell::bg_hex, not duplicated onto runs.
    r_style.bg_hex = None;
    walk_dom_children(&cell_elem.children, depth + 1, &p_style, &r_style, ctx)?;
    ctx.flush_para();
    let mut cell_blocks = std::mem::replace(&mut ctx.ast.blocks, saved_blocks);
    ctx.active_para = saved_para;
    ctx.active_footnote_id = saved_fn;
    ctx.list_stack = saved_lists;
    ctx.pending_list_marker = saved_marker;
    ctx.in_pre = saved_in_pre;
    if cell_blocks.is_empty() {
        cell_blocks.push(HtmlBlock::Paragraph(HtmlPara {
            style: p_style,
            inlines: Vec::new(),
            is_hr: false,
        }));
    }
    Ok(cell_blocks)
}
