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
        0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, b'I', b'H', b'D',
        b'R',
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

mod decode_raster_image;
