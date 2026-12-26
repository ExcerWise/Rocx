use std::io::Write;

use flate2::Compression;
use flate2::write::ZlibEncoder;
use rocx_contracts::{ImportWarningKind, ResourceLimits};
use rocx_store::WarningCollector;

use super::extract_inline_image;
use crate::CancellationToken;

fn minimal_std_wmf() -> Vec<u8> {
    let mut out = Vec::with_capacity(24);
    out.extend_from_slice(&1u16.to_le_bytes()); // memory metafile
    out.extend_from_slice(&9u16.to_le_bytes()); // header size in words
    out.extend_from_slice(&0x0300u16.to_le_bytes());
    out.extend_from_slice(&12u32.to_le_bytes()); // total words (24 bytes)
    out.extend_from_slice(&0u16.to_le_bytes()); // num objects
    out.extend_from_slice(&3u32.to_le_bytes()); // max record words
    out.extend_from_slice(&0u16.to_le_bytes()); // num params
    // META_EOF
    out.extend_from_slice(&3u32.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out
}

fn minimal_emf() -> Vec<u8> {
    let mut out = vec![0u8; 108];
    out[0..4].copy_from_slice(&1u32.to_le_bytes()); // EMR_HEADER
    out[4..8].copy_from_slice(&88u32.to_le_bytes());
    out[8..12].copy_from_slice(&0i32.to_le_bytes());
    out[12..16].copy_from_slice(&0i32.to_le_bytes());
    out[16..20].copy_from_slice(&100i32.to_le_bytes());
    out[20..24].copy_from_slice(&50i32.to_le_bytes());
    out[24..28].copy_from_slice(&0i32.to_le_bytes());
    out[28..32].copy_from_slice(&0i32.to_le_bytes());
    out[32..36].copy_from_slice(&2540i32.to_le_bytes());
    out[36..40].copy_from_slice(&1270i32.to_le_bytes());
    out[40..44].copy_from_slice(&0x464D_4520u32.to_le_bytes());
    out[44..48].copy_from_slice(&0x0001_0000u32.to_le_bytes());
    out[48..52].copy_from_slice(&108u32.to_le_bytes());
    out[52..56].copy_from_slice(&2u32.to_le_bytes());
    out[56..58].copy_from_slice(&1u16.to_le_bytes());
    // EMR_EOF (type 14, size 20)
    out[88..92].copy_from_slice(&14u32.to_le_bytes());
    out[92..96].copy_from_slice(&20u32.to_le_bytes());
    out[96..100].copy_from_slice(&0u32.to_le_bytes());
    out[100..104].copy_from_slice(&16u32.to_le_bytes());
    out[104..108].copy_from_slice(&20u32.to_le_bytes());
    out
}

fn zlib_compress(data: &[u8]) -> Vec<u8> {
    let mut enc = ZlibEncoder::new(Vec::new(), Compression::default());
    enc.write_all(data).unwrap();
    enc.finish().unwrap()
}

fn build_odraw_metafile_blip(
    rec_type: u16,
    inst: u16,
    cb_declared: u32,
    bounds: (i32, i32, i32, i32),
    pt_w: i32,
    compression: u8,
    raw_payload: &[u8],
) -> Vec<u8> {
    let has_uid2 = (rec_type == 0xF01A && inst == 0x03D5) || (rec_type == 0xF01B && inst == 0x0217);
    let mut body = vec![0xAAu8; if has_uid2 { 32 } else { 16 }];
    body.extend_from_slice(&cb_declared.to_le_bytes());
    body.extend_from_slice(&bounds.0.to_le_bytes());
    body.extend_from_slice(&bounds.1.to_le_bytes());
    body.extend_from_slice(&bounds.2.to_le_bytes());
    body.extend_from_slice(&bounds.3.to_le_bytes());
    body.extend_from_slice(&pt_w.to_le_bytes());
    body.extend_from_slice(&914_400i32.to_le_bytes());
    body.extend_from_slice(&u32::try_from(raw_payload.len()).unwrap().to_le_bytes());
    body.push(compression);
    body.push(254); // filter = NONE
    body.extend_from_slice(raw_payload);

    let mut rec = Vec::with_capacity(8 + body.len());
    let ver_inst = inst << 4;
    rec.extend_from_slice(&ver_inst.to_le_bytes());
    rec.extend_from_slice(&rec_type.to_le_bytes());
    rec.extend_from_slice(&u32::try_from(body.len()).unwrap().to_le_bytes());
    rec.extend_from_slice(&body);
    rec
}

fn wrap_fbse(blip_record: &[u8]) -> Vec<u8> {
    let mut body = vec![0u8; 36];
    body[0] = 3; // WMF
    body[33] = 0; // cbName
    body.extend_from_slice(blip_record);
    let mut rec = Vec::with_capacity(8 + body.len());
    let ver_inst = (3u16 << 4) | 2;
    rec.extend_from_slice(&ver_inst.to_le_bytes());
    rec.extend_from_slice(&0xF007u16.to_le_bytes());
    rec.extend_from_slice(&u32::try_from(body.len()).unwrap().to_le_bytes());
    rec.extend_from_slice(&body);
    rec
}

fn wrap_picf(mm: u16, dxa: u16, dya: u16, crop: (i16, i16, i16, i16), payload: &[u8]) -> Vec<u8> {
    let lcb = 68usize + payload.len();
    let mut picf = vec![0u8; lcb];
    picf[0..4].copy_from_slice(&u32::try_from(lcb).unwrap().to_le_bytes());
    picf[4..6].copy_from_slice(&68u16.to_le_bytes());
    picf[6..8].copy_from_slice(&mm.to_le_bytes());
    picf[28..30].copy_from_slice(&dxa.to_le_bytes());
    picf[30..32].copy_from_slice(&dya.to_le_bytes());
    picf[32..34].copy_from_slice(&1000u16.to_le_bytes());
    picf[34..36].copy_from_slice(&1000u16.to_le_bytes());
    picf[36..38].copy_from_slice(&crop.0.to_le_bytes());
    picf[38..40].copy_from_slice(&crop.1.to_le_bytes());
    picf[40..42].copy_from_slice(&crop.2.to_le_bytes());
    picf[42..44].copy_from_slice(&crop.3.to_le_bytes());
    picf[68..].copy_from_slice(payload);
    picf
}

#[test]
fn extracts_compressed_wmf_from_fbse_and_wraps_placeable_header() {
    let raw_wmf = minimal_std_wmf();
    let compressed = zlib_compress(&raw_wmf);
    let blip = build_odraw_metafile_blip(
        0xF01B,
        0x0216,
        u32::try_from(raw_wmf.len()).unwrap(),
        (0, 0, 592, 24),
        5_638_680,
        0x00,
        &compressed,
    );
    let picf = wrap_picf(100, 8880, 360, (0, 0, 0, 0), &wrap_fbse(&blip));
    let mut warnings = WarningCollector::new(16);
    let img = extract_inline_image(
        &picf,
        0,
        &ResourceLimits::default(),
        0,
        &CancellationToken::new(),
        &mut warnings,
    )
    .unwrap()
    .expect("WMF extracted");

    assert_eq!(img.ext, "wmf");
    assert_eq!(img.mime, "image/x-wmf");
    assert!(img.bytes.starts_with(&0x9AC6_CDD7u32.to_le_bytes()));
    assert_eq!(img.width_emu, 8880 * 635);
    assert_eq!(img.height_emu, 360 * 635);
    assert!(warnings.is_empty());
}

#[test]
fn extracts_uncompressed_wmf_with_uid2_and_applies_picf_crop() {
    let raw_wmf = minimal_std_wmf();
    let blip = build_odraw_metafile_blip(
        0xF01B,
        0x0217,
        u32::try_from(raw_wmf.len()).unwrap(),
        (0, 0, 200, 100),
        914_400,
        0xFE,
        &raw_wmf,
    );
    let picf = wrap_picf(100, 2000, 1000, (100, 50, 200, 150), &blip);
    let mut warnings = WarningCollector::new(16);
    let img = extract_inline_image(
        &picf,
        0,
        &ResourceLimits::default(),
        0,
        &CancellationToken::new(),
        &mut warnings,
    )
    .unwrap()
    .expect("uncompressed WMF with uid2 extracted");

    assert_eq!(img.ext, "wmf");
    assert_eq!(img.width_emu, 1700 * 635);
    assert_eq!(img.height_emu, 800 * 635);
}

#[test]
fn extracts_compressed_emf_variants_and_prefixed_mm_shapefile() {
    let raw_emf = minimal_emf();
    let compressed = zlib_compress(&raw_emf);
    for inst in [0x03D4u16, 0x03D5u16] {
        let blip = build_odraw_metafile_blip(
            0xF01A,
            inst,
            u32::try_from(raw_emf.len()).unwrap(),
            (0, 0, 100, 50),
            914_400,
            0x00,
            &compressed,
        );
        let fbse = wrap_fbse(&blip);
        let mut payload = vec![4u8, b'a', b'.', b'b', b'm'];
        payload.extend_from_slice(&fbse);
        let picf = wrap_picf(0x0066, 2880, 1440, (0, 0, 0, 0), &payload);
        let mut warnings = WarningCollector::new(16);
        let img = extract_inline_image(
            &picf,
            0,
            &ResourceLimits::default(),
            0,
            &CancellationToken::new(),
            &mut warnings,
        )
        .unwrap()
        .expect("EMF extracted");
        assert_eq!(img.ext, "emf");
        assert_eq!(img.mime, "image/x-emf");
        assert_eq!(img.bytes, raw_emf);
    }
}

#[test]
fn extracts_legacy_raw_wmf_and_rejects_oversized_or_corrupt_metafile() {
    let raw_wmf = minimal_std_wmf();
    let picf_legacy = wrap_picf(8, 1440, 720, (0, 0, 0, 0), &raw_wmf);
    let mut warnings = WarningCollector::new(16);
    let img = extract_inline_image(
        &picf_legacy,
        0,
        &ResourceLimits::default(),
        0,
        &CancellationToken::new(),
        &mut warnings,
    )
    .unwrap()
    .expect("legacy mm=8 WMF extracted");
    assert_eq!(img.ext, "wmf");

    // Declared cb exceeding limit triggers LimitExceeded (zip-bomb guard).
    let blip_bomb = build_odraw_metafile_blip(
        0xF01B,
        0x0216,
        256 * 1024 * 1024,
        (0, 0, 10, 10),
        914_400,
        0x00,
        &zlib_compress(&raw_wmf),
    );
    let picf_bomb = wrap_picf(100, 1000, 1000, (0, 0, 0, 0), &blip_bomb);
    let err = extract_inline_image(
        &picf_bomb,
        0,
        &ResourceLimits::default(),
        0,
        &CancellationToken::new(),
        &mut warnings,
    )
    .unwrap_err();
    assert!(matches!(err, crate::IoError::LimitExceeded(_)));

    // Decompressed bytes exceeding cap even when declared cb <= cap triggers LimitExceeded.
    let limits_small = ResourceLimits {
        max_part_bytes: 128,
        ..ResourceLimits::default()
    };
    let blip_sneaky_bomb = build_odraw_metafile_blip(
        0xF01B,
        0x0216,
        64,
        (0, 0, 10, 10),
        914_400,
        0x00,
        &zlib_compress(&vec![0u8; 512]),
    );
    let picf_sneaky_bomb = wrap_picf(100, 1000, 1000, (0, 0, 0, 0), &blip_sneaky_bomb);
    let err_decomp = extract_inline_image(
        &picf_sneaky_bomb,
        0,
        &limits_small,
        0,
        &CancellationToken::new(),
        &mut warnings,
    )
    .unwrap_err();
    assert!(matches!(err_decomp, crate::IoError::LimitExceeded(_)));

    // Corrupt WMF header triggers UnreadablePart warning and omits the broken picture.
    let mut bad_wmf = raw_wmf;
    bad_wmf[2] = 1; // hdr_words = 1 (invalid) after valid magic wrapper
    let mut bad_placeable = vec![
        0xD7, 0xCD, 0xC6, 0x9A, 0, 0, 0, 0, 0, 0, 10, 0, 10, 0, 96, 0, 0, 0, 0, 0, 0, 0,
    ];
    bad_placeable.extend_from_slice(&bad_wmf);
    let picf_corrupt = wrap_picf(8, 1000, 1000, (0, 0, 0, 0), &bad_placeable);
    let mut cwarn = WarningCollector::new(16);
    assert!(
        extract_inline_image(
            &picf_corrupt,
            0,
            &ResourceLimits::default(),
            0,
            &CancellationToken::new(),
            &mut cwarn,
        )
        .unwrap()
        .is_none()
    );
    assert!(
        cwarn
            .into_warnings()
            .iter()
            .any(|w| w.kind == ImportWarningKind::UnreadablePart)
    );
}

#[test]
fn compacts_large_metafile_to_lossless_png_and_preserves_small_or_raster_inputs() {
    use super::{RasterImageData, compact_large_metafile_with_raster, decode_raster_image};

    let raster = RasterImageData {
        id: 1,
        width_px: 32,
        height_px: 32,
        rgba8: vec![255u8; 32 * 32 * 4].into(),
    };
    let big_emf = vec![0u8; 4096];

    // Above threshold: metafile is re-encoded to a much smaller valid lossless PNG.
    let (ext, mime, bytes) = compact_large_metafile_with_raster(
        ("emf", "image/x-emf", big_emf.clone()),
        "metafile",
        &raster,
        1024,
    );
    assert_eq!(ext, "png");
    assert_eq!(mime, "image/png");
    assert!(bytes.starts_with(b"\x89PNG\r\n\x1A\n"));
    assert!(bytes.len() < big_emf.len());
    let decoded = decode_raster_image(&bytes).expect("re-encoded PNG must decode");
    assert_eq!(decoded.width_px, 32);
    assert_eq!(decoded.height_px, 32);
    assert_eq!(decoded.rgba8, raster.rgba8);

    // At or below threshold: small vector metafile stays native EMF.
    let (ext_small, mime_small, bytes_small) = compact_large_metafile_with_raster(
        ("emf", "image/x-emf", big_emf.clone()),
        "metafile",
        &raster,
        4096,
    );
    assert_eq!(ext_small, "emf");
    assert_eq!(mime_small, "image/x-emf");
    assert_eq!(bytes_small.len(), big_emf.len());

    // Non-metafile raster stays untouched regardless of size.
    let (ext_jpg, mime_jpg, bytes_jpg) = compact_large_metafile_with_raster(
        ("jpg", "image/jpeg", big_emf.clone()),
        "raster",
        &raster,
        1024,
    );
    assert_eq!(ext_jpg, "jpg");
    assert_eq!(mime_jpg, "image/jpeg");
    assert_eq!(bytes_jpg.len(), big_emf.len());
}

#[test]
fn wmf_placeable_header_handles_extreme_i32_bounds_without_overflow() {
    let raw_wmf = minimal_std_wmf();
    let blip = build_odraw_metafile_blip(
        0xF01B,
        0x0216,
        u32::try_from(raw_wmf.len()).unwrap(),
        (i32::MIN, i32::MIN, i32::MAX, i32::MAX),
        914_400,
        0xFE,
        &raw_wmf,
    );
    let picf = wrap_picf(100, 1440, 720, (0, 0, 0, 0), &blip);
    let mut warnings = WarningCollector::new(16);
    let img = extract_inline_image(
        &picf,
        0,
        &ResourceLimits::default(),
        0,
        &CancellationToken::new(),
        &mut warnings,
    )
    .expect("extreme bounds must not error")
    .expect("WMF extracted");
    assert_eq!(img.ext, "wmf");
    assert!(img.bytes.starts_with(&0x9AC6_CDD7u32.to_le_bytes()));
    let inch = u16::from_le_bytes([img.bytes[14], img.bytes[15]]);
    assert_eq!(inch, u16::MAX);
}
