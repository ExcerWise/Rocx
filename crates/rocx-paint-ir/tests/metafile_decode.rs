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
    assert!(
        line_px[2] > 200 && line_px[3] == 255,
        "expected blue line, got {line_px:?}"
    );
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
    assert!(
        img.rgba8
            .as_chunks::<4>()
            .0
            .iter()
            .any(|p| p[2] == 0x80 && p[3] == 255)
    );
}

#[test]
fn emf_records_and_stretch_dibits_decode_expected_pixels() {
    let mut records = Vec::new();
    // EMR_SETWINDOWORGEX (9): 0, 0
    records.push((9, [0_i32, 0].iter().flat_map(|v| v.to_le_bytes()).collect()));
    // EMR_SETWINDOWEXTEX (11): 120, 120
    records.push((
        11,
        [120_i32, 120]
            .iter()
            .flat_map(|v| v.to_le_bytes())
            .collect(),
    ));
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
    records.push((
        43,
        [10_i32, 10, 50, 50]
            .iter()
            .flat_map(|v| v.to_le_bytes())
            .collect(),
    ));
    // EMR_ELLIPSE (42): rectl (left=60, top=10, right=110, bottom=50)
    records.push((
        42,
        [60_i32, 10, 110, 50]
            .iter()
            .flat_map(|v| v.to_le_bytes())
            .collect(),
    ));
    // EMR_MOVETOEX (27): (10, 90) + EMR_LINETO (54): (110, 90)
    records.push((
        27,
        [10_i32, 90].iter().flat_map(|v| v.to_le_bytes()).collect(),
    ));
    records.push((
        54,
        [110_i32, 90].iter().flat_map(|v| v.to_le_bytes()).collect(),
    ));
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
    assert_eq!(
        pixel_at(&img.rgba8, img.width_px, 30, 30),
        [255, 170, 34, 255]
    );
    assert_eq!(
        pixel_at(&img.rgba8, img.width_px, 85, 30),
        [255, 170, 34, 255]
    );
    assert_eq!(
        pixel_at(&img.rgba8, img.width_px, 80, 75),
        [0, 255, 255, 255]
    );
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
    assert_eq!(
        pixel_at(&img.rgba8, img.width_px, 25, 25),
        [0xEE, 0x88, 0x11, 255]
    );

    // Truncated placeable WMF & corrupt EMF must error gracefully without panicking.
    let err_wmf = decode_raster_image(&bytes[..24]);
    assert!(matches!(err_wmf, Err(PaintError::InvalidRasterImage(_))));

    let bad_emf = vec![1, 0, 0, 0, 88, 0, 0, 0];
    assert!(decode_raster_image(&bad_emf).is_err());
}

fn push_emfplus_rec(out: &mut Vec<u8>, rec_type: u16, flags: u16, payload: &[u8]) {
    let padded = (payload.len() + 3) & !3;
    let size = (12 + padded) as u32;
    out.extend_from_slice(&rec_type.to_le_bytes());
    out.extend_from_slice(&flags.to_le_bytes());
    out.extend_from_slice(&size.to_le_bytes());
    out.extend_from_slice(&(payload.len() as u32).to_le_bytes());
    out.extend_from_slice(payload);
    out.resize(out.len() + (padded - payload.len()), 0);
}

fn make_emf_comment_emfplus(stream: &[u8]) -> (u32, Vec<u8>) {
    let mut payload = Vec::with_capacity(8 + stream.len());
    let data_size = (4 + stream.len()) as u32;
    payload.extend_from_slice(&data_size.to_le_bytes());
    payload.extend_from_slice(&0x2B46_4D45_u32.to_le_bytes()); // "EMF+"
    payload.extend_from_slice(stream);
    (70, payload)
}

fn make_2x2_bgra_dib(pixels: [[u8; 4]; 4]) -> (Vec<u8>, Vec<u8>) {
    let mut bmi = vec![0_u8; 40];
    bmi[0..4].copy_from_slice(&40_u32.to_le_bytes());
    bmi[4..8].copy_from_slice(&2_i32.to_le_bytes());
    bmi[8..12].copy_from_slice(&(-2_i32).to_le_bytes());
    bmi[12..14].copy_from_slice(&1_u16.to_le_bytes());
    bmi[14..16].copy_from_slice(&32_u16.to_le_bytes());
    let mut bits = Vec::with_capacity(16);
    for px in pixels {
        bits.extend_from_slice(&px);
    }
    (bmi, bits)
}

#[test]
fn wmf_text_arc_pie_hatch_and_clip_decode_cleanly() {
    let mut records = vec![
        (0x020B, vec![0, 0]),
        (0x020C, vec![120, 120]),
        // META_CREATEBRUSHINDIRECT (0x02FC): BS_HATCHED(2), RGB(255,0,0), HS_DIAGCROSS(5)
        (0x02FC, vec![2, 0x00FF, 0x0000, 5]),
        (0x012D, vec![0]),
        // META_RECTANGLE clipped to (10..50, 10..50) via META_INTERSECTCLIPRECT
        (0x001E, vec![]), // SaveDC
        (0x0416, vec![50, 50, 10, 10]),
        (0x041B, vec![60, 60, 0, 0]),
        (0x0127, vec![(-1_i16) as u16]), // RestoreDC
        // META_PIE (0x081A): ey, ex, sy, sx, b, r, t, l
        (0x02FC, vec![0, 0xFF00, 0x0000, 0]), // solid green
        (0x012D, vec![1]),
        (0x081A, vec![60, 90, 90, 110, 110, 110, 60, 60]),
        // META_CREATEFONTINDIRECT (0x02FB): h=-24, esc=0, weight=700, face="Arial"
        (
            0x02FB,
            vec![
                (-24_i16) as u16,
                0,
                0,
                0,
                700,
                0,
                0,
                0,
                0,
                u16::from_le_bytes(*b"Ar"),
                u16::from_le_bytes(*b"ia"),
                u16::from_le_bytes([b'l', 0]),
            ],
        ),
        (0x012D, vec![2]),
        (0x0209, vec![0x0000, 0x00FF]), // blue text color
    ];
    // META_EXTTEXTOUT (0x0A32) at (10, 80) "Hi" with ETO_OPAQUE
    let mut eto = vec![80, 10, 2, 2, 105, 60, 75, 5];
    eto.push(u16::from_le_bytes(*b"Hi"));
    records.push((0x0A32, eto));

    let bytes = build_placeable_wmf(0, 0, 120, 120, 96, &records);
    let img = decode_raster_image(&bytes).expect("extended WMF decodes");
    assert_eq!((img.width_px, img.height_px), (120, 120));
    // Outside clipped rect (5, 5) must stay untouched (transparent/blank).
    assert_eq!(pixel_at(&img.rgba8, img.width_px, 5, 5), [0, 0, 0, 0]);
    // Inside clipped hatched rect must have red hatch pixels.
    assert!((10..50).any(|y| (10..50).any(|x| pixel_at(&img.rgba8, img.width_px, x, y)[0] == 255)));
    // Rendered text at (10..60, 75..105) must contain blue glyph pixels.
    assert!(
        (75..105).any(|y| (10..60).any(|x| pixel_at(&img.rgba8, img.width_px, x, y)[2] == 255))
    );
}

#[test]
fn emf_bezier_arc_path_clip_pattern_blend_and_text_decode() {
    let mut records = Vec::new();
    records.push((9, [0_i32, 0].iter().flat_map(|v| v.to_le_bytes()).collect()));
    records.push((
        11,
        [160_i32, 160]
            .iter()
            .flat_map(|v| v.to_le_bytes())
            .collect(),
    ));

    // Handle 1: Pattern brush (2x2 checkerboard DIB) via EMR_CREATEDIBPATTERNBRUSHPT (94)
    let (bmi, bits) = make_2x2_bgra_dib([
        [0, 0, 255, 255],     // red
        [255, 255, 255, 255], // white
        [255, 255, 255, 255],
        [0, 0, 255, 255],
    ]);
    let mut pat_rec = Vec::new();
    pat_rec.extend_from_slice(&1_u32.to_le_bytes()); // ihBrush=1
    pat_rec.extend_from_slice(&0_u32.to_le_bytes()); // iUsage
    pat_rec.extend_from_slice(&32_u32.to_le_bytes()); // offBmi
    pat_rec.extend_from_slice(&(bmi.len() as u32).to_le_bytes());
    pat_rec.extend_from_slice(&(32 + bmi.len() as u32).to_le_bytes()); // offBits
    pat_rec.extend_from_slice(&(bits.len() as u32).to_le_bytes());
    pat_rec.extend_from_slice(&bmi);
    pat_rec.extend_from_slice(&bits);
    records.push((94, pat_rec));
    records.push((37, 1_u32.to_le_bytes().to_vec()));

    // GDI Path: BeginPath (59) -> MoveToEx (27) -> PolyBezierTo16 (88) -> CloseFigure (61) -> EndPath (60) -> FillAndStroke (63)
    records.push((59, vec![]));
    records.push((
        27,
        [10_i32, 10].iter().flat_map(|v| v.to_le_bytes()).collect(),
    ));
    let mut bez16 = Vec::new();
    for v in [10_i32, 10, 60, 60] {
        bez16.extend_from_slice(&v.to_le_bytes());
    }
    bez16.extend_from_slice(&3_u32.to_le_bytes());
    for v in [50_i16, 10, 60, 30, 50, 50] {
        bez16.extend_from_slice(&v.to_le_bytes());
    }
    records.push((88, bez16));
    records.push((
        27,
        [10_i32, 50].iter().flat_map(|v| v.to_le_bytes()).collect(),
    ));
    records.push((
        54,
        [50_i32, 50].iter().flat_map(|v| v.to_le_bytes()).collect(),
    ));
    records.push((61, vec![]));
    records.push((60, vec![]));
    records.push((63, vec![]));

    // EMR_CHORD (46)
    records.push((
        46,
        [80_i32, 10, 140, 60, 140, 35, 80, 35]
            .iter()
            .flat_map(|v| v.to_le_bytes())
            .collect(),
    ));

    // EMR_ALPHABLEND (114): 2x2 semi-transparent green (premultiplied AC_SRC_ALPHA) at (10, 80, 30x30)
    let (ab_bmi, ab_bits) = make_2x2_bgra_dib([[0, 128, 0, 128]; 4]);
    let mut ab = Vec::new();
    for v in [10_i32, 80, 40, 110] {
        ab.extend_from_slice(&v.to_le_bytes());
    }
    ab.extend_from_slice(&10_i32.to_le_bytes());
    ab.extend_from_slice(&80_i32.to_le_bytes());
    ab.extend_from_slice(&30_i32.to_le_bytes());
    ab.extend_from_slice(&30_i32.to_le_bytes());
    ab.extend_from_slice(&0x01FF_0000_u32.to_le_bytes()); // AC_SRC_ALPHA + SCA=255
    ab.extend_from_slice(&0_i32.to_le_bytes());
    ab.extend_from_slice(&0_i32.to_le_bytes());
    for _ in 0..6 {
        ab.extend_from_slice(&0_f32.to_le_bytes());
    }
    ab.extend_from_slice(&0_u32.to_le_bytes());
    ab.extend_from_slice(&0_u32.to_le_bytes());
    ab.extend_from_slice(&108_u32.to_le_bytes());
    ab.extend_from_slice(&(ab_bmi.len() as u32).to_le_bytes());
    ab.extend_from_slice(&(108 + ab_bmi.len() as u32).to_le_bytes());
    ab.extend_from_slice(&(ab_bits.len() as u32).to_le_bytes());
    ab.extend_from_slice(&2_i32.to_le_bytes());
    ab.extend_from_slice(&2_i32.to_le_bytes());
    ab.extend_from_slice(&ab_bmi);
    ab.extend_from_slice(&ab_bits);
    records.push((114, ab));

    // EMR_TRANSPARENTBLT (116): 2x2 with colorkey magenta (255,0,255) & solid blue at (60, 80, 30x30)
    let (tb_bmi, tb_bits) = make_2x2_bgra_dib([
        [255, 0, 255, 255],
        [255, 0, 0, 255], // B=255, G=0, R=0
        [255, 0, 0, 255],
        [255, 0, 255, 255],
    ]);
    let mut tb = Vec::new();
    for v in [60_i32, 80, 90, 110] {
        tb.extend_from_slice(&v.to_le_bytes());
    }
    tb.extend_from_slice(&60_i32.to_le_bytes());
    tb.extend_from_slice(&80_i32.to_le_bytes());
    tb.extend_from_slice(&30_i32.to_le_bytes());
    tb.extend_from_slice(&30_i32.to_le_bytes());
    tb.extend_from_slice(&0x00FF_00FF_u32.to_le_bytes()); // crTransparent = RGB(255,0,255)
    tb.extend_from_slice(&0_i32.to_le_bytes());
    tb.extend_from_slice(&0_i32.to_le_bytes());
    for _ in 0..6 {
        tb.extend_from_slice(&0_f32.to_le_bytes());
    }
    tb.extend_from_slice(&0_u32.to_le_bytes());
    tb.extend_from_slice(&0_u32.to_le_bytes());
    tb.extend_from_slice(&108_u32.to_le_bytes());
    tb.extend_from_slice(&(tb_bmi.len() as u32).to_le_bytes());
    tb.extend_from_slice(&(108 + tb_bmi.len() as u32).to_le_bytes());
    tb.extend_from_slice(&(tb_bits.len() as u32).to_le_bytes());
    tb.extend_from_slice(&2_i32.to_le_bytes());
    tb.extend_from_slice(&2_i32.to_le_bytes());
    tb.extend_from_slice(&tb_bmi);
    tb.extend_from_slice(&tb_bits);
    records.push((116, tb));

    // EMR_EXTCREATEFONTINDIRECTW (82) + EMR_EXTTEXTOUTW (84)
    let mut lf = vec![0_u8; 96];
    lf[0..4].copy_from_slice(&2_u32.to_le_bytes()); // ihFont=2
    lf[4..8].copy_from_slice(&(-20_i32).to_le_bytes());
    lf[20..24].copy_from_slice(&400_i32.to_le_bytes());
    for (i, ch) in "Arial".encode_utf16().enumerate() {
        lf[32 + i * 2..34 + i * 2].copy_from_slice(&ch.to_le_bytes());
    }
    records.push((82, lf));
    records.push((37, 2_u32.to_le_bytes().to_vec()));
    records.push((24, 0x0000_00FF_u32.to_le_bytes().to_vec())); // red text
    let mut etow = vec![0_u8; 68];
    etow[28..32].copy_from_slice(&10_i32.to_le_bytes());
    etow[32..36].copy_from_slice(&125_i32.to_le_bytes());
    etow[36..40].copy_from_slice(&4_u32.to_le_bytes()); // "ROCX"
    etow[40..44].copy_from_slice(&76_u32.to_le_bytes()); // 8-byte header + 68-byte payload prefix
    for ch in "ROCX".encode_utf16() {
        etow.extend_from_slice(&ch.to_le_bytes());
    }
    records.push((84, etow));

    let bytes = build_emf([0, 0, 160, 160], [0, 0, 4233, 4233], &records);
    let img = decode_raster_image(&bytes).expect("extended EMF decodes");
    assert_eq!((img.width_px, img.height_px), (160, 160));
    // AlphaBlend semi-transparent green at (20, 95)
    let ab_px = pixel_at(&img.rgba8, img.width_px, 20, 95);
    assert_eq!(ab_px[1], 255);
    assert!(ab_px[3] > 100 && ab_px[3] < 200);
    // TransparentBlt: top-left quadrant (65, 85) was magenta colorkey -> transparent!
    assert_eq!(pixel_at(&img.rgba8, img.width_px, 65, 85), [0, 0, 0, 0]);
    // TransparentBlt: top-right quadrant (82, 85) -> opaque blue!
    assert_eq!(pixel_at(&img.rgba8, img.width_px, 82, 85), [0, 0, 255, 255]);
    // Text "ROCX" rendered red glyphs near y=125..155
    assert!(
        (120..158).any(|y| (10..100).any(|x| pixel_at(&img.rgba8, img.width_px, x, y)[0] == 255))
    );
}

#[test]
fn emf_plus_comment_stream_decodes_gradients_paths_transforms_images_and_text() {
    use std::io::Cursor;

    let mut ep = Vec::new();
    // Header (0x4001): dual_mode=1, dpi=96
    let mut hdr = vec![0_u8; 16];
    hdr[8..12].copy_from_slice(&96.0_f32.to_le_bytes());
    hdr[12..16].copy_from_slice(&96.0_f32.to_le_bytes());
    push_emfplus_rec(&mut ep, 0x4001, 0x0001, &hdr);

    // Object 0: LinearGradientBrush (type=4) from red to blue across (0,0,100,50)
    let mut lg = vec![0_u8; 48];
    lg[4..8].copy_from_slice(&4_u32.to_le_bytes());
    lg[12..16].copy_from_slice(&4_u32.to_le_bytes()); // Clamp
    lg[16..20].copy_from_slice(&0.0_f32.to_le_bytes());
    lg[20..24].copy_from_slice(&0.0_f32.to_le_bytes());
    lg[24..28].copy_from_slice(&100.0_f32.to_le_bytes());
    lg[28..32].copy_from_slice(&50.0_f32.to_le_bytes());
    lg[32..36].copy_from_slice(&0xFFFF_0000_u32.to_le_bytes()); // ARGB red
    lg[36..40].copy_from_slice(&0xFF00_00FF_u32.to_le_bytes()); // ARGB blue
    push_emfplus_rec(&mut ep, 0x4008, 1 << 8, &lg);

    // Object 1: Pen (type=2), width=3, solid white
    let mut pen = vec![0_u8; 32];
    pen[16..20].copy_from_slice(&3.0_f32.to_le_bytes());
    pen[24..28].copy_from_slice(&0xFFFF_FFFF_u32.to_le_bytes());
    push_emfplus_rec(&mut ep, 0x4008, (2 << 8) | 1, &pen);

    // Object 2: Path (type=3): triangle (10,60), (50,60), (30,90)
    let mut path_obj = vec![0_u8; 12 + 3 * 8 + 3];
    path_obj[4..8].copy_from_slice(&3_u32.to_le_bytes());
    for (i, (x, y)) in [(10.0_f32, 60.0_f32), (50.0, 60.0), (30.0, 90.0)]
        .into_iter()
        .enumerate()
    {
        path_obj[12 + i * 8..16 + i * 8].copy_from_slice(&x.to_le_bytes());
        path_obj[16 + i * 8..20 + i * 8].copy_from_slice(&y.to_le_bytes());
    }
    path_obj[36] = 0x00; // Start
    path_obj[37] = 0x01; // Line
    path_obj[38] = 0x81; // Line + CloseSubpath
    push_emfplus_rec(&mut ep, 0x4008, (3 << 8) | 2, &path_obj);

    // Object 3: Continuable Image PNG (type=5) split across 2 chunks
    let mut png_buf = Cursor::new(Vec::new());
    image::ImageBuffer::from_pixel(4, 4, image::Rgba([0_u8, 220, 40, 255]))
        .write_to(&mut png_buf, image::ImageFormat::Png)
        .expect("png");
    let png_raw = png_buf.into_inner();
    let mut img_obj = vec![0_u8; 28 + png_raw.len()];
    img_obj[4..8].copy_from_slice(&1_u32.to_le_bytes()); // Bitmap
    img_obj[8..12].copy_from_slice(&4_u32.to_le_bytes());
    img_obj[12..16].copy_from_slice(&4_u32.to_le_bytes());
    img_obj[24..28].copy_from_slice(&1_u32.to_le_bytes()); // Compressed
    img_obj[28..].copy_from_slice(&png_raw);
    let mid = img_obj.len() / 2;
    let mut chunk1 = Vec::new();
    chunk1.extend_from_slice(&(img_obj.len() as u32).to_le_bytes());
    chunk1.extend_from_slice(&img_obj[..mid]);
    push_emfplus_rec(&mut ep, 0x4008, 0x8000 | (5 << 8) | 3, &chunk1);
    push_emfplus_rec(&mut ep, 0x4008, 0x8000 | (5 << 8) | 3, &img_obj[mid..]);

    // Object 4: Font (type=6) "Arial", 18pt
    let mut font_obj = vec![0_u8; 24 + 10];
    font_obj[4..8].copy_from_slice(&18.0_f32.to_le_bytes());
    font_obj[8..12].copy_from_slice(&3_u32.to_le_bytes()); // Point
    font_obj[20..24].copy_from_slice(&5_u32.to_le_bytes());
    for (i, ch) in "Arial".encode_utf16().enumerate() {
        font_obj[24 + i * 2..26 + i * 2].copy_from_slice(&ch.to_le_bytes());
    }
    push_emfplus_rec(&mut ep, 0x4008, (6 << 8) | 4, &font_obj);

    // Save (1) -> SetClipRect (Replace) -> FillRects with LinearGradient brush 0 -> Restore (1)
    push_emfplus_rec(&mut ep, 0x4021, 0, &1_u32.to_le_bytes());
    let clip_rect: Vec<u8> = [0.0_f32, 0.0, 100.0, 50.0]
        .iter()
        .flat_map(|v| v.to_le_bytes())
        .collect();
    push_emfplus_rec(&mut ep, 0x4032, 0, &clip_rect);
    let mut fill_rects = Vec::new();
    fill_rects.extend_from_slice(&0_u32.to_le_bytes()); // brush 0
    fill_rects.extend_from_slice(&1_u32.to_le_bytes());
    for v in [0.0_f32, 0.0, 100.0, 50.0] {
        fill_rects.extend_from_slice(&v.to_le_bytes());
    }
    push_emfplus_rec(&mut ep, 0x400A, 0, &fill_rects);
    push_emfplus_rec(&mut ep, 0x4022, 0, &1_u32.to_le_bytes());

    // FillPath (0x4014) with inline green ARGB color, DrawPath (0x4015) with pen 1
    push_emfplus_rec(&mut ep, 0x4014, 0x8000 | 2, &0xFF00_FF00_u32.to_le_bytes());
    push_emfplus_rec(&mut ep, 0x4015, 2, &1_u32.to_le_bytes());

    // TranslateWorldTransform (0x402D) -> FillEllipse (0x400E) -> ResetWorldTransform (0x402A)
    let tr: Vec<u8> = [10.0_f32, 5.0]
        .iter()
        .flat_map(|v| v.to_le_bytes())
        .collect();
    push_emfplus_rec(&mut ep, 0x402D, 0, &tr);
    let mut ell = Vec::new();
    ell.extend_from_slice(&0xFFFF_FF00_u32.to_le_bytes()); // yellow inline
    for v in [60.0_f32, 55.0, 30.0, 30.0] {
        ell.extend_from_slice(&v.to_le_bytes());
    }
    push_emfplus_rec(&mut ep, 0x400E, 0x8000, &ell);
    push_emfplus_rec(&mut ep, 0x402A, 0, &[]);

    // DrawImage (0x401A) object 3 at (10, 100, 20, 20)
    let mut di = vec![0_u8; 40];
    for (i, v) in [0.0_f32, 0.0, 4.0, 4.0, 10.0, 100.0, 20.0, 20.0]
        .into_iter()
        .enumerate()
    {
        di[8 + i * 4..12 + i * 4].copy_from_slice(&v.to_le_bytes());
    }
    push_emfplus_rec(&mut ep, 0x401A, 3, &di);

    // DrawString (0x401C) font 4, inline white color, "OK" at (50, 100, 60, 30)
    let mut ds = Vec::new();
    ds.extend_from_slice(&0xFFFF_FFFF_u32.to_le_bytes());
    ds.extend_from_slice(&0_u32.to_le_bytes());
    ds.extend_from_slice(&2_u32.to_le_bytes());
    for v in [50.0_f32, 100.0, 60.0, 30.0] {
        ds.extend_from_slice(&v.to_le_bytes());
    }
    for ch in "OK".encode_utf16() {
        ds.extend_from_slice(&ch.to_le_bytes());
    }
    push_emfplus_rec(&mut ep, 0x401C, 0x8000 | 4, &ds);
    push_emfplus_rec(&mut ep, 0x4002, 0, &[]); // EndOfFile

    // Include a GDI fallback red rectangle covering everything: dual-mode EMF+ suppression must ignore it!
    let mut recs = vec![make_emf_comment_emfplus(&ep)];
    recs.push((
        43,
        [0_i32, 0, 140, 140]
            .iter()
            .flat_map(|v| v.to_le_bytes())
            .collect(),
    ));

    let bytes = build_emf([0, 0, 140, 140], [0, 0, 3704, 3704], &recs);
    let img = decode_raster_image(&bytes).expect("EMF+ decodes");
    assert_eq!((img.width_px, img.height_px), (140, 140));
    // Left side of gradient (10, 25) is mostly red, right side (90, 25) is mostly blue.
    let left_px = pixel_at(&img.rgba8, img.width_px, 10, 25);
    let right_px = pixel_at(&img.rgba8, img.width_px, 90, 25);
    assert!(left_px[0] > left_px[2]);
    assert!(right_px[2] > right_px[0]);
    // Image 3 drawn at (15, 110) is green [0, 220, 40, 255].
    assert_eq!(
        pixel_at(&img.rgba8, img.width_px, 15, 110),
        [0, 220, 40, 255]
    );
    // White text "OK" rendered in (50..110, 100..130)
    assert!((100..130).any(|y| {
        (50..110).any(|x| pixel_at(&img.rgba8, img.width_px, x, y) == [255, 255, 255, 255])
    }));
}

#[test]
fn hostile_malformed_and_overflow_metafiles_never_panic() {
    // 1. Oversized point counts, invalid string offsets, and huge continuable EMF+ sizes.
    let mut ep = Vec::new();
    push_emfplus_rec(&mut ep, 0x4001, 0, &[0; 16]);
    // Malformed Object continuable claiming 0xFFFF_FFFF bytes
    push_emfplus_rec(&mut ep, 0x4008, 0x8000 | (5 << 8), &[0xFF; 16]);
    // Malformed FillPolygon claiming 1_000_000 points with only 8 bytes
    let mut bad_poly = Vec::new();
    bad_poly.extend_from_slice(&0xFFFF_0000_u32.to_le_bytes());
    bad_poly.extend_from_slice(&1_000_000_u32.to_le_bytes());
    push_emfplus_rec(&mut ep, 0x400C, 0x8000, &bad_poly);
    // 2. EMF+ DrawDriverString (0x4036) with odd count=1 and p.len()==18 (pos_off=20 > p.len()).
    let mut odd_dds = vec![0_u8; 18];
    odd_dds[0..4].copy_from_slice(&0xFF00_0000_u32.to_le_bytes());
    odd_dds[4..8].copy_from_slice(&1_u32.to_le_bytes()); // CmapLookup
    odd_dds[12..16].copy_from_slice(&1_u32.to_le_bytes()); // count=1
    odd_dds[16..18].copy_from_slice(&(b'A' as u16).to_le_bytes());
    push_emfplus_rec(&mut ep, 0x4036, 0x8000, &odd_dds);

    // 3. LinearGradient brush with NaN rect coordinate must be safely ignored.
    let mut nan_lg = vec![0_u8; 48];
    nan_lg[4..8].copy_from_slice(&4_u32.to_le_bytes());
    nan_lg[16..20].copy_from_slice(&f32::NAN.to_le_bytes());
    push_emfplus_rec(&mut ep, 0x4008, 1 << 8, &nan_lg);

    // 4. Inner EMF+ record with hostile data_size = u32::MAX must clamp cleanly.
    let mut max_data_rec = Vec::new();
    max_data_rec.extend_from_slice(&0x400A_u16.to_le_bytes());
    max_data_rec.extend_from_slice(&0x8000_u16.to_le_bytes());
    max_data_rec.extend_from_slice(&20_u32.to_le_bytes()); // size = 20
    max_data_rec.extend_from_slice(&u32::MAX.to_le_bytes()); // data_size = u32::MAX
    max_data_rec.extend_from_slice(&[0_u8; 8]);
    ep.extend_from_slice(&max_data_rec);

    // Truncated EMF+ record header at end
    ep.extend_from_slice(&[0x0A, 0x40, 0x00, 0x00, 0x80, 0x00, 0x00, 0x00]);

    let mut recs = vec![make_emf_comment_emfplus(&ep)];
    // Outer EMR_COMMENT claiming data_sz = u32::MAX
    let mut max_comment = Vec::new();
    max_comment.extend_from_slice(&u32::MAX.to_le_bytes());
    max_comment.extend_from_slice(&0x2B46_4D45_u32.to_le_bytes());
    recs.push((70, max_comment));
    // EMR_EXTTEXTOUTW with out-of-bounds offString=99999
    let mut bad_eto = vec![0_u8; 76];
    bad_eto[44..48].copy_from_slice(&100_u32.to_le_bytes());
    bad_eto[48..52].copy_from_slice(&99_999_u32.to_le_bytes());
    recs.push((84, bad_eto));
    // EMR_POLYGON claiming u32::MAX points
    let mut bad_gpoly = vec![0_u8; 20];
    bad_gpoly[16..20].copy_from_slice(&u32::MAX.to_le_bytes());
    recs.push((3, bad_gpoly));

    let emf = build_emf([0, 0, 64, 64], [0, 0, 1693, 1693], &recs);
    let img = decode_raster_image(&emf).expect("hostile records degrade gracefully");
    assert_eq!((img.width_px, img.height_px), (64, 64));
}

#[test]
fn wmf_dib_stretch_blt_0b41_decodes_exact_20_byte_header_and_pixels() {
    let mut dib = [0u8; 40 + 4 * 4];
    dib[0..4].copy_from_slice(&40_u32.to_le_bytes());
    dib[4..8].copy_from_slice(&2_i32.to_le_bytes());
    dib[8..12].copy_from_slice(&(-2_i32).to_le_bytes()); // top-down 2x2
    dib[12..14].copy_from_slice(&1_u16.to_le_bytes());
    dib[14..16].copy_from_slice(&32_u16.to_le_bytes());
    // BGRA pixels: red, green, blue, yellow
    let px = [
        [0_u8, 0, 255, 255],
        [0, 255, 0, 255],
        [255, 0, 0, 255],
        [0, 255, 255, 255],
    ];
    for (i, c) in px.iter().enumerate() {
        dib[40 + i * 4..44 + i * 4].copy_from_slice(c);
    }

    // META_DIBSTRETCHBLT (0x0B41) has 20 bytes before DIB: ROP(4) + 8 i16s(16)
    let mut payload_words = vec![
        0x0020_u16, 0x00CC, // SRCCOPY
        2, 2, // src_h, src_w
        0, 0, // y_src, x_src
        40, 40, // dest_h, dest_w
        10, 10, // y_dst, x_dst
    ];
    for chunk in dib.as_chunks::<2>().0 {
        payload_words.push(u16::from_le_bytes([chunk[0], chunk[1]]));
    }
    let wmf = build_placeable_wmf(0, 0, 64, 64, 96, &[(0x0B41, payload_words)]);
    let img = decode_raster_image(&wmf).expect("0x0B41 WMF decodes");
    assert_eq!(pixel_at(&img.rgba8, img.width_px, 15, 15), [255, 0, 0, 255]);
    assert_eq!(pixel_at(&img.rgba8, img.width_px, 35, 15), [0, 255, 0, 255]);
    assert_eq!(pixel_at(&img.rgba8, img.width_px, 15, 35), [0, 0, 255, 255]);
}

#[test]
fn emf_plus_compressed_image_enforces_2048px_and_64mib_cumulative_caps() {
    use std::io::Cursor;

    let mut ep = Vec::new();
    push_emfplus_rec(&mut ep, 0x4001, 1, &[0; 16]); // Header dual mode

    // 1. Oversized width (2049x2) PNG must be rejected into slot 0.
    let mut wide_png = Cursor::new(Vec::new());
    image::ImageBuffer::from_pixel(2049, 2, image::Rgba([255_u8, 0, 0, 255]))
        .write_to(&mut wide_png, image::ImageFormat::Png)
        .expect("encode wide png");
    let wide_raw = wide_png.into_inner();
    let mut wide_obj = vec![0_u8; 28 + wide_raw.len()];
    wide_obj[4..8].copy_from_slice(&1_u32.to_le_bytes());
    wide_obj[24..28].copy_from_slice(&1_u32.to_le_bytes());
    wide_obj[28..].copy_from_slice(&wide_raw);
    push_emfplus_rec(&mut ep, 0x4008, 5 << 8, &wide_obj);

    // DrawImage slot 0 at (5, 5, 20x20) -> nothing drawn since slot 0 was rejected!
    let mut draw_wide = Vec::new();
    draw_wide.extend_from_slice(&0_u32.to_le_bytes());
    draw_wide.extend_from_slice(&1_u32.to_le_bytes());
    for v in [0.0_f32, 0.0, 2049.0, 2.0, 5.0, 5.0, 20.0, 20.0] {
        draw_wide.extend_from_slice(&v.to_le_bytes());
    }
    push_emfplus_rec(&mut ep, 0x401A, 0, &draw_wide);

    // 2. Upload 8 1600x1600 PNGs (~10.24 MB RGBA each). Slots 1..=6 fit in 64 MiB; slot 7 exceeds 64 MiB!
    let mut big_png = Cursor::new(Vec::new());
    image::ImageBuffer::from_pixel(1600, 1600, image::Rgba([0_u8, 200, 80, 255]))
        .write_to(&mut big_png, image::ImageFormat::Png)
        .expect("encode 1600x1600 png");
    let big_raw = big_png.into_inner();
    let mut big_obj = vec![0_u8; 28 + big_raw.len()];
    big_obj[4..8].copy_from_slice(&1_u32.to_le_bytes());
    big_obj[24..28].copy_from_slice(&1_u32.to_le_bytes());
    big_obj[28..].copy_from_slice(&big_raw);
    for slot in 1_u16..=7 {
        push_emfplus_rec(&mut ep, 0x4008, (5 << 8) | slot, &big_obj);
    }

    // Slot 1 draws green at (30, 5, 20x20); slot 7 was rejected so (60, 5) stays transparent!
    for (slot, dx) in [(1_u16, 30.0_f32), (7, 60.0)] {
        let mut draw_big = Vec::new();
        draw_big.extend_from_slice(&0_u32.to_le_bytes());
        draw_big.extend_from_slice(&1_u32.to_le_bytes());
        for v in [0.0_f32, 0.0, 1600.0, 1600.0, dx, 5.0, 20.0, 20.0] {
            draw_big.extend_from_slice(&v.to_le_bytes());
        }
        push_emfplus_rec(&mut ep, 0x401A, slot, &draw_big);
    }
    push_emfplus_rec(&mut ep, 0x4002, 0, &[]);

    let emf = build_emf(
        [0, 0, 96, 40],
        [0, 0, 2540, 1058],
        &[make_emf_comment_emfplus(&ep)],
    );
    let img = decode_raster_image(&emf).expect("capped EMF+ decodes");
    assert_eq!(pixel_at(&img.rgba8, img.width_px, 15, 15), [0, 0, 0, 0]);
    assert_eq!(
        pixel_at(&img.rgba8, img.width_px, 40, 15),
        [0, 200, 80, 255]
    );
    assert_eq!(pixel_at(&img.rgba8, img.width_px, 70, 15), [0, 0, 0, 0]);
}

#[test]
fn emf_rejects_zero_bpp_and_truncated_top_down_dib_without_allocating() {
    let make_dib_record = |width: i32, height: i32, bpp: u16, bits: &[u8]| -> (u32, Vec<u8>) {
        let mut dib = Vec::new();
        for v in [0_i32, 0, 32, 32] {
            dib.extend_from_slice(&v.to_le_bytes());
        }
        for v in [0_i32, 0, 0, 0, width, height.abs()] {
            dib.extend_from_slice(&v.to_le_bytes());
        }
        let off_bmi = 80_u32;
        let cb_bmi = 40_u32;
        let off_bits = off_bmi + cb_bmi;
        let cb_bits = bits.len() as u32;
        for v in [off_bmi, cb_bmi, off_bits, cb_bits, 0, 0x00CC_0020] {
            dib.extend_from_slice(&v.to_le_bytes());
        }
        for v in [32_i32, 32] {
            dib.extend_from_slice(&v.to_le_bytes());
        }
        dib.extend_from_slice(&40_u32.to_le_bytes());
        dib.extend_from_slice(&width.to_le_bytes());
        dib.extend_from_slice(&height.to_le_bytes());
        dib.extend_from_slice(&1_u16.to_le_bytes());
        dib.extend_from_slice(&bpp.to_le_bytes());
        dib.resize(dib.len() + 24, 0);
        dib.extend_from_slice(bits);
        (81, dib)
    };

    // Crafted bpp=0 with max allowed dimensions and 0 pixel bytes must be ignored immediately.
    let zero_bpp_emf = build_emf(
        [0, 0, 32, 32],
        [0, 0, 847, 847],
        &[make_dib_record(8192, -8192, 0, &[])],
    );
    let img = decode_raster_image(&zero_bpp_emf).expect("EMF with bpp=0 DIB stays safe");
    assert_eq!(pixel_at(&img.rgba8, img.width_px, 16, 16), [0, 0, 0, 0]);

    // Truncated top-down 32bpp DIB with large height and only 4 bytes must not allocate.
    let trunc_emf = build_emf(
        [0, 0, 32, 32],
        [0, 0, 847, 847],
        &[make_dib_record(4096, -4096, 32, &[255, 0, 0, 255])],
    );
    let img2 = decode_raster_image(&trunc_emf).expect("EMF with truncated DIB stays safe");
    assert_eq!(pixel_at(&img2.rgba8, img2.width_px, 16, 16), [0, 0, 0, 0]);

    // Verify exported zero-allocation heading_level_from_style_label.
    assert_eq!(
        rocx_paint_ir::heading_level_from_style_label("Heading1"),
        Some(1)
    );
    assert_eq!(
        rocx_paint_ir::heading_level_from_style_label("  HEADING 6 "),
        Some(6)
    );
    assert_eq!(
        rocx_paint_ir::heading_level_from_style_label("Heading0"),
        None
    );
    assert_eq!(
        rocx_paint_ir::heading_level_from_style_label("Heading7"),
        None
    );
    assert_eq!(
        rocx_paint_ir::heading_level_from_style_label("Heading"),
        None
    );
    assert_eq!(
        rocx_paint_ir::heading_level_from_style_label("Normal"),
        None
    );
    assert_eq!(rocx_paint_ir::heading_level_from_style_label("über1"), None);
}

#[test]
fn emf_and_emfplus_comprehensive_draw_state_object_and_text_records_decode_cleanly() {
    let i32s = |vals: &[i32]| -> Vec<u8> {
        let mut v = Vec::with_capacity(vals.len() * 4);
        for x in vals {
            v.extend_from_slice(&x.to_le_bytes());
        }
        v
    };
    let u32s = |vals: &[u32]| -> Vec<u8> {
        let mut v = Vec::with_capacity(vals.len() * 4);
        for x in vals {
            v.extend_from_slice(&x.to_le_bytes());
        }
        v
    };
    let f32s = |vals: &[f32]| -> Vec<u8> {
        let mut v = Vec::with_capacity(vals.len() * 4);
        for x in vals {
            v.extend_from_slice(&x.to_le_bytes());
        }
        v
    };

    // Build an EMF exercising state, world transforms, clipping, paths, pens, brushes, fonts, shapes, curves, and text.
    let mut records: Vec<(u32, Vec<u8>)> = vec![
        (9, i32s(&[0, 0])),                          // SetWindowOrgEx
        (11, i32s(&[120, 120])),                     // SetWindowExtEx
        (10, i32s(&[0, 0])),                         // SetViewportOrgEx
        (12, i32s(&[120, 120])),                     // SetViewportExtEx
        (18, u32s(&[2])),                            // SetBkMode OPAQUE
        (19, u32s(&[2])),                            // SetPolyFillMode WINDING
        (22, u32s(&[0])),                            // SetTextAlign
        (24, u32s(&[0x0010_2030])),                  // SetTextColor
        (25, u32s(&[0x00EE_EEFF])),                  // SetBkColor
        (33, vec![]),                                // SaveDC
        (35, f32s(&[1.0, 0.0, 0.0, 1.0, 2.0, 2.0])), // SetWorldTransform
    ];
    let mut mwt = f32s(&[1.0, 0.0, 0.0, 1.0, 1.0, 0.0]);
    mwt.extend_from_slice(&2u32.to_le_bytes());
    records.push((36, mwt)); // ModifyWorldTransform left-mul
    let mut mwt_r = f32s(&[1.0, 0.0, 0.0, 1.0, 0.0, 1.0]);
    mwt_r.extend_from_slice(&3u32.to_le_bytes());
    records.push((36, mwt_r)); // right-mul
    let mut mwt_id = f32s(&[1.0, 0.0, 0.0, 1.0, 0.0, 0.0]);
    mwt_id.extend_from_slice(&1u32.to_le_bytes());
    records.push((36, mwt_id)); // identity
    records.push((30, i32s(&[0, 0, 120, 120]))); // IntersectClipRect
    records.push((29, i32s(&[110, 110, 118, 118]))); // ExcludeClipRect

    // CreatePen(1), ExtCreatePen(2), CreateBrushIndirect solid(3) + hatched(4) + null(5), ExtCreateFontIndirectW(6)
    records.push((38, {
        let mut b = u32s(&[1, 0]);
        b.extend_from_slice(&i32s(&[2, 0]));
        b.extend_from_slice(&0x0000_00CCu32.to_le_bytes());
        b
    }));
    records.push((95, {
        let mut b = vec![0u8; 48];
        b[0..4].copy_from_slice(&2u32.to_le_bytes());
        b[20..24].copy_from_slice(&1u32.to_le_bytes());
        b[24..28].copy_from_slice(&2u32.to_le_bytes());
        b[32..36].copy_from_slice(&0x00CC_0000u32.to_le_bytes());
        b
    }));
    records.push((39, u32s(&[3, 0, 0x0020_AA20, 0])));
    records.push((39, u32s(&[4, 2, 0x00AA_2020, 4])));
    records.push((39, u32s(&[5, 1, 0, 0])));
    records.push((82, {
        let mut b = vec![0u8; 96];
        b[0..4].copy_from_slice(&6u32.to_le_bytes());
        b[4..8].copy_from_slice(&(-16i32).to_le_bytes());
        b[20..24].copy_from_slice(&700i32.to_le_bytes());
        b[24] = 1; // italic
        for (idx, ch) in "Arial".encode_utf16().enumerate() {
            b[32 + idx * 2..34 + idx * 2].copy_from_slice(&ch.to_le_bytes());
        }
        b
    }));

    // Select pen/brush/font & draw shapes
    records.push((37, u32s(&[1])));
    records.push((37, u32s(&[3])));
    records.push((37, u32s(&[6])));
    records.push((43, i32s(&[4, 4, 40, 30]))); // Rectangle
    records.push((42, i32s(&[45, 4, 85, 34]))); // Ellipse
    records.push((44, i32s(&[4, 36, 44, 66, 8, 8]))); // RoundRect
    records.push((45, i32s(&[50, 36, 90, 66, 90, 50, 50, 50]))); // Arc
    records.push((46, i32s(&[50, 68, 90, 98, 90, 80, 50, 80]))); // Chord
    records.push((47, i32s(&[4, 68, 44, 98, 44, 80, 4, 80]))); // Pie
    records.push((55, i32s(&[4, 68, 44, 98, 44, 80, 4, 80]))); // ArcTo

    // Path commands: BeginPath -> MoveTo -> LineTo -> CloseFigure -> EndPath -> StrokeAndFillPath + SelectClipPath + AbortPath
    records.push((59, vec![]));
    records.push((27, i32s(&[10, 10])));
    records.push((54, i32s(&[30, 10])));
    records.push((54, i32s(&[20, 28])));
    records.push((61, vec![]));
    records.push((60, vec![]));
    records.push((63, vec![]));
    records.push((59, vec![]));
    records.push((27, i32s(&[0, 0])));
    records.push((54, i32s(&[100, 0])));
    records.push((54, i32s(&[100, 100])));
    records.push((54, i32s(&[0, 100])));
    records.push((60, vec![]));
    records.push((67, u32s(&[5]))); // SelectClipPath RGN_COPY
    records.push((68, vec![])); // AbortPath

    // Polyline / Polygon / PolyBezier (32-bit and 16-bit) + PolyPolygon16
    let poly32 = {
        let mut b = i32s(&[0, 0, 100, 100]);
        b.extend_from_slice(&4u32.to_le_bytes());
        b.extend_from_slice(&i32s(&[10, 80, 20, 70, 30, 90, 40, 80]));
        b
    };
    records.push((2, poly32.clone())); // PolyBezier
    records.push((3, poly32.clone())); // Polygon
    records.push((4, poly32.clone())); // Polyline
    records.push((5, poly32.clone())); // PolyBezierTo
    records.push((6, poly32)); // PolylineTo

    let poly16 = {
        let mut b = i32s(&[0, 0, 100, 100]);
        b.extend_from_slice(&4u32.to_le_bytes());
        for (x, y) in [(12i16, 82i16), (22, 72), (32, 92), (42, 82)] {
            b.extend_from_slice(&x.to_le_bytes());
            b.extend_from_slice(&y.to_le_bytes());
        }
        b
    };
    records.push((85, poly16.clone())); // PolyBezier16
    records.push((86, poly16.clone())); // Polygon16
    records.push((87, poly16.clone())); // Polyline16
    records.push((88, poly16.clone())); // PolyBezierTo16
    records.push((89, poly16)); // PolylineTo16

    // ExtTextOutA (83) and ExtTextOutW (84)
    let mut text_a = vec![0u8; 76];
    text_a[28..32].copy_from_slice(&12i32.to_le_bytes()); // px (offset 36 in full rec -> 28 in payload)
    text_a[32..36].copy_from_slice(&20i32.to_le_bytes()); // py
    text_a[36..40].copy_from_slice(&2u32.to_le_bytes()); // n_chars
    text_a[40..44].copy_from_slice(&76u32.to_le_bytes()); // off_str (in full rec: 8 + 68 = 76)
    text_a[44..48].copy_from_slice(&2u32.to_le_bytes()); // ETO_OPAQUE
    text_a[48..64].copy_from_slice(&i32s(&[10, 10, 40, 30]));
    text_a.truncate(68);
    text_a.extend_from_slice(b"Hi");
    records.push((83, text_a));

    let mut text_w = vec![0u8; 68];
    text_w[28..32].copy_from_slice(&12i32.to_le_bytes());
    text_w[32..36].copy_from_slice(&40i32.to_le_bytes());
    text_w[36..40].copy_from_slice(&2u32.to_le_bytes());
    text_w[40..44].copy_from_slice(&76u32.to_le_bytes());
    for u in "Ok".encode_utf16() {
        text_w.extend_from_slice(&u.to_le_bytes());
    }
    records.push((84, text_w));

    // Hatched brush + ExtSelectClipRgn reset + RestoreDC + DeleteObject
    records.push((37, u32s(&[4])));
    records.push((43, i32s(&[60, 60, 95, 95])));
    records.push((75, u32s(&[0, 5]))); // ExtSelectClipRgn reset
    records.push((34, i32s(&[-1]))); // RestoreDC
    records.push((40, u32s(&[1])));
    records.push((40, u32s(&[4])));

    let emf = build_emf([0, 0, 120, 120], [0, 0, 3175, 3175], &records);
    let decoded = decode_raster_image(&emf).expect("rich EMF decodes cleanly");
    assert!(decoded.width_px > 0 && decoded.height_px > 0);
    assert!(decoded.rgba8.as_chunks::<4>().0.iter().any(|px| px[3] > 0));

    // Now test EMF+ objects (Solid/Hatch/LinearGradient brush, dashed Pen, Path, Font) + DrawEllipse/FillPie/DrawArc/DrawString/Save/Restore/Transforms.
    let mut ep = Vec::new();
    let mut hdr = Vec::new();
    hdr.extend_from_slice(&0xDBC0_1002u32.to_le_bytes());
    hdr.extend_from_slice(&1u32.to_le_bytes());
    hdr.extend_from_slice(&96.0f32.to_le_bytes());
    hdr.extend_from_slice(&96.0f32.to_le_bytes());
    push_emfplus_rec(&mut ep, 0x4001, 0, &hdr);

    // Hatch brush (slot 1, obj type 1)
    push_emfplus_rec(
        &mut ep,
        0x4008,
        (1 << 8) | 1,
        &u32s(&[0xDBC0_1002, 1, 2, 0xFFCC_2222, 0xFFEE_EEEE]),
    );
    // LinearGradient brush with 2 stops (slot 2, obj type 1)
    let mut grad = u32s(&[0xDBC0_1002, 4, 0x04, 0]);
    grad.extend_from_slice(&f32s(&[0.0, 0.0, 80.0, 80.0]));
    grad.extend_from_slice(&u32s(&[0xFFFF_0000, 0xFF00_00FF, 0xFFFF_0000, 0xFF00_00FF]));
    grad.extend_from_slice(&2u32.to_le_bytes());
    grad.extend_from_slice(&f32s(&[0.0, 1.0]));
    grad.extend_from_slice(&u32s(&[0xFFFF_0000, 0xFF00_00FF]));
    push_emfplus_rec(&mut ep, 0x4008, (1 << 8) | 2, &grad);

    // Dashed Pen (slot 3, obj type 2) with dash style flag 0x20 + solid brush
    let mut pen = u32s(&[0xDBC0_1002, 0, 0x20, 2]);
    pen.extend_from_slice(&2.0f32.to_le_bytes());
    pen.extend_from_slice(&1u32.to_le_bytes()); // dash style
    pen.extend_from_slice(&u32s(&[0xDBC0_1002, 0, 0xFF00_4488]));
    push_emfplus_rec(&mut ep, 0x4008, (2 << 8) | 3, &pen);

    // Save state (0x4021), transforms (SetWorldTransform 0x402A, Translate 0x402D, Scale 0x402E, Rotate 0x402F, Reset 0x402B)
    push_emfplus_rec(&mut ep, 0x4021, 0, &u32s(&[1]));
    push_emfplus_rec(&mut ep, 0x402A, 0, &f32s(&[1.0, 0.0, 0.0, 1.0, 2.0, 2.0]));
    push_emfplus_rec(&mut ep, 0x402D, 0, &f32s(&[1.0, 1.0]));
    push_emfplus_rec(&mut ep, 0x402E, 0, &f32s(&[1.0, 1.0]));
    push_emfplus_rec(&mut ep, 0x402F, 0, &f32s(&[0.0]));
    push_emfplus_rec(&mut ep, 0x402B, 0, &[]);

    // FillRects with hatch brush (0x400A) & gradient brush
    let mut fill_r = u32s(&[1]);
    fill_r.extend_from_slice(&1u32.to_le_bytes());
    fill_r.extend_from_slice(&f32s(&[4.0, 4.0, 30.0, 30.0]));
    push_emfplus_rec(&mut ep, 0x400A, 0, &fill_r);

    let mut fill_g = u32s(&[2]);
    fill_g.extend_from_slice(&1u32.to_le_bytes());
    fill_g.extend_from_slice(&f32s(&[40.0, 4.0, 30.0, 30.0]));
    push_emfplus_rec(&mut ep, 0x400A, 0, &fill_g);

    // DrawEllipse (0x400F), FillPie (0x4010), DrawPie (0x4011), DrawArc (0x4012)
    push_emfplus_rec(&mut ep, 0x400F, 3, &f32s(&[10.0, 40.0, 25.0, 25.0]));
    let mut pie_fill = u32s(&[0xFF22_AA22]);
    pie_fill.extend_from_slice(&f32s(&[0.0, 120.0, 45.0, 40.0, 25.0, 25.0]));
    push_emfplus_rec(&mut ep, 0x4010, 0x8000, &pie_fill);
    push_emfplus_rec(
        &mut ep,
        0x4011,
        3,
        &f32s(&[0.0, 90.0, 45.0, 40.0, 25.0, 25.0]),
    );
    push_emfplus_rec(
        &mut ep,
        0x4012,
        3,
        &f32s(&[0.0, 180.0, 10.0, 70.0, 30.0, 20.0]),
    );

    // DrawString (0x401C) + DrawDriverString (0x4036) + DrawRects (0x400B) + FillPolygon (0x400C)
    // + DrawLines (0x400D) + FillEllipse (0x400E) + SetPageTransform (0x4030) + MultiplyWorldTransform (0x402C)
    // + SetClipRect (0x4032) + ResetClip (0x4031) + Restore (0x4022)
    push_emfplus_rec(&mut ep, 0x402C, 0, &f32s(&[1.0, 0.0, 0.0, 1.0, 0.0, 0.0]));
    push_emfplus_rec(
        &mut ep,
        0x402C,
        0x2000,
        &f32s(&[1.0, 0.0, 0.0, 1.0, 0.0, 0.0]),
    );
    for unit in [2u16, 3, 4, 5, 6, 2] {
        push_emfplus_rec(&mut ep, 0x4030, unit, &f32s(&[1.0]));
    }
    for mode in 0u16..=4 {
        push_emfplus_rec(&mut ep, 0x4032, mode << 8, &f32s(&[0.0, 0.0, 100.0, 100.0]));
    }
    push_emfplus_rec(&mut ep, 0x4031, 0, &[]);

    let mut draw_rects = u32s(&[1]);
    draw_rects.extend_from_slice(&f32s(&[6.0, 6.0, 20.0, 20.0]));
    push_emfplus_rec(&mut ep, 0x400B, 3, &draw_rects);

    let mut fill_poly = u32s(&[0xFF88_44AA, 3]);
    fill_poly.extend_from_slice(&f32s(&[10.0, 50.0, 30.0, 50.0, 20.0, 70.0]));
    push_emfplus_rec(&mut ep, 0x400C, 0x8000, &fill_poly);

    let mut draw_lines = u32s(&[3]);
    draw_lines.extend_from_slice(&f32s(&[50.0, 50.0, 70.0, 50.0, 60.0, 70.0]));
    push_emfplus_rec(&mut ep, 0x400D, 0x2000 | 3, &draw_lines);

    let mut fill_ell = u32s(&[0xFFAA_8800]);
    fill_ell.extend_from_slice(&f32s(&[65.0, 65.0, 20.0, 20.0]));
    push_emfplus_rec(&mut ep, 0x400E, 0x8000, &fill_ell);

    let mut ds = u32s(&[0xFF00_0000, 0, 2]);
    ds.extend_from_slice(&f32s(&[5.0, 80.0, 60.0, 20.0]));
    for u in "Hi".encode_utf16() {
        ds.extend_from_slice(&u.to_le_bytes());
    }
    push_emfplus_rec(&mut ep, 0x401C, 0x8000, &ds);

    let mut dds = u32s(&[0xFF00_0000, 1, 0, 2]);
    for u in "Ok".encode_utf16() {
        dds.extend_from_slice(&u.to_le_bytes());
    }
    dds.extend_from_slice(&f32s(&[20.0, 90.0, 30.0, 90.0]));
    push_emfplus_rec(&mut ep, 0x4036, 0x8000, &dds);

    push_emfplus_rec(&mut ep, 0x4031, 0, &[]);
    push_emfplus_rec(&mut ep, 0x4022, 0, &u32s(&[1]));
    push_emfplus_rec(&mut ep, 0x4002, 0, &[]);

    let ep_emf = build_emf(
        [0, 0, 100, 100],
        [0, 0, 2646, 2646],
        &[make_emf_comment_emfplus(&ep)],
    );
    let ep_img = decode_raster_image(&ep_emf).expect("rich EMF+ decodes cleanly");
    assert!(ep_img.rgba8.as_chunks::<4>().0.iter().any(|px| px[3] > 0));
}

#[test]
fn truncated_emfplus_bitmap_rects_and_wmf_polypolygon_skip_safely_without_large_alloc() {
    let u32s = |vals: &[u32]| -> Vec<u8> {
        let mut out = Vec::with_capacity(vals.len() * 4);
        for v in vals {
            out.extend_from_slice(&v.to_le_bytes());
        }
        out
    };

    let mut ep = Vec::new();
    push_emfplus_rec(&mut ep, 0x4001, 0, &u32s(&[0xDBC0_1002, 1, 96, 96]));
    // Image object (type 5 in flags high byte) with 4096x4096 raw 32-bpp header and 0 pixel bytes.
    let mut trunc_img = u32s(&[0xDBC0_1002, 1, 4096, 4096, 16_384, 0x0026_200A, 0]);
    trunc_img.extend_from_slice(&[0u8; 4]);
    push_emfplus_rec(&mut ep, 0x4008, (5 << 8) | 1, &trunc_img);
    // FillRects (0x400A) and FillPolygon (0x400C) declaring u32::MAX entries with empty payload.
    push_emfplus_rec(&mut ep, 0x400A, 0x8000, &u32s(&[0xFFFF_0000, u32::MAX]));
    push_emfplus_rec(&mut ep, 0x400C, 0x8000, &u32s(&[0xFFFF_0000, u32::MAX]));
    push_emfplus_rec(&mut ep, 0x4002, 0, &[]);

    let ep_emf = build_emf(
        [0, 0, 50, 50],
        [0, 0, 1323, 1323],
        &[make_emf_comment_emfplus(&ep)],
    );
    let img = decode_raster_image(&ep_emf).expect("truncated EMF+ records must not OOM or fail");
    assert!(img.width_px > 0 && img.height_px > 0);

    // WMF META_POLYPOLYGON (0x0538) declaring 65535 polygons in a 2-byte parameter payload.
    let wmf = build_placeable_wmf(
        0,
        0,
        40,
        40,
        96,
        &[
            (0x020B, vec![0, 0]),
            (0x020C, vec![40, 40]),
            (0x0538, vec![u16::MAX]),
            (0x0324, vec![u16::MAX]), // META_POLYGON with 0 point bytes
        ],
    );
    let wmf_img = decode_raster_image(&wmf).expect("truncated WMF polygons must decode cleanly");
    assert!(wmf_img.width_px > 0 && wmf_img.height_px > 0);
}
