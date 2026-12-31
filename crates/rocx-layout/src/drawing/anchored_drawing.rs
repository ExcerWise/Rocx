use super::{
    AnchorResolveCtx, Cursor, DEFAULT_DPI, DrawingBox, DrawingResolveOptions, DrawingWrapPaddingPt,
    MAX_DPI_SCAN_CHUNKS, MAX_DRAWING_EXTENT_PT, MAX_IMAGE_ALLOC_BYTES, MAX_IMAGE_BYTES,
    MAX_IMAGE_DIMENSION_PX, MAX_RASTER_PIXELS, MAX_SVG_BYTES, MAX_SVG_XML_NODES, MAX_VALID_DPI,
    MIN_VALID_DPI, OoxmlElement, OoxmlNode, OoxmlPackage, PX_TO_PT, ParsedAnchoredDrawing, PartId,
    ProbedSvg, Rect, ResolvedInlineDrawing, SVG_FUNCIRI_ATTRS, ThemeCatalog, XmlNamespace,
    anchor_rel_h_span, anchor_rel_v_span, attach_ink_strokes_to_extras, attr_bool, attr_emu_pt,
    finalize_standalone_geom_and_extras, find_child_local, parse_anchored_vml_pict,
    parse_inline_content_part_drawing, parse_position_h, parse_position_v, parse_size_rel_h,
    parse_size_rel_v, parse_wrap_mode, resolve_common_drawing, resolve_inline_vml_pict,
    rotated_aabb,
};

/// Returns `true` when `bytes` begins with a JPEG XL codestream or container signature.
#[must_use]
pub fn is_jxl_signature(bytes: &[u8]) -> bool {
    matches!(
        jxl::api::check_signature(bytes),
        jxl::api::JxlSignature::Codestream | jxl::api::JxlSignature::Container
    )
}

pub(super) fn probe_jxl_dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
    if !is_jxl_signature(bytes) {
        return None;
    }
    let max_px = u64::from(MAX_IMAGE_DIMENSION_PX);
    let sample_limit =
        usize::try_from(max_px.saturating_mul(max_px).saturating_mul(4)).unwrap_or(usize::MAX);
    let mut options = jxl::api::JxlDecoderOptions::default();
    options.adjust_orientation = true;
    options.skip_preview = true;
    options.max_profile_level = jxl::api::ProfileLevel::Main5;
    options.sample_limit = Some(sample_limit);
    let mut decoder = jxl::api::JxlDecoder::new(options);
    let mut input = bytes;
    if !matches!(
        decoder.process(&mut input, None, None),
        Ok(jxl::api::Event::BasicInfo)
    ) {
        return None;
    }
    let info = decoder.basic_info()?;
    let w = u32::try_from(info.size.0).ok()?;
    let h = u32::try_from(info.size.1).ok()?;
    let total_px = u64::from(w).checked_mul(u64::from(h))?;
    if w == 0
        || h == 0
        || w > MAX_IMAGE_DIMENSION_PX
        || h > MAX_IMAGE_DIMENSION_PX
        || total_px > max_px.saturating_mul(max_px)
    {
        return None;
    }
    Some((w, h))
}

/// Probes raster image dimensions from header bytes without network/disk access.
#[must_use]
pub fn probe_raster_dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
    if bytes.is_empty() || bytes.len() > MAX_IMAGE_BYTES {
        return None;
    }
    if is_jxl_signature(bytes) {
        return probe_jxl_dimensions(bytes);
    }
    if let Some((w_pt, h_pt)) = probe_metafile_natural_size_pt(bytes) {
        let raw_w = (w_pt * (DEFAULT_DPI / 72.0)).max(1.0);
        let raw_h = (h_pt * (DEFAULT_DPI / 72.0)).max(1.0);
        let cap = 1024.0_f64;
        let max_side = raw_w.max(raw_h);
        let scale = if max_side > cap { cap / max_side } else { 1.0 };
        return Some((
            (raw_w * scale).round().clamp(1.0, cap) as u32,
            (raw_h * scale).round().clamp(1.0, cap) as u32,
        ));
    }
    let mut reader = image::ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .ok()?;
    let fmt = reader.format()?;
    if !matches!(
        fmt,
        image::ImageFormat::Png
            | image::ImageFormat::Jpeg
            | image::ImageFormat::Gif
            | image::ImageFormat::Bmp
            | image::ImageFormat::WebP
            | image::ImageFormat::Tiff
    ) {
        return None;
    }
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(MAX_IMAGE_DIMENSION_PX);
    limits.max_image_height = Some(MAX_IMAGE_DIMENSION_PX);
    limits.max_alloc = Some(MAX_IMAGE_ALLOC_BYTES);
    reader.limits(limits);
    let (w, h) = reader.into_dimensions().ok()?;
    let total_px = u64::from(w).checked_mul(u64::from(h))?;
    if w == 0 || h == 0 || w > MAX_IMAGE_DIMENSION_PX || h > MAX_IMAGE_DIMENSION_PX {
        return None;
    }
    if total_px > MAX_RASTER_PIXELS {
        return None;
    }
    Some((w, h))
}

pub(super) fn is_valid_dpi_pair(dx: f64, dy: f64) -> bool {
    dx.is_finite()
        && dy.is_finite()
        && (MIN_VALID_DPI..=MAX_VALID_DPI).contains(&dx)
        && (MIN_VALID_DPI..=MAX_VALID_DPI).contains(&dy)
}

pub(super) fn read_be_u32(bytes: &[u8], offset: usize) -> Option<u32> {
    let slice = bytes.get(offset..offset + 4)?;
    Some(u32::from_be_bytes([slice[0], slice[1], slice[2], slice[3]]))
}

pub(super) fn read_be_u16(bytes: &[u8], offset: usize) -> Option<u16> {
    let slice = bytes.get(offset..offset + 2)?;
    Some(u16::from_be_bytes([slice[0], slice[1]]))
}

pub(super) fn read_le_i32(bytes: &[u8], offset: usize) -> Option<i32> {
    let slice = bytes.get(offset..offset + 4)?;
    Some(i32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]]))
}

pub(super) fn read_le_u32(bytes: &[u8], offset: usize) -> Option<u32> {
    let slice = bytes.get(offset..offset + 4)?;
    Some(u32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]]))
}

pub(super) fn probe_png_dpi(bytes: &[u8]) -> Option<(f64, f64)> {
    const PNG_SIG: &[u8; 8] = b"\x89PNG\r\n\x1a\n";
    if bytes.get(..8) != Some(PNG_SIG.as_slice()) {
        return None;
    }
    let mut pos = 8usize;
    for _ in 0..MAX_DPI_SCAN_CHUNKS {
        let len = usize::try_from(read_be_u32(bytes, pos)?).ok()?;
        let chunk_type = bytes.get(pos + 4..pos + 8)?;
        let data_start = pos.checked_add(8)?;
        let data_end = data_start.checked_add(len)?;
        if data_end + 4 > bytes.len() {
            break;
        }
        if chunk_type == b"pHYs" && len == 9 {
            let px = f64::from(read_be_u32(bytes, data_start)?);
            let py = f64::from(read_be_u32(bytes, data_start + 4)?);
            let unit = bytes[data_start + 8];
            if unit == 1 {
                let dx = px * 0.0254;
                let dy = py * 0.0254;
                if is_valid_dpi_pair(dx, dy) {
                    return Some((dx, dy));
                }
            } else if unit == 0 && px > 0.0 && py > 0.0 {
                let dy = DEFAULT_DPI * (py / px);
                if is_valid_dpi_pair(DEFAULT_DPI, dy) {
                    return Some((DEFAULT_DPI, dy));
                }
            }
            return None;
        }
        if chunk_type == b"IDAT" || chunk_type == b"IEND" {
            break;
        }
        pos = data_end + 4;
    }
    None
}

pub(super) fn probe_jpeg_dpi(bytes: &[u8]) -> Option<(f64, f64)> {
    if bytes.get(..2) != Some(&[0xFF, 0xD8]) {
        return None;
    }
    let mut pos = 2usize;
    for _ in 0..MAX_DPI_SCAN_CHUNKS {
        while bytes.get(pos) == Some(&0xFF) {
            pos += 1;
        }
        let marker = *bytes.get(pos)?;
        pos += 1;
        if marker == 0xD9 || marker == 0xDA {
            break;
        }
        if marker == 0x00 || marker == 0x01 || (0xD0..=0xD7).contains(&marker) {
            continue;
        }
        let seg_len = usize::from(read_be_u16(bytes, pos)?);
        if seg_len < 2 || pos + seg_len > bytes.len() {
            break;
        }
        let payload = bytes.get(pos + 2..pos + seg_len)?;
        if marker == 0xE0 && payload.get(..5) == Some(b"JFIF\0".as_slice()) && payload.len() >= 12 {
            let units = payload[7];
            let xd = f64::from(read_be_u16(payload, 8)?);
            let yd = f64::from(read_be_u16(payload, 10)?);
            let (dx, dy) = match units {
                1 => (xd, yd),
                2 => (xd * 2.54, yd * 2.54),
                0 if xd > 0.0 && yd > 0.0 => (DEFAULT_DPI, DEFAULT_DPI * (yd / xd)),
                _ => return None,
            };
            if is_valid_dpi_pair(dx, dy) {
                return Some((dx, dy));
            }
            return None;
        }
        pos += seg_len;
    }
    None
}

pub(super) fn probe_bmp_dpi(bytes: &[u8]) -> Option<(f64, f64)> {
    if bytes.get(..2) != Some(b"BM".as_slice()) || bytes.len() < 54 {
        return None;
    }
    let dib_size = read_le_u32(bytes, 14)?;
    if dib_size < 40 {
        return None;
    }
    let x_ppm = read_le_i32(bytes, 38)?;
    let y_ppm = read_le_i32(bytes, 42)?;
    if x_ppm <= 0 || y_ppm <= 0 {
        return None;
    }
    let dx = f64::from(x_ppm) * 0.0254;
    let dy = f64::from(y_ppm) * 0.0254;
    is_valid_dpi_pair(dx, dy).then_some((dx, dy))
}

/// Probes embedded horizontal and vertical DPI from PNG `pHYs`, JPEG `JFIF`, or BMP headers.
///
/// Defaults to `(96.0, 96.0)` when DPI metadata is absent or invalid.
#[must_use]
pub fn probe_raster_dpi(bytes: &[u8]) -> (f64, f64) {
    if bytes.is_empty() || bytes.len() > MAX_IMAGE_BYTES {
        return (DEFAULT_DPI, DEFAULT_DPI);
    }
    probe_png_dpi(bytes)
        .or_else(|| probe_jpeg_dpi(bytes))
        .or_else(|| probe_bmp_dpi(bytes))
        .unwrap_or((DEFAULT_DPI, DEFAULT_DPI))
}

/// Probes natural physical `(width_pt, height_pt)` from raster pixels+DPI, SVG, or WMF/EMF headers.
#[must_use]
pub fn probe_image_natural_size_pt(bytes: &[u8], content_type: Option<&str>) -> Option<(f64, f64)> {
    let is_svg = content_type.is_some_and(|ct| ct.trim().eq_ignore_ascii_case("image/svg+xml"));
    if is_svg {
        let probed = probe_svg_dimensions(bytes)?;
        return Some((probed.width_pt, probed.height_pt));
    }
    if content_type.is_none()
        && let Some(probed) = probe_svg_dimensions(bytes)
    {
        return Some((probed.width_pt, probed.height_pt));
    }
    if let Some((w_pt, h_pt)) = probe_metafile_natural_size_pt(bytes) {
        return Some((w_pt, h_pt));
    }
    let (w_px, h_px) = probe_raster_dimensions(bytes)?;
    let (dpi_x, dpi_y) = probe_raster_dpi(bytes);
    let w_pt = (f64::from(w_px) * 72.0 / dpi_x).clamp(0.1, MAX_DRAWING_EXTENT_PT);
    let h_pt = (f64::from(h_px) * 72.0 / dpi_y).clamp(0.1, MAX_DRAWING_EXTENT_PT);
    Some((w_pt, h_pt))
}

pub(super) fn probe_metafile_natural_size_pt(bytes: &[u8]) -> Option<(f64, f64)> {
    if bytes.len() >= 22 && read_le_u32(bytes, 0) == Some(0x9AC6_CDD7) {
        let left = f64::from(i16::from_le_bytes([bytes[6], bytes[7]]));
        let top = f64::from(i16::from_le_bytes([bytes[8], bytes[9]]));
        let right = f64::from(i16::from_le_bytes([bytes[10], bytes[11]]));
        let bottom = f64::from(i16::from_le_bytes([bytes[12], bytes[13]]));
        let inch = f64::from(u16::from_le_bytes([bytes[14], bytes[15]]).max(1));
        let lw = (right - left).abs();
        let lh = (bottom - top).abs();
        if lw > 0.0 && lh > 0.0 {
            return Some((
                (lw * 72.0 / inch).clamp(0.1, MAX_DRAWING_EXTENT_PT),
                (lh * 72.0 / inch).clamp(0.1, MAX_DRAWING_EXTENT_PT),
            ));
        }
        return Some((240.0, 180.0));
    }
    if bytes.len() >= 44
        && read_le_u32(bytes, 0) == Some(1)
        && read_le_u32(bytes, 4).is_some_and(|sz| sz >= 88)
        && read_le_u32(bytes, 40) == Some(0x464D_4520)
    {
        let fl = f64::from(read_le_i32(bytes, 24)?);
        let ft = f64::from(read_le_i32(bytes, 28)?);
        let fr = f64::from(read_le_i32(bytes, 32)?);
        let fb = f64::from(read_le_i32(bytes, 36)?);
        let fw = (fr - fl).abs();
        let fh = (fb - ft).abs();
        if fw > 0.0 && fh > 0.0 {
            return Some((
                (fw * 72.0 / 2540.0).clamp(0.1, MAX_DRAWING_EXTENT_PT),
                (fh * 72.0 / 2540.0).clamp(0.1, MAX_DRAWING_EXTENT_PT),
            ));
        }
        let bl = f64::from(read_le_i32(bytes, 8)?);
        let bt = f64::from(read_le_i32(bytes, 12)?);
        let br = f64::from(read_le_i32(bytes, 16)?);
        let bb = f64::from(read_le_i32(bytes, 20)?);
        let bw = (br - bl).abs();
        let bh = (bb - bt).abs();
        if bw > 0.0 && bh > 0.0 {
            return Some((
                (bw * 0.75).clamp(0.1, MAX_DRAWING_EXTENT_PT),
                (bh * 0.75).clamp(0.1, MAX_DRAWING_EXTENT_PT),
            ));
        }
        return Some((240.0, 180.0));
    }
    None
}

/// Fits `(natural_w_pt, natural_h_pt)` proportionally into `(max_w_pt, max_h_pt)`.
///
/// When `upscale_to_width` is `false`, smaller images keep their natural size (scale `<= 1.0`).
#[must_use]
pub fn fit_image_size_to_bounds_pt(
    natural_w_pt: f64,
    natural_h_pt: f64,
    max_w_pt: f64,
    max_h_pt: f64,
    upscale_to_width: bool,
) -> (f64, f64) {
    if !natural_w_pt.is_finite()
        || !natural_h_pt.is_finite()
        || natural_w_pt <= 0.0
        || natural_h_pt <= 0.0
        || !max_w_pt.is_finite()
        || !max_h_pt.is_finite()
        || max_w_pt <= 0.0
        || max_h_pt <= 0.0
    {
        return (72.0, 72.0);
    }
    let scale_w = max_w_pt / natural_w_pt;
    let scale_h = max_h_pt / natural_h_pt;
    let scale = if upscale_to_width {
        scale_w.min(scale_h)
    } else {
        scale_w.min(scale_h).min(1.0)
    };
    let w = (natural_w_pt * scale).clamp(1.0, MAX_DRAWING_EXTENT_PT);
    let h = (natural_h_pt * scale).clamp(1.0, MAX_DRAWING_EXTENT_PT);
    (w, h)
}

/// Probes SVG dimensions offline via `usvg` with DTD disabled and external URIs refused.
#[must_use]
pub fn probe_svg_dimensions(bytes: &[u8]) -> Option<ProbedSvg> {
    if bytes.is_empty() || bytes.len() > MAX_SVG_BYTES {
        return None;
    }
    let svg_str = std::str::from_utf8(bytes).ok()?;
    let roxml_opts = usvg::roxmltree::ParsingOptions {
        allow_dtd: false,
        nodes_limit: MAX_SVG_XML_NODES,
        ..usvg::roxmltree::ParsingOptions::default()
    };
    let doc = usvg::roxmltree::Document::parse_with_options(svg_str, roxml_opts).ok()?;
    let rejected_external_refs = count_external_svg_refs(&doc);
    let opts = usvg::Options {
        resources_dir: None,
        dpi: 96.0,
        ..usvg::Options::default()
    };
    let resolvers = usvg::Resolvers {
        image_href: usvg::ImageHrefResolver {
            resolve_data: Box::new(|_mime, _data, _opts, _resolvers| None),
            resolve_string: Box::new(|_href, _opts, _resolvers| None),
        },
    };
    let tree = usvg::Tree::from_xmltree(&doc, &opts, &resolvers).ok()?;
    let rendered_image_nodes = count_usvg_image_nodes(tree.root(), 0);
    let size = tree.size();
    let width_pt = f64::from(size.width()) * PX_TO_PT;
    let height_pt = f64::from(size.height()) * PX_TO_PT;
    if !width_pt.is_finite()
        || !height_pt.is_finite()
        || width_pt <= 0.0
        || height_pt <= 0.0
        || width_pt > MAX_DRAWING_EXTENT_PT
        || height_pt > MAX_DRAWING_EXTENT_PT
    {
        return None;
    }
    Some(ProbedSvg {
        width_pt,
        height_pt,
        rejected_external_refs,
        rendered_image_nodes,
    })
}

pub(super) fn count_external_svg_refs(doc: &usvg::roxmltree::Document<'_>) -> usize {
    let mut rejected = 0_usize;
    for node in doc.descendants() {
        if !node.is_element() {
            continue;
        }
        let tag = node.tag_name().name();
        if tag == "style" {
            rejected += count_style_element_external_refs(node);
        }
        let uri_holder = matches!(tag, "image" | "feImage" | "use" | "script" | "a");
        for attr in node.attributes() {
            let name = attr.name();
            let val = attr.value().trim();
            if uri_holder && (name == "href" || name.ends_with(":href")) {
                if is_unsafe_svg_uri(val) {
                    rejected += 1;
                }
            } else if name == "style" || SVG_FUNCIRI_ATTRS.contains(&name) {
                rejected += count_external_css_refs(val);
            }
        }
    }
    rejected
}

pub(super) fn count_style_element_external_refs(node: usvg::roxmltree::Node<'_, '_>) -> usize {
    let mut text_nodes = node
        .children()
        .filter(|c| c.is_text())
        .filter_map(|c| c.text());
    let Some(first) = text_nodes.next() else {
        return 0;
    };
    let mut combined = String::new();
    for part in text_nodes {
        if combined.is_empty() {
            combined.push_str(first);
        }
        combined.push_str(part);
    }
    if combined.is_empty() {
        count_external_css_refs(first)
    } else {
        count_external_css_refs(&combined)
    }
}

pub(super) fn is_unsafe_svg_uri(val: &str) -> bool {
    if val.is_empty() || val.starts_with('#') {
        return false;
    }
    let lower = val.to_ascii_lowercase();
    !(lower.starts_with("data:image/png")
        || lower.starts_with("data:image/jpeg")
        || lower.starts_with("data:image/gif")
        || lower.starts_with("data:image/webp")
        || lower.starts_with("data:image/jxl"))
}

pub(super) fn count_external_css_refs(css: &str) -> usize {
    let bytes = css.as_bytes();
    let mut rejected = 0_usize;
    let mut i = 0_usize;

    while i < bytes.len() {
        let next = skip_css_ws_and_comments(bytes, i);
        if next > i {
            i = next;
            continue;
        }
        let b = bytes[i];
        if b == b'"' || b == b'\'' {
            let (_, after) = scan_css_quoted(css, i);
            i = after;
            continue;
        }
        if starts_with_css_import(bytes, i) {
            let (hit, after) = scan_css_import(css, i + 7);
            rejected += usize::from(hit);
            i = after;
            continue;
        }
        if is_url_call_at(bytes, i) {
            let (arg, after) = parse_css_url_arg(css, i + 4);
            if is_unsafe_svg_uri(arg) {
                rejected += 1;
            }
            i = after;
            continue;
        }
        i += utf8_step(css, i, b);
    }
    rejected
}

pub(super) fn utf8_step(s: &str, i: usize, b: u8) -> usize {
    if b < 0x80 {
        1
    } else {
        s[i..].chars().next().map_or(1, char::len_utf8)
    }
}

pub(super) const fn is_css_ident_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_' || b == b'-'
}

pub(super) fn skip_css_ws_and_comments(bytes: &[u8], mut i: usize) -> usize {
    loop {
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if bytes.get(i..i + 2) == Some(b"/*") {
            i += 2;
            while i < bytes.len() {
                if bytes.get(i..i + 2) == Some(b"*/") {
                    i += 2;
                    break;
                }
                i += 1;
            }
            continue;
        }
        break;
    }
    i
}

pub(super) fn starts_with_css_import(bytes: &[u8], i: usize) -> bool {
    bytes
        .get(i..i + 7)
        .is_some_and(|s| s.eq_ignore_ascii_case(b"@import"))
        && bytes.get(i + 7).is_none_or(|&b| !is_css_ident_byte(b))
}

pub(super) fn is_url_call_at(bytes: &[u8], i: usize) -> bool {
    if i > 0 && is_css_ident_byte(bytes[i - 1]) {
        return false;
    }
    bytes
        .get(i..i + 4)
        .is_some_and(|s| s.eq_ignore_ascii_case(b"url("))
}

pub(super) fn scan_css_quoted(css: &str, quote_pos: usize) -> (&str, usize) {
    let bytes = css.as_bytes();
    let quote = bytes[quote_pos];
    let start = quote_pos + 1;
    let mut i = start;
    while i < bytes.len() {
        let b = bytes[i];
        if b == b'\\' {
            if i + 1 >= bytes.len() {
                break;
            }
            i += 1 + utf8_step(css, i + 1, bytes[i + 1]);
            continue;
        }
        if b == quote {
            return (&css[start..i], i + 1);
        }
        i += utf8_step(css, i, b);
    }
    (&css[start..], bytes.len())
}

pub(super) fn scan_css_import(css: &str, after_kw: usize) -> (bool, usize) {
    let bytes = css.as_bytes();
    let pos = skip_css_ws_and_comments(bytes, after_kw);
    if pos >= bytes.len() {
        return (false, pos);
    }
    if bytes[pos] == b'"' || bytes[pos] == b'\'' {
        let (target, after) = scan_css_quoted(css, pos);
        return (is_unsafe_svg_uri(target.trim()), after);
    }
    if is_url_call_at(bytes, pos) {
        return (false, pos);
    }
    (bytes[pos] != b';', pos)
}

pub(super) fn parse_css_url_arg(css: &str, open_paren_next: usize) -> (&str, usize) {
    let bytes = css.as_bytes();
    let mut i = skip_css_ws_and_comments(bytes, open_paren_next);
    if i < bytes.len() && (bytes[i] == b'"' || bytes[i] == b'\'') {
        let (inner, after_quote) = scan_css_quoted(css, i);
        let mut tail = skip_css_ws_and_comments(bytes, after_quote);
        if tail < bytes.len() && bytes[tail] == b')' {
            tail += 1;
        }
        return (inner.trim(), tail);
    }
    let start = i;
    while i < bytes.len() && bytes[i] != b')' {
        if bytes[i] == b'\\' && i + 1 < bytes.len() {
            i += 1 + utf8_step(css, i + 1, bytes[i + 1]);
        } else {
            i += utf8_step(css, i, bytes[i]);
        }
    }
    let raw = css[start..i].trim();
    if i < bytes.len() && bytes[i] == b')' {
        i += 1;
    }
    (raw, i)
}

pub(super) fn count_usvg_image_nodes(group: &usvg::Group, depth: usize) -> usize {
    if depth >= 128 {
        return 0;
    }
    let mut total = 0_usize;
    for child in group.children() {
        match child {
            usvg::Node::Image(_) => total += 1,
            usvg::Node::Group(inner) => {
                total += count_usvg_image_nodes(inner, depth + 1);
            }
            _ => {}
        }
    }
    total
}

/// Checks if a `<w:drawing>` element contains an anchored float (`wp:anchor`).
pub(crate) fn drawing_is_anchored(drawing: &OoxmlElement) -> bool {
    drawing.children.iter().any(|child| {
        matches!(
            child,
            OoxmlNode::Element(el) if el.local_name.as_ref() == "anchor"
        )
    })
}

/// Resolves an inline `<w:drawing>` (`wp:inline`) or shape fallback into a [`ResolvedInlineDrawing`].
pub(crate) fn resolve_inline_drawing(
    drawing_el: &OoxmlElement,
    part_id: &PartId,
    pkg: Option<&OoxmlPackage>,
    theme: &ThemeCatalog,
    opts: DrawingResolveOptions<'_, '_>,
) -> Option<ResolvedInlineDrawing> {
    if drawing_el.is_wml("pict") {
        return resolve_inline_vml_pict(drawing_el, part_id, pkg, opts);
    }
    if drawing_el.namespace == XmlNamespace::W14 && drawing_el.local_name.as_ref() == "contentPart"
    {
        return parse_inline_content_part_drawing(drawing_el, part_id, pkg);
    }
    let container = find_child_local(drawing_el, "inline").unwrap_or(drawing_el);
    let resolved = resolve_common_drawing(drawing_el.id, container, part_id, pkg, theme, opts)?;

    let unrotated_w = resolved.unrotated_w;
    let unrotated_h = resolved.unrotated_h;
    let (rot_w, rot_h) = rotated_aabb(unrotated_w, unrotated_h, resolved.rotation_deg);
    let occupied_w = (rot_w + resolved.eff_left + resolved.eff_right).min(MAX_DRAWING_EXTENT_PT);
    let occupied_h = (rot_h + resolved.eff_top + resolved.eff_bottom).min(MAX_DRAWING_EXTENT_PT);
    let offset_x = resolved.eff_left + 0.5 * (rot_w - unrotated_w);
    let offset_y = resolved.eff_top + 0.5 * (rot_h - unrotated_h);

    let local_rect = Rect::new(0.0, 0.0, unrotated_w, unrotated_h);
    let (vector_path, mut style_extras) = finalize_standalone_geom_and_extras(
        resolved.shape_spec.as_ref(),
        local_rect,
        resolved.rotation_deg,
        resolved.flip_h,
        resolved.flip_v,
        &resolved.appearance,
    );
    attach_ink_strokes_to_extras(&mut style_extras, resolved.ink_strokes);

    let drawing_box = DrawingBox {
        node_id: drawing_el.id,
        part_id: part_id.clone(),
        embed_rel_id: resolved.embed_rel_id,
        rect: local_rect,
        rotation_deg: resolved.rotation_deg,
        flip_h: resolved.flip_h,
        flip_v: resolved.flip_v,
        opacity: resolved.opacity,
        crop: resolved.crop,
        vector_path,
        fill_color: resolved.appearance.fill_color,
        stroke_color: resolved.appearance.stroke_color,
        stroke_width_pt: resolved.appearance.stroke_width_pt,
        textbox_blocks: resolved.textbox_blocks,
        image_effects: resolved.image_effects,
        stroke_dash: resolved.appearance.stroke_dash,
        linked_txbx_id: resolved.linked_txbx_id,
        linked_txbx_seq: resolved.linked_txbx_seq,
        has_overflow: resolved.has_overflow,
        diagram_shapes: resolved.diagram_shapes,
        attachment_card: resolved.attachment_card,
        shape_fill: resolved.appearance.shape_fill,
        text_warp: resolved.text_warp,
        style_extras,
    };

    Some(ResolvedInlineDrawing {
        occupied_w_pt: occupied_w,
        occupied_h_pt: occupied_h,
        box_offset_x_pt: offset_x,
        box_offset_y_pt: offset_y,
        drawing: drawing_box,
    })
}

/// Parses an anchored `<w:drawing>` (`wp:anchor`) before column/page positioning.
pub(crate) fn parse_anchored_drawing(
    drawing_el: &OoxmlElement,
    part_id: &PartId,
    pkg: Option<&OoxmlPackage>,
    theme: &ThemeCatalog,
    mut opts: DrawingResolveOptions<'_, '_>,
) -> Option<ParsedAnchoredDrawing> {
    if drawing_el.is_wml("pict") {
        return parse_anchored_vml_pict(drawing_el, part_id, pkg, opts);
    }
    let anchor_el = find_child_local(drawing_el, "anchor")?;
    let size_rel_h = parse_size_rel_h(anchor_el);
    let size_rel_v = parse_size_rel_v(anchor_el);
    if let Some((page_rect, margin_rect)) = opts.anchor_rel_bounds
        && (size_rel_h.is_some() || size_rel_v.is_some())
    {
        let syn_ctx = AnchorResolveCtx {
            page_rect,
            margin_rect,
            col_rect: margin_rect,
            anchor_para_y_pt: margin_rect.y0,
            anchor_line_y_pt: margin_rect.y0,
            anchor_char_x_pt: margin_rect.x0,
            page_index: 0,
            mirror_margins: false,
            in_header_footer: false,
        };
        let ow = size_rel_h.map(|srh| {
            let (x0, x1, _) = anchor_rel_h_span(srh.rel, &syn_ctx);
            ((x1 - x0).max(0.0) * srh.pct_frac).clamp(1.0, MAX_DRAWING_EXTENT_PT)
        });
        let oh = size_rel_v.map(|srv| {
            let (y0, y1) = anchor_rel_v_span(srv.rel, &syn_ctx);
            ((y1 - y0).max(0.0) * srv.pct_frac).clamp(1.0, MAX_DRAWING_EXTENT_PT)
        });
        opts.anchor_extent_override = (ow, oh);
    }
    let resolved = resolve_common_drawing(drawing_el.id, anchor_el, part_id, pkg, theme, opts)?;

    let behind_doc = attr_bool(anchor_el, "behindDoc");
    let allow_overlap = attr_bool(anchor_el, "allowOverlap");
    let layout_in_cell = attr_bool(anchor_el, "layoutInCell");
    let wrap_dist = DrawingWrapPaddingPt {
        top: attr_emu_pt(anchor_el, "distT"),
        right: attr_emu_pt(anchor_el, "distR"),
        bottom: attr_emu_pt(anchor_el, "distB"),
        left: attr_emu_pt(anchor_el, "distL"),
    };
    let (rel_h, coord_h) = parse_position_h(anchor_el);
    let (rel_v, coord_v) = parse_position_v(anchor_el);
    let (wrap_kind, wrap_text, norm_polygon) = parse_wrap_mode(anchor_el);

    let (rot_w, rot_h) = rotated_aabb(
        resolved.unrotated_w,
        resolved.unrotated_h,
        resolved.rotation_deg,
    );
    let rot_w_pt = rot_w.min(MAX_DRAWING_EXTENT_PT);
    let rot_h_pt = rot_h.min(MAX_DRAWING_EXTENT_PT);
    let effect_extent = DrawingWrapPaddingPt {
        top: resolved.eff_top,
        right: resolved.eff_right,
        bottom: resolved.eff_bottom,
        left: resolved.eff_left,
    };

    let local_rect = Rect::new(0.0, 0.0, resolved.unrotated_w, resolved.unrotated_h);
    let (vector_path, mut style_extras) = finalize_standalone_geom_and_extras(
        resolved.shape_spec.as_ref(),
        local_rect,
        resolved.rotation_deg,
        resolved.flip_h,
        resolved.flip_v,
        &resolved.appearance,
    );
    attach_ink_strokes_to_extras(&mut style_extras, resolved.ink_strokes);

    let drawing = DrawingBox {
        node_id: drawing_el.id,
        part_id: part_id.clone(),
        embed_rel_id: resolved.embed_rel_id,
        rect: local_rect,
        rotation_deg: resolved.rotation_deg,
        flip_h: resolved.flip_h,
        flip_v: resolved.flip_v,
        opacity: resolved.opacity,
        crop: resolved.crop,
        vector_path,
        fill_color: resolved.appearance.fill_color,
        stroke_color: resolved.appearance.stroke_color,
        stroke_width_pt: resolved.appearance.stroke_width_pt,
        textbox_blocks: resolved.textbox_blocks,
        image_effects: resolved.image_effects,
        stroke_dash: resolved.appearance.stroke_dash,
        linked_txbx_id: resolved.linked_txbx_id,
        linked_txbx_seq: resolved.linked_txbx_seq,
        has_overflow: resolved.has_overflow,
        diagram_shapes: resolved.diagram_shapes,
        attachment_card: resolved.attachment_card,
        shape_fill: resolved.appearance.shape_fill,
        text_warp: resolved.text_warp,
        style_extras,
    };

    Some(ParsedAnchoredDrawing {
        node_id: drawing_el.id,
        rel_h,
        coord_h,
        rel_v,
        coord_v,
        behind_doc,
        allow_overlap,
        layout_in_cell,
        wrap_kind,
        wrap_text,
        wrap_dist,
        norm_polygon,
        unrotated_w_pt: resolved.unrotated_w,
        unrotated_h_pt: resolved.unrotated_h,
        rot_w_pt,
        rot_h_pt,
        size_rel_h,
        size_rel_v,
        effect_extent,
        drawing,
    })
}
