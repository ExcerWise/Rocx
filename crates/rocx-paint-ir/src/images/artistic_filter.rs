use super::*;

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

/// Computes bounded display dimensions for `max_scale`, preserving at least `16px` per axis (or the original dimension if smaller).
#[must_use]
pub fn scaled_raster_dimensions(width_px: u32, height_px: u32, max_scale: f64) -> (u32, u32) {
    if !max_scale.is_finite() || max_scale >= 0.999 {
        return (width_px, height_px);
    }
    let scale = max_scale.clamp(0.05, 1.0);
    let min_w = width_px.clamp(1, 16);
    let min_h = height_px.clamp(1, 16);
    let tw = ((f64::from(width_px) * scale).round() as u32).clamp(min_w, width_px.max(1));
    let th = ((f64::from(height_px) * scale).round() as u32).clamp(min_h, height_px.max(1));
    (tw, th)
}

/// Decodes `bytes` into bounded `RGBA8` [`RasterImageData`], downscaling native channels before hashing when `max_scale < 0.999`.
pub fn decode_raster_image_scaled(
    bytes: &[u8],
    max_scale: f64,
) -> Result<RasterImageData, PaintError> {
    if !max_scale.is_finite() || max_scale >= 0.999 {
        return decode_raster_image(bytes);
    }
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
        let img = decode_jxl_image(bytes)?;
        return downscale_decoded_raster(img, max_scale);
    }
    if crate::metafile::is_wmf_signature(bytes) || crate::metafile::is_emf_signature(bytes) {
        let img = crate::metafile::decode_metafile_to_raster(bytes)?;
        return downscale_decoded_raster(img, max_scale);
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
    if dyn_img.width() != width_px || dyn_img.height() != height_px {
        return Err(PaintError::InvalidRasterImage(
            "decoded dimensions did not match header dimensions".to_owned(),
        ));
    }
    let (tw, th) = scaled_raster_dimensions(width_px, height_px, max_scale);
    let raw = if (tw, th) == (width_px, height_px) {
        dyn_img.into_rgba8().into_raw()
    } else if tw.saturating_mul(2) <= width_px && th.saturating_mul(2) <= height_px {
        box_downsample_dynamic_to_rgba8(dyn_img, tw, th)
    } else {
        bilinear_downsample_dynamic_to_rgba8(dyn_img, tw, th)
    };
    let expected_len = usize::try_from(u64::from(tw) * u64::from(th) * 4)
        .map_err(|_| PaintError::ImageLimitExceeded("pixel buffer size overflow".to_owned()))?;
    if raw.len() != expected_len {
        return Err(PaintError::InvalidRasterImage(
            "decoded RGBA8 buffer length mismatch".to_owned(),
        ));
    }

    let id = compute_raster_id(tw, th, &raw);
    Ok(RasterImageData {
        id,
        width_px: tw,
        height_px: th,
        rgba8: Arc::from(raw),
    })
}

fn downscale_decoded_raster(
    img: RasterImageData,
    max_scale: f64,
) -> Result<RasterImageData, PaintError> {
    let (tw, th) = scaled_raster_dimensions(img.width_px, img.height_px, max_scale);
    if (tw, th) == (img.width_px, img.height_px) {
        return Ok(img);
    }
    let raw = if tw.saturating_mul(2) <= img.width_px && th.saturating_mul(2) <= img.height_px {
        box_downsample_rgba8(
            img.rgba8.as_ref(),
            img.width_px as usize,
            img.height_px as usize,
            tw as usize,
            th as usize,
        )
    } else {
        bilinear_downsample_rgba8(
            img.rgba8.as_ref(),
            img.width_px as usize,
            img.height_px as usize,
            tw as usize,
            th as usize,
        )
    };
    let id = compute_raster_id(tw, th, &raw);
    Ok(RasterImageData {
        id,
        width_px: tw,
        height_px: th,
        rgba8: Arc::from(raw),
    })
}

fn compute_axis_ranges(src: usize, dst: usize) -> Vec<(usize, usize)> {
    let src_u64 = src as u64;
    let dst_u64 = dst.max(1) as u64;
    let mut ranges = Vec::with_capacity(dst);
    for i in 0..dst {
        let start = ((i as u64).saturating_mul(src_u64) / dst_u64) as usize;
        let raw_end = (((i + 1) as u64).saturating_mul(src_u64) / dst_u64) as usize;
        let end = raw_end.max(start.saturating_add(1)).min(src);
        ranges.push((start, end));
    }
    ranges
}

fn compute_bilinear_taps(src: usize, dst: usize) -> Vec<(usize, usize, u32)> {
    let max_idx = src.saturating_sub(1);
    let mut taps = Vec::with_capacity(dst);
    for i in 0..dst {
        let fx = if dst <= 1 {
            0.0
        } else {
            ((i as f64 + 0.5) * (src as f64) / (dst as f64) - 0.5).clamp(0.0, max_idx as f64)
        };
        let i0 = (fx.floor() as usize).min(max_idx);
        let i1 = (i0 + 1).min(max_idx);
        let w = ((fx - i0 as f64) * 256.0).round().clamp(0.0, 256.0) as u32;
        taps.push((i0, i1, w));
    }
    taps
}

fn bilinear_channel(c00: u8, c10: u8, c01: u8, c11: u8, wx: u32, wy: u32) -> u8 {
    let wx0 = 256 - wx;
    let wy0 = 256 - wy;
    let sum = u32::from(c00) * wx0 * wy0
        + u32::from(c10) * wx * wy0
        + u32::from(c01) * wx0 * wy
        + u32::from(c11) * wx * wy;
    ((sum + 32_768) >> 16) as u8
}

fn bilinear_downsample_dynamic_to_rgba8(dyn_img: image::DynamicImage, tw: u32, th: u32) -> Vec<u8> {
    let dst_w = tw as usize;
    let dst_h = th as usize;
    match dyn_img {
        image::DynamicImage::ImageLuma8(luma) => {
            let (sw, sh) = (luma.width() as usize, luma.height() as usize);
            bilinear_downsample_luma8_to_rgba8(luma.as_raw(), sw, sh, dst_w, dst_h)
        }
        image::DynamicImage::ImageRgb8(rgb) => {
            let (sw, sh) = (rgb.width() as usize, rgb.height() as usize);
            bilinear_downsample_rgb8_to_rgba8(rgb.as_raw(), sw, sh, dst_w, dst_h)
        }
        image::DynamicImage::ImageRgba8(rgba) => {
            let (sw, sh) = (rgba.width() as usize, rgba.height() as usize);
            bilinear_downsample_rgba8(rgba.as_raw(), sw, sh, dst_w, dst_h)
        }
        other => {
            let rgba = other.into_rgba8();
            let (sw, sh) = (rgba.width() as usize, rgba.height() as usize);
            bilinear_downsample_rgba8(rgba.as_raw(), sw, sh, dst_w, dst_h)
        }
    }
}

fn bilinear_downsample_luma8_to_rgba8(
    src: &[u8],
    sw: usize,
    sh: usize,
    dw: usize,
    dh: usize,
) -> Vec<u8> {
    let xt = compute_bilinear_taps(sw, dw);
    let yt = compute_bilinear_taps(sh, dh);
    let mut out = vec![255_u8; dw.saturating_mul(dh).saturating_mul(4)];
    for (dy, &(y0, y1, wy)) in yt.iter().enumerate() {
        let row0 = y0 * sw;
        let row1 = y1 * sw;
        let row_dst = dy * dw * 4;
        for (dx, &(x0, x1, wx)) in xt.iter().enumerate() {
            let v = bilinear_channel(
                src[row0 + x0],
                src[row0 + x1],
                src[row1 + x0],
                src[row1 + x1],
                wx,
                wy,
            );
            let p = row_dst + dx * 4;
            out[p] = v;
            out[p + 1] = v;
            out[p + 2] = v;
        }
    }
    out
}

fn bilinear_downsample_rgb8_to_rgba8(
    src: &[u8],
    sw: usize,
    sh: usize,
    dw: usize,
    dh: usize,
) -> Vec<u8> {
    let xt = compute_bilinear_taps(sw, dw);
    let yt = compute_bilinear_taps(sh, dh);
    let mut out = vec![255_u8; dw.saturating_mul(dh).saturating_mul(4)];
    for (dy, &(y0, y1, wy)) in yt.iter().enumerate() {
        let row0 = y0 * sw * 3;
        let row1 = y1 * sw * 3;
        let row_dst = dy * dw * 4;
        for (dx, &(x0, x1, wx)) in xt.iter().enumerate() {
            let i00 = row0 + x0 * 3;
            let i10 = row0 + x1 * 3;
            let i01 = row1 + x0 * 3;
            let i11 = row1 + x1 * 3;
            let p = row_dst + dx * 4;
            out[p] = bilinear_channel(src[i00], src[i10], src[i01], src[i11], wx, wy);
            out[p + 1] = bilinear_channel(
                src[i00 + 1],
                src[i10 + 1],
                src[i01 + 1],
                src[i11 + 1],
                wx,
                wy,
            );
            out[p + 2] = bilinear_channel(
                src[i00 + 2],
                src[i10 + 2],
                src[i01 + 2],
                src[i11 + 2],
                wx,
                wy,
            );
        }
    }
    out
}

fn bilinear_downsample_rgba8(src: &[u8], sw: usize, sh: usize, dw: usize, dh: usize) -> Vec<u8> {
    let xt = compute_bilinear_taps(sw, dw);
    let yt = compute_bilinear_taps(sh, dh);
    let mut out = vec![0_u8; dw.saturating_mul(dh).saturating_mul(4)];
    for (dy, &(y0, y1, wy)) in yt.iter().enumerate() {
        let row0 = y0 * sw * 4;
        let row1 = y1 * sw * 4;
        let row_dst = dy * dw * 4;
        for (dx, &(x0, x1, wx)) in xt.iter().enumerate() {
            let i00 = row0 + x0 * 4;
            let i10 = row0 + x1 * 4;
            let i01 = row1 + x0 * 4;
            let i11 = row1 + x1 * 4;
            let p = row_dst + dx * 4;
            out[p] = bilinear_channel(src[i00], src[i10], src[i01], src[i11], wx, wy);
            out[p + 1] = bilinear_channel(
                src[i00 + 1],
                src[i10 + 1],
                src[i01 + 1],
                src[i11 + 1],
                wx,
                wy,
            );
            out[p + 2] = bilinear_channel(
                src[i00 + 2],
                src[i10 + 2],
                src[i01 + 2],
                src[i11 + 2],
                wx,
                wy,
            );
            out[p + 3] = bilinear_channel(
                src[i00 + 3],
                src[i10 + 3],
                src[i01 + 3],
                src[i11 + 3],
                wx,
                wy,
            );
        }
    }
    out
}

fn box_downsample_dynamic_to_rgba8(dyn_img: image::DynamicImage, tw: u32, th: u32) -> Vec<u8> {
    let dst_w = tw as usize;
    let dst_h = th as usize;
    match dyn_img {
        image::DynamicImage::ImageLuma8(luma) => {
            let (sw, sh) = (luma.width() as usize, luma.height() as usize);
            box_downsample_luma8_to_rgba8(luma.as_raw(), sw, sh, dst_w, dst_h)
        }
        image::DynamicImage::ImageRgb8(rgb) => {
            let (sw, sh) = (rgb.width() as usize, rgb.height() as usize);
            box_downsample_rgb8_to_rgba8(rgb.as_raw(), sw, sh, dst_w, dst_h)
        }
        image::DynamicImage::ImageRgba8(rgba) => {
            let (sw, sh) = (rgba.width() as usize, rgba.height() as usize);
            box_downsample_rgba8(rgba.as_raw(), sw, sh, dst_w, dst_h)
        }
        other => {
            let rgba = other.into_rgba8();
            let (sw, sh) = (rgba.width() as usize, rgba.height() as usize);
            box_downsample_rgba8(rgba.as_raw(), sw, sh, dst_w, dst_h)
        }
    }
}

fn box_downsample_luma8_to_rgba8(
    src: &[u8],
    sw: usize,
    sh: usize,
    dw: usize,
    dh: usize,
) -> Vec<u8> {
    let x_ranges = compute_axis_ranges(sw, dw);
    let y_ranges = compute_axis_ranges(sh, dh);
    let mut out = vec![255_u8; dw.saturating_mul(dh).saturating_mul(4)];
    for (dy, &(y0, y1)) in y_ranges.iter().enumerate() {
        let row_dst = dy * dw * 4;
        for (dx, &(x0, x1)) in x_ranges.iter().enumerate() {
            let mut sum = 0_u64;
            for sy in y0..y1 {
                let row = sy * sw;
                for sx in x0..x1 {
                    sum += u64::from(src[row + sx]);
                }
            }
            let count = ((y1 - y0) * (x1 - x0)) as u64;
            let avg = ((sum + count / 2) / count) as u8;
            let p = row_dst + dx * 4;
            out[p] = avg;
            out[p + 1] = avg;
            out[p + 2] = avg;
        }
    }
    out
}

fn box_downsample_rgb8_to_rgba8(src: &[u8], sw: usize, sh: usize, dw: usize, dh: usize) -> Vec<u8> {
    let x_ranges = compute_axis_ranges(sw, dw);
    let y_ranges = compute_axis_ranges(sh, dh);
    let mut out = vec![255_u8; dw.saturating_mul(dh).saturating_mul(4)];
    for (dy, &(y0, y1)) in y_ranges.iter().enumerate() {
        let row_dst = dy * dw * 4;
        for (dx, &(x0, x1)) in x_ranges.iter().enumerate() {
            let (mut sr, mut sg, mut sb) = (0_u64, 0_u64, 0_u64);
            for sy in y0..y1 {
                let row = sy * sw * 3;
                for sx in x0..x1 {
                    let i = row + sx * 3;
                    sr += u64::from(src[i]);
                    sg += u64::from(src[i + 1]);
                    sb += u64::from(src[i + 2]);
                }
            }
            let count = ((y1 - y0) * (x1 - x0)) as u64;
            let half = count / 2;
            let p = row_dst + dx * 4;
            out[p] = ((sr + half) / count) as u8;
            out[p + 1] = ((sg + half) / count) as u8;
            out[p + 2] = ((sb + half) / count) as u8;
        }
    }
    out
}

fn box_downsample_rgba8(src: &[u8], sw: usize, sh: usize, dw: usize, dh: usize) -> Vec<u8> {
    let x_ranges = compute_axis_ranges(sw, dw);
    let y_ranges = compute_axis_ranges(sh, dh);
    let mut out = vec![0_u8; dw.saturating_mul(dh).saturating_mul(4)];
    for (dy, &(y0, y1)) in y_ranges.iter().enumerate() {
        let row_dst = dy * dw * 4;
        for (dx, &(x0, x1)) in x_ranges.iter().enumerate() {
            let (mut sr, mut sg, mut sb, mut sa) = (0_u64, 0_u64, 0_u64, 0_u64);
            for sy in y0..y1 {
                let row = sy * sw * 4;
                for sx in x0..x1 {
                    let i = row + sx * 4;
                    sr += u64::from(src[i]);
                    sg += u64::from(src[i + 1]);
                    sb += u64::from(src[i + 2]);
                    sa += u64::from(src[i + 3]);
                }
            }
            let count = ((y1 - y0) * (x1 - x0)) as u64;
            let half = count / 2;
            let p = row_dst + dx * 4;
            out[p] = ((sr + half) / count) as u8;
            out[p + 1] = ((sg + half) / count) as u8;
            out[p + 2] = ((sb + half) / count) as u8;
            out[p + 3] = ((sa + half) / count) as u8;
        }
    }
    out
}

pub(super) fn decode_jxl_image(bytes: &[u8]) -> Result<RasterImageData, PaintError> {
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
    const MAX_JXL_DECODE_EVENTS: usize = 64;
    let mut decoded_frame = false;
    for _ in 0..MAX_JXL_DECODE_EVENTS {
        match decoder.process(&mut input, Some(std::slice::from_mut(&mut output)), None) {
            Ok(jxl::api::Event::FrameHeader | jxl::api::Event::BasicInfo) => continue,
            Ok(jxl::api::Event::FrameComplete { .. }) => {
                decoded_frame = true;
                break;
            }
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
    if !decoded_frame {
        return Err(PaintError::InvalidRasterImage(
            "JPEG XL decoder exceeded event limit".to_owned(),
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

pub(super) fn validate_supported_raster_format(format: ImageFormat) -> Result<(), PaintError> {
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

pub(super) fn validate_raster_dimensions(width_px: u32, height_px: u32) -> Result<(), PaintError> {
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

pub(super) fn canonical_f32_bits(v: f32) -> u32 {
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
    mix(
        &mut h,
        &canonical_f32_bits(effects.blur_radius_px).to_le_bytes(),
    );
    mix(&mut h, &[effects.artistic_effect as u8]);
    mix(&mut h, &effects.artistic_param.to_le_bytes());
    mix(&mut h, &effects.artistic_param2.to_le_bytes());
    h
}

pub(super) fn build_gamma_lut(gamma: f32) -> Option<[u8; 256]> {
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

pub(super) fn apply_pixel_color_mode(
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

pub(super) fn rgb_to_hsl(r: f64, g: f64, b: f64) -> (f64, f64, f64) {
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

pub(super) fn hue_to_rgb(p: f64, q: f64, t: f64) -> f64 {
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

pub(super) fn hsl_to_rgb(h: f64, s: f64, l: f64) -> (f64, f64, f64) {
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

pub(super) fn box_blur_pass(src: &[u8], w: usize, h: usize, radius: usize) -> Vec<u8> {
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

pub(super) fn apply_bounded_blur(src: &[u8], w: u32, h: u32, radius_px: f32) -> Vec<u8> {
    let wu = w as usize;
    let hu = h as usize;
    let cap = (wu.min(hu) / 2).clamp(1, 32);
    let r = (radius_px.round().max(1.0) as usize).min(cap);
    let first = box_blur_pass(src, wu, hu, r);
    box_blur_pass(&first, wu, hu, (r / 2).max(1))
}

pub(super) fn pixel_lum_at(src: &[u8], w: usize, h: usize, x: isize, y: isize) -> f64 {
    let cx = x.clamp(0, w as isize - 1) as usize;
    let cy = y.clamp(0, h as isize - 1) as usize;
    let off = (cy * w + cx) * 4;
    0.2126 * f64::from(src[off])
        + 0.7152 * f64::from(src[off + 1])
        + 0.0722 * f64::from(src[off + 2])
}

pub(super) fn sobel_edge_strength(src: &[u8], w: usize, h: usize, x: usize, y: usize) -> f64 {
    let xi = x as isize;
    let yi = y as isize;
    let gx = -pixel_lum_at(src, w, h, xi - 1, yi - 1) + pixel_lum_at(src, w, h, xi + 1, yi - 1)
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

pub(super) fn apply_artistic_mosaic_bubbles(
    src: &[u8],
    wu: usize,
    hu: usize,
    param: i16,
) -> Vec<u8> {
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

pub(super) fn apply_artistic_sharpen(src: &[u8], wu: usize, hu: usize, param: i16) -> Vec<u8> {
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

pub(super) fn apply_artistic_pencil(
    src: &[u8],
    wu: usize,
    hu: usize,
    color_sketch: bool,
) -> Vec<u8> {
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

pub(super) fn apply_artistic_glow_edges(src: &[u8], wu: usize, hu: usize, param: i16) -> Vec<u8> {
    let boost = 2.0 + f64::from(param.clamp(0, 10)) * 0.25;
    let mut out = Vec::with_capacity(src.len());
    for y in 0..hu {
        for x in 0..wu {
            let off = (y * wu + x) * 4;
            let edge = sobel_edge_strength(src, wu, hu, x, y);
            for c in 0..3 {
                let base = f64::from(src[off + c]);
                let v = (base * 0.15 + base * edge * boost)
                    .round()
                    .clamp(0.0, 255.0) as u8;
                out.push(v);
            }
            out.push(src[off + 3]);
        }
    }
    out
}

pub(super) fn apply_artistic_light_screen(src: &[u8], wu: usize, hu: usize, param: i16) -> Vec<u8> {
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

pub(super) fn apply_artistic_filter(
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
        ArtisticImageEffect::MosaicBubbles => {
            Some(apply_artistic_mosaic_bubbles(src, wu, hu, param))
        }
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
                let r = (f64::from(px[0]) * (1.0 + 0.35 * shift))
                    .round()
                    .clamp(0.0, 255.0) as u8;
                let g = px[1];
                let b = (f64::from(px[2]) * (1.0 - 0.35 * shift))
                    .round()
                    .clamp(0.0, 255.0) as u8;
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
                out.push(
                    ((lum + (r - lum) * scale) * 255.0)
                        .round()
                        .clamp(0.0, 255.0) as u8,
                );
                out.push(
                    ((lum + (g - lum) * scale) * 255.0)
                        .round()
                        .clamp(0.0, 255.0) as u8,
                );
                out.push(
                    ((lum + (b - lum) * scale) * 255.0)
                        .round()
                        .clamp(0.0, 255.0) as u8,
                );
                out.push(px[3]);
            }
            Some(out)
        }
    }
}
