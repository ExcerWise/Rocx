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
    assert!(
        cmds.iter()
            .any(|c| matches!(c, DisplayCommand::DrawImage { .. }))
    );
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
        assert_ne!(
            out.rgba8, base.rgba8,
            "effect {effect:?} must modify pixels"
        );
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
                assert!(matches!(
                    stroke.style.brush,
                    PaintBrush::RadialGradient { .. }
                ));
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
    assert!(
        clip_cmds
            .iter()
            .all(|c| c.fill_rule == PaintFillRule::NonZero)
    );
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
