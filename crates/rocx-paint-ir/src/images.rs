//! Bounded offline raster decoding and strict SVG-to-display-command translation.

use std::io::Cursor;
use std::sync::Arc;

use image::codecs::jpeg::JpegEncoder;
use image::codecs::png::{CompressionType, FilterType as PngFilterType, PngEncoder};
use image::imageops::{FilterType as ResizeFilter, crop_imm, resize};
use image::{
    ExtendedColorType, ImageBuffer, ImageDecoder as _, ImageEncoder as _, ImageFormat, ImageReader,
    Limits, Rgba,
};
use rocx_contracts::{
    ArtisticImageEffect, EngineError, ImageColorMode, ImageCompressionFormat,
    ImageCompressionPreset, ImageEffectsSpec,
};
use rocx_layout::{
    CropRectFraction, MAX_IMAGE_ALLOC_BYTES, MAX_IMAGE_BYTES, MAX_IMAGE_DIMENSION_PX,
    MAX_SVG_BYTES, MAX_SVG_XML_NODES, is_jxl_signature,
};
use sha2::{Digest, Sha256};

use crate::{
    BrushFillPath, BrushSpread, BrushStrokePath, BrushStrokeStyle, ClipPathCommand, DisplayCommand,
    MAX_BRUSH_STOPS, MAX_CUSTOM_DASH_ELEMENTS, MAX_PAINT_COORD_PT, MAX_PAINT_STROKE_WIDTH_PT,
    MAX_PATTERN_TILE_DIM_PT, PaintBrush, PaintError, PaintFillRule, PaintGradientStop,
    RasterImageData, Rgba8, StrokeCap, StrokeDash, StrokeJoin,
};

/// Hard cap on decoded raster pixels (`16_777_216` px = `64 MiB` at `RGBA8`).
pub const MAX_RASTER_PIXELS: u64 = 16_777_216;

/// Maximum nested group / sub-SVG recursion depth during `usvg` translation.
const MAX_SVG_WALK_DEPTH: usize = 64;

/// Decodes `bytes` into a bounded, straight-alpha `RGBA8` [`RasterImageData`] with content hash ID.
pub fn decode_raster_image(bytes: &[u8]) -> Result<RasterImageData, PaintError> {
    if bytes.is_empty() {
        return Err(PaintError::InvalidRasterImage(
            "empty image buffer".to_owned(),
        ));
    }
    if bytes.len() > MAX_IMAGE_BYTES {
        return Err(PaintError::ImageLimitExceeded(format!(
            "encoded byte size {} exceeds {MAX_IMAGE_BYTES}",
            bytes.len()
        )));
    }
    if is_jxl_signature(bytes) {
        return decode_jxl_image(bytes);
    }
    if crate::metafile::is_wmf_signature(bytes) || crate::metafile::is_emf_signature(bytes) {
        return crate::metafile::decode_metafile_to_raster(bytes);
    }

    let reader = ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .map_err(|err| PaintError::InvalidRasterImage(err.to_string()))?;

    let format = reader.format().ok_or_else(|| {
        PaintError::UnsupportedImageFormat("unable to identify raster image format".to_owned())
    })?;
    validate_supported_raster_format(format)?;

    let mut bounded_reader = reader;
    let mut limits = Limits::default();
    limits.max_image_width = Some(MAX_IMAGE_DIMENSION_PX);
    limits.max_image_height = Some(MAX_IMAGE_DIMENSION_PX);
    limits.max_alloc = Some(MAX_IMAGE_ALLOC_BYTES);
    bounded_reader.limits(limits);

    let decoder = bounded_reader
        .into_decoder()
        .map_err(|err| PaintError::InvalidRasterImage(err.to_string()))?;
    let (width_px, height_px) = decoder.dimensions();
    validate_raster_dimensions(width_px, height_px)?;

    let dyn_img = image::DynamicImage::from_decoder(decoder)
        .map_err(|err| PaintError::InvalidRasterImage(err.to_string()))?;
    let rgba = dyn_img.into_rgba8();
    if rgba.width() != width_px || rgba.height() != height_px {
        return Err(PaintError::InvalidRasterImage(
            "decoded dimensions did not match header dimensions".to_owned(),
        ));
    }
    let raw = rgba.into_raw();
    let expected_len = usize::try_from(u64::from(width_px) * u64::from(height_px) * 4)
        .map_err(|_| PaintError::ImageLimitExceeded("pixel buffer size overflow".to_owned()))?;
    if raw.len() != expected_len {
        return Err(PaintError::InvalidRasterImage(
            "decoded RGBA8 buffer length mismatch".to_owned(),
        ));
    }

    let id = compute_raster_id(width_px, height_px, &raw);
    Ok(RasterImageData {
        id,
        width_px,
        height_px,
        rgba8: Arc::from(raw),
    })
}

fn decode_jxl_image(bytes: &[u8]) -> Result<RasterImageData, PaintError> {
    let sample_limit = usize::try_from(MAX_RASTER_PIXELS.saturating_mul(8)).unwrap_or(usize::MAX);
    let mut options = jxl::api::JxlDecoderOptions::default();
    options.adjust_orientation = true;
    options.skip_preview = true;
    options.alpha_mode = jxl::api::AlphaMode::Unpremultiplied;
    options.max_profile_level = jxl::api::ProfileLevel::Main5;
    options.sample_limit = Some(sample_limit);

    let mut decoder = jxl::api::JxlDecoder::new(options);
    let mut input = bytes;
    match decoder.process(&mut input, None, None) {
        Ok(jxl::api::Event::BasicInfo) => {}
        Ok(jxl::api::Event::NeedMoreInput { .. }) => {
            return Err(PaintError::InvalidRasterImage(
                "truncated JPEG XL header".to_owned(),
            ));
        }
        Ok(_) => {
            return Err(PaintError::InvalidRasterImage(
                "unexpected JPEG XL decoder state before BasicInfo".to_owned(),
            ));
        }
        Err(err) => return Err(PaintError::InvalidRasterImage(err.to_string())),
    }

    let info = decoder
        .basic_info()
        .ok_or_else(|| PaintError::InvalidRasterImage("missing JPEG XL BasicInfo".to_owned()))?
        .clone();
    let width_px = u32::try_from(info.size.0)
        .map_err(|_| PaintError::ImageLimitExceeded("JPEG XL width overflow".to_owned()))?;
    let height_px = u32::try_from(info.size.1)
        .map_err(|_| PaintError::ImageLimitExceeded("JPEG XL height overflow".to_owned()))?;
    validate_raster_dimensions(width_px, height_px)?;

    let expected_len = usize::try_from(u64::from(width_px) * u64::from(height_px) * 4)
        .map_err(|_| PaintError::ImageLimitExceeded("pixel buffer size overflow".to_owned()))?;
    if (expected_len as u64) > MAX_IMAGE_ALLOC_BYTES {
        return Err(PaintError::ImageLimitExceeded(format!(
            "decoded allocation {expected_len} exceeds {MAX_IMAGE_ALLOC_BYTES}"
        )));
    }

    decoder
        .set_pixel_format(jxl::api::JxlPixelFormat::rgba8(info.extra_channels.len()))
        .map_err(|err| PaintError::InvalidRasterImage(err.to_string()))?;

    let mut raw = vec![0u8; expected_len];
    let bytes_per_row = (width_px as usize) * 4;
    let mut output = jxl::api::JxlOutputBuffer::new(&mut raw, height_px as usize, bytes_per_row);
    loop {
        match decoder.process(&mut input, Some(std::slice::from_mut(&mut output)), None) {
            Ok(jxl::api::Event::FrameHeader | jxl::api::Event::BasicInfo) => continue,
            Ok(jxl::api::Event::FrameComplete { .. }) => break,
            Ok(jxl::api::Event::NeedMoreInput { .. }) => {
                return Err(PaintError::InvalidRasterImage(
                    "truncated JPEG XL image".to_owned(),
                ));
            }
            Ok(jxl::api::Event::Complete) => {
                return Err(PaintError::InvalidRasterImage(
                    "JPEG XL image contains no decodable frame".to_owned(),
                ));
            }
            Err(err) => return Err(PaintError::InvalidRasterImage(err.to_string())),
        }
    }

    let id = compute_raster_id(width_px, height_px, &raw);
    Ok(RasterImageData {
        id,
        width_px,
        height_px,
        rgba8: Arc::from(raw),
    })
}

fn validate_supported_raster_format(format: ImageFormat) -> Result<(), PaintError> {
    match format {
        ImageFormat::Png
        | ImageFormat::Jpeg
        | ImageFormat::Gif
        | ImageFormat::Bmp
        | ImageFormat::WebP
        | ImageFormat::Tiff => Ok(()),
        other => Err(PaintError::UnsupportedImageFormat(format!("{other:?}"))),
    }
}

fn validate_raster_dimensions(width_px: u32, height_px: u32) -> Result<(), PaintError> {
    if width_px == 0 || height_px == 0 {
        return Err(PaintError::InvalidRasterImage(
            "raster image must have non-zero width and height".to_owned(),
        ));
    }
    if width_px > MAX_IMAGE_DIMENSION_PX || height_px > MAX_IMAGE_DIMENSION_PX {
        return Err(PaintError::ImageLimitExceeded(format!(
            "dimensions {width_px}x{height_px} exceed max edge {MAX_IMAGE_DIMENSION_PX}"
        )));
    }
    let pixels = u64::from(width_px).saturating_mul(u64::from(height_px));
    if pixels > MAX_RASTER_PIXELS {
        return Err(PaintError::ImageLimitExceeded(format!(
            "pixel count {pixels} exceeds {MAX_RASTER_PIXELS}"
        )));
    }
    Ok(())
}

pub(crate) fn compute_raster_id(width_px: u32, height_px: u32, rgba8: &[u8]) -> u64 {
    let mut hasher = Sha256::new();
    hasher.update(b"DOCX_RASTER_V1");
    hasher.update(width_px.to_le_bytes());
    hasher.update(height_px.to_le_bytes());
    hasher.update(rgba8);
    let digest = hasher.finalize();
    u64::from_le_bytes([
        digest[0], digest[1], digest[2], digest[3], digest[4], digest[5], digest[6], digest[7],
    ])
}

fn canonical_f32_bits(v: f32) -> u32 {
    if v == 0.0 {
        0.0_f32.to_bits()
    } else if v.is_nan() {
        0x7fc0_0000
    } else {
        v.to_bits()
    }
}

/// Deterministic FNV-1a cache key hash for [`ImageEffectsSpec`] using canonical `gamma.to_bits()`.
#[must_use]
pub fn hash_image_effects(effects: &ImageEffectsSpec) -> u64 {
    const FNV_OFFSET: u64 = 0xcbf2_9ce4_8422_2325;
    const FNV_PRIME: u64 = 0x0100_0000_01b3;
    let mix = |h: &mut u64, bytes: &[u8]| {
        for &b in bytes {
            *h ^= u64::from(b);
            *h = h.wrapping_mul(FNV_PRIME);
        }
    };
    let mut h = FNV_OFFSET;
    let gamma_bits = canonical_f32_bits(effects.gamma);
    let thresh = if effects.color_mode == ImageColorMode::BlackWhite {
        effects.bilevel_threshold
    } else {
        0
    };
    mix(&mut h, &[effects.color_mode as u8, thresh]);
    mix(&mut h, &effects.brightness.to_le_bytes());
    mix(&mut h, &effects.contrast.to_le_bytes());
    mix(&mut h, &effects.saturation.to_le_bytes());
    mix(&mut h, &gamma_bits.to_le_bytes());
    mix(&mut h, &effects.red_offset.to_le_bytes());
    mix(&mut h, &effects.green_offset.to_le_bytes());
    mix(&mut h, &effects.blue_offset.to_le_bytes());
    match effects.duotone {
        None => mix(&mut h, &[0]),
        Some([c0, c1]) => {
            mix(&mut h, &[1]);
            mix(&mut h, &c0);
            mix(&mut h, &c1);
        }
    }
    for opt_c in [
        effects.color_change_from,
        effects.color_change_to,
        effects.color_replace,
    ] {
        match opt_c {
            None => mix(&mut h, &[0]),
            Some(c) => {
                mix(&mut h, &[1]);
                mix(&mut h, &c);
            }
        }
    }
    mix(&mut h, &effects.hue_shift_deg.to_le_bytes());
    mix(&mut h, &effects.lum_shift.to_le_bytes());
    mix(&mut h, &effects.tint_hue_deg.to_le_bytes());
    mix(&mut h, &effects.tint_amount.to_le_bytes());
    mix(&mut h, &canonical_f32_bits(effects.blur_radius_px).to_le_bytes());
    mix(&mut h, &[effects.artistic_effect as u8]);
    mix(&mut h, &effects.artistic_param.to_le_bytes());
    mix(&mut h, &effects.artistic_param2.to_le_bytes());
    h
}

fn build_gamma_lut(gamma: f32) -> Option<[u8; 256]> {
    if !gamma.is_finite() || (gamma - ImageEffectsSpec::DEFAULT_GAMMA).abs() < 1e-6 {
        return None;
    }
    let clamped = f64::from(gamma.clamp(ImageEffectsSpec::MIN_GAMMA, ImageEffectsSpec::MAX_GAMMA));
    let inv_gamma = 1.0 / clamped;
    let mut lut = [0u8; 256];
    for (i, slot) in lut.iter_mut().enumerate() {
        let norm = i as f64 / 255.0;
        *slot = (norm.powf(inv_gamma) * 255.0).round().clamp(0.0, 255.0) as u8;
    }
    Some(lut)
}

fn apply_pixel_color_mode(
    r: f64,
    g: f64,
    b: f64,
    mode: ImageColorMode,
    bilevel_threshold: u8,
) -> (f64, f64, f64) {
    match mode {
        ImageColorMode::Normal => (r, g, b),
        ImageColorMode::Grayscale => {
            let lum = (0.2126 * r + 0.7152 * g + 0.0722 * b).clamp(0.0, 1.0);
            (lum, lum, lum)
        }
        ImageColorMode::BlackWhite => {
            let lum_255 = (0.2126 * r + 0.7152 * g + 0.0722 * b) * 255.0;
            let bw = if lum_255 >= f64::from(bilevel_threshold) {
                1.0
            } else {
                0.0
            };
            (bw, bw, bw)
        }
        ImageColorMode::Washout => (
            (0.30 * r + 0.70).clamp(0.0, 1.0),
            (0.30 * g + 0.70).clamp(0.0, 1.0),
            (0.30 * b + 0.70).clamp(0.0, 1.0),
        ),
        ImageColorMode::Sepia => (
            (0.393 * r + 0.769 * g + 0.189 * b).clamp(0.0, 1.0),
            (0.349 * r + 0.686 * g + 0.168 * b).clamp(0.0, 1.0),
            (0.272 * r + 0.534 * g + 0.131 * b).clamp(0.0, 1.0),
        ),
        ImageColorMode::Invert => (
            (1.0 - r).clamp(0.0, 1.0),
            (1.0 - g).clamp(0.0, 1.0),
            (1.0 - b).clamp(0.0, 1.0),
        ),
    }
}

fn rgb_to_hsl(r: f64, g: f64, b: f64) -> (f64, f64, f64) {
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let l = 0.5 * (max + min);
    let d = max - min;
    if d <= 1e-9 {
        return (0.0, 0.0, l);
    }
    let s = if l > 0.5 {
        d / (2.0 - max - min).max(1e-9)
    } else {
        d / (max + min).max(1e-9)
    };
    let mut h = if (max - r).abs() <= 1e-9 {
        (g - b) / d + if g < b { 6.0 } else { 0.0 }
    } else if (max - g).abs() <= 1e-9 {
        (b - r) / d + 2.0
    } else {
        (r - g) / d + 4.0
    };
    h /= 6.0;
    (h.rem_euclid(1.0), s.clamp(0.0, 1.0), l.clamp(0.0, 1.0))
}

fn hue_to_rgb(p: f64, q: f64, t: f64) -> f64 {
    let t = t.rem_euclid(1.0);
    if t < 1.0 / 6.0 {
        p + (q - p) * 6.0 * t
    } else if t < 0.5 {
        q
    } else if t < 2.0 / 3.0 {
        p + (q - p) * (2.0 / 3.0 - t) * 6.0
    } else {
        p
    }
}

fn hsl_to_rgb(h: f64, s: f64, l: f64) -> (f64, f64, f64) {
    if s <= 1e-9 {
        return (l, l, l);
    }
    let q = if l < 0.5 {
        l * (1.0 + s)
    } else {
        l + s - l * s
    };
    let p = 2.0 * l - q;
    (
        hue_to_rgb(p, q, h + 1.0 / 3.0).clamp(0.0, 1.0),
        hue_to_rgb(p, q, h).clamp(0.0, 1.0),
        hue_to_rgb(p, q, h - 1.0 / 3.0).clamp(0.0, 1.0),
    )
}

fn box_blur_pass(src: &[u8], w: usize, h: usize, radius: usize) -> Vec<u8> {
    if w == 0 || h == 0 || radius == 0 || src.len() < w * h * 4 {
        return src.to_vec();
    }
    let r = radius.min(w.max(h)).min(32);
    let mut horiz = vec![0_u8; w * h * 4];
    for y in 0..h {
        let row = y * w * 4;
        for c in 0..4 {
            let mut sum: u32 = 0;
            let mut count: u32 = 0;
            for x in 0..=r.min(w - 1) {
                sum += u32::from(src[row + x * 4 + c]);
                count += 1;
            }
            for x in 0..w {
                horiz[row + x * 4 + c] = (sum / count.max(1)) as u8;
                if x + r + 1 < w {
                    sum += u32::from(src[row + (x + r + 1) * 4 + c]);
                    count += 1;
                }
                if x >= r {
                    sum -= u32::from(src[row + (x - r) * 4 + c]);
                    count -= 1;
                }
            }
        }
    }
    let mut out = vec![0_u8; w * h * 4];
    for x in 0..w {
        for c in 0..4 {
            let mut sum: u32 = 0;
            let mut count: u32 = 0;
            for y in 0..=r.min(h - 1) {
                sum += u32::from(horiz[(y * w + x) * 4 + c]);
                count += 1;
            }
            for y in 0..h {
                out[(y * w + x) * 4 + c] = (sum / count.max(1)) as u8;
                if y + r + 1 < h {
                    sum += u32::from(horiz[((y + r + 1) * w + x) * 4 + c]);
                    count += 1;
                }
                if y >= r {
                    sum -= u32::from(horiz[((y - r) * w + x) * 4 + c]);
                    count -= 1;
                }
            }
        }
    }
    out
}

fn apply_bounded_blur(src: &[u8], w: u32, h: u32, radius_px: f32) -> Vec<u8> {
    let wu = w as usize;
    let hu = h as usize;
    let cap = (wu.min(hu) / 2).clamp(1, 32);
    let r = (radius_px.round().max(1.0) as usize).min(cap);
    let first = box_blur_pass(src, wu, hu, r);
    box_blur_pass(&first, wu, hu, (r / 2).max(1))
}

fn pixel_lum_at(src: &[u8], w: usize, h: usize, x: isize, y: isize) -> f64 {
    let cx = x.clamp(0, w as isize - 1) as usize;
    let cy = y.clamp(0, h as isize - 1) as usize;
    let off = (cy * w + cx) * 4;
    0.2126 * f64::from(src[off]) + 0.7152 * f64::from(src[off + 1]) + 0.0722 * f64::from(src[off + 2])
}

fn sobel_edge_strength(src: &[u8], w: usize, h: usize, x: usize, y: usize) -> f64 {
    let xi = x as isize;
    let yi = y as isize;
    let gx = -pixel_lum_at(src, w, h, xi - 1, yi - 1)
        + pixel_lum_at(src, w, h, xi + 1, yi - 1)
        - 2.0 * pixel_lum_at(src, w, h, xi - 1, yi)
        + 2.0 * pixel_lum_at(src, w, h, xi + 1, yi)
        - pixel_lum_at(src, w, h, xi - 1, yi + 1)
        + pixel_lum_at(src, w, h, xi + 1, yi + 1);
    let gy = -pixel_lum_at(src, w, h, xi - 1, yi - 1)
        - 2.0 * pixel_lum_at(src, w, h, xi, yi - 1)
        - pixel_lum_at(src, w, h, xi + 1, yi - 1)
        + pixel_lum_at(src, w, h, xi - 1, yi + 1)
        + 2.0 * pixel_lum_at(src, w, h, xi, yi + 1)
        + pixel_lum_at(src, w, h, xi + 1, yi + 1);
    (gx.hypot(gy) / 1020.0).clamp(0.0, 1.0)
}

fn apply_artistic_mosaic_bubbles(src: &[u8], wu: usize, hu: usize, param: i16) -> Vec<u8> {
    let cell = usize::try_from((param.clamp(0, 100) / 8).clamp(3, 24)).unwrap_or(6);
    let mut out = src.to_vec();
    for by in (0..hu).step_by(cell) {
        for bx in (0..wu).step_by(cell) {
            let y_end = (by + cell).min(hu);
            let x_end = (bx + cell).min(wu);
            let mut sum = [0_u64; 3];
            let mut cnt = 0_u64;
            for y in by..y_end {
                for x in bx..x_end {
                    let off = (y * wu + x) * 4;
                    sum[0] += u64::from(src[off]);
                    sum[1] += u64::from(src[off + 1]);
                    sum[2] += u64::from(src[off + 2]);
                    cnt += 1;
                }
            }
            let avg = [
                (sum[0] / cnt.max(1)) as u8,
                (sum[1] / cnt.max(1)) as u8,
                (sum[2] / cnt.max(1)) as u8,
            ];
            for y in by..y_end {
                for x in bx..x_end {
                    let off = (y * wu + x) * 4;
                    out[off..off + 3].copy_from_slice(&avg);
                }
            }
        }
    }
    out
}

fn apply_artistic_sharpen(src: &[u8], wu: usize, hu: usize, param: i16) -> Vec<u8> {
    let amt = f64::from(param.clamp(0, 100)) / 100.0;
    let mut out = Vec::with_capacity(src.len());
    for y in 0..hu {
        for x in 0..wu {
            let off = (y * wu + x) * 4;
            for c in 0..3 {
                let sample = |sx: isize, sy: isize| -> f64 {
                    let cx = sx.clamp(0, wu as isize - 1) as usize;
                    let cy = sy.clamp(0, hu as isize - 1) as usize;
                    f64::from(src[(cy * wu + cx) * 4 + c])
                };
                let xi = x as isize;
                let yi = y as isize;
                let center = sample(xi, yi);
                let neighbors = sample(xi - 1, yi)
                    + sample(xi + 1, yi)
                    + sample(xi, yi - 1)
                    + sample(xi, yi + 1);
                let v = (center * (1.0 + 4.0 * amt) - neighbors * amt)
                    .round()
                    .clamp(0.0, 255.0) as u8;
                out.push(v);
            }
            out.push(src[off + 3]);
        }
    }
    out
}

fn apply_artistic_pencil(src: &[u8], wu: usize, hu: usize, color_sketch: bool) -> Vec<u8> {
    let mut out = Vec::with_capacity(src.len());
    for y in 0..hu {
        for x in 0..wu {
            let off = (y * wu + x) * 4;
            let edge = sobel_edge_strength(src, wu, hu, x, y);
            let stroke = (1.0 - edge * 2.2).clamp(0.0, 1.0);
            if color_sketch {
                for c in 0..3 {
                    let base = f64::from(src[off + c]) / 255.0;
                    let v = ((0.45 * base + 0.55) * stroke * 255.0)
                        .round()
                        .clamp(0.0, 255.0) as u8;
                    out.push(v);
                }
            } else {
                let v = (stroke * 255.0).round().clamp(0.0, 255.0) as u8;
                out.extend_from_slice(&[v, v, v]);
            }
            out.push(src[off + 3]);
        }
    }
    out
}

fn apply_artistic_glow_edges(src: &[u8], wu: usize, hu: usize, param: i16) -> Vec<u8> {
    let boost = 2.0 + f64::from(param.clamp(0, 10)) * 0.25;
    let mut out = Vec::with_capacity(src.len());
    for y in 0..hu {
        for x in 0..wu {
            let off = (y * wu + x) * 4;
            let edge = sobel_edge_strength(src, wu, hu, x, y);
            for c in 0..3 {
                let base = f64::from(src[off + c]);
                let v = (base * 0.15 + base * edge * boost).round().clamp(0.0, 255.0) as u8;
                out.push(v);
            }
            out.push(src[off + 3]);
        }
    }
    out
}

fn apply_artistic_light_screen(src: &[u8], wu: usize, hu: usize, param: i16) -> Vec<u8> {
    let period = (usize::try_from(param.max(2)).unwrap_or(4) * 2).clamp(4, 24);
    let mut out = Vec::with_capacity(src.len());
    for y in 0..hu {
        for x in 0..wu {
            let off = (y * wu + x) * 4;
            let on_grid = (x % period == 0) || (y % period == 0);
            let scale = if on_grid { 1.15 } else { 0.85 };
            for c in 0..3 {
                let v = (f64::from(src[off + c]) * scale + if on_grid { 24.0 } else { 0.0 })
                    .round()
                    .clamp(0.0, 255.0) as u8;
                out.push(v);
            }
            out.push(src[off + 3]);
        }
    }
    out
}

fn apply_artistic_filter(
    src: &[u8],
    w: u32,
    h: u32,
    effect: ArtisticImageEffect,
    param: i16,
    param2: i16,
) -> Option<Vec<u8>> {
    let wu = w as usize;
    let hu = h as usize;
    if wu == 0 || hu == 0 || src.len() < wu * hu * 4 {
        return None;
    }
    match effect {
        ArtisticImageEffect::None => None,
        ArtisticImageEffect::Blur => {
            let r = (f32::from(param.max(1)) / 5.0).clamp(1.0, 20.0);
            Some(apply_bounded_blur(src, w, h, r))
        }
        ArtisticImageEffect::Grayscale => {
            let mut out = Vec::with_capacity(src.len());
            for px in src.as_chunks::<4>().0 {
                let l = (0.2126 * f64::from(px[0])
                    + 0.7152 * f64::from(px[1])
                    + 0.0722 * f64::from(px[2]))
                .round()
                .clamp(0.0, 255.0) as u8;
                out.extend_from_slice(&[l, l, l, px[3]]);
            }
            Some(out)
        }
        ArtisticImageEffect::Invert => {
            let mut out = Vec::with_capacity(src.len());
            for px in src.as_chunks::<4>().0 {
                out.extend_from_slice(&[255 - px[0], 255 - px[1], 255 - px[2], px[3]]);
            }
            Some(out)
        }
        ArtisticImageEffect::LightScreen => Some(apply_artistic_light_screen(src, wu, hu, param)),
        ArtisticImageEffect::Marker => {
            let levels = f64::from((8 - param.clamp(0, 100) / 20).clamp(2, 8));
            let mut out = Vec::with_capacity(src.len());
            for px in src.as_chunks::<4>().0 {
                for &ch in &px[..3] {
                    let q = ((f64::from(ch) / 255.0 * levels).round() / levels * 255.0)
                        .round()
                        .clamp(0.0, 255.0) as u8;
                    out.push(q);
                }
                out.push(px[3]);
            }
            Some(out)
        }
        ArtisticImageEffect::MosaicBubbles => Some(apply_artistic_mosaic_bubbles(src, wu, hu, param)),
        ArtisticImageEffect::PencilGrayscale => Some(apply_artistic_pencil(src, wu, hu, false)),
        ArtisticImageEffect::PencilSketch => Some(apply_artistic_pencil(src, wu, hu, true)),
        ArtisticImageEffect::GlowEdges => Some(apply_artistic_glow_edges(src, wu, hu, param)),
        ArtisticImageEffect::SharpenSoften if param < 0 => {
            let r = (f32::from((-param).max(1)) / 25.0).clamp(1.0, 12.0);
            Some(apply_bounded_blur(src, w, h, r))
        }
        ArtisticImageEffect::SharpenSoften => Some(apply_artistic_sharpen(src, wu, hu, param)),
        ArtisticImageEffect::BrightnessContrast => {
            let br = f64::from(param.clamp(-100, 100)) / 100.0;
            let ct = f64::from(param2.clamp(-100, 100)) / 100.0;
            let cf = if ct >= 0.0 {
                1.0 / (1.0 - ct.min(0.99))
            } else {
                1.0 + ct
            };
            let mut out = Vec::with_capacity(src.len());
            for px in src.as_chunks::<4>().0 {
                for &ch in &px[..3] {
                    let v = (((f64::from(ch) / 255.0 - 0.5) * cf + 0.5 + br) * 255.0)
                        .round()
                        .clamp(0.0, 255.0) as u8;
                    out.push(v);
                }
                out.push(px[3]);
            }
            Some(out)
        }
        ArtisticImageEffect::ColorTemperature => {
            let temp = if param <= 0 { 6500 } else { param };
            let shift = (f64::from(temp - 6500) / 5000.0).clamp(-0.6, 0.6);
            let mut out = Vec::with_capacity(src.len());
            for px in src.as_chunks::<4>().0 {
                let r = (f64::from(px[0]) * (1.0 + 0.35 * shift)).round().clamp(0.0, 255.0) as u8;
                let g = px[1];
                let b = (f64::from(px[2]) * (1.0 - 0.35 * shift)).round().clamp(0.0, 255.0) as u8;
                out.extend_from_slice(&[r, g, b, px[3]]);
            }
            Some(out)
        }
        ArtisticImageEffect::Saturation => {
            let scale = (f64::from(param.max(0)) / 100.0).clamp(0.0, 4.0);
            let mut out = Vec::with_capacity(src.len());
            for px in src.as_chunks::<4>().0 {
                let r = f64::from(px[0]) / 255.0;
                let g = f64::from(px[1]) / 255.0;
                let b = f64::from(px[2]) / 255.0;
                let lum = 0.2126 * r + 0.7152 * g + 0.0722 * b;
                out.push(((lum + (r - lum) * scale) * 255.0).round().clamp(0.0, 255.0) as u8);
                out.push(((lum + (g - lum) * scale) * 255.0).round().clamp(0.0, 255.0) as u8);
                out.push(((lum + (b - lum) * scale) * 255.0).round().clamp(0.0, 255.0) as u8);
                out.push(px[3]);
            }
            Some(out)
        }
    }
}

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

/// Configuration for [`compress_raster_image`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ImageCompressionOptions {
    /// Target resolution in pixels per inch (`None` preserves existing pixel dimensions).
    pub target_ppi: Option<u16>,
    /// Target JPEG quality (`10..=100`, default `85`).
    pub jpeg_quality: u8,
    /// Optional target JPEG XL quality (`10..=100`; `100` encodes losslessly).
    /// When `None`, falls back to `jpeg_quality`.
    pub jxl_quality: Option<u8>,
    /// Output container format (`Auto` preserves PNG when transparent pixels exist).
    pub format: ImageCompressionFormat,
    /// Displayed box width on the page in typographic points (`0.0` skips PPI downsampling).
    pub display_width_pt: f64,
    /// Displayed box height on the page in typographic points (`0.0` skips PPI downsampling).
    pub display_height_pt: f64,
    /// Normalized `<a:srcRect>` crop fractions (`0.0..=1.0`).
    pub crop: CropRectFraction,
    /// When `true` and `crop` is non-zero, physically crops pixels so `<a:srcRect>` can be cleared.
    pub delete_cropped_areas: bool,
}

impl ImageCompressionOptions {
    /// Effective JPEG XL compression quality (`10..=100`, where `100` is lossless).
    #[must_use]
    pub const fn effective_jxl_quality(&self) -> u8 {
        match self.jxl_quality {
            Some(q) => q,
            None => self.jpeg_quality,
        }
    }
}

impl Default for ImageCompressionOptions {
    fn default() -> Self {
        Self {
            target_ppi: ImageCompressionPreset::Print220.target_ppi(),
            jpeg_quality: 85,
            jxl_quality: None,
            format: ImageCompressionFormat::Auto,
            display_width_pt: 0.0,
            display_height_pt: 0.0,
            crop: CropRectFraction::default(),
            delete_cropped_areas: false,
        }
    }
}

/// Output payload returned by [`compress_raster_image`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompressedImageResult {
    /// Re-encoded compressed raster bytes.
    pub bytes: Vec<u8>,
    /// Output MIME type (`"image/jpeg"` or `"image/png"`).
    pub content_type: &'static str,
    /// Resulting pixel width.
    pub width_px: u32,
    /// Resulting pixel height.
    pub height_px: u32,
    /// Original input byte length.
    pub original_bytes: usize,
    /// Whether `<a:srcRect>` crop bounds were baked into `bytes`.
    pub crop_baked: bool,
}

fn validate_compression_options(opts: &ImageCompressionOptions) -> Result<(), PaintError> {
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

fn maybe_bake_crop(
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

fn maybe_downsample_for_ppi(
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

fn pack_opaque_rgb8(buf: &ImageBuffer<Rgba<u8>, Vec<u8>>) -> Vec<u8> {
    let cap = usize::try_from(u64::from(buf.width()) * u64::from(buf.height()) * 3).unwrap_or(0);
    let mut rgb = Vec::with_capacity(cap);
    for px in buf.as_raw().as_chunks::<4>().0 {
        rgb.extend_from_slice(&px[..3]);
    }
    rgb
}

fn encode_jxl_raster(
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

fn encode_compressed_raster(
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
        image_href_resolver: usvg::ImageHrefResolver {
            resolve_data: Box::new(resolve_inline_raster_data),
            // Strictly offline: refuse all relative/file/HTTP/external URI references.
            resolve_string: Box::new(|_href, _opts| None),
        },
        ..usvg::Options::default()
    };
    let tree = usvg::Tree::from_xmltree(&doc, &usvg_opts)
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

fn reject_external_svg_css_urls(doc: &usvg::roxmltree::Document<'_>) -> Result<(), PaintError> {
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

fn contains_external_css_reference(css: &str) -> bool {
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

fn extract_css_url_arg(after_open: &str) -> Option<(&str, usize)> {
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

fn encode_rgba_to_usvg_png(decoded: &RasterImageData) -> Option<usvg::ImageKind> {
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

fn decode_jxl_to_usvg_png(data: &[u8]) -> Option<usvg::ImageKind> {
    let decoded = decode_jxl_image(data).ok()?;
    encode_rgba_to_usvg_png(&decoded)
}

fn decode_tiff_to_usvg_png(data: &[u8]) -> Option<usvg::ImageKind> {
    let decoded = decode_raster_image(data).ok()?;
    encode_rgba_to_usvg_png(&decoded)
}

fn resolve_inline_raster_data(
    mime: &str,
    data: Arc<Vec<u8>>,
    _opts: &usvg::Options,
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

fn emit_svg_tree_fitted(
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

fn emit_usvg_group(group: &usvg::Group, depth: usize, out: &mut Vec<DisplayCommand>) {
    if depth >= MAX_SVG_WALK_DEPTH {
        return;
    }
    if let Some(mask) = group.mask()
        && mask.root().children().is_empty()
    {
        return;
    }
    let mut clip_paths = Vec::new();
    if let Some(cp) = group.clip_path()
        && !collect_svg_clip_paths(cp, 0, &mut clip_paths)
    {
        return;
    }

    let has_transform = group.transform() != usvg::Transform::default();
    let mask_rect = group.mask().map(|m| tiny_rect_to_kurbo(m.rect().to_rect()));
    let opacity = group.opacity().get();
    let has_opacity = opacity < 1.0 - f32::EPSILON;

    if has_transform {
        out.push(DisplayCommand::PushTransform(usvg_transform_to_kurbo(
            group.transform(),
        )));
    }
    let clip_count = clip_paths.len();
    for clip_cmd in clip_paths {
        out.push(DisplayCommand::PushClipPath(Box::new(clip_cmd)));
    }
    if let Some(rect) = mask_rect {
        out.push(DisplayCommand::PushClip(rect));
    }
    if has_opacity {
        out.push(DisplayCommand::PushOpacity(opacity.clamp(0.0, 1.0)));
    }

    for child in group.children() {
        emit_usvg_node(child, depth + 1, out);
    }

    if has_opacity {
        out.push(DisplayCommand::PopOpacity);
    }
    if mask_rect.is_some() {
        out.push(DisplayCommand::PopClip);
    }
    for _ in 0..clip_count {
        out.push(DisplayCommand::PopClip);
    }
    if has_transform {
        out.push(DisplayCommand::PopTransform);
    }
}

fn emit_usvg_node(node: &usvg::Node, depth: usize, out: &mut Vec<DisplayCommand>) {
    match node {
        usvg::Node::Group(group) => emit_usvg_group(group, depth, out),
        usvg::Node::Path(path) => emit_usvg_path(path, out),
        usvg::Node::Image(image) => emit_usvg_image(image, depth, out),
        usvg::Node::Text(text) => emit_usvg_group(text.flattened(), depth, out),
    }
}

fn emit_usvg_path(path: &usvg::Path, out: &mut Vec<DisplayCommand>) {
    if !path.is_visible() {
        return;
    }
    let bez = tiny_path_to_kurbo(path.data());
    if bez.elements().is_empty() {
        return;
    }

    match path.paint_order() {
        usvg::PaintOrder::FillAndStroke => {
            emit_svg_fill(path.fill(), &bez, 0, out);
            emit_svg_stroke(path.stroke(), &bez, 0, out);
        }
        usvg::PaintOrder::StrokeAndFill => {
            emit_svg_stroke(path.stroke(), &bez, 0, out);
            emit_svg_fill(path.fill(), &bez, 0, out);
        }
    }
}

fn emit_svg_fill(
    fill: Option<&usvg::Fill>,
    bez: &kurbo::BezPath,
    depth: usize,
    out: &mut Vec<DisplayCommand>,
) {
    let Some(fill) = fill else {
        return;
    };
    let fill_rule = match fill.rule() {
        usvg::FillRule::NonZero => PaintFillRule::NonZero,
        usvg::FillRule::EvenOdd => PaintFillRule::EvenOdd,
    };
    if let usvg::Paint::Color(c) = fill.paint() {
        let alpha = (fill.opacity().get().clamp(0.0, 1.0) * 255.0).round() as u8;
        if alpha == 0 {
            return;
        }
        let color = Rgba8::rgba(c.red, c.green, c.blue, alpha);
        if fill_rule == PaintFillRule::NonZero {
            out.push(DisplayCommand::FillPath {
                path: bez.clone(),
                color,
            });
        } else {
            out.push(DisplayCommand::FillPathBrush(Box::new(BrushFillPath {
                path: bez.clone(),
                fill_rule,
                brush: PaintBrush::Solid(color),
            })));
        }
        return;
    }
    let Some(brush) = usvg_paint_to_brush(fill.paint(), fill.opacity().get(), depth) else {
        return;
    };
    out.push(DisplayCommand::FillPathBrush(Box::new(BrushFillPath {
        path: bez.clone(),
        fill_rule,
        brush,
    })));
}

fn emit_svg_stroke(
    stroke: Option<&usvg::Stroke>,
    bez: &kurbo::BezPath,
    depth: usize,
    out: &mut Vec<DisplayCommand>,
) {
    let Some(stroke) = stroke else {
        return;
    };
    let width_pt = stroke.width().get();
    if width_pt <= 0.0 || !width_pt.is_finite() || f64::from(width_pt) > MAX_PAINT_STROKE_WIDTH_PT {
        return;
    }
    if let usvg::Paint::Color(c) = stroke.paint() {
        let alpha = (stroke.opacity().get().clamp(0.0, 1.0) * 255.0).round() as u8;
        if alpha == 0 {
            return;
        }
        let color = Rgba8::rgba(c.red, c.green, c.blue, alpha);
        match stroke.dasharray() {
            Some(dashes) if !dashes.is_empty() => {
                out.push(DisplayCommand::StrokePathStyled {
                    path: bez.clone(),
                    color,
                    width_pt,
                    dash: classify_svg_dasharray(dashes, width_pt),
                });
            }
            _ => {
                out.push(DisplayCommand::StrokePath {
                    path: bez.clone(),
                    color,
                    width_pt: f64::from(width_pt),
                });
            }
        }
        return;
    }

    let Some(brush) = usvg_paint_to_brush(stroke.paint(), stroke.opacity().get(), depth) else {
        return;
    };
    let cap = match stroke.linecap() {
        usvg::LineCap::Butt => StrokeCap::Butt,
        usvg::LineCap::Round => StrokeCap::Round,
        usvg::LineCap::Square => StrokeCap::Square,
    };
    let join = match stroke.linejoin() {
        usvg::LineJoin::Miter | usvg::LineJoin::MiterClip => StrokeJoin::Miter,
        usvg::LineJoin::Round => StrokeJoin::Round,
        usvg::LineJoin::Bevel => StrokeJoin::Bevel,
    };
    let (dash, custom_dash) = match stroke.dasharray() {
        Some(dashes) if !dashes.is_empty() => {
            let capped: Vec<f32> = dashes
                .iter()
                .copied()
                .filter(|v| v.is_finite() && *v >= 0.0 && f64::from(*v) <= MAX_PAINT_STROKE_WIDTH_PT)
                .take(MAX_CUSTOM_DASH_ELEMENTS)
                .collect();
            let offset = if stroke.dashoffset().is_finite()
                && f64::from(stroke.dashoffset().abs()) <= MAX_PAINT_COORD_PT
            {
                stroke.dashoffset()
            } else {
                0.0
            };
            let preset = classify_svg_dasharray(dashes, width_pt);
            if capped.is_empty() {
                (preset, None)
            } else {
                (preset, Some((capped, offset)))
            }
        }
        _ => (StrokeDash::Solid, None),
    };
    let miter = stroke.miterlimit().get();
    let miter_limit = if miter.is_finite() && miter >= 0.0 && f64::from(miter) <= MAX_PAINT_COORD_PT {
        miter
    } else {
        4.0
    };
    out.push(DisplayCommand::StrokePathBrush(Box::new(BrushStrokePath {
        path: bez.clone(),
        style: BrushStrokeStyle {
            brush,
            width_pt,
            miter_limit,
            cap,
            join,
            dash,
            custom_dash,
        },
    })));
}

fn emit_usvg_image(image: &usvg::Image, depth: usize, out: &mut Vec<DisplayCommand>) {
    if !image.is_visible() || depth >= MAX_SVG_WALK_DEPTH {
        return;
    }
    let rect = tiny_rect_to_kurbo(image.bounding_box());
    if rect.width() <= 0.0 || rect.height() <= 0.0 {
        return;
    }
    let raw_bytes: &[u8] = match image.kind() {
        usvg::ImageKind::PNG(data)
        | usvg::ImageKind::JPEG(data)
        | usvg::ImageKind::GIF(data)
        | usvg::ImageKind::WEBP(data) => data.as_slice(),
        usvg::ImageKind::SVG(sub_tree) => {
            emit_svg_tree_fitted(sub_tree, rect, 0.0, false, false, depth + 1, out);
            return;
        }
    };
    if let Ok(decoded) = decode_raster_image(raw_bytes) {
        out.push(DisplayCommand::DrawImage {
            rect,
            image: Arc::new(decoded),
            opacity: 1.0,
        });
    }
}

fn collect_svg_clip_paths(
    clip: &usvg::ClipPath,
    depth: usize,
    out: &mut Vec<ClipPathCommand>,
) -> bool {
    if depth >= MAX_SVG_WALK_DEPTH {
        return false;
    }
    let mut local_out: Vec<ClipPathCommand> = Vec::new();
    if let Some(parent_clip) = clip.clip_path()
        && !collect_svg_clip_paths(parent_clip, depth + 1, &mut local_out)
    {
        return false;
    }
    let mut leaves: Vec<(kurbo::BezPath, PaintFillRule)> = Vec::new();
    let base_xf = usvg_transform_to_kurbo(clip.transform());
    collect_clip_group_paths(clip.root(), base_xf, depth, &mut leaves, &mut local_out);
    if leaves.is_empty() {
        return false;
    }
    if leaves.len() == 1 {
        let (path, fill_rule) = leaves.into_iter().next().unwrap_or_default();
        if path.elements().is_empty() {
            return false;
        }
        local_out.push(ClipPathCommand { path, fill_rule });
        out.extend(local_out);
        return true;
    }
    let mut combined = kurbo::BezPath::new();
    for (leaf_path, leaf_rule) in leaves {
        let oriented = orient_clip_leaf_for_nonzero(&leaf_path, leaf_rule);
        combined.extend(oriented.elements().iter().copied());
    }
    if combined.elements().is_empty() {
        return false;
    }
    local_out.push(ClipPathCommand {
        path: combined,
        fill_rule: PaintFillRule::NonZero,
    });
    out.extend(local_out);
    true
}

fn split_bez_subpaths(path: &kurbo::BezPath) -> Vec<kurbo::BezPath> {
    let mut subs = Vec::new();
    let mut cur = kurbo::BezPath::new();
    for &el in path.elements() {
        if matches!(el, kurbo::PathEl::MoveTo(_)) && !cur.elements().is_empty() {
            subs.push(std::mem::take(&mut cur));
        }
        cur.push(el);
    }
    if !cur.elements().is_empty() {
        subs.push(cur);
    }
    subs
}

fn interior_sample_point(sub: &kurbo::BezPath) -> kurbo::Point {
    use kurbo::{ParamCurve as _, Shape as _};

    let bb = sub.bounding_box();
    let center = bb.center();
    if sub.winding(center) != 0 {
        return center;
    }
    for frac in [0.5_f64, 0.25, 0.75] {
        let y = bb.y0 + bb.height() * frac;
        let mut xs = Vec::new();
        for seg in sub.segments() {
            let mut prev = seg.eval(0.0);
            for step in 1..=8 {
                let cur = seg.eval(f64::from(step) / 8.0);
                let crosses = (prev.y <= y && cur.y > y) || (cur.y <= y && prev.y > y);
                if crosses && (cur.y - prev.y).abs() > 1e-12 {
                    let t = (y - prev.y) / (cur.y - prev.y);
                    xs.push(prev.x + t * (cur.x - prev.x));
                }
                prev = cur;
            }
        }
        xs.sort_by(f64::total_cmp);
        for pair in xs.as_chunks::<2>().0 {
            let candidate = kurbo::Point::new((pair[0] + pair[1]) * 0.5, y);
            if sub.winding(candidate) != 0 {
                return candidate;
            }
        }
    }
    center
}

fn orient_clip_leaf_for_nonzero(
    path: &kurbo::BezPath,
    fill_rule: PaintFillRule,
) -> kurbo::BezPath {
    use kurbo::Shape as _;

    let subs = split_bez_subpaths(path);
    if subs.len() <= 1 || fill_rule == PaintFillRule::NonZero {
        return if path.area() < 0.0 {
            path.reverse_subpaths()
        } else {
            path.clone()
        };
    }

    // Convert EvenOdd compound subpaths (e.g. same-direction outer + hole) into NonZero winding.
    let areas: Vec<f64> = subs.iter().map(|s| s.area()).collect();
    let mut out = kurbo::BezPath::new();
    for (i, sub) in subs.iter().enumerate() {
        let pt = interior_sample_point(sub);
        let sub_abs_area = areas[i].abs();
        let nesting_depth = subs
            .iter()
            .enumerate()
            .filter(|&(j, other)| {
                j != i && areas[j].abs() > sub_abs_area && other.winding(pt) != 0
            })
            .count();
        let want_positive = nesting_depth.is_multiple_of(2);
        let area = areas[i];
        let oriented = if (area < 0.0 && want_positive) || (area > 0.0 && !want_positive) {
            sub.reverse_subpaths()
        } else {
            sub.clone()
        };
        out.extend(oriented.elements().iter().copied());
    }
    out
}

type ClipLeafList = Vec<(kurbo::BezPath, PaintFillRule)>;
type ClipChildEntry = (ClipLeafList, Vec<ClipPathCommand>);

fn collect_clip_group_paths(
    group: &usvg::Group,
    parent_xf: kurbo::Affine,
    depth: usize,
    leaves: &mut ClipLeafList,
    nested_clips: &mut Vec<ClipPathCommand>,
) {
    if depth >= MAX_SVG_WALK_DEPTH {
        return;
    }
    let xf = parent_xf * usvg_transform_to_kurbo(group.transform());
    let mut per_child: Vec<ClipChildEntry> = Vec::new();
    for child in group.children() {
        let mut c_leaves = Vec::new();
        let mut c_clips = Vec::new();
        match child {
            usvg::Node::Group(sub) => {
                collect_clip_group_paths(sub, xf, depth + 1, &mut c_leaves, &mut c_clips);
                if c_leaves.is_empty() {
                    continue;
                }
                if let Some(sub_cp) = sub.clip_path() {
                    let mut cp_scratch = Vec::new();
                    if !collect_svg_clip_paths(sub_cp, depth + 1, &mut cp_scratch) {
                        continue;
                    }
                    cp_scratch.extend(c_clips);
                    c_clips = cp_scratch;
                }
            }
            usvg::Node::Text(text) => {
                collect_clip_group_paths(text.flattened(), xf, depth + 1, &mut c_leaves, &mut c_clips);
                if c_leaves.is_empty() {
                    continue;
                }
            }
            usvg::Node::Path(path) => {
                if !path.is_visible() {
                    continue;
                }
                let rule = match path.fill().map(usvg::Fill::rule) {
                    Some(usvg::FillRule::EvenOdd) => PaintFillRule::EvenOdd,
                    _ => PaintFillRule::NonZero,
                };
                let mut bez = tiny_path_to_kurbo(path.data());
                if xf != kurbo::Affine::IDENTITY {
                    bez.apply_affine(xf);
                }
                if !bez.elements().is_empty() {
                    c_leaves.push((bez, rule));
                }
            }
            usvg::Node::Image(_) => {}
        }
        if !c_leaves.is_empty() {
            per_child.push((c_leaves, c_clips));
        }
    }
    let single_child = per_child.len() == 1;
    for (c_leaves, c_clips) in per_child {
        leaves.extend(c_leaves);
        if single_child {
            nested_clips.extend(c_clips);
        }
    }
}

fn usvg_transform_to_kurbo(ts: usvg::Transform) -> kurbo::Affine {
    kurbo::Affine::new([
        f64::from(ts.sx),
        f64::from(ts.ky),
        f64::from(ts.kx),
        f64::from(ts.sy),
        f64::from(ts.tx),
        f64::from(ts.ty),
    ])
}

fn tiny_rect_to_kurbo(r: usvg::tiny_skia_path::Rect) -> kurbo::Rect {
    kurbo::Rect::new(
        f64::from(r.left()),
        f64::from(r.top()),
        f64::from(r.right()),
        f64::from(r.bottom()),
    )
}

fn tiny_path_to_kurbo(src: &usvg::tiny_skia_path::Path) -> kurbo::BezPath {
    let mut bez = kurbo::BezPath::new();
    for seg in src.segments() {
        match seg {
            usvg::tiny_skia_path::PathSegment::MoveTo(pt) => {
                bez.move_to((f64::from(pt.x), f64::from(pt.y)));
            }
            usvg::tiny_skia_path::PathSegment::LineTo(pt) => {
                bez.line_to((f64::from(pt.x), f64::from(pt.y)));
            }
            usvg::tiny_skia_path::PathSegment::QuadTo(ctrl, end) => {
                bez.quad_to(
                    (f64::from(ctrl.x), f64::from(ctrl.y)),
                    (f64::from(end.x), f64::from(end.y)),
                );
            }
            usvg::tiny_skia_path::PathSegment::CubicTo(c1, c2, end) => {
                bez.curve_to(
                    (f64::from(c1.x), f64::from(c1.y)),
                    (f64::from(c2.x), f64::from(c2.y)),
                    (f64::from(end.x), f64::from(end.y)),
                );
            }
            usvg::tiny_skia_path::PathSegment::Close => bez.close_path(),
        }
    }
    bez
}

fn usvg_spread_to_brush(spread: usvg::SpreadMethod) -> BrushSpread {
    match spread {
        usvg::SpreadMethod::Pad => BrushSpread::Pad,
        usvg::SpreadMethod::Repeat => BrushSpread::Repeat,
        usvg::SpreadMethod::Reflect => BrushSpread::Reflect,
    }
}

fn convert_usvg_stops(stops: &[usvg::Stop], layer_opacity: f32) -> Vec<PaintGradientStop> {
    stops
        .iter()
        .take(MAX_BRUSH_STOPS)
        .map(|stop| PaintGradientStop {
            offset: stop.offset().get().clamp(0.0, 1.0),
            color: scale_stop_color(stop.color(), stop.opacity().get(), layer_opacity),
        })
        .collect()
}

fn point_in_paint_bounds(p: kurbo::Point) -> bool {
    p.x.is_finite()
        && p.y.is_finite()
        && p.x.abs() <= MAX_PAINT_COORD_PT
        && p.y.abs() <= MAX_PAINT_COORD_PT
}

fn affine_in_paint_bounds(xf: kurbo::Affine) -> bool {
    xf.as_coeffs()
        .iter()
        .all(|c| c.is_finite() && c.abs() <= MAX_PAINT_COORD_PT)
}

fn usvg_paint_to_brush(
    paint: &usvg::Paint,
    opacity: f32,
    depth: usize,
) -> Option<PaintBrush> {
    let alpha = (opacity.clamp(0.0, 1.0) * 255.0).round() as u8;
    match paint {
        usvg::Paint::Color(c) => {
            if alpha == 0 {
                None
            } else {
                Some(PaintBrush::Solid(Rgba8::rgba(c.red, c.green, c.blue, alpha)))
            }
        }
        usvg::Paint::LinearGradient(lg) => {
            let stops = convert_usvg_stops(lg.stops(), opacity);
            if stops.is_empty() {
                return None;
            }
            let start = kurbo::Point::new(f64::from(lg.x1()), f64::from(lg.y1()));
            let end = kurbo::Point::new(f64::from(lg.x2()), f64::from(lg.y2()));
            let transform = usvg_transform_to_kurbo(lg.transform());
            if !point_in_paint_bounds(start)
                || !point_in_paint_bounds(end)
                || !affine_in_paint_bounds(transform)
            {
                return None;
            }
            Some(PaintBrush::LinearGradient {
                start,
                end,
                spread: usvg_spread_to_brush(lg.spread_method()),
                stops,
                transform,
            })
        }
        usvg::Paint::RadialGradient(rg) => {
            let stops = convert_usvg_stops(rg.stops(), opacity);
            if stops.is_empty() {
                return None;
            }
            let center0 = kurbo::Point::new(f64::from(rg.fx()), f64::from(rg.fy()));
            let center1 = kurbo::Point::new(f64::from(rg.cx()), f64::from(rg.cy()));
            let radius1 = rg.r().get();
            let transform = usvg_transform_to_kurbo(rg.transform());
            if !point_in_paint_bounds(center0)
                || !point_in_paint_bounds(center1)
                || !radius1.is_finite()
                || radius1 < 0.0
                || f64::from(radius1) > MAX_PAINT_COORD_PT
                || !affine_in_paint_bounds(transform)
            {
                return None;
            }
            Some(PaintBrush::RadialGradient {
                center0,
                radius0: 0.0,
                center1,
                radius1,
                spread: usvg_spread_to_brush(rg.spread_method()),
                stops,
                transform,
            })
        }
        usvg::Paint::Pattern(patt) => rasterize_svg_pattern_brush(patt, opacity, depth),
    }
}

fn rasterize_svg_pattern_brush(
    patt: &usvg::Pattern,
    opacity: f32,
    depth: usize,
) -> Option<PaintBrush> {
    if depth >= MAX_SVG_WALK_DEPTH {
        return None;
    }
    let rect = patt.rect();
    let tile_w = f64::from(rect.width());
    let tile_h = f64::from(rect.height());
    if !tile_w.is_finite()
        || !tile_h.is_finite()
        || tile_w <= 0.0
        || tile_h <= 0.0
        || tile_w > MAX_PATTERN_TILE_DIM_PT
        || tile_h > MAX_PATTERN_TILE_DIM_PT
    {
        return None;
    }
    let min_dim = tile_w.min(tile_h);
    let desired_scale = if min_dim < 8.0 {
        (16.0 / min_dim).clamp(1.0, 8.0)
    } else {
        2.0
    };
    let max_px = 512.0_f64;
    let scale = desired_scale.min(max_px / tile_w).min(max_px / tile_h);
    let px_w = (tile_w * scale).round().clamp(1.0, max_px) as u32;
    let px_h = (tile_h * scale).round().clamp(1.0, max_px) as u32;
    let mut canvas = crate::metafile::Canvas::new(px_w, px_h);
    let tile_xf = kurbo::Affine::scale_non_uniform(f64::from(px_w) / tile_w, f64::from(px_h) / tile_h);
    rasterize_usvg_group_to_canvas(patt.root(), tile_xf, depth + 1, &mut canvas);

    let id = compute_raster_id(px_w, px_h, &canvas.rgba);
    let image = Arc::new(RasterImageData {
        id,
        width_px: px_w,
        height_px: px_h,
        rgba8: Arc::from(canvas.rgba),
    });
    let transform = usvg_transform_to_kurbo(patt.transform())
        * kurbo::Affine::translate((f64::from(rect.x()), f64::from(rect.y())));
    if !affine_in_paint_bounds(transform) {
        return None;
    }
    Some(PaintBrush::Pattern {
        image,
        tile_width_pt: tile_w,
        tile_height_pt: tile_h,
        opacity: opacity.clamp(0.0, 1.0),
        transform,
    })
}

fn rasterize_usvg_group_to_canvas(
    group: &usvg::Group,
    parent_xf: kurbo::Affine,
    depth: usize,
    canvas: &mut crate::metafile::Canvas,
) {
    if depth >= MAX_SVG_WALK_DEPTH {
        return;
    }
    let xf = parent_xf * usvg_transform_to_kurbo(group.transform());
    let group_alpha = group.opacity().get().clamp(0.0, 1.0);
    for child in group.children() {
        match child {
            usvg::Node::Group(sub) => rasterize_usvg_group_to_canvas(sub, xf, depth + 1, canvas),
            usvg::Node::Text(text) => {
                rasterize_usvg_group_to_canvas(text.flattened(), xf, depth + 1, canvas);
            }
            usvg::Node::Path(path) => {
                if !path.is_visible() {
                    continue;
                }
                let mut bez = tiny_path_to_kurbo(path.data());
                bez.apply_affine(xf);
                let polys = flatten_bez_polys(&bez);
                if let Some(fill) = path.fill()
                    && let Some(c) = usvg_paint_fallback_rgba8(fill.paint(), fill.opacity().get() * group_alpha)
                {
                    canvas.fill_polypolygon(&polys, fill.rule() == usvg::FillRule::NonZero, c);
                }
                if let Some(stroke) = path.stroke()
                    && let Some(c) =
                        usvg_paint_fallback_rgba8(stroke.paint(), stroke.opacity().get() * group_alpha)
                {
                    let [a, b, _, _, _, _] = xf.as_coeffs();
                    let w = (f64::from(stroke.width().get()) * a.hypot(b)).clamp(0.5, 64.0);
                    for poly in &polys {
                        canvas.stroke_polyline(poly, false, w, c, stroke.dasharray().is_some());
                    }
                }
            }
            usvg::Node::Image(img) => {
                if !img.is_visible() {
                    continue;
                }
                let rect = tiny_rect_to_kurbo(img.bounding_box());
                let raw: Option<&[u8]> = match img.kind() {
                    usvg::ImageKind::PNG(d)
                    | usvg::ImageKind::JPEG(d)
                    | usvg::ImageKind::GIF(d)
                    | usvg::ImageKind::WEBP(d) => Some(d.as_slice()),
                    usvg::ImageKind::SVG(_) => None,
                };
                if let Some(bytes) = raw
                    && let Ok(dec) = decode_raster_image(bytes)
                {
                    let p0 = xf * kurbo::Point::new(rect.x0, rect.y0);
                    let p1 = xf * kurbo::Point::new(rect.x1, rect.y1);
                    canvas.blit_rgba_scaled(
                        &dec.rgba8,
                        (dec.width_px, dec.height_px),
                        [p0.x, p0.y, p1.x - p0.x, p1.y - p0.y],
                        [0, 0, dec.width_px as i32, dec.height_px as i32],
                        crate::metafile::BlitOptions::default(),
                    );
                }
            }
        }
    }
}

fn flatten_bez_polys(bez: &kurbo::BezPath) -> Vec<Vec<(f64, f64)>> {
    let mut polys = Vec::new();
    let mut cur = Vec::new();
    kurbo::flatten(bez, 0.25, |el| match el {
        kurbo::PathEl::MoveTo(p) => {
            if cur.len() >= 2 {
                polys.push(std::mem::take(&mut cur));
            } else {
                cur.clear();
            }
            cur.push((p.x, p.y));
        }
        kurbo::PathEl::LineTo(p) => cur.push((p.x, p.y)),
        kurbo::PathEl::ClosePath => {
            if cur.len() >= 2 {
                polys.push(std::mem::take(&mut cur));
            } else {
                cur.clear();
            }
        }
        _ => {}
    });
    if cur.len() >= 2 {
        polys.push(cur);
    }
    polys
}

fn usvg_paint_fallback_rgba8(paint: &usvg::Paint, opacity: f32) -> Option<[u8; 4]> {
    let c = match paint {
        usvg::Paint::Color(c) => {
            let a = (opacity.clamp(0.0, 1.0) * 255.0).round() as u8;
            Rgba8::rgba(c.red, c.green, c.blue, a)
        }
        usvg::Paint::LinearGradient(lg) => lg
            .stops()
            .first()
            .map(|stop| scale_stop_color(stop.color(), stop.opacity().get(), opacity))?,
        usvg::Paint::RadialGradient(rg) => rg
            .stops()
            .first()
            .map(|stop| scale_stop_color(stop.color(), stop.opacity().get(), opacity))?,
        usvg::Paint::Pattern(_) => return None,
    };
    Some([c.r, c.g, c.b, c.a])
}

fn scale_stop_color(c: usvg::Color, stop_opacity: f32, layer_opacity: f32) -> Rgba8 {
    let alpha = ((stop_opacity * layer_opacity).clamp(0.0, 1.0) * 255.0).round() as u8;
    Rgba8::rgba(c.red, c.green, c.blue, alpha)
}

fn classify_svg_dasharray(dashes: &[f32], width_pt: f32) -> StrokeDash {
    if dashes.len() >= 4 {
        return StrokeDash::DashDot;
    }
    let first = dashes[0].abs();
    if first <= (width_pt * 1.5).max(1.5) {
        StrokeDash::Dotted
    } else {
        StrokeDash::Dashed
    }
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use image::{ImageBuffer, ImageFormat, Rgba};
    use rocx_layout::{MAX_IMAGE_BYTES, MAX_SVG_BYTES};

    use super::{decode_raster_image, translate_svg_to_commands};
    use crate::{DisplayCommand, PaintError};

    fn encode_test_img(fmt: ImageFormat, w: u32, h: u32) -> Vec<u8> {
        let mut img = ImageBuffer::<Rgba<u8>, Vec<u8>>::new(w, h);
        for p in img.pixels_mut() {
            *p = Rgba([10, 120, 220, 255]);
        }
        let mut out = Cursor::new(Vec::new());
        image::DynamicImage::ImageRgba8(img)
            .to_rgb8()
            .write_to(&mut out, fmt)
            .unwrap_or_else(|_| {
                let mut retry = Cursor::new(Vec::new());
                ImageBuffer::<Rgba<u8>, Vec<u8>>::new(w, h)
                    .write_to(&mut retry, fmt)
                    .expect("encode img");
                out = retry;
            });
        out.into_inner()
    }

    #[test]
    fn decode_raster_image_handles_all_formats_and_error_bounds() {
        assert!(matches!(
            decode_raster_image(b""),
            Err(PaintError::InvalidRasterImage(_))
        ));
        assert!(matches!(
            decode_raster_image(b"not-a-raster"),
            Err(PaintError::UnsupportedImageFormat(_))
        ));
        let oversize = vec![0_u8; MAX_IMAGE_BYTES + 1];
        assert!(matches!(
            decode_raster_image(&oversize),
            Err(PaintError::ImageLimitExceeded(_))
        ));

        for fmt in [
            ImageFormat::Png,
            ImageFormat::Jpeg,
            ImageFormat::Bmp,
            ImageFormat::Gif,
            ImageFormat::WebP,
        ] {
            let bytes = encode_test_img(fmt, 8, 6);
            let decoded = decode_raster_image(&bytes).expect("decode valid image");
            assert_eq!(decoded.width_px, 8);
            assert_eq!(decoded.height_px, 6);
            assert_eq!(decoded.rgba8.len(), 8 * 6 * 4);
        }
    }

    #[test]
    fn translate_svg_to_commands_covers_gradients_dashes_clip_and_security_rejections() {
        let r = kurbo::Rect::new(10.0, 20.0, 110.0, 70.0);
        assert!(matches!(
            translate_svg_to_commands(b"", r, 0.0, false, false),
            Err(PaintError::InvalidSvg(_))
        ));
        assert!(matches!(
            translate_svg_to_commands(&vec![b' '; MAX_SVG_BYTES + 1], r, 0.0, false, false),
            Err(PaintError::ImageLimitExceeded(_))
        ));
        assert!(matches!(
            translate_svg_to_commands(b"\xFF\xFE", r, 0.0, false, false),
            Err(PaintError::InvalidSvg(_))
        ));
        assert!(matches!(
            translate_svg_to_commands(b"<!DOCTYPE svg><svg/>", r, 0.0, false, false),
            Err(PaintError::InvalidSvg(_))
        ));
        let bad_css = br#"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"><style>@import url("https://bad.invalid/x.css");</style></svg>"#;
        assert!(matches!(
            translate_svg_to_commands(bad_css, r, 0.0, false, false),
            Err(PaintError::InvalidSvg(_))
        ));
        let bad_attr = br#"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"><rect width="10" height="10" fill="url(http://bad.invalid/g)"/></svg>"#;
        assert!(matches!(
            translate_svg_to_commands(bad_attr, r, 0.0, false, false),
            Err(PaintError::InvalidSvg(_))
        ));

        let rich_svg = br##"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="50">
            <defs>
                <linearGradient id="g"><stop offset="0%" stop-color="#ff0000"/><stop offset="100%" stop-color="#0000ff"/></linearGradient>
                <clipPath id="c"><rect x="0" y="0" width="80" height="40"/></clipPath>
            </defs>
            <g clip-path="url(#c)">
                <rect x="2" y="2" width="60" height="30" fill="url(#g)" stroke="#112233" stroke-width="2" stroke-dasharray="6 3"/>
                <circle cx="20" cy="20" r="8" fill="none" stroke="#334455" stroke-width="1.5"/>
                <path d="M5,5 Q20,0 35,15 C45,25 55,10 70,20 Z" fill="none" stroke="#00aa00" stroke-width="1" stroke-dasharray="6 2 1 2"/>
            </g>
        </svg>"##;
        let cmds = translate_svg_to_commands(rich_svg, r, 45.0, true, false).expect("rich svg");
        assert!(
            cmds.iter()
                .any(|c| matches!(c, DisplayCommand::FillPathBrush(_)))
        );
        assert!(
            cmds.iter()
                .any(|c| matches!(c, DisplayCommand::PushClipPath(_)))
        );
        assert!(
            cmds.iter()
                .any(|c| matches!(c, DisplayCommand::StrokePath { .. }))
        );
        assert!(
            cmds.iter()
                .any(|c| matches!(c, DisplayCommand::StrokePathStyled { .. }))
        );
    }

    fn verify_effects_golden_hashes() {
        use rocx_contracts::{ImageColorMode, ImageEffectsSpec};
        use sha2::{Digest, Sha256};

        use super::apply_image_effects;
        use crate::RasterImageData;

        let base = RasterImageData {
            id: 1,
            width_px: 2,
            height_px: 2,
            rgba8: std::sync::Arc::from(vec![
                200, 100, 50, 255, // pixel 0
                40, 180, 90, 255, // pixel 1
                0, 0, 255, 128, // pixel 2 (semi-transparent)
                255, 255, 255, 255, // pixel 3
            ]),
        };
        let digest_of = |img: &RasterImageData| -> String {
            let mut h = Sha256::new();
            h.update(&img.rgba8);
            h.finalize()
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect::<String>()
        };

        let id_out = apply_image_effects(&base, &ImageEffectsSpec::default());
        assert_eq!(id_out.rgba8.as_ref(), base.rgba8.as_ref());

        let gray = apply_image_effects(
            &base,
            &ImageEffectsSpec {
                color_mode: ImageColorMode::Grayscale,
                ..ImageEffectsSpec::default()
            },
        );
        let sepia = apply_image_effects(
            &base,
            &ImageEffectsSpec {
                color_mode: ImageColorMode::Sepia,
                ..ImageEffectsSpec::default()
            },
        );
        let invert = apply_image_effects(
            &base,
            &ImageEffectsSpec {
                color_mode: ImageColorMode::Invert,
                ..ImageEffectsSpec::default()
            },
        );
        let gamma = apply_image_effects(
            &base,
            &ImageEffectsSpec {
                gamma: 2.2,
                ..ImageEffectsSpec::default()
            },
        );
        let bright = apply_image_effects(
            &base,
            &ImageEffectsSpec {
                brightness: 30,
                contrast: 20,
                ..ImageEffectsSpec::default()
            },
        );

        let d_gray = digest_of(&gray);
        assert_eq!(
            d_gray,
            "2b281dff4df1f35a1707da7fb08d50bf20a045944cc6a42f9300d4872062c794"
        );
        assert_eq!(
            digest_of(&sepia),
            "3e8c8317d0a25e89f1e03bc0d70aca666a7f388395cb2bb80c0b253cae47a3c0"
        );
        assert_eq!(
            digest_of(&invert),
            "75dd5c71c128003b374e791b52beec888062d6f9bd8c6f13a2f8b37afce329e4"
        );
        assert_eq!(
            digest_of(&gamma),
            "2753436f0351458801fcbc8b33e41167c24c1ed456e0a6128959b75681e35400"
        );
        assert_eq!(
            digest_of(&bright),
            "b90fb08299c27c1df14949ac48f21895322af5070fc1c15b930fd85d315c3e3b"
        );
        assert_eq!(
            d_gray,
            digest_of(&apply_image_effects(
                &base,
                &ImageEffectsSpec {
                    color_mode: ImageColorMode::Grayscale,
                    ..ImageEffectsSpec::default()
                }
            ))
        );
        assert_eq!(gray.rgba8[11], 128, "alpha channel must remain untouched");
        assert_eq!(invert.rgba8[0..4], [55, 155, 205, 255]);
        assert_ne!(gray.id, base.id);
    }

    fn verify_raster_compression_bounds() {
        use rocx_contracts::ImageCompressionFormat;
        use rocx_layout::CropRectFraction;

        use super::{ImageCompressionOptions, compress_raster_image};

        let mut alpha_img = ImageBuffer::<Rgba<u8>, Vec<u8>>::new(64, 64);
        for (x, y, px) in alpha_img.enumerate_pixels_mut() {
            *px = Rgba([
                (x * 3) as u8,
                (y * 3) as u8,
                120,
                if x < 16 { 64 } else { 255 },
            ]);
        }
        let mut alpha_png = Cursor::new(Vec::new());
        alpha_img
            .write_to(&mut alpha_png, ImageFormat::Png)
            .expect("encode alpha png");
        let alpha_res = compress_raster_image(
            alpha_png.get_ref(),
            &ImageCompressionOptions {
                target_ppi: Some(96),
                jpeg_quality: 80,
                format: ImageCompressionFormat::Auto,
                display_width_pt: 72.0,
                display_height_pt: 72.0,
                crop: CropRectFraction::default(),
                delete_cropped_areas: false,
                ..ImageCompressionOptions::default()
            },
        )
        .expect("compress alpha png");
        assert_eq!(alpha_res.content_type, "image/png");
        assert!(alpha_res.width_px <= 64 && alpha_res.height_px <= 64);

        let mut big_img = ImageBuffer::<Rgba<u8>, Vec<u8>>::new(800, 600);
        for (x, y, px) in big_img.enumerate_pixels_mut() {
            let v1 = ((x.wrapping_mul(37) ^ y.wrapping_mul(91)) & 0xFF) as u8;
            let v2 = ((x.wrapping_mul(13) + y.wrapping_mul(53)) & 0xFF) as u8;
            *px = Rgba([v1, v2, v1 ^ v2, 255]);
        }
        let mut big_png = Cursor::new(Vec::new());
        big_img
            .write_to(&mut big_png, ImageFormat::Png)
            .expect("encode big png");
        let big_bytes = big_png.into_inner();
        let big_res = compress_raster_image(
            &big_bytes,
            &ImageCompressionOptions {
                target_ppi: Some(96),
                jpeg_quality: 75,
                format: ImageCompressionFormat::Jpeg,
                display_width_pt: 72.0,
                display_height_pt: 54.0,
                crop: CropRectFraction {
                    left: 0.25,
                    top: 0.0,
                    right: 0.25,
                    bottom: 0.0,
                },
                delete_cropped_areas: true,
                ..ImageCompressionOptions::default()
            },
        )
        .expect("compress oversized image");
        assert_eq!(big_res.content_type, "image/jpeg");
        assert!(big_res.crop_baked);
        assert_eq!(big_res.width_px, 96);
        assert_eq!(big_res.height_px, 72);
        assert!(big_res.bytes.len() < big_bytes.len());

        let oversized = vec![0_u8; MAX_IMAGE_BYTES + 1];
        assert!(matches!(
            compress_raster_image(&oversized, &ImageCompressionOptions::default()),
            Err(PaintError::ImageLimitExceeded(_))
        ));
        let mut bomb_png = vec![
            0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, b'I', b'H',
            b'D', b'R',
        ];
        bomb_png.extend_from_slice(&20_000_u32.to_be_bytes());
        bomb_png.extend_from_slice(&20_000_u32.to_be_bytes());
        bomb_png.extend_from_slice(&[8, 6, 0, 0, 0, 0, 0, 0, 0]);
        assert!(compress_raster_image(&bomb_png, &ImageCompressionOptions::default()).is_err());
    }

    fn verify_remaining_effects_modes_and_hash_sensitivity() {
        use rocx_contracts::{ImageColorMode, ImageEffectsSpec};

        use super::{apply_image_effects, hash_image_effects};
        use crate::RasterImageData;

        let raster = RasterImageData {
            id: 7,
            width_px: 2,
            height_px: 1,
            rgba8: std::sync::Arc::from(vec![
                220, 120, 40, 190, // high-luma warm pixel with partial alpha
                20, 25, 30, 80, // dark cool pixel with partial alpha
            ]),
        };

        // BlackWhite thresholds luma cleanly while preserving alpha.
        let bw = apply_image_effects(
            &raster,
            &ImageEffectsSpec {
                color_mode: ImageColorMode::BlackWhite,
                bilevel_threshold: 128,
                ..ImageEffectsSpec::default()
            },
        );
        assert_eq!(&bw.rgba8[0..4], &[255, 255, 255, 190]);
        assert_eq!(&bw.rgba8[4..8], &[0, 0, 0, 80]);

        // Washout lightens toward white (0.30 * ch + 0.70) while preserving alpha.
        let wash = apply_image_effects(
            &raster,
            &ImageEffectsSpec {
                color_mode: ImageColorMode::Washout,
                ..ImageEffectsSpec::default()
            },
        );
        assert!(wash.rgba8[0] > raster.rgba8[0] && wash.rgba8[4] > raster.rgba8[4]);
        assert_eq!(wash.rgba8[3], 190);
        assert_eq!(wash.rgba8[7], 80);

        // Saturation -100 desaturates pixels to equal RGB channels.
        let desat = apply_image_effects(
            &raster,
            &ImageEffectsSpec {
                saturation: -100,
                ..ImageEffectsSpec::default()
            },
        );
        assert_eq!(desat.rgba8[0], desat.rgba8[1]);
        assert_eq!(desat.rgba8[1], desat.rgba8[2]);
        assert_eq!(desat.rgba8[3], 190);

        // RGB offsets adjust channels independently and preserve alpha.
        let rgb_off = apply_image_effects(
            &raster,
            &ImageEffectsSpec {
                red_offset: 10,
                green_offset: -20,
                blue_offset: 30,
                ..ImageEffectsSpec::default()
            },
        );
        assert!(rgb_off.rgba8[0] > raster.rgba8[0]);
        assert!(rgb_off.rgba8[1] < raster.rgba8[1]);
        assert!(rgb_off.rgba8[2] > raster.rgba8[2]);
        assert_eq!(rgb_off.rgba8[3], 190);

        // hash_image_effects canonicalizes -0.0 gamma and differentiates active fields.
        let base_fx = ImageEffectsSpec {
            color_mode: ImageColorMode::BlackWhite,
            bilevel_threshold: 140,
            ..ImageEffectsSpec::default()
        };
        let base_h = hash_image_effects(&base_fx);
        assert_ne!(
            base_h,
            hash_image_effects(&ImageEffectsSpec {
                bilevel_threshold: 180,
                ..base_fx
            })
        );
        assert_ne!(
            base_h,
            hash_image_effects(&ImageEffectsSpec {
                saturation: 15,
                ..base_fx
            })
        );
        assert_ne!(
            base_h,
            hash_image_effects(&ImageEffectsSpec {
                red_offset: 5,
                ..base_fx
            })
        );
        assert_eq!(
            hash_image_effects(&ImageEffectsSpec {
                gamma: 0.0,
                ..ImageEffectsSpec::default()
            }),
            hash_image_effects(&ImageEffectsSpec {
                gamma: -0.0,
                ..ImageEffectsSpec::default()
            })
        );
        // Threshold is ignored outside BlackWhite mode.
        assert_eq!(
            hash_image_effects(&ImageEffectsSpec {
                bilevel_threshold: 50,
                ..ImageEffectsSpec::default()
            }),
            hash_image_effects(&ImageEffectsSpec {
                bilevel_threshold: 220,
                ..ImageEffectsSpec::default()
            })
        );
    }

    #[test]
    fn image_effects_and_compression_are_deterministic_and_bounded() {
        verify_effects_golden_hashes();
        verify_remaining_effects_modes_and_hash_sensitivity();
        verify_raster_compression_bounds();
    }

    #[test]
    fn barcode_svg_parses_offline() {
        use rocx_contracts::{BarcodeSymbology, QrErrorCorrection};
        use rocx_layout::probe_svg_dimensions;
        use rocx_store::barcode::{BarcodeSpec, render_barcode_svg};

        let cases = [
            (
                BarcodeSymbology::QrCode,
                "https://github.com/Hefaistos68/rocx",
                false,
            ),
            (BarcodeSymbology::QrCode, "HELLO", true),
            (BarcodeSymbology::Code128, "ROCX-2026!", true),
            (BarcodeSymbology::Ean13, "4006381333931", true),
            (BarcodeSymbology::Code39, "CODE-39/OK", true),
        ];
        for (symbology, payload, show_human_text) in cases {
            let spec = BarcodeSpec {
                symbology,
                payload: payload.to_owned(),
                ec_level: QrErrorCorrection::M,
                fg_hex: "000000".to_owned(),
                bg_hex: Some("FFFFFF".to_owned()),
                show_human_text,
                width_emu: 2_743_200,
                height_emu: 1_828_800,
            };
            let svg = render_barcode_svg(&spec).expect("render barcode svg");
            assert!(!svg.contains("<!DOCTYPE"), "no DTD allowed: {svg}");
            assert!(!svg.contains("<script"), "no script allowed: {svg}");
            assert!(!svg.contains("url("), "no external url() allowed: {svg}");

            let probed = probe_svg_dimensions(svg.as_bytes()).expect("probe_svg_dimensions");
            assert_eq!(probed.rejected_external_refs, 0);
            assert!(probed.width_pt > 0.0 && probed.height_pt > 0.0);

            let cmds = translate_svg_to_commands(
                svg.as_bytes(),
                kurbo::Rect::new(0.0, 0.0, 216.0, 144.0),
                0.0,
                false,
                false,
            )
            .expect("translate_svg_to_commands");
            assert!(
                cmds.iter()
                    .any(|c| matches!(c, crate::DisplayCommand::FillPath { .. })),
                "expected FillPath commands for {symbology:?}"
            );
        }
    }

    fn build_textured_jxl_test_buffers(w: u32, h: u32) -> (Vec<u8>, Vec<u8>, Vec<u8>) {
        let mut rgba = Vec::with_capacity((w * h * 4) as usize);
        let mut rgb = Vec::with_capacity((w * h * 3) as usize);
        let mut gray = Vec::with_capacity((w * h) as usize);
        for y in 0..h {
            for x in 0..w {
                let r = ((x * 7 + y * 3) ^ (x.wrapping_mul(y) >> 2)) as u8;
                let g = ((x * 5 + y * 11) ^ (y.wrapping_mul(17) >> 1)) as u8;
                let b = ((x * 13 + y * 2) ^ (x.wrapping_mul(29) >> 3)) as u8;
                let a = if x < 32 { 128 } else { 255 };
                rgba.extend_from_slice(&[r, g, b, a]);
                rgb.extend_from_slice(&[r, g, b]);
                gray.push(r);
            }
        }
        (rgba, rgb, gray)
    }

    fn encode_test_png_rgb(rgb: &[u8], w: u32, h: u32) -> Vec<u8> {
        use image::codecs::png::{CompressionType, FilterType as PngFilterType, PngEncoder};
        use image::{ExtendedColorType, ImageEncoder as _};

        let mut png_bytes = Vec::new();
        PngEncoder::new_with_quality(
            &mut png_bytes,
            CompressionType::Best,
            PngFilterType::Adaptive,
        )
        .write_image(rgb, w, h, ExtendedColorType::Rgb8)
        .expect("encode source png");
        png_bytes
    }

    fn encode_test_base64(input: &[u8]) -> String {
        const TBL: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
        let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
        for chunk in input.chunks(3) {
            let b0 = u32::from(chunk[0]);
            let b1 = u32::from(*chunk.get(1).unwrap_or(&0));
            let b2 = u32::from(*chunk.get(2).unwrap_or(&0));
            let triple = (b0 << 16) | (b1 << 8) | b2;
            out.push(TBL[((triple >> 18) & 0x3F) as usize] as char);
            out.push(TBL[((triple >> 12) & 0x3F) as usize] as char);
            out.push(if chunk.len() > 1 {
                TBL[((triple >> 6) & 0x3F) as usize] as char
            } else {
                '='
            });
            out.push(if chunk.len() > 2 {
                TBL[(triple & 0x3F) as usize] as char
            } else {
                '='
            });
        }
        out
    }

    #[test]
    fn jxl_lossless_rgba_and_grayscale_roundtrip() {
        use rocx_layout::{is_jxl_signature, probe_raster_dimensions};

        use super::decode_raster_image;

        let (w, h) = (128_u32, 128_u32);
        let (rgba, _rgb, gray) = build_textured_jxl_test_buffers(w, h);
        let lossless_cfg = jixel::EncodeConfig::default()
            .with_lossless(true)
            .with_speed(jixel::Speed::Fast)
            .with_num_threads(1);

        let jxl_lossless_rgba =
            jixel::encode_image_with_alpha(&rgba, w as usize, h as usize, &lossless_cfg)
                .expect("encode lossless rgba jxl");
        assert!(is_jxl_signature(&jxl_lossless_rgba));
        assert_eq!(probe_raster_dimensions(&jxl_lossless_rgba), Some((w, h)));
        let decoded_rgba = decode_raster_image(&jxl_lossless_rgba).expect("decode lossless jxl");
        assert_eq!((decoded_rgba.width_px, decoded_rgba.height_px), (w, h));
        assert_eq!(decoded_rgba.rgba8.as_ref(), rgba.as_slice());

        let jxl_gray = jixel::encode_image_gray(&gray, w as usize, h as usize, &lossless_cfg)
            .expect("encode gray jxl");
        let decoded_gray = decode_raster_image(&jxl_gray).expect("decode gray jxl");
        assert_eq!((decoded_gray.width_px, decoded_gray.height_px), (w, h));
        for px in decoded_gray.rgba8.as_chunks::<4>().0 {
            assert_eq!(px[0], px[1]);
            assert_eq!(px[1], px[2]);
            assert_eq!(px[3], 255);
        }

        assert!(decode_raster_image(&[0xFF, 0x0A]).is_err());
        assert!(decode_raster_image(&jxl_lossless_rgba[..jxl_lossless_rgba.len() / 2]).is_err());
    }

    #[test]
    fn jxl_compression_rates_crop_and_svg_inline_work() {
        use rocx_contracts::ImageCompressionFormat;
        use rocx_layout::{CropRectFraction, is_jxl_signature, probe_raster_dimensions};

        use super::{ImageCompressionOptions, compress_raster_image, decode_raster_image};

        let (w, h) = (128_u32, 128_u32);
        let (_rgba, rgb, _gray) = build_textured_jxl_test_buffers(w, h);
        let png_bytes = encode_test_png_rgb(&rgb, w, h);

        let res_compact = compress_raster_image(
            &png_bytes,
            &ImageCompressionOptions {
                target_ppi: None,
                format: ImageCompressionFormat::Jxl,
                jxl_quality: Some(40),
                ..ImageCompressionOptions::default()
            },
        )
        .expect("compress jxl q40");
        let res_high = compress_raster_image(
            &png_bytes,
            &ImageCompressionOptions {
                target_ppi: None,
                format: ImageCompressionFormat::Jxl,
                jxl_quality: Some(90),
                ..ImageCompressionOptions::default()
            },
        )
        .expect("compress jxl q90");
        let res_lossless = compress_raster_image(
            &png_bytes,
            &ImageCompressionOptions {
                target_ppi: None,
                format: ImageCompressionFormat::Jxl,
                jxl_quality: Some(100),
                ..ImageCompressionOptions::default()
            },
        )
        .expect("compress jxl q100 lossless");

        assert_eq!(res_compact.content_type, "image/jxl");
        assert_eq!(res_high.content_type, "image/jxl");
        assert_eq!(res_lossless.content_type, "image/jxl");
        assert!(is_jxl_signature(&res_compact.bytes));
        assert!(res_compact.bytes.len() < res_high.bytes.len());
        assert!(res_high.bytes.len() < res_lossless.bytes.len());
        assert!(res_compact.bytes.len() < png_bytes.len());

        let decoded_lossless_jxl =
            decode_raster_image(&res_lossless.bytes).expect("decode compressed lossless jxl");
        for (idx, px) in decoded_lossless_jxl
            .rgba8
            .as_chunks::<4>()
            .0
            .iter()
            .enumerate()
        {
            assert_eq!(&px[..3], &rgb[idx * 3..idx * 3 + 3]);
            assert_eq!(px[3], 255);
        }

        let cropped = compress_raster_image(
            &png_bytes,
            &ImageCompressionOptions {
                target_ppi: Some(72),
                format: ImageCompressionFormat::Jxl,
                jxl_quality: Some(75),
                display_width_pt: 32.0,
                display_height_pt: 32.0,
                crop: CropRectFraction {
                    left: 0.25,
                    top: 0.25,
                    right: 0.25,
                    bottom: 0.25,
                },
                delete_cropped_areas: true,
                ..ImageCompressionOptions::default()
            },
        )
        .expect("crop + downsample + jxl");
        assert!(cropped.crop_baked);
        assert_eq!((cropped.width_px, cropped.height_px), (32, 32));
        assert_eq!(cropped.content_type, "image/jxl");
        assert_eq!(probe_raster_dimensions(&cropped.bytes), Some((32, 32)));

        for bad_q in [9_u8, 101_u8] {
            assert!(
                compress_raster_image(
                    &png_bytes,
                    &ImageCompressionOptions {
                        format: ImageCompressionFormat::Jxl,
                        jxl_quality: Some(bad_q),
                        ..ImageCompressionOptions::default()
                    },
                )
                .is_err()
            );
        }

        let b64 = encode_test_base64(&res_compact.bytes);
        let svg = format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="64" height="64"><image href="data:image/jxl;base64,{b64}" width="64" height="64"/></svg>"#
        );
        let svg_cmds = translate_svg_to_commands(
            svg.as_bytes(),
            kurbo::Rect::new(0.0, 0.0, 64.0, 64.0),
            0.0,
            false,
            false,
        )
        .expect("svg with data:image/jxl");
        assert!(
            svg_cmds
                .iter()
                .any(|c| matches!(c, crate::DisplayCommand::DrawImage { .. })),
            "expected DrawImage command from inline data:image/jxl in SVG"
        );
    }

    fn build_minimal_tiff_ifd_header(width: u32, height: u32) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(b"II*\0");
        out.extend_from_slice(&8_u32.to_le_bytes()); // IFD offset
        out.extend_from_slice(&3_u16.to_le_bytes()); // 3 entries
        // Tag 256 ImageWidth (LONG=4, count=1)
        out.extend_from_slice(&256_u16.to_le_bytes());
        out.extend_from_slice(&4_u16.to_le_bytes());
        out.extend_from_slice(&1_u32.to_le_bytes());
        out.extend_from_slice(&width.to_le_bytes());
        // Tag 257 ImageLength (LONG=4, count=1)
        out.extend_from_slice(&257_u16.to_le_bytes());
        out.extend_from_slice(&4_u16.to_le_bytes());
        out.extend_from_slice(&1_u32.to_le_bytes());
        out.extend_from_slice(&height.to_le_bytes());
        // Tag 259 Compression=1 (SHORT=3, count=1)
        out.extend_from_slice(&259_u16.to_le_bytes());
        out.extend_from_slice(&3_u16.to_le_bytes());
        out.extend_from_slice(&1_u32.to_le_bytes());
        out.extend_from_slice(&1_u32.to_le_bytes());
        out.extend_from_slice(&0_u32.to_le_bytes()); // next IFD
        out
    }

    #[test]
    fn tiff_decoding_validates_pixels_and_enforces_limits() {
        let tiff_bytes = encode_test_img(ImageFormat::Tiff, 10, 8);
        let decoded = decode_raster_image(&tiff_bytes).expect("valid TIFF decodes");
        assert_eq!((decoded.width_px, decoded.height_px), (10, 8));
        assert_eq!(decoded.rgba8.len(), 10 * 8 * 4);
        assert_eq!(&decoded.rgba8[0..4], &[10, 120, 220, 255]);

        // Truncated TIFF fails cleanly.
        assert!(decode_raster_image(&tiff_bytes[..tiff_bytes.len() / 3]).is_err());

        // Oversized edge (> 16,384 px) and > 64 MiB pixel budget (8192x8192) fail cleanly.
        let wide_tiff = build_minimal_tiff_ifd_header(16_385, 2);
        assert!(decode_raster_image(&wide_tiff).is_err());
        let bomb_tiff = build_minimal_tiff_ifd_header(8_192, 8_192);
        assert!(decode_raster_image(&bomb_tiff).is_err());

        // Inline data:image/tiff in SVG translates into DrawImage.
        let b64 = encode_test_base64(&tiff_bytes);
        let svg = format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="20" height="16"><image href="data:image/tiff;base64,{b64}" width="20" height="16"/></svg>"#
        );
        let cmds = translate_svg_to_commands(
            svg.as_bytes(),
            kurbo::Rect::new(0.0, 0.0, 20.0, 16.0),
            0.0,
            false,
            false,
        )
        .expect("svg inline tiff");
        assert!(cmds.iter().any(|c| matches!(c, DisplayCommand::DrawImage { .. })));
    }

    #[test]
    fn drawingml_and_a14_image_effects_produce_distinct_deterministic_pixels() {
        use rocx_contracts::{ArtisticImageEffect, ImageEffectsSpec};

        use super::{apply_image_effects, hash_image_effects};
        use crate::RasterImageData;

        let mut rgba = Vec::with_capacity(4 * 4 * 4);
        for y in 0..4_u8 {
            for x in 0..4_u8 {
                let r = if x < 2 { 250 } else { 30 };
                let g = if y < 2 { 20 } else { 180 };
                let b = 60 + x * 40;
                rgba.extend_from_slice(&[r, g, b, if x == 3 && y == 3 { 128 } else { 255 }]);
            }
        }
        let base = RasterImageData {
            id: 42,
            width_px: 4,
            height_px: 4,
            rgba8: std::sync::Arc::from(rgba),
        };

        // Duotone maps luminance between dark and light endpoints.
        let duotone = apply_image_effects(
            &base,
            &ImageEffectsSpec {
                duotone: Some([[10, 20, 30, 255], [220, 200, 180, 255]]),
                ..ImageEffectsSpec::default()
            },
        );
        assert_ne!(duotone.rgba8, base.rgba8);
        assert_eq!(duotone.rgba8[15 * 4 + 3], 128);

        // Chroma-key clrChange replaces matching color with transparent alpha.
        let key_fx = ImageEffectsSpec {
            color_change_from: Some([250, 20, 60, 255]),
            color_change_to: Some([0, 0, 0, 0]),
            ..ImageEffectsSpec::default()
        };
        let keyed = apply_image_effects(&base, &key_fx);
        assert_eq!(&keyed.rgba8[0..4], &[0, 0, 0, 0]);
        assert_ne!(keyed.rgba8[2 * 4 + 3], 0);

        // clrRepl replaces solid RGB while preserving original alpha.
        let replaced = apply_image_effects(
            &base,
            &ImageEffectsSpec {
                color_replace: Some([12, 34, 56, 255]),
                ..ImageEffectsSpec::default()
            },
        );
        assert_eq!(&replaced.rgba8[0..4], &[12, 34, 56, 255]);
        assert_eq!(&replaced.rgba8[15 * 4..15 * 4 + 4], &[12, 34, 56, 128]);

        // HSL, Tint, and Blur all mutate pixels & hash deterministically.
        let mut prev_hashes = std::collections::BTreeSet::new();
        for fx in [
            ImageEffectsSpec {
                hue_shift_deg: 90,
                lum_shift: 15,
                ..ImageEffectsSpec::default()
            },
            ImageEffectsSpec {
                tint_hue_deg: 200,
                tint_amount: 60,
                ..ImageEffectsSpec::default()
            },
            ImageEffectsSpec {
                blur_radius_px: 2.5,
                ..ImageEffectsSpec::default()
            },
            key_fx,
        ] {
            let h = hash_image_effects(&fx);
            assert!(prev_hashes.insert(h));
            let out = apply_image_effects(&base, &fx);
            assert_ne!(out.rgba8, base.rgba8);
        }

        // All 13 core <a14:imgEffect> artistic filters execute deterministically and alter hashes.
        for (effect, param, param2) in [
            (ArtisticImageEffect::Blur, 15, 0),
            (ArtisticImageEffect::Grayscale, 0, 0),
            (ArtisticImageEffect::Invert, 0, 0),
            (ArtisticImageEffect::LightScreen, 2, 0),
            (ArtisticImageEffect::Marker, 40, 0),
            (ArtisticImageEffect::MosaicBubbles, 32, 0),
            (ArtisticImageEffect::PencilGrayscale, 20, 0),
            (ArtisticImageEffect::PencilSketch, 50, 0),
            (ArtisticImageEffect::GlowEdges, 4, 0),
            (ArtisticImageEffect::SharpenSoften, 50, 0),
            (ArtisticImageEffect::SharpenSoften, -50, 0),
            (ArtisticImageEffect::BrightnessContrast, 20, 15),
            (ArtisticImageEffect::ColorTemperature, 9500, 0),
            (ArtisticImageEffect::Saturation, 180, 0),
        ] {
            let fx = ImageEffectsSpec {
                artistic_effect: effect,
                artistic_param: param,
                artistic_param2: param2,
                ..ImageEffectsSpec::default()
            };
            assert!(prev_hashes.insert(hash_image_effects(&fx)));
            let out = apply_image_effects(&base, &fx);
            assert_ne!(out.rgba8, base.rgba8, "effect {effect:?} must modify pixels");
        }
    }

    #[test]
    fn svg_emits_native_gradient_pattern_brushes_and_unions_sibling_clips() {
        use crate::{PaintBrush, PaintFillRule};

        let svg = br##"<svg xmlns="http://www.w3.org/2000/svg" width="120" height="80">
            <defs>
                <linearGradient id="lg" x1="0" y1="0" x2="100" y2="0" gradientUnits="userSpaceOnUse" spreadMethod="reflect">
                    <stop offset="0%" stop-color="#ff0000"/>
                    <stop offset="50%" stop-color="#00ff00" stop-opacity="0.5"/>
                    <stop offset="100%" stop-color="#0000ff"/>
                </linearGradient>
                <radialGradient id="rg" cx="60" cy="40" fx="50" fy="35" r="25" gradientUnits="userSpaceOnUse" spreadMethod="repeat">
                    <stop offset="0%" stop-color="#ffffff"/>
                    <stop offset="100%" stop-color="#112233"/>
                </radialGradient>
                <pattern id="pat" width="10" height="10" patternUnits="userSpaceOnUse">
                    <rect x="0" y="0" width="5" height="5" fill="#aa2244"/>
                    <rect x="5" y="5" width="5" height="5" fill="#22aa44"/>
                </pattern>
                <clipPath id="innerClip">
                    <rect x="5" y="5" width="90" height="70"/>
                </clipPath>
                <clipPath id="outerClip" clip-path="url(#innerClip)">
                    <path d="M0,0 L60,0 L60,40 L0,40 Z" clip-rule="evenodd"/>
                    <path d="M40,0 L40,40 L100,40 L100,0 Z"/>
                </clipPath>
            </defs>
            <g clip-path="url(#outerClip)">
                <rect x="0" y="0" width="100" height="40" fill="url(#lg)" stroke="url(#rg)" stroke-width="3" stroke-dasharray="4 2"/>
                <circle cx="60" cy="40" r="20" fill="url(#rg)"/>
                <rect x="0" y="40" width="50" height="30" fill="url(#pat)"/>
            </g>
        </svg>"##;

        let cmds = translate_svg_to_commands(
            svg,
            kurbo::Rect::new(0.0, 0.0, 120.0, 80.0),
            0.0,
            false,
            false,
        )
        .expect("native gradient/pattern SVG translates");

        let mut saw_linear = false;
        let mut saw_radial = false;
        let mut saw_pattern = false;
        let mut saw_stroke_brush = false;
        let mut clip_cmds = Vec::new();

        for cmd in &cmds {
            match cmd {
                DisplayCommand::FillPathBrush(fill) => match &fill.brush {
                    PaintBrush::LinearGradient { stops, .. } => {
                        assert_eq!(stops.len(), 3);
                        saw_linear = true;
                    }
                    PaintBrush::RadialGradient { stops, .. } => {
                        assert_eq!(stops.len(), 2);
                        saw_radial = true;
                    }
                    PaintBrush::Pattern { image, .. } => {
                        assert!(image.width_px > 0 && image.height_px > 0);
                        assert!(image.rgba8.iter().any(|&b| b != 0));
                        saw_pattern = true;
                    }
                    PaintBrush::Solid(_) => {}
                },
                DisplayCommand::StrokePathBrush(stroke) => {
                    assert!(matches!(stroke.style.brush, PaintBrush::RadialGradient { .. }));
                    assert!(stroke.style.custom_dash.is_some());
                    saw_stroke_brush = true;
                }
                DisplayCommand::PushClipPath(cp) => clip_cmds.push(cp.as_ref()),
                _ => {}
            }
        }
        assert!(saw_linear, "expected LinearGradient FillPathBrush");
        assert!(saw_radial, "expected RadialGradient FillPathBrush");
        assert!(saw_pattern, "expected Pattern FillPathBrush");
        assert!(saw_stroke_brush, "expected StrokePathBrush");
        // Both nested innerClip and multi-sibling outerClip (NonZero union) must be pushed.
        assert_eq!(clip_cmds.len(), 2);
        assert!(clip_cmds.iter().all(|c| c.fill_rule == PaintFillRule::NonZero));
    }

    #[test]
    fn svg_clip_preserves_compound_donut_hole_and_isolates_nested_sub_clip_paths() {
        use kurbo::Shape as _;

        use crate::PaintFillRule;

        // 1. Compound EvenOdd donut (both CW outer and CW hole) + sibling rect inside clipPath:
        //    Hole interior (40, 40) must have winding == 0 while ring (10, 40) and sibling (120, 40) != 0.
        let donut_svg = br##"<svg xmlns="http://www.w3.org/2000/svg" width="150" height="100">
            <defs>
                <clipPath id="donutUnion">
                    <path d="M0,0 L80,0 L80,80 L0,80 Z M20,20 L60,20 L60,60 L20,60 Z" clip-rule="evenodd"/>
                    <rect x="100" y="10" width="40" height="60"/>
                </clipPath>
                <clipPath id="emptyNested"/>
                <clipPath id="siblingClip">
                    <rect x="0" y="0" width="40" height="40"/>
                    <rect x="60" y="0" width="40" height="40" clip-path="url(#emptyNested)"/>
                </clipPath>
                <clipPath id="innerValid">
                    <rect x="5" y="5" width="30" height="30"/>
                </clipPath>
                <clipPath id="outerWithSub">
                    <rect x="0" y="0" width="80" height="80"/>
                    <rect x="90" y="0" width="30" height="30" clip-path="url(#innerValid)"/>
                </clipPath>
            </defs>
            <g clip-path="url(#donutUnion)">
                <rect x="0" y="0" width="150" height="100" fill="#112233"/>
            </g>
            <g clip-path="url(#siblingClip)">
                <rect x="0" y="0" width="100" height="50" fill="#334455"/>
            </g>
            <g clip-path="url(#outerWithSub)">
                <rect x="0" y="0" width="130" height="90" fill="#556677"/>
            </g>
        </svg>"##;

        let cmds = translate_svg_to_commands(
            donut_svg,
            kurbo::Rect::new(0.0, 0.0, 150.0, 100.0),
            0.0,
            false,
            false,
        )
        .expect("compound clip SVG translates");

        let clips: Vec<_> = cmds
            .iter()
            .filter_map(|c| match c {
                DisplayCommand::PushClipPath(cp) => Some(cp.as_ref()),
                _ => None,
            })
            .collect();
        // Donut union pushes 1 NonZero clip, siblingClip (with failing emptyNested child) pushes 1,
        // and outerWithSub pushes 1 (innerValid does NOT leak to clip the (0..80, 0..80) sibling!).
        assert_eq!(clips.len(), 3);
        let donut = &clips[0];
        assert_eq!(donut.fill_rule, PaintFillRule::NonZero);
        assert_eq!(donut.path.winding(kurbo::Point::new(40.0, 40.0)), 0);
        assert_ne!(donut.path.winding(kurbo::Point::new(10.0, 40.0)), 0);
        assert_ne!(donut.path.winding(kurbo::Point::new(120.0, 40.0)), 0);

        let outer_sub = &clips[2];
        assert_ne!(outer_sub.path.winding(kurbo::Point::new(60.0, 60.0)), 0);
    }
}
