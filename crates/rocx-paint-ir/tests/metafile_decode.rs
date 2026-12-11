use rocx_paint_ir::{PaintError, decode_raster_image};

fn build_placeable_wmf(
    left: i16,
    top: i16,
    right: i16,
    bottom: i16,
    inch: u16,
    records: &[(u16, Vec<u16>)],
) -> Vec<u8> {
    let mut out = Vec::new();
    // Aldus Placeable Metafile Header (22 bytes)
    out.extend_from_slice(&0x9AC6_CDD7_u32.to_le_bytes());
    out.extend_from_slice(&0_u16.to_le_bytes()); // hmf handle
    out.extend_from_slice(&left.to_le_bytes());
    out.extend_from_slice(&top.to_le_bytes());
    out.extend_from_slice(&right.to_le_bytes());
    out.extend_from_slice(&bottom.to_le_bytes());
    out.extend_from_slice(&inch.to_le_bytes());
    out.extend_from_slice(&0_u32.to_le_bytes()); // reserved
    let mut checksum = 0_u16;
    for chunk in out.as_chunks::<2>().0 {
        checksum ^= u16::from_le_bytes(*chunk);
    }
    out.extend_from_slice(&checksum.to_le_bytes());

    let mut body = build_standard_wmf_body(records);
    out.append(&mut body);
    out
}

fn build_standard_wmf_body(records: &[(u16, Vec<u16>)]) -> Vec<u8> {
    let mut rec_bytes = Vec::new();
    let mut max_record_words = 3_u32;
    for (func, params) in records {
        let words = 3_u32 + params.len() as u32;
        max_record_words = max_record_words.max(words);
        rec_bytes.extend_from_slice(&words.to_le_bytes());
        rec_bytes.extend_from_slice(&func.to_le_bytes());
        for p in params {
            rec_bytes.extend_from_slice(&p.to_le_bytes());
        }
    }
    // META_EOF
    rec_bytes.extend_from_slice(&3_u32.to_le_bytes());
    rec_bytes.extend_from_slice(&0x0000_u16.to_le_bytes());

    let total_words = 9_u32 + (rec_bytes.len() as u32) / 2;
    let mut out = Vec::with_capacity(18 + rec_bytes.len());
    out.extend_from_slice(&1_u16.to_le_bytes()); // Type: MEMORYMETAFILE
    out.extend_from_slice(&9_u16.to_le_bytes()); // HeaderSize in 16-bit words
    out.extend_from_slice(&0x0300_u16.to_le_bytes()); // Version 3.0
    out.extend_from_slice(&total_words.to_le_bytes());
    out.extend_from_slice(&16_u16.to_le_bytes()); // NumObjects
    out.extend_from_slice(&max_record_words.to_le_bytes());
    out.extend_from_slice(&0_u16.to_le_bytes()); // NumMembers
    out.extend_from_slice(&rec_bytes);
    out
}

fn build_emf(bounds: [i32; 4], frame_mm100: [i32; 4], records: &[(u32, Vec<u8>)]) -> Vec<u8> {
    let mut body = Vec::new();
    let mut num_records = 2_u32; // HEADER + EOF
    for (rec_type, payload) in records {
        num_records += 1;
        let padded_len = (payload.len() + 3) & !3;
        let size = 8 + padded_len as u32;
        body.extend_from_slice(&rec_type.to_le_bytes());
        body.extend_from_slice(&size.to_le_bytes());
        body.extend_from_slice(payload);
        body.resize(body.len() + (padded_len - payload.len()), 0);
    }
    // EMR_EOF (type 14, size 20)
    body.extend_from_slice(&14_u32.to_le_bytes());
    body.extend_from_slice(&20_u32.to_le_bytes());
    body.extend_from_slice(&0_u32.to_le_bytes()); // nPalEntries
    body.extend_from_slice(&16_u32.to_le_bytes()); // offPalEntries
    body.extend_from_slice(&20_u32.to_le_bytes()); // nSizeLast

    let hdr_size = 88_u32;
    let total_bytes = hdr_size + body.len() as u32;
    let mut out = vec![0_u8; hdr_size as usize];
    out[0..4].copy_from_slice(&1_u32.to_le_bytes()); // EMR_HEADER
    out[4..8].copy_from_slice(&hdr_size.to_le_bytes());
    for (i, v) in bounds.iter().enumerate() {
        out[8 + i * 4..12 + i * 4].copy_from_slice(&v.to_le_bytes());
    }
    for (i, v) in frame_mm100.iter().enumerate() {
        out[24 + i * 4..28 + i * 4].copy_from_slice(&v.to_le_bytes());
    }
    out[40..44].copy_from_slice(&0x464D_4520_u32.to_le_bytes()); // " EMF"
    out[44..48].copy_from_slice(&0x0001_0000_u32.to_le_bytes()); // Version 1.0
    out[48..52].copy_from_slice(&total_bytes.to_le_bytes());
    out[52..56].copy_from_slice(&num_records.to_le_bytes());
    out[56..58].copy_from_slice(&16_u16.to_le_bytes()); // Handles
    out.extend_from_slice(&body);
    out
}

fn pixel_at(rgba: &[u8], w: u32, x: u32, y: u32) -> [u8; 4] {
    let idx = ((y * w + x) * 4) as usize;
    [rgba[idx], rgba[idx + 1], rgba[idx + 2], rgba[idx + 3]]
}

#[test]
fn placeable_wmf_renders_shapes_and_strokes() {
    // 100x100 window mapped to 96 dpi (100 logical units at 96 units/inch -> 100x100 px)
    let records = vec![
        // META_SETWINDOWORG (0x020B): y=0, x=0
        (0x020B, vec![0, 0]),
        // META_SETWINDOWEXT (0x020C): cy=100, cx=100
        (0x020C, vec![100, 100]),
        // Object 0: META_CREATEBRUSHINDIRECT (0x02FC): BS_SOLID(0), RGB(255,0,0) -> RG, B0, hatch
        (0x02FC, vec![0, 0x00FF, 0x0000, 0]),
        // Object 1: META_CREATEPENINDIRECT (0x02FA): PS_SOLID(0), widthX=2, widthY=0, RGB(0,0,255)
        (0x02FA, vec![0, 2, 0, 0x0000, 0x00FF]),
        // META_SELECTOBJECT (0x012D) brush=0, pen=1
        (0x012D, vec![0]),
        (0x012D, vec![1]),
        // META_RECTANGLE (0x041B): bottom, right, top, left
        (0x041B, vec![45, 45, 5, 5]),
        // Object 2: green solid brush
        (0x02FC, vec![0, 0xFF00, 0x0000, 0]),
        (0x012D, vec![2]),
        // META_ELLIPSE (0x0418): bottom=95, right=95, top=55, left=55
        (0x0418, vec![95, 95, 55, 55]),
        // META_POLYGON (0x0324): count=3, (x,y) pairs
        (0x0324, vec![3, 10, 80, 40, 80, 25, 60]),
        // META_MOVETO (0x0214): y, x -> META_LINETO (0x0213): y, x
        (0x0214, vec![10, 60]),
        (0x0213, vec![40, 90]),
    ];

    let bytes = build_placeable_wmf(0, 0, 100, 100, 96, &records);
    let img = decode_raster_image(&bytes).expect("placeable WMF should decode");
    assert_eq!((img.width_px, img.height_px), (100, 100));
    // Inside red rectangle (25, 25)
    assert_eq!(pixel_at(&img.rgba8, img.width_px, 25, 25), [255, 0, 0, 255]);
    // Inside green ellipse center (75, 75)
    assert_eq!(pixel_at(&img.rgba8, img.width_px, 75, 75), [0, 255, 0, 255]);
    // Blue diagonal line midpoint (75, 25)
    let line_px = pixel_at(&img.rgba8, img.width_px, 75, 25);
    assert!(line_px[2] > 200 && line_px[3] == 255, "expected blue line, got {line_px:?}");
}

#[test]
fn standard_non_placeable_wmf_decodes_cleanly() {
    let records = vec![
        (0x020B, vec![0, 0]),
        (0x020C, vec![80, 80]),
        (0x02FC, vec![0, 0x0010, 0x0080, 0]), // dark blue fill
        (0x012D, vec![0]),
        (0x041B, vec![70, 70, 10, 10]),
    ];
    let bytes = build_standard_wmf_body(&records);
    let img = decode_raster_image(&bytes).expect("standard WMF should decode");
    assert!(img.width_px > 0 && img.height_px > 0);
    assert!(img.rgba8.as_chunks::<4>().0.iter().any(|p| p[2] == 0x80 && p[3] == 255));
}

#[test]
fn emf_records_and_stretch_dibits_decode_expected_pixels() {
    let mut records = Vec::new();
    // EMR_SETWINDOWORGEX (9): 0, 0
    records.push((9, [0_i32, 0].iter().flat_map(|v| v.to_le_bytes()).collect()));
    // EMR_SETWINDOWEXTEX (11): 120, 120
    records.push((11, [120_i32, 120].iter().flat_map(|v| v.to_le_bytes()).collect()));
    // EMR_CREATEBRUSHINDIRECT (39): ihBrush=1, lbStyle=0(solid), ColorRef=0x0022AAFF (R=FF,G=AA,B=22), hatch=0
    let mut brush_payload = Vec::new();
    brush_payload.extend_from_slice(&1_u32.to_le_bytes());
    brush_payload.extend_from_slice(&0_u32.to_le_bytes());
    brush_payload.extend_from_slice(&0x0022_AAFF_u32.to_le_bytes());
    brush_payload.extend_from_slice(&0_u32.to_le_bytes());
    records.push((39, brush_payload));
    // EMR_CREATEPEN (38): ihPen=2, style=0, widthX=2, widthY=0, color=0x00000000
    let mut pen_payload = Vec::new();
    pen_payload.extend_from_slice(&2_u32.to_le_bytes());
    pen_payload.extend_from_slice(&0_u32.to_le_bytes());
    pen_payload.extend_from_slice(&2_u32.to_le_bytes());
    pen_payload.extend_from_slice(&0_u32.to_le_bytes());
    pen_payload.extend_from_slice(&0_u32.to_le_bytes());
    records.push((38, pen_payload));
    // EMR_SELECTOBJECT (37): handle 1, handle 2
    records.push((37, 1_u32.to_le_bytes().to_vec()));
    records.push((37, 2_u32.to_le_bytes().to_vec()));
    // EMR_RECTANGLE (43): rectl (left=10, top=10, right=50, bottom=50)
    records.push((43, [10_i32, 10, 50, 50].iter().flat_map(|v| v.to_le_bytes()).collect()));
    // EMR_ELLIPSE (42): rectl (left=60, top=10, right=110, bottom=50)
    records.push((42, [60_i32, 10, 110, 50].iter().flat_map(|v| v.to_le_bytes()).collect()));
    // EMR_MOVETOEX (27): (10, 90) + EMR_LINETO (54): (110, 90)
    records.push((27, [10_i32, 90].iter().flat_map(|v| v.to_le_bytes()).collect()));
    records.push((54, [110_i32, 90].iter().flat_map(|v| v.to_le_bytes()).collect()));
    // EMR_POLYGON16 (86): bounds(16) + count(4) + 3 * (i16, i16)
    let mut poly16 = Vec::new();
    for v in [10_i32, 60, 50, 85] {
        poly16.extend_from_slice(&v.to_le_bytes());
    }
    poly16.extend_from_slice(&3_u32.to_le_bytes());
    for pt in [10_i16, 85, 50, 85, 30, 60] {
        poly16.extend_from_slice(&pt.to_le_bytes());
    }
    records.push((86, poly16));

    // EMR_STRETCHDIBITS (81): 2x2 24-bit DIB blitted at (70, 65, 20x20)
    // Header inside record:
    // rclBounds(16), xDest(4), yDest(4), xSrc(4), ySrc(4), cxSrc(4), cySrc(4),
    // offBmiSrc(4), cbBmiSrc(4), offBitsSrc(4), cbBitsSrc(4), iUsageSrc(4), dwRop(4), cxDest(4), cyDest(4)
    let mut dib = Vec::new();
    for v in [70_i32, 65, 90, 85] {
        dib.extend_from_slice(&v.to_le_bytes());
    }
    dib.extend_from_slice(&70_i32.to_le_bytes()); // xDest
    dib.extend_from_slice(&65_i32.to_le_bytes()); // yDest
    dib.extend_from_slice(&0_i32.to_le_bytes()); // xSrc
    dib.extend_from_slice(&0_i32.to_le_bytes()); // ySrc
    dib.extend_from_slice(&2_i32.to_le_bytes()); // cxSrc
    dib.extend_from_slice(&2_i32.to_le_bytes()); // cySrc
    let off_bmi = 80_u32;
    let cb_bmi = 40_u32;
    let off_bits = off_bmi + cb_bmi;
    let cb_bits = 16_u32; // 2 rows * 8 bytes padded stride (2*3=6 -> 8)
    dib.extend_from_slice(&off_bmi.to_le_bytes());
    dib.extend_from_slice(&cb_bmi.to_le_bytes());
    dib.extend_from_slice(&off_bits.to_le_bytes());
    dib.extend_from_slice(&cb_bits.to_le_bytes());
    dib.extend_from_slice(&0_u32.to_le_bytes()); // DIB_RGB_COLORS
    dib.extend_from_slice(&0x00CC_0020_u32.to_le_bytes()); // SRCCOPY
    dib.extend_from_slice(&20_i32.to_le_bytes()); // cxDest
    dib.extend_from_slice(&20_i32.to_le_bytes()); // cyDest
    // BITMAPINFOHEADER (40 bytes)
    dib.extend_from_slice(&40_u32.to_le_bytes());
    dib.extend_from_slice(&2_i32.to_le_bytes()); // width
    dib.extend_from_slice(&(-2_i32).to_le_bytes()); // top-down height
    dib.extend_from_slice(&1_u16.to_le_bytes()); // planes
    dib.extend_from_slice(&24_u16.to_le_bytes()); // bpp
    dib.resize(dib.len() + 24, 0);
    // Row 0: pure cyan (B=255, G=255, R=0), pad 2
    dib.extend_from_slice(&[255, 255, 0, 255, 255, 0, 0, 0]);
    // Row 1: pure cyan
    dib.extend_from_slice(&[255, 255, 0, 255, 255, 0, 0, 0]);
    records.push((81, dib));

    // frame_mm100 = 3175 => 3175 / 2540 * 96 = 120px
    let bytes = build_emf([0, 0, 120, 120], [0, 0, 3175, 3175], &records);
    let img = decode_raster_image(&bytes).expect("EMF should decode");
    assert_eq!((img.width_px, img.height_px), (120, 120));
    assert_eq!(pixel_at(&img.rgba8, img.width_px, 30, 30), [255, 170, 34, 255]);
    assert_eq!(pixel_at(&img.rgba8, img.width_px, 85, 30), [255, 170, 34, 255]);
    assert_eq!(pixel_at(&img.rgba8, img.width_px, 80, 75), [0, 255, 255, 255]);
}

#[test]
fn wmf_stretch_dib_and_32bit_dib_decode_and_malformed_metafiles_fail_cleanly() {
    // META_STRETCHDIB (0x0F43): rop(4), usage(2), srcH(2), srcW(2), ySrc(2), xSrc(2), destH(2), destW(2), yDst(2), xDst(2) + BMI(40) + pixels
    let mut dib_params = Vec::new();
    let mut push_u32_words = |v: u32| {
        dib_params.push((v & 0xFFFF) as u16);
        dib_params.push((v >> 16) as u16);
    };
    push_u32_words(0x00CC_0020); // SRCCOPY
    dib_params.push(0); // DIB_RGB_COLORS
    dib_params.push(1); // srcH
    dib_params.push(1); // srcW
    dib_params.push(0); // ySrc
    dib_params.push(0); // xSrc
    dib_params.push(40); // destH
    dib_params.push(40); // destW
    dib_params.push(10); // yDst
    dib_params.push(10); // xDst
    // BITMAPINFOHEADER (32-bit BGRA, 1x1)
    let mut bmi = [0_u8; 44];
    bmi[0..4].copy_from_slice(&40_u32.to_le_bytes());
    bmi[4..8].copy_from_slice(&1_i32.to_le_bytes());
    bmi[8..12].copy_from_slice(&1_i32.to_le_bytes());
    bmi[12..14].copy_from_slice(&1_u16.to_le_bytes());
    bmi[14..16].copy_from_slice(&32_u16.to_le_bytes());
    bmi[40..44].copy_from_slice(&[0x11, 0x88, 0xEE, 0xFF]); // B=11, G=88, R=EE
    for ch in bmi.as_chunks::<2>().0 {
        dib_params.push(u16::from_le_bytes(*ch));
    }

    let bytes = build_placeable_wmf(
        0,
        0,
        60,
        60,
        96,
        &[
            (0x020B, vec![0, 0]),
            (0x020C, vec![60, 60]),
            (0x0F43, dib_params),
        ],
    );
    let img = decode_raster_image(&bytes).expect("WMF StretchDIB should decode");
    assert_eq!(pixel_at(&img.rgba8, img.width_px, 25, 25), [0xEE, 0x88, 0x11, 255]);

    // Truncated placeable WMF & corrupt EMF must error gracefully without panicking.
    let err_wmf = decode_raster_image(&bytes[..24]);
    assert!(matches!(err_wmf, Err(PaintError::InvalidRasterImage(_))));

    let bad_emf = vec![1, 0, 0, 0, 88, 0, 0, 0];
    assert!(decode_raster_image(&bad_emf).is_err());
}
