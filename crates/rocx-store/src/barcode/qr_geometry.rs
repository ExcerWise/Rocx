use super::*;

pub(super) fn merge_unit_bars(raw: Vec<(usize, usize, bool)>) -> Vec<(usize, usize, bool)> {
    let mut out: Vec<(usize, usize, bool)> = Vec::with_capacity(raw.len());
    for (x, w, guard) in raw {
        if let Some(last) = out.last_mut()
            && last.2 == guard
            && last.0 + last.1 == x
        {
            last.1 += w;
        } else {
            out.push((x, w, guard));
        }
    }
    out
}

pub(super) fn encode_ean13_bars(payload: &str) -> Result<Ean13Encoded, StoreRejection> {
    let digits = compute_ean13_digits(payload)?;
    let parity = EAN13_PARITY_TABLE[usize::from(digits[0])];
    let left_quiet = 11usize;
    let right_quiet = 7usize;
    let mut x = left_quiet;
    let mut raw = Vec::new();

    // Left guard: 101
    raw.push((x, 1, true));
    raw.push((x + 2, 1, true));
    x += 3;

    for i in 0..6 {
        let l_pat = EAN13_L_PATTERNS[usize::from(digits[i + 1])];
        let pat = if parity[i] {
            reverse_7bits(!l_pat & 0x7F)
        } else {
            l_pat
        };
        push_ean_bits(pat, &mut x, false, &mut raw);
    }

    // Center guard: 01010
    raw.push((x + 1, 1, true));
    raw.push((x + 3, 1, true));
    x += 5;

    for &d in &digits[7..13] {
        let r_pat = !EAN13_L_PATTERNS[usize::from(d)] & 0x7F;
        push_ean_bits(r_pat, &mut x, false, &mut raw);
    }

    // Right guard: 101
    raw.push((x, 1, true));
    raw.push((x + 2, 1, true));
    x += 3;

    Ok(Ean13Encoded {
        total_w: x + right_quiet,
        bars: merge_unit_bars(raw),
        digits,
    })
}

// ---------------------------------------------------------------------------
// Code 39 ([0-9A-Z\-. $/+%], * start/stop)
// ---------------------------------------------------------------------------

pub(super) fn code39_pattern_mask(ch: u8) -> Option<u16> {
    match ch {
        b'0' => Some(0b000110100),
        b'1' => Some(0b100100001),
        b'2' => Some(0b001100001),
        b'3' => Some(0b101100000),
        b'4' => Some(0b000110001),
        b'5' => Some(0b100110000),
        b'6' => Some(0b001110000),
        b'7' => Some(0b000100101),
        b'8' => Some(0b100100100),
        b'9' => Some(0b001100100),
        b'A' => Some(0b100001001),
        b'B' => Some(0b001001001),
        b'C' => Some(0b101001000),
        b'D' => Some(0b000011001),
        b'E' => Some(0b100011000),
        b'F' => Some(0b001011000),
        b'G' => Some(0b000001101),
        b'H' => Some(0b100001100),
        b'I' => Some(0b001001100),
        b'J' => Some(0b000011100),
        b'K' => Some(0b100000011),
        b'L' => Some(0b001000011),
        b'M' => Some(0b101000010),
        b'N' => Some(0b000010011),
        b'O' => Some(0b100010010),
        b'P' => Some(0b001010010),
        b'Q' => Some(0b000000111),
        b'R' => Some(0b100000110),
        b'S' => Some(0b001000110),
        b'T' => Some(0b000010110),
        b'U' => Some(0b110000001),
        b'V' => Some(0b011000001),
        b'W' => Some(0b111000000),
        b'X' => Some(0b010010001),
        b'Y' => Some(0b110010000),
        b'Z' => Some(0b011010000),
        b'-' => Some(0b010000101),
        b'.' => Some(0b110000100),
        b' ' => Some(0b011000100),
        b'*' => Some(0b010010100),
        b'$' => Some(0b010101000),
        b'/' => Some(0b010100010),
        b'+' => Some(0b010001010),
        b'%' => Some(0b000101010),
        _ => None,
    }
}

pub(super) fn validate_code39_payload(payload: &str) -> Result<(), StoreRejection> {
    let bytes = payload.as_bytes();
    if bytes.is_empty() || bytes.len() > CODE39_MAX_CHARS {
        return Err(StoreRejection::InvalidArgs(format!(
            "Code 39 payload length {} must be in 1..={CODE39_MAX_CHARS}",
            bytes.len()
        )));
    }
    for &b in bytes {
        if b == b'*' || code39_pattern_mask(b).is_none() {
            return Err(StoreRejection::InvalidArgs(
                "Code 39 allows only [0-9A-Z\\-. $/+%]".to_owned(),
            ));
        }
    }
    Ok(())
}

pub(super) fn encode_code39_bars(
    payload: &str,
) -> Result<(usize, Vec<(usize, usize)>), StoreRejection> {
    validate_code39_payload(payload)?;
    let quiet = 10usize;
    let mut x = quiet;
    let mut bars = Vec::new();
    let seq = std::iter::once(b'*')
        .chain(payload.as_bytes().iter().copied())
        .chain(std::iter::once(b'*'));
    for (idx, ch) in seq.enumerate() {
        if idx > 0 {
            x += 1; // Narrow inter-character gap.
        }
        let mask = code39_pattern_mask(ch)
            .ok_or_else(|| StoreRejection::InvalidArgs("invalid Code 39 character".to_owned()))?;
        for elem_idx in 0..9 {
            let wide = ((mask >> (8 - elem_idx)) & 1) != 0;
            let w = if wide { 3 } else { 1 };
            if elem_idx % 2 == 0 {
                bars.push((x, w));
            }
            x += w;
        }
    }
    Ok((x + quiet, bars))
}

pub(super) fn glyph_5x7(ch: char) -> [u8; 7] {
    let code = ch as u32;
    if (0x20..=0x7E).contains(&code) {
        GLYPH_5X7_SPACE_TO_TILDE[(code - 0x20) as usize]
    } else {
        GLYPH_5X7_SPACE_TO_TILDE[(b'?' - 0x20) as usize]
    }
}

pub(super) fn collect_vector_label_rects(
    text: &str,
    center_x: f64,
    top_y: f64,
    cell_px: f64,
    out: &mut Vec<(f64, f64, f64, f64)>,
) {
    let chars: Vec<char> = text.chars().collect();
    if chars.is_empty() || cell_px <= 0.0 {
        return;
    }
    let advance = 6.0 * cell_px;
    let total_w = chars.len() as f64 * advance - cell_px;
    let start_x = center_x - total_w * 0.5;
    for (ci, ch) in chars.iter().enumerate() {
        let rows = glyph_5x7(*ch);
        let gx = start_x + ci as f64 * advance;
        for (ry, &mask) in rows.iter().enumerate() {
            let py = top_y + ry as f64 * cell_px;
            let mut col = 0u8;
            while col < 5 {
                if ((mask >> (4 - col)) & 1) == 0 {
                    col += 1;
                    continue;
                }
                let run_start = col;
                while col < 5 && ((mask >> (4 - col)) & 1) != 0 {
                    col += 1;
                }
                let rx = gx + f64::from(run_start) * cell_px;
                let rw = f64::from(col - run_start) * cell_px;
                out.push((rx, py, rw, cell_px));
            }
        }
    }
}

pub(super) fn append_rects_svg_path(
    svg: &mut String,
    rects: &[(f64, f64, f64, f64)],
    fg_hex: &str,
) {
    if rects.is_empty() {
        return;
    }
    let mut d = String::new();
    for &(rx, py, rw, rh) in rects {
        let _ = write!(d, "M{rx:.3} {py:.3}h{rw:.3}v{rh:.3}h-{rw:.3}z");
    }
    let _ = write!(svg, r##"<path d="{d}" fill="#{fg_hex}"/>"##);
}

pub(super) fn emu_to_svg_px(width_emu: i64, height_emu: i64) -> (f64, f64) {
    let raw_w = (width_emu as f64 / EMU_PER_INCH) * SVG_DPI;
    let raw_h = (height_emu as f64 / EMU_PER_INCH) * SVG_DPI;
    let max_dim = raw_w.max(raw_h);
    if max_dim > MAX_SVG_PX {
        let scale = MAX_SVG_PX / max_dim;
        ((raw_w * scale).max(1.0), (raw_h * scale).max(1.0))
    } else {
        (raw_w.clamp(1.0, MAX_SVG_PX), raw_h.clamp(1.0, MAX_SVG_PX))
    }
}

pub(super) fn build_qr_geometry(
    spec: &BarcodeSpec,
) -> Result<BarcodeVectorGeometry, StoreRejection> {
    let qr = encode_qr_matrix(spec.payload.as_bytes(), spec.ec_level)?;
    let quiet = 4usize;
    let vw = (qr.size + quiet * 2) as f64;
    let label_str: String = if spec.show_human_text {
        let chars: Vec<char> = spec.payload.chars().collect();
        if chars.len() > 28 {
            let mut s: String = chars[..25].iter().collect();
            s.push_str("...");
            s
        } else {
            spec.payload.clone()
        }
    } else {
        String::new()
    };
    let cell_px = if label_str.is_empty() {
        0.0
    } else {
        let target_w = (vw - 4.0).max(8.0);
        let units = (label_str.chars().count() as f64 * 6.0 - 1.0).max(1.0);
        (target_w / units).clamp(0.22, 0.55)
    };
    let text_zone = if label_str.is_empty() {
        0.0
    } else {
        cell_px * 7.0 + 1.5
    };
    let vh = vw + text_zone;

    let mut rects = Vec::new();
    for r in 0..qr.size {
        let mut c = 0usize;
        while c < qr.size {
            if !qr.module(r, c) {
                c += 1;
                continue;
            }
            let start_c = c;
            while c < qr.size && qr.module(r, c) {
                c += 1;
            }
            rects.push((
                (start_c + quiet) as f64,
                (r + quiet) as f64,
                (c - start_c) as f64,
                1.0,
            ));
        }
    }

    let mut label_rects = Vec::new();
    if !label_str.is_empty() {
        collect_vector_label_rects(&label_str, vw * 0.5, vw - 0.5, cell_px, &mut label_rects);
    }

    Ok(BarcodeVectorGeometry {
        view_width: vw,
        view_height: vh,
        width_pt: spec.width_emu as f64 / 12_700.0,
        height_pt: spec.height_emu as f64 / 12_700.0,
        fg_hex: spec.fg_hex.clone(),
        bg_hex: spec.bg_hex.clone(),
        rects,
        label_rects,
    })
}

pub(super) fn build_1d_bars_geometry(
    total_modules: usize,
    bars: &[(usize, usize, bool)],
    label_groups: &[(&str, f64, f64)],
    spec: &BarcodeSpec,
) -> BarcodeVectorGeometry {
    let vw = total_modules as f64;
    let aspect = (spec.height_emu as f64 / spec.width_emu as f64).clamp(0.18, 2.0);
    let vh = (vw * aspect).clamp(26.0, vw * 2.0);
    let top_pad = 2.0;
    let bottom_pad = 2.0;
    let text_h = if spec.show_human_text {
        (vh * 0.22).clamp(7.0, 14.0)
    } else {
        0.0
    };
    let bar_h = (vh - top_pad - bottom_pad - text_h).max(12.0);
    let guard_extra = if spec.show_human_text && bars.iter().any(|b| b.2) {
        (text_h * 0.45).clamp(2.5, 5.0)
    } else {
        0.0
    };

    let rects = bars
        .iter()
        .map(|&(x, w, is_guard)| {
            let h = if is_guard { bar_h + guard_extra } else { bar_h };
            (x as f64, top_pad, w as f64, h)
        })
        .collect();

    let mut label_rects = Vec::new();
    if spec.show_human_text {
        let label_top = top_pad + bar_h + (text_h * 0.18);
        for &(text, center_x, max_w) in label_groups {
            let char_cnt = text.chars().count().max(1);
            let units = (char_cnt as f64 * 6.0 - 1.0).max(1.0);
            let max_cell_h = (text_h * 0.72) / 7.0;
            let max_cell_w = max_w / units;
            let cell_px = max_cell_h.min(max_cell_w).clamp(0.35, 1.5);
            collect_vector_label_rects(text, center_x, label_top, cell_px, &mut label_rects);
        }
    }

    BarcodeVectorGeometry {
        view_width: vw,
        view_height: vh,
        width_pt: spec.width_emu as f64 / 12_700.0,
        height_pt: spec.height_emu as f64 / 12_700.0,
        fg_hex: spec.fg_hex.clone(),
        bg_hex: spec.bg_hex.clone(),
        rects,
        label_rects,
    }
}

/// Validates `spec` and computes offline vector rectangle geometry for layout and rendering.
pub fn encode_barcode_vector_geometry(
    spec: &BarcodeSpec,
) -> Result<BarcodeVectorGeometry, StoreRejection> {
    let clean = spec.normalized()?;
    match clean.symbology {
        BarcodeSymbology::QrCode => build_qr_geometry(&clean),
        BarcodeSymbology::Code128 => {
            let (total_w, raw_bars) = encode_code128_bars(&clean.payload)?;
            let bars: Vec<(usize, usize, bool)> =
                raw_bars.into_iter().map(|(x, w)| (x, w, false)).collect();
            let center = total_w as f64 * 0.5;
            let avail_w = (total_w.saturating_sub(20)) as f64;
            Ok(build_1d_bars_geometry(
                total_w,
                &bars,
                &[(&clean.payload, center, avail_w)],
                &clean,
            ))
        }
        BarcodeSymbology::Ean13 => {
            let ean = encode_ean13_bars(&clean.payload)?;
            let full: String = ean.digits.iter().map(|d| char::from(b'0' + d)).collect();
            let d0 = &full[0..1];
            let left_grp = &full[1..7];
            let right_grp = &full[7..13];
            Ok(build_1d_bars_geometry(
                ean.total_w,
                &ean.bars,
                &[
                    (d0, 5.5, 7.0),
                    (left_grp, 35.0, 39.0),
                    (right_grp, 82.0, 39.0),
                ],
                &clean,
            ))
        }
        BarcodeSymbology::Code39 => {
            let (total_w, raw_bars) = encode_code39_bars(&clean.payload)?;
            let bars: Vec<(usize, usize, bool)> =
                raw_bars.into_iter().map(|(x, w)| (x, w, false)).collect();
            let label = format!("*{}*", clean.payload);
            let center = total_w as f64 * 0.5;
            let avail_w = (total_w.saturating_sub(20)) as f64;
            Ok(build_1d_bars_geometry(
                total_w,
                &bars,
                &[(&label, center, avail_w)],
                &clean,
            ))
        }
    }
}

pub(super) fn start_svg(
    vw: f64,
    vh: f64,
    width_px: f64,
    height_px: f64,
    bg_hex: Option<&str>,
) -> String {
    let mut svg = format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {vw:.3} {vh:.3}" width="{width_px:.2}" height="{height_px:.2}">"#,
    );
    if let Some(bg) = bg_hex {
        let _ = write!(
            svg,
            r##"<rect x="0" y="0" width="{vw:.3}" height="{vh:.3}" fill="#{bg}"/>"##
        );
    }
    svg
}

/// Validates `spec` and renders a strictly offline SVG (`<svg xmlns="http://www.w3.org/2000/svg" ...>`).
pub fn render_barcode_svg(spec: &BarcodeSpec) -> Result<String, StoreRejection> {
    let clean = spec.normalized()?;
    let geom = encode_barcode_vector_geometry(&clean)?;
    let (w_px, h_px) = emu_to_svg_px(clean.width_emu, clean.height_emu);
    let mut svg = start_svg(
        geom.view_width,
        geom.view_height,
        w_px,
        h_px,
        geom.bg_hex.as_deref(),
    );
    for &(x, y, w, h) in &geom.rects {
        let _ = write!(
            svg,
            r##"<rect x="{x}" y="{y:.3}" width="{w}" height="{h:.3}" fill="#{}"/>"##,
            geom.fg_hex
        );
    }
    append_rects_svg_path(&mut svg, &geom.label_rects, &geom.fg_hex);
    svg.push_str("</svg>");
    Ok(svg)
}

// ---------------------------------------------------------------------------
// OOXML DrawingML `<a:ext uri="{ROCX_BARCODE_EXT_URI}">` Metadata Helpers
// ---------------------------------------------------------------------------

pub(super) fn unprefixed_attr(local: &str, value: impl Into<Box<str>>) -> OoxmlAttribute {
    OoxmlAttribute::new(XmlNamespace::None, local, None, value)
}

pub(super) fn a_elem(
    alloc: &mut NodeIdAllocator,
    local: &str,
    attrs: Vec<OoxmlAttribute>,
    children: Vec<OoxmlNode>,
) -> Arc<OoxmlElement> {
    Arc::new(OoxmlElement {
        id: alloc.alloc(),
        kind: NodeKind::Generic,
        prefix_tag: PrefixTag::A,
        namespace: XmlNamespace::DrawingMl,
        local_name: Arc::from(local),
        meta: None,
        attributes: attrs.into_boxed_slice(),
        children: children.into_boxed_slice(),
    })
}

pub(crate) fn is_barcode_ext(node: &OoxmlNode) -> bool {
    node.as_element().is_some_and(|e| {
        e.namespace == XmlNamespace::DrawingMl
            && e.local_name.as_ref() == "ext"
            && e.attr(&XmlNamespace::None, "uri") == Some(ROCX_BARCODE_EXT_URI)
    })
}

pub(crate) fn build_barcode_ext_node(
    spec: &BarcodeSpec,
    alloc: &mut NodeIdAllocator,
) -> Result<OoxmlNode, StoreRejection> {
    let norm = spec.normalized()?;
    let mut attrs = vec![
        unprefixed_attr("symbology", symbology_id_str(norm.symbology)),
        unprefixed_attr("payload", norm.payload),
        unprefixed_attr("ecLevel", ec_level_id_str(norm.ec_level)),
        unprefixed_attr("fg", norm.fg_hex),
        unprefixed_attr("showText", if norm.show_human_text { "1" } else { "0" }),
        unprefixed_attr("widthEmu", norm.width_emu.to_string()),
        unprefixed_attr("heightEmu", norm.height_emu.to_string()),
    ];
    if let Some(bg) = norm.bg_hex {
        attrs.push(unprefixed_attr("bg", bg));
    }
    let meta_elem = Arc::new(OoxmlElement {
        id: alloc.alloc(),
        kind: NodeKind::Generic,
        prefix_tag: PrefixTag::Custom,
        namespace: XmlNamespace::from_uri(ROCX_EXT_NS),
        local_name: Arc::from("barcode"),
        meta: ElementMeta::from_parts(
            Some(Arc::from("rocx")),
            Arc::from([NamespaceBinding {
                prefix: "rocx".to_owned(),
                namespace: XmlNamespace::from_uri(ROCX_EXT_NS),
            }]),
        ),
        attributes: attrs.into_boxed_slice(),
        children: Box::new([]),
    });
    Ok(OoxmlNode::Element(a_elem(
        alloc,
        "ext",
        vec![unprefixed_attr("uri", ROCX_BARCODE_EXT_URI)],
        vec![OoxmlNode::Element(meta_elem)],
    )))
}

pub(super) fn find_drawing_extent_emu(drawing: &OoxmlElement) -> Option<(i64, i64)> {
    for top in &drawing.children {
        let Some(container) = top.as_element() else {
            continue;
        };
        if !matches!(
            container.kind,
            NodeKind::InlineDrawing | NodeKind::AnchoredDrawing
        ) {
            continue;
        }
        for c in &container.children {
            let Some(ce) = c.as_element() else {
                continue;
            };
            if ce.kind == NodeKind::DrawingExtent
                && let Some(cx_raw) = ce.attr(&XmlNamespace::None, "cx")
                && let Some(cy_raw) = ce.attr(&XmlNamespace::None, "cy")
                && let Some(cx) = parse_i64_bytes(cx_raw.as_bytes())
                && let Some(cy) = parse_i64_bytes(cy_raw.as_bytes())
                && cx > 0
                && cy > 0
            {
                return Some((cx, cy));
            }
        }
    }
    None
}

pub(super) fn find_barcode_ext_elem(elem: &OoxmlElement) -> Option<&OoxmlElement> {
    if elem.namespace == XmlNamespace::DrawingMl
        && elem.local_name.as_ref() == "ext"
        && elem.attr(&XmlNamespace::None, "uri") == Some(ROCX_BARCODE_EXT_URI)
    {
        for c in &elem.children {
            if let Some(ce) = c.as_element()
                && ce.local_name.as_ref() == "barcode"
            {
                return Some(ce);
            }
        }
    }
    for c in &elem.children {
        if let Some(ce) = c.as_element()
            && let Some(found) = find_barcode_ext_elem(ce)
        {
            return Some(found);
        }
    }
    None
}

/// Reads lossless [`BarcodeSpec`] metadata stored inside `<a:ext uri="{ROCX_BARCODE_EXT_URI}">` on `drawing`.
#[must_use]
pub fn read_barcode_spec(drawing: &OoxmlElement) -> Option<BarcodeSpec> {
    let bc = find_barcode_ext_elem(drawing)?;
    let symbology = parse_symbology_str(bc.attr(&XmlNamespace::None, "symbology")?)?;
    let payload = bc.attr(&XmlNamespace::None, "payload")?.to_owned();
    let ec_level = bc
        .attr(&XmlNamespace::None, "ecLevel")
        .and_then(parse_ec_level_str)
        .unwrap_or_default();
    let fg_hex = bc
        .attr(&XmlNamespace::None, "fg")
        .and_then(|s| normalize_hex_rgb(s).ok())?;
    let bg_hex = match bc.attr(&XmlNamespace::None, "bg") {
        Some(raw) if !raw.trim().is_empty() => Some(normalize_hex_rgb(raw).ok()?),
        _ => None,
    };
    let show_human_text = matches!(
        bc.attr(&XmlNamespace::None, "showText").map(str::trim),
        Some("1" | "true")
    );
    let fallback_w = bc
        .attr(&XmlNamespace::None, "widthEmu")
        .and_then(|s| parse_i64_bytes(s.as_bytes()))
        .unwrap_or(DEFAULT_BARCODE_WIDTH_EMU);
    let fallback_h = bc
        .attr(&XmlNamespace::None, "heightEmu")
        .and_then(|s| parse_i64_bytes(s.as_bytes()))
        .unwrap_or(DEFAULT_BARCODE_HEIGHT_EMU);
    let (width_emu, height_emu) =
        find_drawing_extent_emu(drawing).unwrap_or((fallback_w, fallback_h));
    let spec = BarcodeSpec {
        symbology,
        payload,
        ec_level,
        fg_hex,
        bg_hex,
        show_human_text,
        width_emu,
        height_emu,
    };
    spec.validate().ok()?;
    Some(spec)
}
