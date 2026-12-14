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
    EngineError, ImageColorMode, ImageCompressionFormat, ImageCompressionPreset, ImageEffectsSpec,
};
use rocx_layout::{
    CropRectFraction, MAX_IMAGE_ALLOC_BYTES, MAX_IMAGE_BYTES, MAX_IMAGE_DIMENSION_PX,
    MAX_SVG_BYTES, MAX_SVG_XML_NODES, is_jxl_signature,
};
use sha2::{Digest, Sha256};

use crate::{
    ClipPathCommand, DisplayCommand, PaintError, PaintFillRule, RasterImageData, Rgba8, StrokeDash,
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
        | ImageFormat::WebP => Ok(()),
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
    let gamma_bits = if effects.gamma == 0.0 {
        0.0_f32.to_bits()
    } else if effects.gamma.is_nan() {
        0x7fc0_0000
    } else {
        effects.gamma.to_bits()
    };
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

/// Applies non-destructive tone, gamma, color-mode, and RGB offsets deterministically on straight-alpha `RGBA8`.
#[must_use]
pub fn apply_image_effects(
    raster: &RasterImageData,
    effects: &ImageEffectsSpec,
) -> RasterImageData {
    if effects.is_identity() {
        return raster.clone();
    }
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
    let has_rgb_off =
        effects.red_offset != 0 || effects.green_offset != 0 || effects.blue_offset != 0;

    let mut out = Vec::with_capacity(raster.rgba8.len());
    for px in raster.rgba8.as_chunks::<4>().0 {
        let mut r = f64::from(px[0]) / 255.0;
        let mut g = f64::from(px[1]) / 255.0;
        let mut b = f64::from(px[2]) / 255.0;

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
        (r, g, b) = apply_pixel_color_mode(r, g, b, effects.color_mode, effects.bilevel_threshold);
        if has_rgb_off {
            r = (r + r_off).clamp(0.0, 1.0);
            g = (g + g_off).clamp(0.0, 1.0);
            b = (b + b_off).clamp(0.0, 1.0);
        }

        out.push((r * 255.0).round().clamp(0.0, 255.0) as u8);
        out.push((g * 255.0).round().clamp(0.0, 255.0) as u8);
        out.push((b * 255.0).round().clamp(0.0, 255.0) as u8);
        out.push(px[3]);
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

fn decode_jxl_to_usvg_png(data: &[u8]) -> Option<usvg::ImageKind> {
    let decoded = decode_jxl_image(data).ok()?;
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
        "image/jxl" => decode_jxl_to_usvg_png(&data),
        "text/plain" if is_jxl_signature(&data) => decode_jxl_to_usvg_png(&data),
        "text/plain" => match image::guess_format(&data).ok() {
            Some(ImageFormat::Png) => Some(usvg::ImageKind::PNG(data)),
            Some(ImageFormat::Jpeg) => Some(usvg::ImageKind::JPEG(data)),
            Some(ImageFormat::Gif) => Some(usvg::ImageKind::GIF(data)),
            Some(ImageFormat::WebP) => Some(usvg::ImageKind::WEBP(data)),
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
            emit_svg_fill(path.fill(), &bez, out);
            emit_svg_stroke(path.stroke(), &bez, out);
        }
        usvg::PaintOrder::StrokeAndFill => {
            emit_svg_stroke(path.stroke(), &bez, out);
            emit_svg_fill(path.fill(), &bez, out);
        }
    }
}

fn emit_svg_fill(fill: Option<&usvg::Fill>, bez: &kurbo::BezPath, out: &mut Vec<DisplayCommand>) {
    let Some(fill) = fill else {
        return;
    };
    let Some(color) = usvg_paint_to_rgba8(fill.paint(), fill.opacity().get()) else {
        return;
    };
    if color.a == 0 {
        return;
    }
    out.push(DisplayCommand::FillPath {
        path: bez.clone(),
        color,
    });
}

fn emit_svg_stroke(
    stroke: Option<&usvg::Stroke>,
    bez: &kurbo::BezPath,
    out: &mut Vec<DisplayCommand>,
) {
    let Some(stroke) = stroke else {
        return;
    };
    let width_pt = stroke.width().get();
    if width_pt <= 0.0 || !width_pt.is_finite() {
        return;
    }
    let Some(color) = usvg_paint_to_rgba8(stroke.paint(), stroke.opacity().get()) else {
        return;
    };
    if color.a == 0 {
        return;
    }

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
    if let Some(parent_clip) = clip.clip_path()
        && !collect_svg_clip_paths(parent_clip, depth + 1, out)
    {
        return false;
    }
    let mut combined = kurbo::BezPath::new();
    let mut fill_rule = PaintFillRule::NonZero;
    let base_xf = usvg_transform_to_kurbo(clip.transform());
    collect_clip_group_paths(clip.root(), base_xf, depth, &mut combined, &mut fill_rule);
    if combined.elements().is_empty() {
        return false;
    }
    out.push(ClipPathCommand {
        path: combined,
        fill_rule,
    });
    true
}

fn collect_clip_group_paths(
    group: &usvg::Group,
    parent_xf: kurbo::Affine,
    depth: usize,
    combined: &mut kurbo::BezPath,
    fill_rule: &mut PaintFillRule,
) {
    if depth >= MAX_SVG_WALK_DEPTH {
        return;
    }
    let xf = parent_xf * usvg_transform_to_kurbo(group.transform());
    for child in group.children() {
        match child {
            usvg::Node::Group(sub) => {
                collect_clip_group_paths(sub, xf, depth + 1, combined, fill_rule);
            }
            usvg::Node::Text(text) => {
                collect_clip_group_paths(text.flattened(), xf, depth + 1, combined, fill_rule);
            }
            usvg::Node::Path(path) => {
                if !path.is_visible() {
                    continue;
                }
                if let Some(fill) = path.fill()
                    && fill.rule() == usvg::FillRule::EvenOdd
                {
                    *fill_rule = PaintFillRule::EvenOdd;
                }
                let mut bez = tiny_path_to_kurbo(path.data());
                if xf != kurbo::Affine::IDENTITY {
                    bez.apply_affine(xf);
                }
                combined.extend(bez.elements().iter().copied());
            }
            usvg::Node::Image(_) => {}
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

fn usvg_paint_to_rgba8(paint: &usvg::Paint, opacity: f32) -> Option<Rgba8> {
    let alpha = (opacity.clamp(0.0, 1.0) * 255.0).round() as u8;
    match paint {
        usvg::Paint::Color(c) => Some(Rgba8::rgba(c.red, c.green, c.blue, alpha)),
        usvg::Paint::LinearGradient(lg) => lg
            .stops()
            .first()
            .map(|stop| scale_stop_color(stop.color(), stop.opacity().get(), opacity)),
        usvg::Paint::RadialGradient(rg) => rg
            .stops()
            .first()
            .map(|stop| scale_stop_color(stop.color(), stop.opacity().get(), opacity)),
        usvg::Paint::Pattern(_) => None,
    }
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
                .any(|c| matches!(c, DisplayCommand::FillPath { .. }))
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
}
