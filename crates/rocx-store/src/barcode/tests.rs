use std::collections::BTreeSet;

use rocx_contracts::{BarcodeSymbology, QrErrorCorrection};

use super::{
    BarcodeSpec, CODE39_MAX_CHARS, CODE128_MAX_CHARS, CODE128_PATTERNS, QR_EC_SPECS,
    ST_POSITIVE_COORDINATE_MAX, bch_18_6_version, code39_pattern_mask, encode_qr_matrix,
    normalize_hex_rgb, render_barcode_svg, verify_gf256_rs_syndrome,
};

#[test]
fn qr_tables_version_bits_and_capacity_bounds_match_iso_18004() {
    const EXPECTED_TOTAL_CW: [usize; 10] = [26, 44, 70, 100, 134, 172, 196, 242, 292, 346];
    for (v_idx, row) in QR_EC_SPECS.iter().enumerate() {
        let expected = EXPECTED_TOTAL_CW[v_idx];
        for entry in row {
            assert_eq!(entry.version as usize, v_idx + 1);
            let data_cw = entry.total_data_cw();
            let blocks = entry.g1_blocks + entry.g2_blocks;
            assert_eq!(data_cw + blocks * entry.ec_cw_per_block, expected);
        }
    }

    // Version 7 BCH(18, 6) == 0x07C94; verify Version 7..=10 matrix encodes & decodes cleanly.
    assert_eq!(bch_18_6_version(7), 0x07C94);
    let payload_v7 = vec![b'A'; 150]; // Exceeds V6-L (134), fits V7-L (154)
    let qr7 = encode_qr_matrix(&payload_v7, QrErrorCorrection::L).expect("QR V7-L");
    assert_eq!(qr7.version, 7);
    assert_eq!(qr7.size, 45);
    // Check LSB bit 0 of 0x07C94 (0) and bit 2 (1) in both 6x3 and 3x6 version info blocks.
    assert!(!qr7.module(qr7.size - 11, 0));
    assert!(!qr7.module(0, qr7.size - 11));
    assert!(qr7.module(qr7.size - 9, 0));
    assert!(qr7.module(0, qr7.size - 9));

    // 256 UTF-8 bytes fits Version 10-L (271 capacity), rejects 257 bytes and rejects 10-H.
    let payload_256 = "B".repeat(256);
    let qr10 = encode_qr_matrix(payload_256.as_bytes(), QrErrorCorrection::L).expect("QR V10-L");
    assert_eq!(qr10.version, 10);
    assert_eq!(qr10.size, 57);
    assert!(encode_qr_matrix(payload_256.as_bytes(), QrErrorCorrection::H).is_err());
    assert!(encode_qr_matrix(&[b'X'; 257], QrErrorCorrection::L).is_err());
    assert!(encode_qr_matrix(b"", QrErrorCorrection::M).is_err());

    // RS syndrome fails when corrupted by 1 bit.
    let qr1 = encode_qr_matrix(b"HELLO", QrErrorCorrection::M).unwrap();
    let mut cw = qr1.decode_unmasked_codewords();
    assert!(verify_gf256_rs_syndrome(&cw, 10));
    cw[0] ^= 0x01;
    assert!(!verify_gf256_rs_syndrome(&cw, 10));
}

#[test]
fn code128_and_code39_tables_satisfy_mathematical_invariants_and_bounds() {
    // Code 128 patterns 0..=105: all distinct, 6 runs in 1..=4, sum 11, even bar sum.
    let mut seen_128 = BTreeSet::new();
    for pat in &CODE128_PATTERNS {
        assert!(seen_128.insert(*pat), "duplicate Code 128 pattern {pat:?}");
        assert!(pat.iter().all(|&w| (1..=4).contains(&w)));
        assert_eq!(pat.iter().map(|&w| usize::from(w)).sum::<usize>(), 11);
        let bar_sum = usize::from(pat[0]) + usize::from(pat[2]) + usize::from(pat[4]);
        assert_eq!(bar_sum % 2, 0);
    }
    assert_eq!(seen_128.len(), 106);

    // Code 39 patterns: all 44 chars distinct, 9 bits with exactly 3 wide bits.
    let valid_39 = b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZ-. $/+%*";
    let mut seen_39 = BTreeSet::new();
    for &ch in valid_39 {
        let mask = code39_pattern_mask(ch).expect("valid Code 39 char");
        assert_eq!(mask.count_ones(), 3, "char `{}`", char::from(ch));
        assert!(seen_39.insert(mask));
    }
    assert_eq!(seen_39.len(), 44);

    // Bounds checks.
    let base = BarcodeSpec::default();
    assert!(
        BarcodeSpec {
            symbology: BarcodeSymbology::Code128,
            payload: "A".repeat(CODE128_MAX_CHARS),
            ..base.clone()
        }
        .validate()
        .is_ok()
    );
    assert!(
        BarcodeSpec {
            symbology: BarcodeSymbology::Code128,
            payload: "A".repeat(CODE128_MAX_CHARS + 1),
            ..base.clone()
        }
        .validate()
        .is_err()
    );
    assert!(
        BarcodeSpec {
            symbology: BarcodeSymbology::Code39,
            payload: "Z".repeat(CODE39_MAX_CHARS),
            ..base.clone()
        }
        .validate()
        .is_ok()
    );
    assert!(
        BarcodeSpec {
            symbology: BarcodeSymbology::Code39,
            payload: "Z".repeat(CODE39_MAX_CHARS + 1),
            ..base.clone()
        }
        .validate()
        .is_err()
    );

    // Hex, XML, EMU, and EAN-13 length validation.
    assert_eq!(normalize_hex_rgb(" #1a2b3c ").unwrap(), "1A2B3C");
    assert!(normalize_hex_rgb("12345").is_err());
    assert!(
        BarcodeSpec {
            width_emu: 0,
            ..base.clone()
        }
        .validate()
        .is_err()
    );
    assert!(
        BarcodeSpec {
            height_emu: ST_POSITIVE_COORDINATE_MAX + 1,
            ..base.clone()
        }
        .validate()
        .is_err()
    );
    assert!(
        BarcodeSpec {
            payload: "bad\x00xml".to_owned(),
            ..base.clone()
        }
        .validate()
        .is_err()
    );
    assert!(
        BarcodeSpec {
            symbology: BarcodeSymbology::Ean13,
            payload: "12345678901".to_owned(),
            ..base.clone()
        }
        .validate()
        .is_err()
    );

    // SVG output with leading '#' normalizes cleanly.
    let svg = render_barcode_svg(&BarcodeSpec {
        fg_hex: "#aabbcc".to_owned(),
        bg_hex: Some("#112233".to_owned()),
        ..base
    })
    .expect("render with # hex");
    assert!(svg.contains(r##"fill="#AABBCC""##));
    assert!(svg.contains(r##"fill="#112233""##));
}

#[test]
fn encode_barcode_vector_geometry_covers_qr_and_1d_variants() {
    use super::encode_barcode_vector_geometry;

    let base = BarcodeSpec::default();
    let qr = encode_barcode_vector_geometry(&base).expect("qr vector geometry");
    assert!((qr.width_pt - 144.0).abs() < 0.01);
    assert!((qr.height_pt - 144.0).abs() < 0.01);
    assert!(!qr.rects.is_empty());
    assert!(!qr.label_rects.is_empty());

    let qr_no_label = encode_barcode_vector_geometry(&BarcodeSpec {
        show_human_text: false,
        ..base.clone()
    })
    .expect("qr without label");
    assert!(qr_no_label.label_rects.is_empty());

    let code128 = encode_barcode_vector_geometry(&BarcodeSpec {
        symbology: BarcodeSymbology::Code128,
        payload: "ABC-1234".to_owned(),
        fg_hex: "#123456".to_owned(),
        bg_hex: None,
        show_human_text: true,
        width_emu: 1_828_800,
        height_emu: 914_400,
        ..base.clone()
    })
    .expect("code128 geometry");
    assert_eq!(code128.fg_hex, "123456");
    assert_eq!(code128.bg_hex, None);
    assert!((code128.width_pt - 144.0).abs() < 0.01);
    assert!(!code128.rects.is_empty());
    assert!(!code128.label_rects.is_empty());

    let code39_no_label = encode_barcode_vector_geometry(&BarcodeSpec {
        symbology: BarcodeSymbology::Code39,
        payload: "ROC X".to_owned(),
        show_human_text: false,
        ..base.clone()
    })
    .expect("code39 geometry");
    assert!(!code39_no_label.rects.is_empty());
    assert!(code39_no_label.label_rects.is_empty());

    let ean13 = encode_barcode_vector_geometry(&BarcodeSpec {
        symbology: BarcodeSymbology::Ean13,
        payload: "4006381333931".to_owned(),
        show_human_text: true,
        ..base
    })
    .expect("ean13 geometry");
    assert!(!ean13.rects.is_empty());
    assert!(!ean13.label_rects.is_empty());
}
