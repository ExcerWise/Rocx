//! Compact raster encoding and verified `/DCTDecode` JPEG passthrough for PDF import/export.

use std::io::Cursor;

use flate2::Compression;
use flate2::write::ZlibEncoder;
use hayro_interpret::hayro_syntax::object::{Array, Name};
use hayro_interpret::{ImageData, LumaData, RasterImage};
use image::codecs::jpeg::{JpegDecoder, JpegEncoder};
use image::codecs::png::{CompressionType, FilterType, PngEncoder};
use image::{ColorType, ExtendedColorType, ImageDecoder, ImageEncoder};
use rocx_paint_ir::{MAX_IMAGE_DIMENSION_PX, MAX_RASTER_PIXELS};

const MIN_COMPACT_ENCODE_PIXELS: u64 = 65_536;
const JPEG_EXPORT_QUALITY: u8 = 88;
const MAX_SAMPLE_POINTS: usize = 512;
const PHOTO_RGB_UNIQUE_THRESHOLD: usize = 64;
const PHOTO_LUMA_UNIQUE_THRESHOLD: usize = 48;

/// Returns `raw` JPEG bytes verbatim when `raster` is a plain 8-bit `/DeviceRGB` or `/DeviceGray`
/// single-filter `/DCTDecode` stream with no masks, decode arrays, or color transforms.
pub(crate) fn try_passthrough_pdf_jpeg(
    raster: &RasterImage<'_>,
    max_bytes: usize,
) -> Option<(u32, u32, Vec<u8>)> {
    let stream = raster.stream();
    let dict = stream.dict();
    if stream.filters().len() != 1 || !is_single_dct_filter(dict) {
        return None;
    }
    if dict.contains_key(b"SMask")
        || dict.contains_key(b"Mask")
        || dict.contains_key(b"Decode")
        || dict.contains_key(b"ImageMask")
        || dict.get::<u32>(b"BitsPerComponent").is_some_and(|b| b != 8)
    {
        return None;
    }
    if has_color_transform_param(dict) || !is_passthrough_colorspace(dict) {
        return None;
    }

    let raw = stream.raw_data();
    if raw.is_empty() || raw.len() > max_bytes || !raw.starts_with(&[0xFF, 0xD8, 0xFF]) {
        return None;
    }
    let decoder = JpegDecoder::new(Cursor::new(raw.as_ref())).ok()?;
    if !matches!(decoder.color_type(), ColorType::Rgb8 | ColorType::L8) {
        return None;
    }
    let (w, h) = decoder.dimensions();
    if w == 0
        || h == 0
        || w > MAX_IMAGE_DIMENSION_PX
        || h > MAX_IMAGE_DIMENSION_PX
        || u64::from(w).saturating_mul(u64::from(h)) > MAX_RASTER_PIXELS
    {
        return None;
    }
    Some((w, h, raw.into_owned()))
}

fn is_single_dct_filter(dict: &hayro_interpret::hayro_syntax::object::Dict<'_>) -> bool {
    if let Some(name) = dict.get::<Name<'_>>(b"Filter") {
        return matches!(name.as_ref(), b"DCTDecode" | b"DCT");
    }
    if let Some(arr) = dict.get::<Array<'_>>(b"Filter") {
        let mut iter = arr.iter::<Name<'_>>();
        let first = iter.next();
        if iter.next().is_some() {
            return false;
        }
        return first.is_some_and(|n| matches!(n.as_ref(), b"DCTDecode" | b"DCT"));
    }
    false
}

fn has_color_transform_param(dict: &hayro_interpret::hayro_syntax::object::Dict<'_>) -> bool {
    use hayro_interpret::hayro_syntax::object::Dict;
    if let Some(parms) = dict.get::<Dict<'_>>(b"DecodeParms") {
        return parms.contains_key(b"ColorTransform");
    }
    if let Some(arr) = dict.get::<Array<'_>>(b"DecodeParms") {
        return arr
            .iter::<Dict<'_>>()
            .any(|d| d.contains_key(b"ColorTransform"));
    }
    false
}

fn is_passthrough_colorspace(dict: &hayro_interpret::hayro_syntax::object::Dict<'_>) -> bool {
    if let Some(name) = dict.get::<Name<'_>>(b"ColorSpace") {
        return matches!(name.as_ref(), b"DeviceRGB" | b"DeviceGray" | b"RGB" | b"G");
    }
    false
}

/// Encodes a decoded PDF raster image compactly: lossless RGBA PNG when alpha is present,
/// 1-bit grayscale PNG for bi-level masks/scans, JPEG q=88 for large photographic images,
/// and fast RGB8/L8 PNG otherwise.
pub(crate) fn encode_raster_image(img_data: ImageData, alpha: Option<LumaData>) -> Option<Vec<u8>> {
    if alpha.is_some() {
        return super::walk_ops::encode_raster_png(img_data, alpha);
    }
    match img_data {
        ImageData::Rgb(rgb) => {
            let pixels = u64::from(rgb.width).saturating_mul(u64::from(rgb.height));
            if pixels >= MIN_COMPACT_ENCODE_PIXELS && is_photographic_rgb(&rgb.data) {
                encode_jpeg_buffer(&rgb.data, rgb.width, rgb.height, ExtendedColorType::Rgb8)
                    .or_else(|| {
                        super::walk_ops::encode_png_buffer(
                            &rgb.data,
                            rgb.width,
                            rgb.height,
                            ColorType::Rgb8,
                        )
                    })
            } else {
                super::walk_ops::encode_png_buffer(
                    &rgb.data,
                    rgb.width,
                    rgb.height,
                    ColorType::Rgb8,
                )
            }
        }
        ImageData::Luma(luma) => {
            let pixels = u64::from(luma.width).saturating_mul(u64::from(luma.height));
            if luma.data.iter().all(|&b| b == 0 || b == 255) {
                encode_bilevel_l1_png(&luma.data, luma.width, luma.height).or_else(|| {
                    super::walk_ops::encode_png_buffer(
                        &luma.data,
                        luma.width,
                        luma.height,
                        ColorType::L8,
                    )
                })
            } else if pixels >= MIN_COMPACT_ENCODE_PIXELS && is_photographic_luma(&luma.data) {
                encode_jpeg_buffer(&luma.data, luma.width, luma.height, ExtendedColorType::L8)
                    .or_else(|| {
                        super::walk_ops::encode_png_buffer(
                            &luma.data,
                            luma.width,
                            luma.height,
                            ColorType::L8,
                        )
                    })
            } else {
                super::walk_ops::encode_png_buffer(
                    &luma.data,
                    luma.width,
                    luma.height,
                    ColorType::L8,
                )
            }
        }
    }
}

/// Encodes an opaque `RGBA8` buffer into compact PNG/JPEG bytes for PDF export.
pub(crate) fn encode_opaque_rgba_for_pdf(
    rgba: &[u8],
    width: u32,
    height: u32,
) -> Option<EncodedPdfImage> {
    let pixels = u64::from(width).saturating_mul(u64::from(height));
    if pixels < 4_096 || !rgba.chunks_exact(4).all(|px| px[3] == 255) {
        return None;
    }
    if pixels >= MIN_COMPACT_ENCODE_PIXELS && is_bilevel_rgba(rgba) {
        let luma: Vec<u8> = rgba.chunks_exact(4).map(|px| px[0]).collect();
        let bytes = encode_bilevel_l1_png(&luma, width, height)?;
        return Some(EncodedPdfImage::Png(bytes));
    }
    let rgb: Vec<u8> = rgba
        .chunks_exact(4)
        .flat_map(|px| [px[0], px[1], px[2]])
        .collect();
    if pixels >= MIN_COMPACT_ENCODE_PIXELS
        && is_photographic_rgb(&rgb)
        && let Some(jpeg) = encode_jpeg_buffer(&rgb, width, height, ExtendedColorType::Rgb8)
    {
        return Some(EncodedPdfImage::Jpeg(jpeg));
    }
    let mut png = Vec::new();
    let encoder = PngEncoder::new_with_quality(&mut png, CompressionType::Fast, FilterType::Sub);
    encoder
        .write_image(&rgb, width, height, ExtendedColorType::Rgb8)
        .ok()?;
    Some(EncodedPdfImage::Png(png))
}

pub(crate) enum EncodedPdfImage {
    Png(Vec<u8>),
    Jpeg(Vec<u8>),
}

fn is_bilevel_rgba(rgba: &[u8]) -> bool {
    rgba.chunks_exact(4)
        .all(|px| px[0] == px[1] && px[1] == px[2] && (px[0] == 0 || px[0] == 255))
}

fn is_photographic_rgb(rgb: &[u8]) -> bool {
    let count = rgb.len() / 3;
    if count == 0 {
        return false;
    }
    let stride = (count / MAX_SAMPLE_POINTS).max(1);
    let mut samples = Vec::with_capacity(MAX_SAMPLE_POINTS.min(count));
    let mut idx = 0usize;
    while idx < count && samples.len() < MAX_SAMPLE_POINTS {
        let base = idx * 3;
        samples.push((rgb[base], rgb[base + 1], rgb[base + 2]));
        idx = idx.saturating_add(stride);
    }
    samples.sort_unstable();
    samples.dedup();
    samples.len() > PHOTO_RGB_UNIQUE_THRESHOLD
}

fn is_photographic_luma(luma: &[u8]) -> bool {
    let count = luma.len();
    if count == 0 {
        return false;
    }
    let stride = (count / MAX_SAMPLE_POINTS).max(1);
    let mut samples = Vec::with_capacity(MAX_SAMPLE_POINTS.min(count));
    let mut idx = 0usize;
    while idx < count && samples.len() < MAX_SAMPLE_POINTS {
        samples.push(luma[idx]);
        idx = idx.saturating_add(stride);
    }
    samples.sort_unstable();
    samples.dedup();
    samples.len() > PHOTO_LUMA_UNIQUE_THRESHOLD
}

fn encode_jpeg_buffer(
    pixels: &[u8],
    width: u32,
    height: u32,
    color_type: ExtendedColorType,
) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    let mut encoder = JpegEncoder::new_with_quality(&mut out, JPEG_EXPORT_QUALITY);
    encoder.encode(pixels, width, height, color_type).ok()?;
    Some(out)
}

/// Encodes an 8-bit bi-level (`0` or `255`) grayscale buffer as a standard 1-bit grayscale PNG
/// (`bit_depth = 1`, `color_type = 0`, filter `0`), avoiding `image` 0.25's lack of `L1` encoding.
pub(crate) fn encode_bilevel_l1_png(luma: &[u8], width: u32, height: u32) -> Option<Vec<u8>> {
    use std::io::Write;

    let w = usize::try_from(width).ok()?;
    let h = usize::try_from(height).ok()?;
    if w == 0 || h == 0 || luma.len() != w.checked_mul(h)? {
        return None;
    }
    let row_bytes = w.div_ceil(8);
    let raw_len = row_bytes.checked_add(1)?.checked_mul(h)?;
    let mut scanlines = Vec::with_capacity(raw_len);
    for y in 0..h {
        scanlines.push(0u8); // PNG filter type 0 (None)
        let row = &luma[y * w..(y + 1) * w];
        for chunk in row.chunks(8) {
            let mut byte = 0u8;
            for (bit, &px) in chunk.iter().enumerate() {
                if px != 0 {
                    byte |= 1u8 << (7 - bit);
                }
            }
            scanlines.push(byte);
        }
    }

    let mut encoder = ZlibEncoder::new(Vec::new(), Compression::fast());
    encoder.write_all(&scanlines).ok()?;
    let idat = encoder.finish().ok()?;

    let mut ihdr = [0u8; 13];
    ihdr[0..4].copy_from_slice(&width.to_be_bytes());
    ihdr[4..8].copy_from_slice(&height.to_be_bytes());
    ihdr[8] = 1; // bit depth = 1
    ihdr[9] = 0; // color type = grayscale

    let mut out = Vec::with_capacity(8 + 25 + 12 + idat.len() + 12);
    out.extend_from_slice(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]);
    push_png_chunk(&mut out, *b"IHDR", &ihdr);
    push_png_chunk(&mut out, *b"IDAT", &idat);
    push_png_chunk(&mut out, *b"IEND", &[]);
    Some(out)
}

fn push_png_chunk(out: &mut Vec<u8>, tag: [u8; 4], data: &[u8]) {
    let len = u32::try_from(data.len()).unwrap_or(0);
    out.extend_from_slice(&len.to_be_bytes());
    out.extend_from_slice(&tag);
    out.extend_from_slice(data);
    let mut crc = 0xFFFF_FFFF_u32;
    for &b in tag.iter().chain(data.iter()) {
        crc ^= u32::from(b);
        for _ in 0..8 {
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0xEDB8_8320 & mask);
        }
    }
    out.extend_from_slice(&(!crc).to_be_bytes());
}
