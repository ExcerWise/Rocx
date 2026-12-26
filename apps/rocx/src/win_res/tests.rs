use super::compile_ico_to_res;

fn le_u16(bytes: &[u8], off: usize) -> u16 {
    u16::from_le_bytes([bytes[off], bytes[off + 1]])
}

fn le_u32(bytes: &[u8], off: usize) -> u32 {
    u32::from_le_bytes([bytes[off], bytes[off + 1], bytes[off + 2], bytes[off + 3]])
}

fn synthetic_png(width: u32, height: u32) -> Vec<u8> {
    let mut out = Vec::with_capacity(45);
    out.extend_from_slice(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]);
    out.extend_from_slice(&13u32.to_be_bytes());
    out.extend_from_slice(b"IHDR");
    out.extend_from_slice(&width.to_be_bytes());
    out.extend_from_slice(&height.to_be_bytes());
    out.extend_from_slice(&[8, 6, 0, 0, 0]);
    out.extend_from_slice(&[0, 0, 0, 0]);
    out.extend_from_slice(&0u32.to_be_bytes());
    out.extend_from_slice(b"IEND");
    out.extend_from_slice(&[0xAE, 0x42, 0x60, 0x82]);
    out
}

fn build_synthetic_ico(entries: &[(u32, Vec<u8>)]) -> Vec<u8> {
    let count = u16::try_from(entries.len()).expect("count fits u16");
    let mut out = Vec::new();
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&count.to_le_bytes());
    let mut offset = 6usize + entries.len() * 16;
    for (size, png) in entries {
        let dim = if *size >= 256 {
            0u8
        } else {
            u8::try_from(*size).expect("size fits u8")
        };
        out.push(dim);
        out.push(dim);
        out.push(0);
        out.push(0);
        out.extend_from_slice(&1u16.to_le_bytes());
        out.extend_from_slice(&32u16.to_le_bytes());
        out.extend_from_slice(&u32::try_from(png.len()).expect("len u32").to_le_bytes());
        out.extend_from_slice(&u32::try_from(offset).expect("off u32").to_le_bytes());
        offset += png.len();
    }
    for (_, png) in entries {
        out.extend_from_slice(png);
    }
    out
}

type ParsedResRecords = (Vec<(u16, Vec<u8>)>, Vec<u8>);

fn parse_res_records(res: &[u8]) -> ParsedResRecords {
    assert!(res.len() > 32);
    assert_eq!(le_u32(res, 0), 0x0000_0000);
    assert_eq!(le_u32(res, 4), 0x0000_0020);
    assert_eq!(le_u16(res, 8), 0xFFFF);
    assert_eq!(le_u16(res, 10), 0x0000);
    assert_eq!(le_u16(res, 12), 0xFFFF);
    assert_eq!(le_u16(res, 14), 0x0000);

    let mut cursor = 32usize;
    let mut icons = Vec::new();
    let mut group_payload = None;
    while cursor < res.len() {
        assert_eq!(cursor % 4, 0, "record header must be 4-byte DWORD aligned");
        let data_size = usize::try_from(le_u32(res, cursor)).expect("u32");
        let header_size = usize::try_from(le_u32(res, cursor + 4)).expect("u32");
        assert_eq!(header_size, 32);
        assert_eq!(le_u16(res, cursor + 8), 0xFFFF);
        let type_id = le_u16(res, cursor + 10);
        assert_eq!(le_u16(res, cursor + 12), 0xFFFF);
        let name_id = le_u16(res, cursor + 14);
        let payload_start = cursor + header_size;
        let payload = &res[payload_start..payload_start + data_size];

        match type_id {
            0x0003 => icons.push((name_id, payload.to_vec())),
            0x000E => {
                assert_eq!(name_id, 1);
                group_payload = Some(payload.to_vec());
            }
            other => panic!("unexpected resource type {other:#x}"),
        }
        let padded = (data_size + 3) & !3;
        cursor = payload_start + padded;
    }
    assert_eq!(cursor, res.len());
    (icons, group_payload.expect("RT_GROUP_ICON ID 1 present"))
}

fn verify_group_icon_dir(grp: &[u8], expected: &[(u8, usize, u16)]) {
    assert_eq!(grp.len(), 6 + expected.len() * 14);
    assert_eq!(le_u16(grp, 0), 0);
    assert_eq!(le_u16(grp, 2), 1);
    assert_eq!(usize::from(le_u16(grp, 4)), expected.len());
    for (idx, (dim, len, id)) in expected.iter().enumerate() {
        let off = 6 + idx * 14;
        assert_eq!(grp[off], *dim);
        assert_eq!(grp[off + 1], *dim);
        assert_eq!(usize::try_from(le_u32(grp, off + 8)).expect("len"), *len);
        assert_eq!(le_u16(grp, off + 12), *id);
    }
}

fn verify_invalid_ico_rejections(valid_ico: &[u8]) {
    assert!(compile_ico_to_res(&[]).is_err());
    assert!(compile_ico_to_res(&valid_ico[..5]).is_err());
    let mut bad_type = valid_ico.to_vec();
    bad_type[2] = 2;
    assert!(compile_ico_to_res(&bad_type).is_err());
    let mut zero_count = valid_ico.to_vec();
    zero_count[4] = 0;
    zero_count[5] = 0;
    assert!(compile_ico_to_res(&zero_count).is_err());
    let mut truncated = valid_ico.to_vec();
    truncated.pop();
    assert!(compile_ico_to_res(&truncated).is_err());
    let mut bad_png = valid_ico.to_vec();
    let last = bad_png.len() - 45;
    bad_png[last] = b'X';
    assert!(compile_ico_to_res(&bad_png).is_err());
}

#[test]
fn compiles_multi_size_ico_into_valid_pe_res_with_group_icon_id_1() {
    let png16 = synthetic_png(16, 16);
    let png32 = synthetic_png(32, 32);
    let png256 = synthetic_png(256, 256);
    let ico = build_synthetic_ico(&[
        (16, png16.clone()),
        (32, png32.clone()),
        (256, png256.clone()),
    ]);

    let res = compile_ico_to_res(&ico).expect("compile synthetic multi-size ico");
    let (icons, grp) = parse_res_records(&res);
    assert_eq!(
        icons,
        vec![(1, png16.clone()), (2, png32.clone()), (3, png256.clone())]
    );
    verify_group_icon_dir(
        &grp,
        &[
            (16, png16.len(), 1),
            (32, png32.len(), 2),
            (0, png256.len(), 3),
        ],
    );
    verify_invalid_ico_rejections(&ico);

    // Count exceeding MAX_ICO_ENTRIES (65), truncated directory table, overlapping offset, and IHDR mismatch.
    let mut too_many = ico.clone();
    too_many[4..6].copy_from_slice(&65u16.to_le_bytes());
    let err = compile_ico_to_res(&too_many).expect_err("65 entries must fail");
    assert!(err.to_string().contains("out of range"));

    let short_dir = vec![0, 0, 1, 0, 2, 0, 16, 16];
    assert!(compile_ico_to_res(&short_dir).is_err());

    let mut overlap = build_synthetic_ico(&[(16, synthetic_png(16, 16))]);
    overlap[6 + 12..6 + 16].copy_from_slice(&6u32.to_le_bytes());
    assert!(compile_ico_to_res(&overlap).is_err());

    let dim_mismatch = build_synthetic_ico(&[(16, synthetic_png(32, 32))]);
    assert!(compile_ico_to_res(&dim_mismatch).is_err());
}
