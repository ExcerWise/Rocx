use super::*;

/// Applies non-destructive tone, gamma, color-mode, DrawingML, and artistic effects deterministically on straight-alpha `RGBA8`.
#[must_use]
pub fn apply_image_effects(
    raster: &RasterImageData,
    effects: &ImageEffectsSpec,
) -> RasterImageData {
    if effects.is_identity() {
        return raster.clone();
    }
    let blurred = if effects.blur_radius_px.is_finite() && effects.blur_radius_px > 0.0 {
        Some(apply_bounded_blur(
            &raster.rgba8,
            raster.width_px,
            raster.height_px,
            effects.blur_radius_px,
        ))
    } else {
        None
    };
    let art_buf = apply_artistic_filter(
        blurred.as_deref().unwrap_or(&raster.rgba8),
        raster.width_px,
        raster.height_px,
        effects.artistic_effect,
        effects.artistic_param,
        effects.artistic_param2,
    );
    let src_rgba: &[u8] = art_buf
        .as_deref()
        .or(blurred.as_deref())
        .unwrap_or(&raster.rgba8);

    let bright = f64::from(
        effects
            .brightness
            .clamp(ImageEffectsSpec::MIN_OFFSET, ImageEffectsSpec::MAX_OFFSET),
    ) / 100.0;
    let contrast = f64::from(
        effects
            .contrast
            .clamp(ImageEffectsSpec::MIN_OFFSET, ImageEffectsSpec::MAX_OFFSET),
    ) / 100.0;
    let contrast_factor = if contrast >= 0.0 {
        1.0 / (1.0 - contrast.min(0.99))
    } else {
        1.0 + contrast
    };
    let sat_scale = (1.0
        + f64::from(
            effects
                .saturation
                .clamp(ImageEffectsSpec::MIN_OFFSET, ImageEffectsSpec::MAX_OFFSET),
        ) / 100.0)
        .max(0.0);
    let gamma_lut = build_gamma_lut(effects.gamma);
    let r_off = f64::from(
        effects
            .red_offset
            .clamp(ImageEffectsSpec::MIN_OFFSET, ImageEffectsSpec::MAX_OFFSET),
    ) / 100.0;
    let g_off = f64::from(
        effects
            .green_offset
            .clamp(ImageEffectsSpec::MIN_OFFSET, ImageEffectsSpec::MAX_OFFSET),
    ) / 100.0;
    let b_off = f64::from(
        effects
            .blue_offset
            .clamp(ImageEffectsSpec::MIN_OFFSET, ImageEffectsSpec::MAX_OFFSET),
    ) / 100.0;
    let has_bc = effects.brightness != 0 || effects.contrast != 0;
    let has_sat = effects.saturation != 0;
    let has_hsl = effects.hue_shift_deg != 0 || effects.lum_shift != 0;
    let has_tint = effects.tint_amount != 0;
    let has_rgb_off =
        effects.red_offset != 0 || effects.green_offset != 0 || effects.blue_offset != 0;

    let mut out = Vec::with_capacity(src_rgba.len());
    for px in src_rgba.as_chunks::<4>().0 {
        let mut r = f64::from(px[0]) / 255.0;
        let mut g = f64::from(px[1]) / 255.0;
        let mut b = f64::from(px[2]) / 255.0;
        let mut a = px[3];

        if has_bc {
            r = ((r - 0.5) * contrast_factor + 0.5 + bright).clamp(0.0, 1.0);
            g = ((g - 0.5) * contrast_factor + 0.5 + bright).clamp(0.0, 1.0);
            b = ((b - 0.5) * contrast_factor + 0.5 + bright).clamp(0.0, 1.0);
        }
        if let Some(ref lut) = gamma_lut {
            r = f64::from(lut[(r * 255.0).round().clamp(0.0, 255.0) as usize]) / 255.0;
            g = f64::from(lut[(g * 255.0).round().clamp(0.0, 255.0) as usize]) / 255.0;
            b = f64::from(lut[(b * 255.0).round().clamp(0.0, 255.0) as usize]) / 255.0;
        }
        if has_sat {
            let lum = 0.2126 * r + 0.7152 * g + 0.0722 * b;
            r = (lum + (r - lum) * sat_scale).clamp(0.0, 1.0);
            g = (lum + (g - lum) * sat_scale).clamp(0.0, 1.0);
            b = (lum + (b - lum) * sat_scale).clamp(0.0, 1.0);
        }
        if has_hsl {
            let (h, s, l) = rgb_to_hsl(r, g, b);
            let nh = (h + f64::from(effects.hue_shift_deg) / 360.0).rem_euclid(1.0);
            let nl = (l + f64::from(effects.lum_shift) / 100.0).clamp(0.0, 1.0);
            (r, g, b) = hsl_to_rgb(nh, s, nl);
        }
        if has_tint {
            let lum = (0.2126 * r + 0.7152 * g + 0.0722 * b).clamp(0.0, 1.0);
            let hue = f64::from(effects.tint_hue_deg.rem_euclid(360)) / 360.0;
            let (tr, tg, tb) = hsl_to_rgb(hue, 1.0, lum.clamp(0.1, 0.9));
            let amt = (f64::from(effects.tint_amount.abs()) / 100.0).clamp(0.0, 1.0);
            r = (r + (tr - r) * amt).clamp(0.0, 1.0);
            g = (g + (tg - g) * amt).clamp(0.0, 1.0);
            b = (b + (tb - b) * amt).clamp(0.0, 1.0);
        }
        (r, g, b) = apply_pixel_color_mode(r, g, b, effects.color_mode, effects.bilevel_threshold);
        if let Some([c0, c1]) = effects.duotone {
            let lum = (0.2126 * r + 0.7152 * g + 0.0722 * b).clamp(0.0, 1.0);
            let lerp = |u: u8, v: u8| -> f64 {
                (f64::from(u) + (f64::from(v) - f64::from(u)) * lum) / 255.0
            };
            r = lerp(c0[0], c1[0]).clamp(0.0, 1.0);
            g = lerp(c0[1], c1[1]).clamp(0.0, 1.0);
            b = lerp(c0[2], c1[2]).clamp(0.0, 1.0);
            let da = lerp(c0[3], c1[3]).clamp(0.0, 1.0);
            a = (f64::from(a) * da).round().clamp(0.0, 255.0) as u8;
        }
        if let Some(repl) = effects.color_replace {
            r = f64::from(repl[0]) / 255.0;
            g = f64::from(repl[1]) / 255.0;
            b = f64::from(repl[2]) / 255.0;
            a = ((u16::from(a) * u16::from(repl[3]) + 127) / 255) as u8;
        }
        if let (Some(from_c), Some(to_c)) = (effects.color_change_from, effects.color_change_to) {
            let ru = (r * 255.0).round().clamp(0.0, 255.0) as i16;
            let gu = (g * 255.0).round().clamp(0.0, 255.0) as i16;
            let bu = (b * 255.0).round().clamp(0.0, 255.0) as i16;
            let tol = 16_i16;
            if (ru - i16::from(from_c[0])).abs() <= tol
                && (gu - i16::from(from_c[1])).abs() <= tol
                && (bu - i16::from(from_c[2])).abs() <= tol
            {
                r = f64::from(to_c[0]) / 255.0;
                g = f64::from(to_c[1]) / 255.0;
                b = f64::from(to_c[2]) / 255.0;
                a = to_c[3];
            }
        }
        if has_rgb_off {
            r = (r + r_off).clamp(0.0, 1.0);
            g = (g + g_off).clamp(0.0, 1.0);
            b = (b + b_off).clamp(0.0, 1.0);
        }

        out.push((r * 255.0).round().clamp(0.0, 255.0) as u8);
        out.push((g * 255.0).round().clamp(0.0, 255.0) as u8);
        out.push((b * 255.0).round().clamp(0.0, 255.0) as u8);
        out.push(a);
    }

    let id = compute_raster_id(raster.width_px, raster.height_px, &out);
    RasterImageData {
        id,
        width_px: raster.width_px,
        height_px: raster.height_px,
        rgba8: Arc::from(out),
    }
}

pub(super) fn validate_compression_options(
    opts: &ImageCompressionOptions,
) -> Result<(), PaintError> {
    if !(10..=100).contains(&opts.jpeg_quality) {
        return Err(PaintError::Engine(EngineError::InvalidDimension(format!(
            "jpeg_quality {} must be in 10..=100",
            opts.jpeg_quality
        ))));
    }
    if let Some(q) = opts.jxl_quality
        && !(10..=100).contains(&q)
    {
        return Err(PaintError::Engine(EngineError::InvalidDimension(format!(
            "jxl_quality {q} must be in 10..=100"
        ))));
    }
    if let Some(ppi) = opts.target_ppi
        && !(1..=2400).contains(&ppi)
    {
        return Err(PaintError::Engine(EngineError::InvalidDimension(format!(
            "target_ppi {ppi} must be in 1..=2400"
        ))));
    }
    if !opts.display_width_pt.is_finite()
        || !opts.display_height_pt.is_finite()
        || opts.display_width_pt < 0.0
        || opts.display_height_pt < 0.0
    {
        return Err(PaintError::Engine(EngineError::InvalidDimension(
            "display dimensions must be finite and non-negative".to_owned(),
        )));
    }
    for (label, val) in [
        ("left", opts.crop.left),
        ("top", opts.crop.top),
        ("right", opts.crop.right),
        ("bottom", opts.crop.bottom),
    ] {
        if !val.is_finite() || !(0.0..1.0).contains(&val) {
            return Err(PaintError::Engine(EngineError::InvalidDimension(format!(
                "crop.{label} must be finite in 0.0..1.0"
            ))));
        }
    }
    if opts.crop.left + opts.crop.right >= 1.0 || opts.crop.top + opts.crop.bottom >= 1.0 {
        return Err(PaintError::Engine(EngineError::InvalidDimension(
            "opposing crop fractions must sum to < 1.0".to_owned(),
        )));
    }
    Ok(())
}

pub(super) fn maybe_bake_crop(
    buf: ImageBuffer<Rgba<u8>, Vec<u8>>,
    crop: CropRectFraction,
    delete_cropped_areas: bool,
) -> (ImageBuffer<Rgba<u8>, Vec<u8>>, bool) {
    let has_crop = crop.left > 1e-6 || crop.top > 1e-6 || crop.right > 1e-6 || crop.bottom > 1e-6;
    if !delete_cropped_areas || !has_crop {
        return (buf, false);
    }
    let w = buf.width();
    let h = buf.height();
    let x = ((crop.left * f64::from(w)).round() as u32).min(w.saturating_sub(1));
    let y = ((crop.top * f64::from(h)).round() as u32).min(h.saturating_sub(1));
    let r = (crop.right * f64::from(w)).round() as u32;
    let b = (crop.bottom * f64::from(h)).round() as u32;
    let cw = w.saturating_sub(x).saturating_sub(r).max(1).min(w - x);
    let ch = h.saturating_sub(y).saturating_sub(b).max(1).min(h - y);
    (crop_imm(&buf, x, y, cw, ch).to_image(), true)
}

pub(super) fn maybe_downsample_for_ppi(
    buf: ImageBuffer<Rgba<u8>, Vec<u8>>,
    opts: &ImageCompressionOptions,
    crop_baked: bool,
) -> Result<ImageBuffer<Rgba<u8>, Vec<u8>>, PaintError> {
    let Some(ppi) = opts.target_ppi else {
        return Ok(buf);
    };
    if opts.display_width_pt <= 0.0 || opts.display_height_pt <= 0.0 {
        return Ok(buf);
    }
    let (vis_w, vis_h) = if crop_baked {
        (1.0, 1.0)
    } else {
        (
            (1.0 - opts.crop.left - opts.crop.right).clamp(0.01, 1.0),
            (1.0 - opts.crop.top - opts.crop.bottom).clamp(0.01, 1.0),
        )
    };
    let eff_w_in = (opts.display_width_pt / vis_w) / 72.0;
    let eff_h_in = (opts.display_height_pt / vis_h) / 72.0;
    let target_w = ((eff_w_in * f64::from(ppi)).round() as u32)
        .max(1)
        .min(buf.width());
    let target_h = ((eff_h_in * f64::from(ppi)).round() as u32)
        .max(1)
        .min(buf.height());
    validate_raster_dimensions(target_w, target_h)?;
    if target_w < buf.width() || target_h < buf.height() {
        Ok(resize(&buf, target_w, target_h, ResizeFilter::Lanczos3))
    } else {
        Ok(buf)
    }
}

pub(super) fn pack_opaque_rgb8(buf: &ImageBuffer<Rgba<u8>, Vec<u8>>) -> Vec<u8> {
    let cap = usize::try_from(u64::from(buf.width()) * u64::from(buf.height()) * 3).unwrap_or(0);
    let mut rgb = Vec::with_capacity(cap);
    for px in buf.as_raw().as_chunks::<4>().0 {
        rgb.extend_from_slice(&px[..3]);
    }
    rgb
}

pub(super) fn encode_jxl_raster(
    buf: &ImageBuffer<Rgba<u8>, Vec<u8>>,
    quality: u8,
    has_alpha: bool,
) -> Result<Vec<u8>, PaintError> {
    let w = buf.width() as usize;
    let h = buf.height() as usize;
    let base = jixel::EncodeConfig::default()
        .with_speed(jixel::Speed::Fast)
        .with_num_threads(1);
    let cfg = if quality >= 100 {
        base.with_lossless(true)
    } else {
        base.with_quality(f32::from(quality))
    };
    if has_alpha {
        jixel::encode_image_with_alpha(buf.as_raw(), w, h, &cfg)
            .map_err(|err| PaintError::InvalidRasterImage(err.to_string()))
    } else {
        let rgb = pack_opaque_rgb8(buf);
        jixel::encode_image(&rgb, w, h, &cfg)
            .map_err(|err| PaintError::InvalidRasterImage(err.to_string()))
    }
}

pub(super) fn encode_compressed_raster(
    buf: &ImageBuffer<Rgba<u8>, Vec<u8>>,
    opts: &ImageCompressionOptions,
) -> Result<(Vec<u8>, &'static str), PaintError> {
    let w = buf.width();
    let h = buf.height();
    let has_alpha = buf.as_raw().as_chunks::<4>().0.iter().any(|px| px[3] < 255);
    if opts.format == ImageCompressionFormat::Jxl {
        let jxl_bytes = encode_jxl_raster(buf, opts.effective_jxl_quality(), has_alpha)?;
        return Ok((jxl_bytes, "image/jxl"));
    }

    let encode_jpeg = match opts.format {
        ImageCompressionFormat::Jpeg => true,
        ImageCompressionFormat::Png => false,
        ImageCompressionFormat::Auto => !has_alpha,
        ImageCompressionFormat::Jxl => unreachable!(),
    };

    let mut out = Vec::new();
    if encode_jpeg {
        let mut rgb = Vec::with_capacity(usize::try_from(w * h * 3).unwrap_or(0));
        for px in buf.as_raw().as_chunks::<4>().0 {
            if px[3] == 255 {
                rgb.extend_from_slice(&px[..3]);
            } else {
                let a = u16::from(px[3]);
                let inv = 255 - a;
                for &ch in &px[..3] {
                    rgb.push(((u16::from(ch) * a + 255 * inv + 127) / 255) as u8);
                }
            }
        }
        JpegEncoder::new_with_quality(&mut out, opts.jpeg_quality)
            .write_image(&rgb, w, h, ExtendedColorType::Rgb8)
            .map_err(|e| PaintError::InvalidRasterImage(e.to_string()))?;
        Ok((out, "image/jpeg"))
    } else if has_alpha {
        PngEncoder::new_with_quality(&mut out, CompressionType::Best, PngFilterType::Adaptive)
            .write_image(buf.as_raw(), w, h, ExtendedColorType::Rgba8)
            .map_err(|e| PaintError::InvalidRasterImage(e.to_string()))?;
        Ok((out, "image/png"))
    } else {
        let rgb = pack_opaque_rgb8(buf);
        PngEncoder::new_with_quality(&mut out, CompressionType::Best, PngFilterType::Adaptive)
            .write_image(&rgb, w, h, ExtendedColorType::Rgb8)
            .map_err(|e| PaintError::InvalidRasterImage(e.to_string()))?;
        Ok((out, "image/png"))
    }
}

/// Decodes, optionally crops and Lanczos3-downsamples, and re-encodes a raster image under strict resource limits.
pub fn compress_raster_image(
    bytes: &[u8],
    opts: &ImageCompressionOptions,
) -> Result<CompressedImageResult, PaintError> {
    validate_compression_options(opts)?;
    let decoded = decode_raster_image(bytes)?;
    let raw_buf = ImageBuffer::<Rgba<u8>, Vec<u8>>::from_raw(
        decoded.width_px,
        decoded.height_px,
        decoded.rgba8.to_vec(),
    )
    .ok_or_else(|| PaintError::InvalidRasterImage("pixel buffer dimension mismatch".to_owned()))?;

    let (cropped, crop_baked) = maybe_bake_crop(raw_buf, opts.crop, opts.delete_cropped_areas);
    let resized = maybe_downsample_for_ppi(cropped, opts, crop_baked)?;
    let width_px = resized.width();
    let height_px = resized.height();
    let (out_bytes, content_type) = encode_compressed_raster(&resized, opts)?;
    if out_bytes.len() > MAX_IMAGE_BYTES {
        return Err(PaintError::ImageLimitExceeded(format!(
            "compressed byte size {} exceeds {MAX_IMAGE_BYTES}",
            out_bytes.len()
        )));
    }
    Ok(CompressedImageResult {
        bytes: out_bytes,
        content_type,
        width_px,
        height_px,
        original_bytes: bytes.len(),
        crop_baked,
    })
}

/// Computes the drawing placement transform around `rect.center()` for rotation and mirror flips.
#[must_use]
pub(crate) fn drawing_placement_transform(
    rect: kurbo::Rect,
    rotation_deg: f64,
    flip_h: bool,
    flip_v: bool,
) -> kurbo::Affine {
    let center = rect.center();
    let sx = if flip_h { -1.0 } else { 1.0 };
    let sy = if flip_v { -1.0 } else { 1.0 };
    kurbo::Affine::translate((center.x, center.y))
        * kurbo::Affine::rotate(rotation_deg.to_radians())
        * kurbo::Affine::scale_non_uniform(sx, sy)
        * kurbo::Affine::translate((-center.x, -center.y))
}

/// Translates an SVG document offline into balanced [`DisplayCommand`] primitives fitted to `target_rect`.
///
/// External file/HTTP image hrefs and DTD declarations are strictly rejected without I/O.
pub fn translate_svg_to_commands(
    svg_bytes: &[u8],
    target_rect: kurbo::Rect,
    rotation_deg: f64,
    flip_h: bool,
    flip_v: bool,
) -> Result<Vec<DisplayCommand>, PaintError> {
    let tree = parse_svg_tree(svg_bytes)?;
    Ok(translate_svg_tree_to_commands(
        &tree,
        target_rect,
        rotation_deg,
        flip_h,
        flip_v,
    ))
}

/// Validates and translates an SVG payload into intrinsic-coordinate [`DisplayCommand`] primitives.
///
/// Returns `(width_px, height_px, commands)` in the SVG's own `(0..width_px, 0..height_px)` box
/// so callers in a privileged process can replay pre-translated vector commands without invoking `usvg`.
pub fn translate_svg_intrinsic(
    svg_bytes: &[u8],
) -> Result<(f64, f64, Vec<DisplayCommand>), PaintError> {
    let tree = parse_svg_tree(svg_bytes)?;
    let svg_w = f64::from(tree.size().width());
    let svg_h = f64::from(tree.size().height());
    if !svg_w.is_finite() || !svg_h.is_finite() || svg_w <= 0.0 || svg_h <= 0.0 {
        return Err(PaintError::InvalidSvg(
            "SVG has non-positive or non-finite intrinsic dimensions".to_owned(),
        ));
    }
    let mut out = Vec::new();
    emit_usvg_group(tree.root(), 0, &mut out);
    Ok((svg_w, svg_h, out))
}

/// Validates and parses an SVG payload offline into a reusable [`usvg::Tree`].
///
/// Preserves all byte-size, UTF-8, DTD-rejection, XML-node-budget, and external-CSS-`url()`
/// security checks without performing any external I/O.
pub(crate) fn parse_svg_tree(svg_bytes: &[u8]) -> Result<Arc<usvg::Tree>, PaintError> {
    if svg_bytes.is_empty() {
        return Err(PaintError::InvalidSvg("empty SVG payload".to_owned()));
    }
    if svg_bytes.len() > MAX_SVG_BYTES {
        return Err(PaintError::ImageLimitExceeded(format!(
            "SVG byte size {} exceeds {MAX_SVG_BYTES}",
            svg_bytes.len()
        )));
    }
    let raw_str = std::str::from_utf8(svg_bytes)
        .map_err(|err| PaintError::InvalidSvg(format!("non-UTF-8 SVG XML: {err}")))?;
    let trimmed = raw_str.trim_start_matches('\u{FEFF}');
    let xml_opt = usvg::roxmltree::ParsingOptions {
        allow_dtd: false,
        nodes_limit: MAX_SVG_XML_NODES,
        ..usvg::roxmltree::ParsingOptions::default()
    };
    let doc = usvg::roxmltree::Document::parse_with_options(trimmed, xml_opt)
        .map_err(|err| PaintError::InvalidSvg(format!("SVG XML parse failed: {err}")))?;
    reject_external_svg_css_urls(&doc)?;

    let usvg_opts = usvg::Options {
        resources_dir: None,
        ..usvg::Options::default()
    };
    let resolvers = usvg::Resolvers {
        image_href: usvg::ImageHrefResolver {
            resolve_data: Box::new(resolve_inline_raster_data),
            // Strictly offline: refuse all relative/file/HTTP/external URI references.
            resolve_string: Box::new(|_href, _opts, _resolvers| None),
        },
    };
    let tree = usvg::Tree::from_xmltree(&doc, &usvg_opts, &resolvers)
        .map_err(|err| PaintError::InvalidSvg(format!("SVG tree conversion failed: {err}")))?;
    Ok(Arc::new(tree))
}

/// Translates a pre-parsed [`usvg::Tree`] into balanced [`DisplayCommand`] primitives fitted to `target_rect`.
#[must_use]
pub(crate) fn translate_svg_tree_to_commands(
    tree: &usvg::Tree,
    target_rect: kurbo::Rect,
    rotation_deg: f64,
    flip_h: bool,
    flip_v: bool,
) -> Vec<DisplayCommand> {
    let mut out = Vec::new();
    emit_svg_tree_fitted(tree, target_rect, rotation_deg, flip_h, flip_v, 0, &mut out);
    out
}

pub(super) fn reject_external_svg_css_urls(
    doc: &usvg::roxmltree::Document<'_>,
) -> Result<(), PaintError> {
    const URL_ATTRS: &[&str] = &[
        "style",
        "fill",
        "stroke",
        "clip-path",
        "mask",
        "filter",
        "marker-start",
        "marker-mid",
        "marker-end",
    ];
    for node in doc.descendants() {
        if !node.is_element() {
            continue;
        }
        if node.tag_name().name().eq_ignore_ascii_case("style") {
            for child in node.children() {
                if let Some(text) = child.text()
                    && contains_external_css_reference(text)
                {
                    return Err(PaintError::InvalidSvg(
                        "SVG <style> contains disallowed external CSS reference".to_owned(),
                    ));
                }
            }
        }
        for attr in node.attributes() {
            let name = attr.name();
            if URL_ATTRS
                .iter()
                .any(|candidate| name.eq_ignore_ascii_case(candidate))
                && contains_external_css_reference(attr.value())
            {
                return Err(PaintError::InvalidSvg(format!(
                    "SVG `{name}` attribute contains disallowed external CSS url()"
                )));
            }
        }
    }
    Ok(())
}

pub(super) fn contains_external_css_reference(css: &str) -> bool {
    let lower = css.to_ascii_lowercase();
    if lower.contains("@import") {
        return true;
    }
    let bytes = lower.as_bytes();
    let mut cursor = 0_usize;
    while let Some(rel) = lower[cursor..].find("url(") {
        let match_pos = cursor + rel;
        let is_word_start = match_pos == 0 || {
            let prev = bytes[match_pos - 1];
            !prev.is_ascii_alphanumeric() && prev != b'-' && prev != b'_'
        };
        if !is_word_start {
            cursor = match_pos + 4;
            continue;
        }
        let arg_start = match_pos + 4;
        let Some((inner, next_cursor)) = extract_css_url_arg(&css[arg_start..]) else {
            return true;
        };
        let uri = inner.trim();
        if !uri.starts_with('#') {
            return true;
        }
        cursor = arg_start + next_cursor;
    }
    false
}

pub(super) fn extract_css_url_arg(after_open: &str) -> Option<(&str, usize)> {
    let trimmed = after_open.trim_start();
    let leading_ws = after_open.len() - trimmed.len();
    let mut chars = trimmed.char_indices();
    if let Some((_, quote @ ('"' | '\''))) = chars.next() {
        for (idx, ch) in chars {
            if ch == quote {
                let rest = &trimmed[idx + 1..];
                let after_ws = rest.trim_start();
                let close_offset = idx + 1 + (rest.len() - after_ws.len());
                if after_ws.starts_with(')') {
                    return Some((&trimmed[1..idx], leading_ws + close_offset + 1));
                }
                return None;
            }
        }
        return None;
    }
    let close = trimmed.find(')')?;
    Some((&trimmed[..close], leading_ws + close + 1))
}

pub(super) fn encode_rgba_to_usvg_png(decoded: &RasterImageData) -> Option<usvg::ImageKind> {
    let mut png_bytes = Vec::new();
    PngEncoder::new_with_quality(
        &mut png_bytes,
        CompressionType::Fast,
        PngFilterType::Adaptive,
    )
    .write_image(
        &decoded.rgba8,
        decoded.width_px,
        decoded.height_px,
        ExtendedColorType::Rgba8,
    )
    .ok()?;
    Some(usvg::ImageKind::PNG(Arc::new(png_bytes)))
}

pub(super) fn decode_jxl_to_usvg_png(data: &[u8]) -> Option<usvg::ImageKind> {
    let decoded = decode_jxl_image(data).ok()?;
    encode_rgba_to_usvg_png(&decoded)
}

pub(super) fn decode_tiff_to_usvg_png(data: &[u8]) -> Option<usvg::ImageKind> {
    let decoded = decode_raster_image(data).ok()?;
    encode_rgba_to_usvg_png(&decoded)
}

pub(super) fn resolve_inline_raster_data(
    mime: &str,
    data: Arc<Vec<u8>>,
    _opts: &usvg::Options,
    _resolvers: &usvg::Resolvers<'_>,
) -> Option<usvg::ImageKind> {
    if data.len() > MAX_IMAGE_BYTES {
        return None;
    }
    match mime {
        "image/png" => Some(usvg::ImageKind::PNG(data)),
        "image/jpeg" | "image/jpg" => Some(usvg::ImageKind::JPEG(data)),
        "image/gif" => Some(usvg::ImageKind::GIF(data)),
        "image/webp" => Some(usvg::ImageKind::WEBP(data)),
        "image/tiff" | "image/tif" => decode_tiff_to_usvg_png(&data),
        "image/jxl" => decode_jxl_to_usvg_png(&data),
        "text/plain" if is_jxl_signature(&data) => decode_jxl_to_usvg_png(&data),
        "text/plain" => match image::guess_format(&data).ok() {
            Some(ImageFormat::Png) => Some(usvg::ImageKind::PNG(data)),
            Some(ImageFormat::Jpeg) => Some(usvg::ImageKind::JPEG(data)),
            Some(ImageFormat::Gif) => Some(usvg::ImageKind::GIF(data)),
            Some(ImageFormat::WebP) => Some(usvg::ImageKind::WEBP(data)),
            Some(ImageFormat::Tiff) => decode_tiff_to_usvg_png(&data),
            _ => None,
        },
        _ => None,
    }
}

pub(super) fn emit_svg_tree_fitted(
    tree: &usvg::Tree,
    target_rect: kurbo::Rect,
    rotation_deg: f64,
    flip_h: bool,
    flip_v: bool,
    depth: usize,
    out: &mut Vec<DisplayCommand>,
) {
    if depth >= MAX_SVG_WALK_DEPTH {
        return;
    }
    let svg_w = f64::from(tree.size().width());
    let svg_h = f64::from(tree.size().height());
    let target_w = target_rect.width();
    let target_h = target_rect.height();
    if svg_w <= 0.0 || svg_h <= 0.0 || target_w <= 0.0 || target_h <= 0.0 {
        return;
    }

    let svg_to_target = kurbo::Affine::translate((target_rect.x0, target_rect.y0))
        * kurbo::Affine::scale_non_uniform(target_w / svg_w, target_h / svg_h);
    let placement = drawing_placement_transform(target_rect, rotation_deg, flip_h, flip_v);
    let outer_affine = placement * svg_to_target;

    out.push(DisplayCommand::PushTransform(outer_affine));
    out.push(DisplayCommand::PushClip(kurbo::Rect::new(
        0.0, 0.0, svg_w, svg_h,
    )));
    emit_usvg_group(tree.root(), depth, out);
    out.push(DisplayCommand::PopClip);
    out.push(DisplayCommand::PopTransform);
}
