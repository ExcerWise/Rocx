use hayro_syntax::Pdf;

use super::extract_pdf_pages;
use crate::{ImportOptions, IoError};

#[test]
fn explicit_space_after_a_hyphen_survives_line_change() {
    for suffix in ["", " "] {
        let stream = format!("BT /F1 12 Tf 72 700 Td (left-{suffix}) Tj 0 -14 Td (right) Tj ET");
        let body = format!(
            "<< /Length {} >>\nstream\n{stream}\nendstream",
            stream.len()
        );
        let pdf = Pdf::new(build_pdf_with_objects(&[
            "<< /Type /Catalog /Pages 2 0 R >>",
            "<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Resources << /Font << /F1 5 0 R >> >> /Contents 4 0 R >>",
            &body,
            "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>",
        ])).unwrap();
        let pages = extract_pdf_pages(&pdf, &ImportOptions::default()).unwrap();
        assert_eq!(pages[0].spans[0].text, format!("left-{suffix}"));
    }
}

#[test]
fn rejects_cyclic_form_xobject_and_records_rules() {
    // 1) Cyclic Form XObject exceeding MAX_PDF_FORM_DEPTH.
    let cyclic_pdf = build_pdf_with_objects(&[
        "<< /Type /Catalog /Pages 2 0 R >>",
        "<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Resources << /XObject << /F1 4 0 R >> >> /Contents 5 0 R >>",
        "<< /Type /XObject /Subtype /Form /BBox [0 0 100 100] /Resources << /XObject << /F1 4 0 R >> >> /Length 6 >>\nstream\n/F1 Do\nendstream",
        "<< /Length 6 >>\nstream\n/F1 Do\nendstream",
    ]);
    let pdf = Pdf::new(cyclic_pdf).expect("valid pdf syntax");
    let err = extract_pdf_pages(&pdf, &ImportOptions::default())
        .expect_err("cyclic Form XObject must fail cleanly");
    assert!(matches!(err, IoError::LimitExceeded(_)), "got {err:?}");

    // 2) Stroke and thin filled rect rules.
    let rules_stream = "0 0 0 RG 1 w 72 700 m 300 700 l S 72 680 120 2 re f 72 600 1 40 re f";
    let rules_obj = format!(
        "<< /Length {} >>\nstream\n{rules_stream}\nendstream",
        rules_stream.len()
    );
    let rules_pdf = build_pdf_with_objects(&[
        "<< /Type /Catalog /Pages 2 0 R >>",
        "<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Contents 4 0 R >>",
        &rules_obj,
    ]);
    let pdf2 = Pdf::new(rules_pdf).expect("valid rules pdf");
    let pages = extract_pdf_pages(&pdf2, &ImportOptions::default()).expect("extract rules");
    assert_eq!(pages.len(), 1);
    assert_eq!(pages[0].rules.len(), 3);
    assert!(pages[0].rules[0].horizontal);
    assert!(pages[0].rules[1].horizontal);
    assert!(!pages[0].rules[2].horizontal);
    assert!(pages[0].rules[0].thickness_pt <= 4.0);
    assert!((pages[0].rules[0].x1 - pages[0].rules[0].x0) >= 8.0);
}

#[test]
fn enforces_form_depth_path_glyph_and_image_dimension_limits() {
    // 1) Non-cyclic Form XObject nesting exceeding MAX_PDF_FORM_DEPTH.
    let depth = crate::limits::MAX_PDF_FORM_DEPTH + 1;
    let first_form_id = 5_usize;
    let mut form_objs: Vec<String> = Vec::with_capacity(depth);
    for i in 0..depth {
        let obj_num = first_form_id + i;
        if i + 1 < depth {
            let next_num = obj_num + 1;
            form_objs.push(format!(
                    "<< /Type /XObject /Subtype /Form /BBox [0 0 100 100] /Resources << /XObject << /FN {next_num} 0 R >> >> /Length 6 >>\nstream\n/FN Do\nendstream"
                ));
        } else {
            form_objs.push(
                    "<< /Type /XObject /Subtype /Form /BBox [0 0 100 100] /Length 0 >>\nstream\n\nendstream"
                        .to_owned(),
                );
        }
    }
    let page_obj = format!(
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Resources << /XObject << /F0 {first_form_id} 0 R >> >> /Contents 4 0 R >>"
    );
    let mut objects: Vec<String> = vec![
        "<< /Type /Catalog /Pages 2 0 R >>".to_owned(),
        "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_owned(),
        page_obj,
        "<< /Length 6 >>\nstream\n/F0 Do\nendstream".to_owned(),
    ];
    objects.extend(form_objs);
    let refs: Vec<&str> = objects.iter().map(String::as_str).collect();
    let deep_pdf = Pdf::new(build_pdf_with_objects(&refs)).expect("valid deep form pdf");
    let err = extract_pdf_pages(&deep_pdf, &ImportOptions::default())
        .expect_err("deep non-cyclic Form XObjects must fail cleanly");
    assert!(matches!(err, IoError::LimitExceeded(_)), "got {err:?}");

    // 2) Exceeding MAX_PDF_PATHS_PER_PAGE.
    let mut path_stream = String::new();
    for _ in 0..=crate::limits::MAX_PDF_PATHS_PER_PAGE {
        path_stream.push_str("0 0 1 1 re f\n");
    }
    let path_obj = format!(
        "<< /Length {} >>\nstream\n{path_stream}\nendstream",
        path_stream.len()
    );
    let path_pdf = Pdf::new(build_pdf_with_objects(&[
        "<< /Type /Catalog /Pages 2 0 R >>",
        "<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Contents 4 0 R >>",
        &path_obj,
    ]))
    .expect("valid path pdf");
    let err = extract_pdf_pages(&path_pdf, &ImportOptions::default())
        .expect_err("excess path count must fail cleanly");
    assert!(matches!(err, IoError::LimitExceeded(_)), "got {err:?}");

    // 3) Exceeding MAX_PDF_GLYPHS_PER_PAGE.
    let glyphs = "A".repeat(crate::limits::MAX_PDF_GLYPHS_PER_PAGE + 1);
    let glyph_stream = format!("BT /F1 12 Tf 72 720 Td ({glyphs}) Tj ET");
    let glyph_obj = format!(
        "<< /Length {} >>\nstream\n{glyph_stream}\nendstream",
        glyph_stream.len()
    );
    let glyph_pdf = Pdf::new(build_pdf_with_objects(&[
            "<< /Type /Catalog /Pages 2 0 R >>",
            "<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Resources << /Font << /F1 << /Type /Font /Subtype /Type1 /BaseFont /Helvetica >> >> >> /Contents 4 0 R >>",
            &glyph_obj,
        ]))
        .expect("valid glyph pdf");
    let err = extract_pdf_pages(&glyph_pdf, &ImportOptions::default())
        .expect_err("excess glyph count must fail cleanly");
    assert!(matches!(err, IoError::LimitExceeded(_)), "got {err:?}");

    // 4) Exceeding MAX_IMAGE_DIMENSION_PX without decoding oversized raster buffer.
    let oversized_w = rocx_paint_ir::MAX_IMAGE_DIMENSION_PX + 1;
    let img_dict = format!(
        "<< /Type /XObject /Subtype /Image /Width {oversized_w} /Height 1 /ColorSpace /DeviceGray /BitsPerComponent 8 /Length 0 >>\nstream\n\nendstream"
    );
    let img_pdf = Pdf::new(build_pdf_with_objects(&[
            "<< /Type /Catalog /Pages 2 0 R >>",
            "<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Resources << /XObject << /Im1 4 0 R >> >> /Contents 5 0 R >>",
            &img_dict,
            "<< /Length 19 >>\nstream\n100 0 0 10 0 0 cm /Im1 Do\nendstream",
        ]))
        .expect("valid oversized image pdf");
    let err = extract_pdf_pages(&img_pdf, &ImportOptions::default())
        .expect_err("oversized image dimension must fail cleanly");
    assert!(matches!(err, IoError::LimitExceeded(_)), "got {err:?}");
}

#[test]
fn encodes_rgb_luma_alpha_and_stencil_images_to_png() {
    use super::{encode_raster_png, encode_stencil_png};
    use hayro_interpret::{ImageData, LumaData, RgbData};
    use rocx_paint_ir::Rgba8;

    let rgb_png = encode_raster_png(
        ImageData::Rgb(RgbData {
            data: vec![255, 0, 0, 0, 255, 0],
            width: 2,
            height: 1,
            interpolate: false,
            scale_factors: (1.0, 1.0),
        }),
        Some(LumaData {
            data: vec![128, 255],
            width: 2,
            height: 1,
            interpolate: false,
            scale_factors: (1.0, 1.0),
        }),
    )
    .expect("rgb+alpha png");
    let decoded_rgb = image::load_from_memory(&rgb_png)
        .expect("valid png")
        .to_rgba8();
    assert_eq!(decoded_rgb.dimensions(), (2, 1));
    assert_eq!(decoded_rgb.get_pixel(0, 0).0, [255, 0, 0, 128]);
    assert_eq!(decoded_rgb.get_pixel(1, 0).0, [0, 255, 0, 255]);

    let luma_png = encode_raster_png(
        ImageData::Luma(LumaData {
            data: vec![64, 200],
            width: 2,
            height: 1,
            interpolate: false,
            scale_factors: (1.0, 1.0),
        }),
        Some(LumaData {
            data: vec![100],
            width: 1,
            height: 1,
            interpolate: false,
            scale_factors: (1.0, 1.0),
        }),
    )
    .expect("luma+scaled-alpha png");
    let decoded_luma = image::load_from_memory(&luma_png)
        .expect("valid luma png")
        .to_rgba8();
    assert_eq!(decoded_luma.dimensions(), (2, 1));
    assert_eq!(decoded_luma.get_pixel(0, 0).0, [64, 64, 64, 100]);

    let stencil_png = encode_stencil_png(
        &LumaData {
            data: vec![255, 0],
            width: 2,
            height: 1,
            interpolate: false,
            scale_factors: (1.0, 1.0),
        },
        Rgba8::rgba(10, 20, 30, 255),
    )
    .expect("stencil png");
    let decoded_stencil = image::load_from_memory(&stencil_png)
        .expect("valid stencil png")
        .to_rgba8();
    assert_eq!(decoded_stencil.get_pixel(0, 0).0, [10, 20, 30, 255]);
    assert_eq!(decoded_stencil.get_pixel(1, 0).0, [10, 20, 30, 0]);
}

#[test]
fn rejects_non_cyclic_form_dag_bomb_within_depth_cap() {
    // 10-level non-cyclic DAG (within MAX_PDF_FORM_DEPTH=16), 4 calls per level => 4^10 visits.
    let levels = 10_usize;
    let first_form_id = 5_usize;
    let mut objs = vec![
        "<< /Type /Catalog /Pages 2 0 R >>".to_owned(),
        "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_owned(),
        format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Resources << /XObject << /F0 {first_form_id} 0 R >> >> /Contents 4 0 R >>"
        ),
        "<< /Length 6 >>\nstream\n/F0 Do\nendstream".to_owned(),
    ];
    for level in 0..levels {
        let next_id = first_form_id + level + 1;
        if level + 1 < levels {
            let body = "/FN Do /FN Do /FN Do /FN Do";
            objs.push(format!(
                    "<< /Type /XObject /Subtype /Form /BBox [0 0 100 100] /Resources << /XObject << /FN {next_id} 0 R >> >> /Length {} >>\nstream\n{body}\nendstream",
                    body.len()
                ));
        } else {
            objs.push(
                    "<< /Type /XObject /Subtype /Form /BBox [0 0 100 100] /Length 0 >>\nstream\n\nendstream"
                        .to_owned(),
                );
        }
    }
    let refs: Vec<&str> = objs.iter().map(String::as_str).collect();
    let dag_pdf = Pdf::new(build_pdf_with_objects(&refs)).expect("valid DAG pdf");
    let err = extract_pdf_pages(&dag_pdf, &ImportOptions::default())
        .expect_err("exponential Form DAG must trip prewalk invocation cap");
    assert!(matches!(err, IoError::LimitExceeded(_)), "got {err:?}");
}

#[test]
fn keeps_font_sync_past_invisible_and_hidden_ops_and_inherited_form_font() {
    // Tests:
    // 1) Hidden (F=2) and NoView (F=32) annotations containing text before visible page text,
    // 2) >32 invisible `3 Tr` runs on the page,
    // 3) Outer `/F1` (Type1 Courier-Bold with /Differences + /ToUnicode) inherited inside a Form XObject,
    // 4) Visible text after the 40 invisible ops still resolves /F1 family + bold + /Differences glyph.
    let form_stream = "BT 1 0 0 1 72 680 Tm (\\001) Tj ET";
    let form_obj = format!(
        "<< /Type /XObject /Subtype /Form /BBox [0 0 400 800] /Length {} >>\nstream\n{form_stream}\nendstream",
        form_stream.len()
    );
    let hidden_ap_stream = "BT /F1 12 Tf 72 750 Td (HIDDEN) Tj ET";
    let hidden_ap_obj = format!(
        "<< /Type /XObject /Subtype /Form /BBox [0 0 400 800] /Length {} >>\nstream\n{hidden_ap_stream}\nendstream",
        hidden_ap_stream.len()
    );
    let tounicode_cmap = concat!(
        "/CIDInit /ProcSet findresource begin\n",
        "12 dict begin begincmap\n",
        "1 begincodespacerange\n<00> <FF>\nendcodespacerange\n",
        "1 beginbfchar\n<01> <2605>\nendbfchar\n",
        "endcmap CMapName currentdict /CMap defineresource pop end end\n",
    );
    let cmap_obj = format!(
        "<< /Length {} >>\nstream\n{tounicode_cmap}\nendstream",
        tounicode_cmap.len()
    );

    let mut page_stream = String::from("BT /F1 12 Tf 3 Tr\n");
    for i in 0..40 {
        page_stream.push_str(&format!("1 0 0 1 72 {} Tm (ghost{i}) Tj\n", 500 - i));
    }
    page_stream
        .push_str("ET\nBT /F1 14 Tf 0 Tr 1 0 0 1 72 650 Tm (Visible\\001) Tj ET\n/Form1 Do\n");
    let page_stream_obj = format!(
        "<< /Length {} >>\nstream\n{page_stream}\nendstream",
        page_stream.len()
    );

    let pdf_bytes = build_pdf_with_objects(&[
        "<< /Type /Catalog /Pages 2 0 R >>",
        "<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Resources << /Font << /F1 5 0 R >> /XObject << /Form1 6 0 R >> >> /Annots [8 0 R 9 0 R] /Contents 4 0 R >>",
        &page_stream_obj,
        "<< /Type /Font /Subtype /Type1 /BaseFont /Courier-Bold /Encoding << /Type /Encoding /BaseEncoding /WinAnsiEncoding /Differences [1 /star] >> /ToUnicode 7 0 R >>",
        &form_obj,
        &cmap_obj,
        "<< /Type /Annot /Subtype /Widget /Rect [0 0 200 200] /F 2 /AP << /N 10 0 R >> >>",
        "<< /Type /Annot /Subtype /Widget /Rect [0 0 200 200] /F 32 /AP << /N 10 0 R >> >>",
        &hidden_ap_obj,
    ]);

    let pdf = Pdf::new(pdf_bytes).expect("valid sync pdf");
    let pages = extract_pdf_pages(&pdf, &ImportOptions::default()).expect("extract sync pdf");
    assert_eq!(pages.len(), 1);
    let texts: Vec<String> = pages[0].spans.iter().map(|s| s.text.clone()).collect();
    let visible_texts: Vec<&str> = pages[0]
        .spans
        .iter()
        .filter(|s| !s.invisible)
        .map(|s| s.text.as_str())
        .collect();
    let invisible_texts: Vec<&str> = pages[0]
        .spans
        .iter()
        .filter(|s| s.invisible)
        .map(|s| s.text.as_str())
        .collect();
    assert!(
        visible_texts.iter().any(|t| t.contains("Visible★")),
        "post-40-invisible text must retain /ToUnicode and style: {texts:?}"
    );
    assert!(
        visible_texts.contains(&"★"),
        "Form XObject must inherit outer /F1 font & /ToUnicode: {texts:?}"
    );
    assert!(
        !visible_texts
            .iter()
            .any(|t| t.contains("ghost") || t.contains("HIDDEN")),
        "invisible and Hidden/NoView annotation text must not be extracted as visible: {visible_texts:?}"
    );
    assert!(
        !texts.iter().any(|t| t.contains("HIDDEN")),
        "Hidden/NoView annotation text must not be extracted: {texts:?}"
    );
    assert!(
        invisible_texts.iter().any(|t| t.contains("ghost0")),
        "3 Tr OCR text must be preserved as invisible spans: {invisible_texts:?}"
    );
    for span in &pages[0].spans {
        assert_eq!(span.font_family, "Courier");
        assert!(
            span.bold,
            "Courier-Bold metadata must remain bold: {span:?}"
        );
    }
}

fn build_pdf_with_objects(objects: &[&str]) -> Vec<u8> {
    let mut pdf = Vec::from(b"%PDF-1.7\n".as_slice());
    let mut offsets = Vec::with_capacity(objects.len());
    for (idx, body) in objects.iter().enumerate() {
        offsets.push(pdf.len());
        let num = idx + 1;
        pdf.extend_from_slice(format!("{num} 0 obj\n{body}\nendobj\n").as_bytes());
    }
    let xref_pos = pdf.len();
    let total = objects.len() + 1;
    pdf.extend_from_slice(format!("xref\n0 {total}\n0000000000 65535 f \r\n").as_bytes());
    for off in offsets {
        pdf.extend_from_slice(format!("{off:010} 00000 n \r\n").as_bytes());
    }
    pdf.extend_from_slice(
        format!("trailer\n<< /Size {total} /Root 1 0 R >>\nstartxref\n{xref_pos}\n%%EOF\n")
            .as_bytes(),
    );
    pdf
}

#[test]
fn extracts_actual_text_marked_content_including_gid0_and_outlined_glyphs() {
    // Marked content with ActualText covering both outlined paths (e.g. .notdef/outlined glyph)
    // and whitespace ActualText separating spans.
    let page_stream = concat!(
        "/Span << /ActualText <FEFF0BA40BAE0BBF0BB4> >> BDC\n",
        "72 700 24 12 re f\n",
        "EMC\n",
        "/Span << /ActualText ( ) >> BDC\n",
        "98 700 4 12 re f\n",
        "EMC\n",
        "BT /F1 12 Tf 1 0 0 1 104 700 Tm (OK) Tj ET\n",
    );
    let page_stream_obj = format!(
        "<< /Length {} >>\nstream\n{page_stream}\nendstream",
        page_stream.len()
    );
    let pdf_bytes = build_pdf_with_objects(&[
        "<< /Type /Catalog /Pages 2 0 R >>",
        "<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Resources << /Font << /F1 5 0 R >> >> /Contents 4 0 R >>",
        &page_stream_obj,
        "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /Encoding /WinAnsiEncoding >>",
    ]);
    let pdf = Pdf::new(pdf_bytes).expect("valid ActualText pdf");
    let pages = extract_pdf_pages(&pdf, &ImportOptions::default()).expect("extract");
    assert_eq!(pages.len(), 1);
    assert_eq!(pages[0].spans.len(), 2, "got spans: {:?}", pages[0].spans);
    assert_eq!(pages[0].spans[0].text, "தமிழ");
    assert_eq!(pages[0].spans[1].text, "OK");
    assert!(pages[0].spans[1].preceded_by_space);
}

#[test]
fn truncates_excess_images_gracefully_with_dropped_count() {
    let img_obj = "<< /Type /XObject /Subtype /Image /Width 1 /Height 1 /ColorSpace /DeviceGray /BitsPerComponent 8 /Length 1 >>\nstream\n\x00\nendstream";
    let total = crate::limits::MAX_PDF_IMAGES + 3;
    let mut page_stream = String::from("BT /F1 12 Tf 1 0 0 1 72 720 Tm (Keep) Tj ET\n");
    for _ in 0..total {
        page_stream.push_str("q 10 0 0 10 72 600 cm /Im1 Do Q\n");
    }
    let page_stream_obj = format!(
        "<< /Length {} >>\nstream\n{page_stream}\nendstream",
        page_stream.len()
    );
    let pdf_bytes = build_pdf_with_objects(&[
        "<< /Type /Catalog /Pages 2 0 R >>",
        "<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Resources << /Font << /F1 5 0 R >> /XObject << /Im1 6 0 R >> >> /Contents 4 0 R >>",
        &page_stream_obj,
        "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /Encoding /WinAnsiEncoding >>",
        img_obj,
    ]);
    let pdf = Pdf::new(pdf_bytes.clone()).expect("valid many-image pdf");
    let (pages, dropped, _) =
        super::extract_pdf_pages_with_dropped_images(&pdf, &ImportOptions::default())
            .expect("excess images must degrade gracefully");
    assert_eq!(dropped, 3);
    assert_eq!(pages[0].images.len(), crate::limits::MAX_PDF_IMAGES);

    let imported = crate::pdf_import::import_pdf_to_docx(&pdf_bytes, &ImportOptions::default())
        .expect("import_pdf_to_docx succeeds with warning");
    assert!(
        imported
            .warnings
            .iter()
            .any(|w| w.kind == rocx_contracts::ImportWarningKind::Loss
                && w.message.contains("MAX_PDF_IMAGES")),
        "expected Loss warning, got {:?}",
        imported.warnings
    );
}

#[test]
fn records_followed_by_space_and_from_actual_text_flags() {
    let stream = concat!(
        "BT /F1 12 Tf 72 700 Td (and/ ) Tj 0 -14 Td (or) Tj ET\n",
        "/Span << /ActualText (Hello) >> BDC 72 660 24 12 re f EMC\n",
        "/Span << /ActualText ( ) >> BDC 96 660 4 12 re f EMC\n",
        "BT /F1 12 Tf 100 660 Td (world) Tj ET\n",
    );
    let body = format!(
        "<< /Length {} >>\nstream\n{stream}\nendstream",
        stream.len()
    );
    let pdf_bytes = build_pdf_with_objects(&[
        "<< /Type /Catalog /Pages 2 0 R >>",
        "<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Resources << /Font << /F1 5 0 R >> >> /Contents 4 0 R >>",
        &body,
        "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /Encoding /WinAnsiEncoding >>",
    ]);
    let pdf = Pdf::new(pdf_bytes).expect("valid pdf");
    let pages = extract_pdf_pages(&pdf, &ImportOptions::default()).expect("extract");
    let spans = &pages[0].spans;
    assert_eq!(spans.len(), 4, "got {spans:?}");
    assert_eq!(spans[0].text, "and/");
    assert!(spans[0].followed_by_space);
    assert!(!spans[0].from_actual_text);
    assert_eq!(spans[2].text, "Hello");
    assert!(spans[2].from_actual_text);
    assert!(spans[2].followed_by_space);
    assert_eq!(spans[3].text, "world");
    assert!(!spans[3].from_actual_text);
}

#[test]
fn rtl_or_actual_text_hyphen_span_sets_followed_by_space_without_mutating_text() {
    let stream = concat!(
        "/Span << /ActualText <FEFF06860627067E0020062F064806450020002D> >> BDC 100 700 40 12 re f EMC\n",
        "/Span << /ActualText ( ) >> BDC 140 700 4 12 re f EMC\n",
        "BT /F1 12 Tf 144 700 Td (1379) Tj ET\n",
    );
    let body = format!(
        "<< /Length {} >>\nstream\n{stream}\nendstream",
        stream.len()
    );
    let pdf_bytes = build_pdf_with_objects(&[
        "<< /Type /Catalog /Pages 2 0 R >>",
        "<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Resources << /Font << /F1 5 0 R >> >> /Contents 4 0 R >>",
        &body,
        "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /Encoding /WinAnsiEncoding >>",
    ]);
    let pdf = Pdf::new(pdf_bytes).expect("valid pdf");
    let pages = extract_pdf_pages(&pdf, &ImportOptions::default()).expect("extract");
    let spans = &pages[0].spans;
    assert_eq!(spans.len(), 2, "got {spans:?}");
    assert!(spans[0].from_actual_text);
    assert!(spans[0].followed_by_space);
    assert!(
        spans[0].text.ends_with('-'),
        "must not append trailing space: {:?}",
        spans[0].text
    );
    assert_eq!(spans[1].text, "1379");
}

#[test]
fn shared_full_bfrange_tounicode_font_decodes_fast_across_pages() {
    let tounicode = concat!(
        "/CIDInit /ProcSet findresource begin\n",
        "12 dict begin begincmap\n",
        "1 begincodespacerange\n<0000> <FFFF>\nendcodespacerange\n",
        "1 beginbfrange\n<0000> <FFFF> <0000>\nendbfrange\n",
        "endcmap CMapName currentdict /CMap defineresource pop end end\n",
    );
    let cmap_obj = format!(
        "<< /Length {} >>\nstream\n{tounicode}\nendstream",
        tounicode.len()
    );
    let mut page_stream = String::new();
    for i in 0..100 {
        page_stream.push_str(&format!(
            "BT /F1 10 Tf 1 0 0 1 72 {} Tm [<004100420043>] TJ ET\n",
            720 - (i % 60) * 10
        ));
    }
    let page_stream_obj = format!(
        "<< /Length {} >>\nstream\n{page_stream}\nendstream",
        page_stream.len()
    );
    let pdf_bytes = build_pdf_with_objects(&[
        "<< /Type /Catalog /Pages 2 0 R >>",
        "<< /Type /Pages /Kids [3 0 R 4 0 R 5 0 R 6 0 R] /Count 4 >>",
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Resources << /Font << /F1 8 0 R >> >> /Contents 7 0 R >>",
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Resources << /Font << /F1 8 0 R >> >> /Contents 7 0 R >>",
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Resources << /Font << /F1 8 0 R >> >> /Contents 7 0 R >>",
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Resources << /Font << /F1 8 0 R >> >> /Contents 7 0 R >>",
        &page_stream_obj,
        "<< /Type /Font /Subtype /Type0 /BaseFont /TestFont /Encoding /Identity-H /DescendantFonts [9 0 R] /ToUnicode 10 0 R >>",
        "<< /Type /Font /Subtype /CIDFontType2 /BaseFont /TestFont >>",
        &cmap_obj,
    ]);
    let pdf = Pdf::new(pdf_bytes).expect("valid full-bfrange pdf");
    let start = std::time::Instant::now();
    let pages = extract_pdf_pages(&pdf, &ImportOptions::default()).expect("extract");
    let elapsed = start.elapsed();
    assert_eq!(pages.len(), 4);
    for page in &pages {
        assert!(
            page.spans.iter().any(|s| s.text.contains("ABC")),
            "expected decoded ABC, got {:?}",
            page.spans.first()
        );
    }
    assert!(
        elapsed < std::time::Duration::from_secs(5),
        "shared full-bfrange extraction took too long: {elapsed:?}"
    );
}

#[test]
fn jpeg_dct_passthrough_preserves_bytes_and_bilevel_encodes_l1_png() {
    use image::ExtendedColorType;
    use image::codecs::jpeg::JpegEncoder;
    use rocx_paint_ir::decode_raster_image;

    let (w, h) = (16_u32, 16_u32);
    let rgb = vec![120_u8; (w * h * 3) as usize];
    let mut jpeg = Vec::new();
    JpegEncoder::new_with_quality(&mut jpeg, 85)
        .encode(&rgb, w, h, ExtendedColorType::Rgb8)
        .expect("encode jpeg");

    let mut pdf_bytes = Vec::from(b"%PDF-1.7\n".as_slice());
    let mut offsets = Vec::new();
    let push_obj = |buf: &mut Vec<u8>, offs: &mut Vec<usize>, num: usize, body: &[u8]| {
        offs.push(buf.len());
        buf.extend_from_slice(format!("{num} 0 obj\n").as_bytes());
        buf.extend_from_slice(body);
        buf.extend_from_slice(b"\nendobj\n");
    };
    push_obj(
        &mut pdf_bytes,
        &mut offsets,
        1,
        b"<< /Type /Catalog /Pages 2 0 R >>",
    );
    push_obj(
        &mut pdf_bytes,
        &mut offsets,
        2,
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
    );
    push_obj(
        &mut pdf_bytes,
        &mut offsets,
        3,
        b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Resources << /XObject << /Im1 5 0 R >> >> /Contents 4 0 R >>",
    );
    let content = b"q 100 0 0 100 50 500 cm /Im1 Do Q";
    push_obj(
        &mut pdf_bytes,
        &mut offsets,
        4,
        format!(
            "<< /Length {} >>\nstream\n{}\nendstream",
            content.len(),
            String::from_utf8_lossy(content)
        )
        .as_bytes(),
    );
    let mut img_body = format!(
        "<< /Type /XObject /Subtype /Image /Width {w} /Height {h} /ColorSpace /DeviceRGB /BitsPerComponent 8 /Filter /DCTDecode /Length {} >>\nstream\n",
        jpeg.len()
    )
    .into_bytes();
    img_body.extend_from_slice(&jpeg);
    img_body.extend_from_slice(b"\nendstream");
    push_obj(&mut pdf_bytes, &mut offsets, 5, &img_body);
    let xref = pdf_bytes.len();
    pdf_bytes.extend_from_slice(
        format!("xref\n0 {}\n0000000000 65535 f\r\n", offsets.len() + 1).as_bytes(),
    );
    for off in offsets {
        pdf_bytes.extend_from_slice(format!("{off:010} 00000 n\r\n").as_bytes());
    }
    pdf_bytes.extend_from_slice(
        format!(
            "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n",
            6
        )
        .as_bytes(),
    );

    let pdf = Pdf::new(pdf_bytes).expect("valid jpeg pdf");
    let pages = extract_pdf_pages(&pdf, &ImportOptions::default()).expect("extract jpeg");
    assert_eq!(pages[0].images.len(), 1);
    assert_eq!(
        pages[0].images[0].png_bytes, jpeg,
        "DCT JPEG must pass through verbatim"
    );
    let decoded_jpg = decode_raster_image(&pages[0].images[0].png_bytes).expect("decode jpeg");
    assert_eq!((decoded_jpg.width_px, decoded_jpg.height_px), (w, h));

    // Bi-level 64x64 luma image encodes as 1-bit grayscale PNG and round-trips exact pixels.
    let (bw, bh) = (64_u32, 64_u32);
    let luma: Vec<u8> = (0..(bw * bh))
        .map(|i| if (i / bw + i) % 2 == 0 { 255 } else { 0 })
        .collect();
    let png = super::image_encode::encode_bilevel_l1_png(&luma, bw, bh).expect("encode L1 png");
    assert_eq!(png[24], 1, "expected PNG bit depth 1");
    assert_eq!(png[25], 0, "expected PNG grayscale color type 0");
    assert!(
        png.len() < luma.len() / 2,
        "expected compact L1 PNG, got {} bytes",
        png.len()
    );
    let decoded_bw = decode_raster_image(&png).expect("decode L1 png");
    assert_eq!((decoded_bw.width_px, decoded_bw.height_px), (bw, bh));
    for (i, &expected) in luma.iter().enumerate() {
        assert_eq!(decoded_bw.rgba8[i * 4], expected, "pixel mismatch at {i}");
    }
}

#[test]
fn single_glyph_arabic_lam_alef_ligature_imports_logical_order() {
    let tounicode = concat!(
        "/CIDInit /ProcSet findresource begin\n",
        "12 dict begin begincmap\n",
        "1 begincodespacerange\n<00> <FF>\nendcodespacerange\n",
        "1 beginbfchar\n<01> <06440627>\nendbfchar\n",
        "endcmap CMapName currentdict /CMap defineresource pop end end\n",
    );
    let cmap_obj = format!(
        "<< /Length {} >>\nstream\n{tounicode}\nendstream",
        tounicode.len()
    );
    let stream = "BT /F1 12 Tf 1 0 0 1 200 700 Tm (\\001) Tj ET";
    let stream_obj = format!(
        "<< /Length {} >>\nstream\n{stream}\nendstream",
        stream.len()
    );
    let pdf_bytes = build_pdf_with_objects(&[
        "<< /Type /Catalog /Pages 2 0 R >>",
        "<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Resources << /Font << /F1 5 0 R >> >> /Contents 4 0 R >>",
        &stream_obj,
        "<< /Type /Font /Subtype /Type1 /BaseFont /Arial /ToUnicode 6 0 R >>",
        &cmap_obj,
    ]);
    let imported =
        crate::pdf_import::import_pdf_to_docx(&pdf_bytes, &ImportOptions::default()).unwrap();
    let xml =
        String::from_utf8(rocx_store::serialize_ooxml_part(imported.package.main_part()).unwrap())
            .unwrap();
    assert!(
        xml.contains("\u{0644}\u{0627}"),
        "expected logical lam-alef (لا), got: {xml}"
    );
}

#[test]
fn outlined_faux_bold_overlay_stays_visible_while_3tr_stays_ocr_layer() {
    use rocx_fonts::{DiscoveryMode, FontRegistry};
    use rocx_paint_ir::Rgba8;

    use crate::pdf_export::export_document_to_pdf;
    use crate::pdf_import::docx_builder::build_docx_from_structure;
    use crate::pdf_import::structure::{DocBlock, DocParagraph, DocRun, StructuredDocument};
    use crate::{ExportContext, ExportOptions};

    let make_run = |text: &str, bold: bool| DocRun {
        text: text.to_owned(),
        font_family: "Carlito".to_owned(),
        font_size_pt: 12.0,
        bold,
        italic: false,
        underline: false,
        hidden: false,
        color: Rgba8::BLACK,
    };
    let make_para = |runs: Vec<DocRun>| {
        DocBlock::Paragraph(DocParagraph {
            heading_level: None,
            is_ocr_layer: false,
            runs,
            align: None,
            indent_left_pt: 0.0,
            indent_hanging_pt: 0.0,
            indent_first_line_pt: 0.0,
            line_spacing_pt: None,
            space_before_pt: 0.0,
            space_after_pt: 6.0,
            top_border: None,
            bottom_border: None,
        })
    };
    let doc = StructuredDocument {
        page_width_pt: 612.0,
        page_height_pt: 792.0,
        margins_pt: None,
        blocks: vec![
            make_para(vec![make_run("HeadingBold", true)]),
            make_para(vec![make_run("BodyRegular", false)]),
        ],
        warnings: Vec::new(),
    };
    let built = build_docx_from_structure(&doc, &ImportOptions::default()).expect("build docx");
    let fonts = FontRegistry::new(DiscoveryMode::BundledOnly);
    let ctx = ExportContext {
        package: &built.package,
        layout: None,
        fonts: Some(&fonts),
    };
    let (pdf_bytes, _) = export_document_to_pdf(&ctx, &ExportOptions::default()).expect("export");
    let reloaded = crate::pdf_import::import_pdf_to_docx(&pdf_bytes, &ImportOptions::default())
        .expect("reload");
    let xml =
        String::from_utf8(rocx_store::serialize_ooxml_part(reloaded.package.main_part()).unwrap())
            .unwrap();
    let idx_bold = xml.find("HeadingBold").expect("HeadingBold present");
    let idx_body = xml.find("BodyRegular").expect("BodyRegular present");
    assert!(
        idx_bold < idx_body,
        "HeadingBold must stay before BodyRegular: {xml}"
    );
    assert!(
        !xml.contains("PdfOcrLayer"),
        "visible bold text must not become PdfOcrLayer: {xml}"
    );

    // True 3 Tr OCR text over a glyph-sized filled path MUST remain invisible.
    let stream =
        "q 0.2 0.2 0.2 rg 70 595 100 14 re f Q\nBT /F1 12 Tf 3 Tr 72 600 Td (TrueOcr) Tj ET";
    let stream_obj = format!(
        "<< /Length {} >>\nstream\n{stream}\nendstream",
        stream.len()
    );
    let ocr_pdf = build_pdf_with_objects(&[
        "<< /Type /Catalog /Pages 2 0 R >>",
        "<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Resources << /Font << /F1 << /Type /Font /Subtype /Type1 /BaseFont /Helvetica >> >> >> /Contents 4 0 R >>",
        &stream_obj,
    ]);
    let ocr_imported = crate::pdf_import::import_pdf_to_docx(&ocr_pdf, &ImportOptions::default())
        .expect("import 3Tr");
    let ocr_xml = String::from_utf8(
        rocx_store::serialize_ooxml_part(ocr_imported.package.main_part()).unwrap(),
    )
    .unwrap();
    assert!(
        ocr_xml.contains(r#"<w:pStyle w:val="PdfOcrLayer"/>"#),
        "3 Tr text over filled path must remain PdfOcrLayer: {ocr_xml}"
    );
}

#[test]
fn rotated_vertical_margin_text_separates_from_horizontal_body_and_italic_stays_horizontal() {
    // 90 deg CCW rotated English watermark at x=14 plus horizontal body prose + italic skew line.
    let stream = concat!(
        "BT /F1 9 Tf 0 1 -1 0 14 42 Tm ([ Downloaded from test.example ]) Tj ET\n",
        "BT /F1 11 Tf 1 0 0 1 72 600 Tm (First horizontal sentence.) Tj ET\n",
        "BT /F1 11 Tf 1 0 0.33 1 72 580 Tm (Italic skew line.) Tj ET"
    );
    let stream_obj = format!(
        "<< /Length {} >>\nstream\n{stream}\nendstream",
        stream.len()
    );
    let pdf_bytes = build_pdf_with_objects(&[
        "<< /Type /Catalog /Pages 2 0 R >>",
        "<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Resources << /Font << /F1 << /Type /Font /Subtype /Type1 /BaseFont /Helvetica >> >> >> /Contents 4 0 R >>",
        &stream_obj,
    ]);
    let pdf = Pdf::new(pdf_bytes).expect("valid rotated pdf");
    let pages = extract_pdf_pages(&pdf, &ImportOptions::default()).expect("extract");
    assert_eq!(pages.len(), 1);
    let rotated: Vec<_> = pages[0]
        .spans
        .iter()
        .filter(|s| s.vertical_dir == 1)
        .collect();
    assert!(!rotated.is_empty(), "expected vertical_dir == 1 spans");
    let skew_span = pages[0]
        .spans
        .iter()
        .find(|s| s.text.contains("Italic"))
        .expect("italic skew span");
    assert_eq!(
        skew_span.vertical_dir, 0,
        "italic skew must remain horizontal"
    );

    let doc = crate::pdf_import::structure::reconstruct_document(
        &pages,
        &crate::CancellationToken::new(),
    )
    .expect("reconstruct");
    let texts: Vec<String> = doc
        .blocks
        .iter()
        .filter_map(|b| match b {
            crate::pdf_import::structure::DocBlock::Paragraph(p) => {
                Some(p.runs.iter().map(|r| r.text.as_str()).collect())
            }
            _ => None,
        })
        .collect();
    assert!(
        texts
            .iter()
            .any(|t| t.contains("First horizontal sentence.")),
        "horizontal prose must stay intact: {texts:?}"
    );
    assert!(
        texts
            .iter()
            .any(|t| t.contains("[ Downloaded from test.example ]")),
        "rotated margin watermark must stay intact: {texts:?}"
    );
    let margins = doc.margins_pt.expect("margins inferred");
    assert!(
        margins.left >= 70.0,
        "rotated margin watermark at x=14 must not collapse left margin: {margins:?}"
    );
}

#[test]
fn deduplicates_three_pass_overprinted_faux_bold_text() {
    let stream = concat!(
        "BT /F1 12 Tf 1 0 0 1 72 700 Tm (Asignatura:) Tj ET\n",
        "BT /F1 12 Tf 1 0 0 1 72 680 Tm (Informatica) Tj ET\n",
        "BT /F1 12 Tf 1 0 0 1 72.10 700 Tm (Asignatura:) Tj ET\n",
        "BT /F1 12 Tf 1 0 0 1 72.10 680 Tm (Informatica) Tj ET\n",
        "BT /F1 12 Tf 1 0 0 1 72.11 700 Tm (Asignatura:) Tj ET\n",
        "BT /F1 12 Tf 1 0 0 1 72.11 680 Tm (Informatica) Tj ET\n",
    );
    let body = format!(
        "<< /Length {} >>\nstream\n{stream}\nendstream",
        stream.len()
    );
    let pdf = Pdf::new(build_pdf_with_objects(&[
        "<< /Type /Catalog /Pages 2 0 R >>",
        "<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Resources << /Font << /F1 5 0 R >> >> /Contents 4 0 R >>",
        &body,
        "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>",
    ]))
    .expect("valid pdf");
    let pages = extract_pdf_pages(&pdf, &ImportOptions::default()).expect("extract");
    let texts: Vec<&str> = pages[0].spans.iter().map(|s| s.text.as_str()).collect();
    assert_eq!(texts, vec!["Asignatura:", "Informatica"]);
}

#[test]
fn stroke_before_fill_deduplicates_and_keeps_fill_color() {
    let stream = concat!(
        "1 0 0 RG 0 0 1 rg\n",
        "BT /F1 14 Tf 1 Tr 1 0 0 1 72 700 Tm (Outlined) Tj ET\n",
        "BT /F1 14 Tf 0 Tr 1 0 0 1 72 680 Tm (Other) Tj ET\n",
        "BT /F1 14 Tf 0 Tr 1 0 0 1 72 700 Tm (Outlined) Tj ET\n",
    );
    let body = format!(
        "<< /Length {} >>\nstream\n{stream}\nendstream",
        stream.len()
    );
    let pdf = Pdf::new(build_pdf_with_objects(&[
        "<< /Type /Catalog /Pages 2 0 R >>",
        "<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Resources << /Font << /F1 5 0 R >> >> /Contents 4 0 R >>",
        &body,
        "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>",
    ]))
    .expect("valid pdf");
    let pages = extract_pdf_pages(&pdf, &ImportOptions::default()).expect("extract");
    let outlined: Vec<_> = pages[0]
        .spans
        .iter()
        .filter(|s| s.text == "Outlined")
        .collect();
    assert_eq!(outlined.len(), 1, "spans={:?}", pages[0].spans);
    assert_eq!(outlined[0].color, rocx_paint_ir::Rgba8::rgb(0, 0, 255));
}

#[test]
fn preserves_adjacent_identical_glyphs_and_repeated_words() {
    let stream = concat!(
        "BT /F1 12 Tf 1 0 0 1 72 700 Tm (l) Tj ET\n",
        "BT /F1 12 Tf 1 0 0 1 75 700 Tm (l) Tj ET\n",
        "BT /F1 12 Tf 1 0 0 1 100 700 Tm (no) Tj ET\n",
        "BT /F1 12 Tf 1 0 0 1 130 700 Tm (no) Tj ET\n",
    );
    let body = format!(
        "<< /Length {} >>\nstream\n{stream}\nendstream",
        stream.len()
    );
    let pdf = Pdf::new(build_pdf_with_objects(&[
        "<< /Type /Catalog /Pages 2 0 R >>",
        "<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Resources << /Font << /F1 5 0 R >> >> /Contents 4 0 R >>",
        &body,
        "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>",
    ]))
    .expect("valid pdf");
    let pages = extract_pdf_pages(&pdf, &ImportOptions::default()).expect("extract");
    let texts: Vec<&str> = pages[0].spans.iter().map(|s| s.text.as_str()).collect();
    assert_eq!(texts, vec!["l", "l", "no", "no"]);
}

#[test]
fn tagged_pdf_stroke_before_fill_deduplicates_cleanly() {
    let stream = concat!(
        "/P <</MCID 0>> BDC 1 0 0 RG BT /F1 14 Tf 1 Tr 1 0 0 1 72 700 Tm (Title) Tj ET EMC\n",
        "/P <</MCID 1>> BDC 0 0 1 rg BT /F1 14 Tf 0 Tr 1 0 0 1 72 700 Tm (Title) Tj ET EMC\n",
    );
    let body = format!(
        "<< /Length {} >>\nstream\n{stream}\nendstream",
        stream.len()
    );
    let pdf_bytes = build_pdf_with_objects(&[
        "<< /Type /Catalog /Pages 2 0 R /StructTreeRoot 6 0 R >>",
        "<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Resources << /Font << /F1 5 0 R >> >> /Contents 4 0 R >>",
        &body,
        "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>",
        "<< /Type /StructTreeRoot /K [7 0 R 8 0 R] >>",
        "<< /Type /StructElem /S /P /Pg 3 0 R /K 0 >>",
        "<< /Type /StructElem /S /P /Pg 3 0 R /K 1 >>",
    ]);
    let imported = crate::pdf_import::import_pdf_to_docx(&pdf_bytes, &ImportOptions::default())
        .expect("import tagged pdf");
    let xml =
        String::from_utf8(rocx_store::serialize_ooxml_part(imported.package.main_part()).unwrap())
            .unwrap();
    assert_eq!(xml.matches("Title").count(), 1, "{xml}");
}

#[test]
fn preserves_repeated_zero_width_format_characters_at_same_position() {
    let stream = concat!(
        "/Span <</ActualText <FEFF2060>>> BDC BT /F1 12 Tf 1 0 0 1 72 700 Tm (a) Tj ET EMC\n",
        "/Span <</ActualText <FEFF2060>>> BDC BT /F1 12 Tf 1 0 0 1 72 700 Tm (a) Tj ET EMC\n",
        "/Span <</ActualText <FEFF00AD>>> BDC BT /F1 12 Tf 1 0 0 1 72 700 Tm (a) Tj ET EMC\n",
        "/Span <</ActualText <FEFF00AD>>> BDC BT /F1 12 Tf 1 0 0 1 72 700 Tm (a) Tj ET EMC\n",
    );
    let body = format!(
        "<< /Length {} >>\nstream\n{stream}\nendstream",
        stream.len()
    );
    let pdf = Pdf::new(build_pdf_with_objects(&[
        "<< /Type /Catalog /Pages 2 0 R >>",
        "<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Resources << /Font << /F1 5 0 R >> >> /Contents 4 0 R >>",
        &body,
        "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>",
    ]))
    .expect("valid pdf");
    let pages = extract_pdf_pages(&pdf, &ImportOptions::default()).expect("extract");
    let texts: Vec<&str> = pages[0].spans.iter().map(|s| s.text.as_str()).collect();
    assert_eq!(texts, vec!["\u{2060}", "\u{2060}", "\u{00AD}", "\u{00AD}"]);
}

#[test]
fn filters_off_clip_ghost_text_while_keeping_visible_and_ocr_text() {
    let stream = concat!(
        "q 50 700 40 20 re W* n BT /F1 12 Tf 1 0 0 1 120 705 Tm (GhostOffClip) Tj ET Q\n",
        "q 100 700 200 20 re W* n BT /F1 12 Tf 1 0 0 1 120 705 Tm (VisibleTitle) Tj ET Q\n",
        "q 50 700 40 20 re W* n BT /F1 12 Tf 3 Tr 1 0 0 1 120 705 Tm (OcrKept) Tj ET Q\n",
    );
    let body = format!(
        "<< /Length {} >>\nstream\n{stream}\nendstream",
        stream.len()
    );
    let pdf = Pdf::new(build_pdf_with_objects(&[
        "<< /Type /Catalog /Pages 2 0 R >>",
        "<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Resources << /Font << /F1 5 0 R >> >> /Contents 4 0 R >>",
        &body,
        "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>",
    ]))
    .expect("valid pdf");
    let pages = extract_pdf_pages(&pdf, &ImportOptions::default()).expect("extract");
    let texts: Vec<&str> = pages[0].spans.iter().map(|s| s.text.as_str()).collect();
    assert_eq!(texts, vec!["VisibleTitle", "OcrKept"]);
}

#[test]
fn deduplicates_tiled_clip_strip_straddling_glyph_and_shifted_pass() {
    // Strip 1 clips at x=110 (straddling 'd' in "Aplicada" at x=72, 12pt Helvetica),
    // Strip 2 starts at x=106 with a +0.10pt shifted pass.
    let stream = concat!(
        "q 0 0 110 792 re W n BT /F1 12 Tf 1 0 0 1 72 700 Tm (Aplicada) Tj ET Q\n",
        "q 106 0 200 792 re W n BT /F1 12 Tf 1 0 0 1 72.10 700 Tm (Aplicada) Tj ET Q\n",
    );
    let body = format!(
        "<< /Length {} >>\nstream\n{stream}\nendstream",
        stream.len()
    );
    let pdf = Pdf::new(build_pdf_with_objects(&[
        "<< /Type /Catalog /Pages 2 0 R >>",
        "<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Resources << /Font << /F1 5 0 R >> >> /Contents 4 0 R >>",
        &body,
        "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>",
    ]))
    .expect("valid tiled-strip pdf");
    let pages = extract_pdf_pages(&pdf, &ImportOptions::default()).expect("extract");
    let combined: String = pages[0].spans.iter().map(|s| s.text.as_str()).collect();
    assert_eq!(combined, "Aplicada", "spans={:?}", pages[0].spans);
}

#[test]
fn preserves_isolated_interior_colliding_glyph_between_unrelated_words() {
    // In 12pt Helvetica: "arti" = 16.668pt, "St" = 11.340pt, so x=105.328 places
    // 'u' in "Studierende" directly atop 'u' in "artium" at x=100 while neighbors differ.
    let stream = concat!(
        "BT /F1 12 Tf 1 0 0 1 100 700 Tm (artium) Tj ET\n",
        "BT /F1 12 Tf 1 0 0 1 105.328 700 Tm (Studierende) Tj ET\n",
    );
    let body = format!(
        "<< /Length {} >>\nstream\n{stream}\nendstream",
        stream.len()
    );
    let pdf = Pdf::new(build_pdf_with_objects(&[
        "<< /Type /Catalog /Pages 2 0 R >>",
        "<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Resources << /Font << /F1 5 0 R >> >> /Contents 4 0 R >>",
        &body,
        "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>",
    ]))
    .expect("valid pdf");
    let pages = extract_pdf_pages(&pdf, &ImportOptions::default()).expect("extract");
    let texts: Vec<&str> = pages[0].spans.iter().map(|s| s.text.as_str()).collect();
    assert_eq!(
        texts,
        vec!["artium", "Studierende"],
        "spans={:?}",
        pages[0].spans
    );
}

#[test]
fn clips_off_page_pasteboard_text_and_clipped_out_images() {
    let img_obj = "<< /Type /XObject /Subtype /Image /Width 1 /Height 1 /ColorSpace /DeviceGray /BitsPerComponent 8 /Length 1 >>\nstream\n\x00\nendstream";
    let form_stream = "q 50 0 0 50 200 200 cm /Im1 Do Q";
    let form_obj = format!(
        "<< /Type /XObject /Subtype /Form /BBox [0 0 100 100] /Resources << /XObject << /Im1 6 0 R >> >> /Length {} >>\nstream\n{form_stream}\nendstream",
        form_stream.len()
    );
    let page_stream = concat!(
        "BT /F1 12 Tf 1 0 0 1 72 700 Tm (OnPage) Tj ET\n",
        "BT /F1 12 Tf 1 0 0 1 800 700 Tm (OffPasteboard) Tj ET\n",
        "BT /F1 12 Tf 3 Tr 1 0 0 1 800 680 Tm (OffOcr) Tj ET\n",
        "q /Fm1 Do Q\n",
    );
    let page_stream_obj = format!(
        "<< /Length {} >>\nstream\n{page_stream}\nendstream",
        page_stream.len()
    );
    let pdf = Pdf::new(build_pdf_with_objects(&[
        "<< /Type /Catalog /Pages 2 0 R >>",
        "<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Resources << /Font << /F1 5 0 R >> /XObject << /Im1 6 0 R /Fm1 7 0 R >> >> /Contents 4 0 R >>",
        &page_stream_obj,
        "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>",
        img_obj,
        &form_obj,
    ]))
    .expect("valid pdf");
    let (pages, dropped, _) =
        super::extract_pdf_pages_with_dropped_images(&pdf, &ImportOptions::default())
            .expect("extract");
    let visible: Vec<&str> = pages[0]
        .spans
        .iter()
        .filter(|s| !s.invisible)
        .map(|s| s.text.as_str())
        .collect();
    let invisible: Vec<&str> = pages[0]
        .spans
        .iter()
        .filter(|s| s.invisible)
        .map(|s| s.text.as_str())
        .collect();
    assert_eq!(visible, vec!["OnPage"]);
    assert_eq!(invisible, vec!["OffOcr"]);
    assert!(
        pages[0].images.is_empty(),
        "clipped-out image must be dropped"
    );
    assert_eq!(dropped, 0);
}
