use super::build_docx_from_structure;
use crate::ImportOptions;
use crate::pdf_import::import_pdf_to_docx;
use crate::pdf_import::structure::{DocBlock, DocParagraph, DocRun, StructuredDocument};
use rocx_paint_ir::Rgba8;
use rocx_store::{NodeKind, OoxmlElement, OoxmlNode, project_final_paragraph_text};

fn collect_para_texts(root: &OoxmlElement) -> Vec<String> {
    let mut out = Vec::new();
    for child in &root.children {
        if let OoxmlNode::Element(el) = child {
            if el.kind == NodeKind::Paragraph {
                out.push(project_final_paragraph_text(el));
            } else {
                out.extend(collect_para_texts(el));
            }
        }
    }
    out
}

#[test]
fn terminal_hyphen_retains_a_paragraph_gap() {
    let opts = ImportOptions::default();
    let mut state = super::DocxBuildState::new(&opts, &[]);
    let run = DocRun {
        text: "reference-".into(),
        font_family: "Arial".into(),
        font_size_pt: 10.0,
        bold: false,
        italic: false,
        underline: false,
        hidden: false,
        color: Rgba8::BLACK,
    };
    let para = DocParagraph {
        heading_level: None,
        is_ocr_layer: false,
        runs: vec![run],
        align: None,
        indent_left_pt: 0.0,
        indent_hanging_pt: 0.0,
        indent_first_line_pt: 0.0,
        line_spacing_pt: None,
        space_before_pt: 0.0,
        space_after_pt: 0.0,
        top_border: None,
        bottom_border: None,
    };
    state.append_paragraph(&para, true, None).unwrap();
    assert!(state.body_xml.contains("<w:suppressAutoHyphens/>"));
    assert!(state.body_xml.contains(r#"<w:spacing w:after="320"/>"#));
}

#[test]
fn narrow_cells_fit_short_labels_across_color_runs() {
    use crate::pdf_import::structure::{DocTable, DocTableCell, DocTableRow};
    let run = DocRun {
        text: "A".into(),
        font_family: "Times New Roman".into(),
        font_size_pt: 18.0,
        bold: false,
        italic: false,
        underline: false,
        hidden: false,
        color: Rgba8::BLACK,
    };
    let para = DocParagraph {
        heading_level: None,
        is_ocr_layer: false,
        runs: vec![
            run.clone(),
            DocRun {
                text: "B".into(),
                color: Rgba8::WHITE,
                ..run
            },
        ],
        align: None,
        indent_left_pt: 0.0,
        indent_hanging_pt: 0.0,
        indent_first_line_pt: 0.0,
        line_spacing_pt: None,
        space_before_pt: 0.0,
        space_after_pt: 0.0,
        top_border: None,
        bottom_border: None,
    };
    let table = DocTable {
        ruled: true,
        border_color: Rgba8::BLACK,
        indent_left_pt: 0.0,
        col_widths_pt: vec![21.5, 80.0],
        rows: vec![DocTableRow {
            cells: vec![DocTableCell {
                col_span: 1,
                v_merge: None,
                paragraphs: vec![para],
                top_border: None,
                bottom_border: None,
            }],
        }],
    };
    let opts = ImportOptions::default();
    let mut state = super::DocxBuildState::new(&opts, &[]);
    state.append_table(&table, &opts, 612.0).unwrap();
    let mut constrained = [430, 1600];
    super::fit_short_labels(&table, &mut constrained, 120.0, &opts).unwrap();
    assert_eq!(constrained, [430, 1600]);
    assert!(
        state
            .body_xml
            .contains(r#"<w:gridCol w:w="960"/><w:gridCol w:w="1600"/>"#)
    );
}

#[test]
fn multi_paragraph_table_rows_keep_their_cell_reading_order_on_reflow() {
    use crate::pdf_import::structure::{DocTable, DocTableCell, DocTableRow};
    let para = DocParagraph {
        heading_level: None,
        is_ocr_layer: false,
        runs: vec![],
        align: None,
        indent_left_pt: 0.0,
        indent_hanging_pt: 0.0,
        indent_first_line_pt: 0.0,
        line_spacing_pt: None,
        space_before_pt: 0.0,
        space_after_pt: 6.0,
        top_border: None,
        bottom_border: None,
    };
    let table = DocTable {
        ruled: true,
        border_color: Rgba8::BLACK,
        indent_left_pt: 0.0,
        col_widths_pt: vec![150.0],
        rows: vec![DocTableRow {
            cells: vec![DocTableCell {
                col_span: 1,
                v_merge: None,
                paragraphs: vec![para.clone(), para],
                top_border: None,
                bottom_border: None,
            }],
        }],
    };
    let opts = ImportOptions::default();
    let mut state = super::DocxBuildState::new(&opts, &[]);
    state.append_table(&table, &opts, 612.0).unwrap();
    assert!(state.body_xml.contains("<w:cantSplit/>"));
    assert_eq!(state.body_xml.matches(r#"w:after="0""#).count(), 2);
}

#[test]
fn sanitizes_control_characters_in_font_family_and_basefont() {
    let doc = StructuredDocument {
        page_width_pt: 612.0,
        page_height_pt: 792.0,
        margins_pt: None,
        blocks: vec![DocBlock::Paragraph(DocParagraph {
            heading_level: None,
            is_ocr_layer: false,
            runs: vec![DocRun {
                text: "Hello".to_owned(),
                font_family: "Evil\x01Font\x0B".to_owned(),
                font_size_pt: 11.0,
                bold: false,
                italic: false,
                underline: false,
                hidden: false,
                color: Rgba8::BLACK,
            }],
            align: None,
            indent_left_pt: 0.0,
            indent_hanging_pt: 0.0,
            indent_first_line_pt: 0.0,
            line_spacing_pt: None,
            space_before_pt: 0.0,
            space_after_pt: 0.0,
            top_border: None,
            bottom_border: None,
        })],
        warnings: Vec::new(),
    };
    let res =
        build_docx_from_structure(&doc, &ImportOptions::default()).expect("sanitizes font_family");
    let texts = collect_para_texts(&res.package.main_part().root);
    assert!(texts.iter().any(|t| t.contains("Hello")), "got {texts:?}");

    // End-to-end PDF with `/BaseFont /Evil#01FontMT` imported cleanly via `import_pdf_to_docx`.
    let stream = "BT /F1 12 Tf 72 720 Td (Safe) Tj ET";
    let stream_obj = format!(
        "<< /Length {} >>\nstream\n{stream}\nendstream",
        stream.len()
    );
    let objs = [
        "<< /Type /Catalog /Pages 2 0 R >>",
        "<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Resources << /Font << /F1 << /Type /Font /Subtype /Type1 /BaseFont /Evil#01FontMT >> >> >> /Contents 4 0 R >>",
        &stream_obj,
    ];
    let mut pdf = Vec::from(b"%PDF-1.7\n".as_slice());
    let mut offsets = Vec::with_capacity(objs.len());
    for (i, body) in objs.iter().enumerate() {
        offsets.push(pdf.len());
        pdf.extend_from_slice(format!("{} 0 obj\n{body}\nendobj\n", i + 1).as_bytes());
    }
    let xref = pdf.len();
    pdf.extend_from_slice(b"xref\n0 5\n0000000000 65535 f \r\n");
    for off in offsets {
        pdf.extend_from_slice(format!("{off:010} 00000 n \r\n").as_bytes());
    }
    pdf.extend_from_slice(
        format!("trailer\n<< /Size 5 /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n").as_bytes(),
    );

    let imported =
        import_pdf_to_docx(&pdf, &ImportOptions::default()).expect("import PDF with #01 BaseFont");
    let imported_texts = collect_para_texts(&imported.package.main_part().root);
    assert!(
        imported_texts.iter().any(|t| t.contains("Safe")),
        "got {imported_texts:?}"
    );
}

#[test]
fn scales_page_margins_proportionally_on_narrow_or_short_pages() {
    let narrow = super::build_document_xml("<w:p/>", 200.0, 50.0);
    assert!(
        narrow.contains(r#"w:left="500""#)
            && narrow.contains(r#"w:right="500""#)
            && narrow.contains(r#"w:top="180""#),
        "narrow page must scale margins proportionally: {narrow}"
    );

    let letter = super::build_document_xml("<w:p/>", 612.0, 792.0);
    assert!(
        letter.contains(r#"w:top="1440" w:right="1440" w:bottom="1440" w:left="1440""#),
        "letter page keeps standard 1-inch margins: {letter}"
    );
}

#[test]
fn emits_spacing_indent_tabs_underline_and_borders_in_ooxml_order() {
    use crate::pdf_import::structure::{
        DocBorder, DocPageMargins, DocTable, DocTableCell, DocTableRow,
    };

    let opts = ImportOptions::default();
    let mut state = super::DocxBuildState::new(&opts, &[]);
    let para = DocParagraph {
        heading_level: None,
        is_ocr_layer: false,
        runs: vec![
            DocRun {
                text: "1.\tFirst item ".to_owned(),
                font_family: "Calibri".to_owned(),
                font_size_pt: 11.0,
                bold: false,
                italic: false,
                underline: false,
                hidden: false,
                color: Rgba8::BLACK,
            },
            DocRun {
                text: "link@example.com".to_owned(),
                font_family: "Calibri".to_owned(),
                font_size_pt: 11.0,
                bold: false,
                italic: false,
                underline: true,
                hidden: false,
                color: Rgba8::rgb(0x05, 0x63, 0xC1),
            },
        ],
        align: Some("both"),
        indent_left_pt: 18.0,
        indent_hanging_pt: 18.0,
        indent_first_line_pt: 0.0,
        line_spacing_pt: Some(20.16),
        space_before_pt: 2.0,
        space_after_pt: 133.0,
        top_border: Some(DocBorder {
            thickness_pt: 0.5,
            color: Rgba8::BLACK,
        }),
        bottom_border: None,
    };
    state.append_paragraph(&para, false, None).unwrap();
    assert!(state.body_xml.contains(
        r#"<w:pBdr><w:top w:val="single" w:sz="4" w:space="4" w:color="000000"/></w:pBdr>"#
    ));
    assert!(state.body_xml.contains(
        r#"<w:spacing w:before="40" w:after="2660" w:line="403" w:lineRule="atLeast"/>"#
    ));
    assert!(
        state
            .body_xml
            .contains(r#"<w:ind w:left="360" w:hanging="360"/>"#)
    );
    assert!(state.body_xml.contains(r#"<w:jc w:val="both"/>"#));
    assert!(
        state
            .body_xml
            .contains(r#"<w:t>1.</w:t><w:tab/><w:t xml:space="preserve">First item </w:t>"#)
    );
    assert!(state.body_xml.contains(r#"<w:u w:val="single"/>"#));

    let p_bdr = state.body_xml.find("<w:pBdr>").unwrap();
    let p_sp = state.body_xml.find("<w:spacing").unwrap();
    let p_ind = state.body_xml.find("<w:ind").unwrap();
    let p_jc = state.body_xml.find("<w:jc").unwrap();
    assert!(p_bdr < p_sp && p_sp < p_ind && p_ind < p_jc);

    let table = DocTable {
        ruled: false,
        border_color: Rgba8::BLACK,
        indent_left_pt: 10.0,
        col_widths_pt: vec![198.0, 42.0, 198.0],
        rows: vec![DocTableRow {
            cells: vec![
                DocTableCell {
                    col_span: 1,
                    v_merge: None,
                    paragraphs: vec![DocParagraph {
                        heading_level: None,
                        is_ocr_layer: false,
                        runs: vec![DocRun {
                            text: "Left".to_owned(),
                            font_family: "Calibri".to_owned(),
                            font_size_pt: 11.0,
                            bold: false,
                            italic: false,
                            underline: false,
                            hidden: false,
                            color: Rgba8::BLACK,
                        }],
                        align: Some("center"),
                        indent_left_pt: 0.0,
                        indent_hanging_pt: 0.0,
                        indent_first_line_pt: 0.0,
                        line_spacing_pt: None,
                        space_before_pt: 4.0,
                        space_after_pt: 0.0,
                        top_border: None,
                        bottom_border: None,
                    }],
                    top_border: Some(DocBorder {
                        thickness_pt: 0.5,
                        color: Rgba8::BLACK,
                    }),
                    bottom_border: None,
                },
                DocTableCell {
                    col_span: 1,
                    v_merge: None,
                    paragraphs: vec![],
                    top_border: None,
                    bottom_border: None,
                },
                DocTableCell {
                    col_span: 1,
                    v_merge: None,
                    paragraphs: vec![],
                    top_border: Some(DocBorder {
                        thickness_pt: 0.5,
                        color: Rgba8::BLACK,
                    }),
                    bottom_border: None,
                },
            ],
        }],
    };
    let mut t_state = super::DocxBuildState::new(&opts, &[]);
    t_state.append_table(&table, &opts, 595.3).unwrap();
    assert!(
        t_state
            .body_xml
            .contains(r#"<w:tblInd w:w="200" w:type="dxa"/>"#)
    );
    assert!(t_state.body_xml.contains(r#"<w:tcBorders><w:top w:val="single" w:sz="4" w:space="0" w:color="000000"/></w:tcBorders>"#));
    assert!(
        t_state
            .body_xml
            .contains(r#"<w:spacing w:before="80" w:after="0" w:line="240" w:lineRule="auto"/>"#)
    );
    assert!(!t_state.body_xml.contains("<w:tblCellMar>"));

    let doc_xml = super::build_document_xml_with_margins(
        "<w:p/>",
        595.3,
        841.9,
        Some(DocPageMargins {
            top: 72.0,
            right: 64.6,
            bottom: 72.0,
            left: 65.9,
        }),
    );
    assert!(doc_xml.contains(r#"w:top="1440" w:right="1292" w:bottom="1440" w:left="1318""#));

    let styles = super::build_styles_xml();
    assert!(styles.contains(r#"<w:spacing w:after="120" w:line="276" w:lineRule="auto"/>"#));
}

#[test]
fn story_ending_table_emits_compact_trailing_paragraph_without_repair_warning() {
    use crate::pdf_import::structure::{DocTable, DocTableCell, DocTableRow};
    use rocx_contracts::ImportWarningKind;

    let doc = StructuredDocument {
        page_width_pt: 595.3,
        page_height_pt: 841.9,
        margins_pt: None,
        blocks: vec![DocBlock::Table(DocTable {
            ruled: false,
            border_color: Rgba8::BLACK,
            indent_left_pt: 0.0,
            col_widths_pt: vec![198.0],
            rows: vec![DocTableRow {
                cells: vec![DocTableCell {
                    col_span: 1,
                    v_merge: None,
                    paragraphs: vec![DocParagraph {
                        heading_level: None,
                        is_ocr_layer: false,
                        runs: vec![DocRun {
                            text: "Signature".to_owned(),
                            font_family: "Calibri".to_owned(),
                            font_size_pt: 11.0,
                            bold: false,
                            italic: false,
                            underline: false,
                            hidden: false,
                            color: Rgba8::BLACK,
                        }],
                        align: Some("center"),
                        indent_left_pt: 0.0,
                        indent_hanging_pt: 0.0,
                        indent_first_line_pt: 0.0,
                        line_spacing_pt: None,
                        space_before_pt: 0.0,
                        space_after_pt: 0.0,
                        top_border: None,
                        bottom_border: None,
                    }],
                    top_border: None,
                    bottom_border: None,
                }],
            }],
        })],
        warnings: Vec::new(),
    };
    let res = build_docx_from_structure(&doc, &ImportOptions::default()).expect("build");
    assert!(
        !res.warnings
            .iter()
            .any(|w| w.kind == ImportWarningKind::Repair),
        "unexpected repair warning: {:?}",
        res.warnings
    );
}

#[test]
fn terminal_hyphen_retains_gap_even_with_explicit_line_spacing() {
    let opts = ImportOptions::default();
    let mut state = super::DocxBuildState::new(&opts, &[]);
    let para = DocParagraph {
        heading_level: None,
        is_ocr_layer: false,
        runs: vec![DocRun {
            text: "correspond-".to_owned(),
            font_family: "Calibri".to_owned(),
            font_size_pt: 10.0,
            bold: false,
            italic: false,
            underline: false,
            hidden: false,
            color: Rgba8::BLACK,
        }],
        align: None,
        indent_left_pt: 0.0,
        indent_hanging_pt: 0.0,
        indent_first_line_pt: 0.0,
        line_spacing_pt: Some(13.0),
        space_before_pt: 0.0,
        space_after_pt: 0.0,
        top_border: None,
        bottom_border: None,
    };
    state.append_paragraph(&para, true, None).unwrap();
    assert!(state.body_xml.contains("<w:suppressAutoHyphens/>"));
    assert!(
        state
            .body_xml
            .contains(r#"<w:spacing w:after="320" w:line="260" w:lineRule="atLeast"/>"#),
        "got {}",
        state.body_xml
    );
}

#[test]
fn heading_preserves_style_after_spacing_and_emits_suppress_auto_hyphens_for_slash_and_endash() {
    let opts = ImportOptions::default();
    let mut state = super::DocxBuildState::new(&opts, &[]);
    let make_para =
        |text: &str, heading_level: Option<u8>, line_spacing_pt: Option<f64>| DocParagraph {
            heading_level,
            is_ocr_layer: false,
            runs: vec![DocRun {
                text: text.to_owned(),
                font_family: "Calibri".to_owned(),
                font_size_pt: 11.0,
                bold: false,
                italic: false,
                underline: false,
                hidden: false,
                color: Rgba8::BLACK,
            }],
            align: None,
            indent_left_pt: 0.0,
            indent_hanging_pt: 0.0,
            indent_first_line_pt: 0.0,
            line_spacing_pt,
            space_before_pt: 0.0,
            space_after_pt: 0.0,
            top_border: None,
            bottom_border: None,
        };
    let heading = make_para("Section", Some(3), Some(12.6));
    state.append_paragraph(&heading, false, None).unwrap();
    assert!(
        !state.body_xml.contains(r#"w:after="0""#),
        "heading must not override Heading3 w:after: {}",
        state.body_xml
    );

    let mut slash_state = super::DocxBuildState::new(&opts, &[]);
    slash_state
        .append_paragraph(&make_para("subsistence/personal", None, None), false, None)
        .unwrap();
    assert!(slash_state.body_xml.contains("<w:suppressAutoHyphens/>"));

    let mut dash_state = super::DocxBuildState::new(&opts, &[]);
    dash_state
        .append_paragraph(&make_para("3001\u{2013}3013", None, None), false, None)
        .unwrap();
    assert!(dash_state.body_xml.contains("<w:suppressAutoHyphens/>"));

    let mut spaced_heading = make_para("p", Some(3), Some(12.0));
    spaced_heading.space_after_pt = 18.0;
    let mut heading_state = super::DocxBuildState::new(&opts, &[]);
    heading_state
        .append_paragraph(&spaced_heading, false, None)
        .unwrap();
    assert!(
        heading_state.body_xml.contains(r#"w:after="360""#),
        "expected heading with >12pt gap to emit w:after=360: {}",
        heading_state.body_xml
    );
}

#[test]
fn emits_bidi_and_suppress_auto_hyphens_and_borderless_cell_margins_in_schema_order() {
    use crate::pdf_import::structure::{DocBorder, DocTable, DocTableCell, DocTableRow};

    let opts = ImportOptions::default();
    let make_para = |text: &str| DocParagraph {
        heading_level: None,
        is_ocr_layer: false,
        runs: vec![DocRun {
            text: text.to_owned(),
            font_family: "Calibri".to_owned(),
            font_size_pt: 11.0,
            bold: false,
            italic: false,
            underline: false,
            hidden: false,
            color: Rgba8::BLACK,
        }],
        align: None,
        indent_left_pt: 0.0,
        indent_hanging_pt: 0.0,
        indent_first_line_pt: 0.0,
        line_spacing_pt: None,
        space_before_pt: 0.0,
        space_after_pt: 0.0,
        top_border: None,
        bottom_border: None,
    };

    // 1. RTL paragraph emits <w:bidi/> after <w:suppressAutoHyphens/> and before <w:spacing/>.
    let mut rtl_state = super::DocxBuildState::new(&opts, &[]);
    let mut rtl_para = make_para("\u{0633}\u{0644}\u{0627}\u{0645} (1)");
    rtl_para.space_after_pt = 6.0;
    rtl_state.append_paragraph(&rtl_para, false, None).unwrap();
    let sup_pos = rtl_state.body_xml.find("<w:suppressAutoHyphens/>").unwrap();
    let bidi_pos = rtl_state.body_xml.find("<w:bidi/>").unwrap();
    let spacing_pos = rtl_state.body_xml.find("<w:spacing").unwrap();
    assert!(sup_pos < bidi_pos && bidi_pos < spacing_pos);

    // 2. LTR paragraph with braces/parens emits <w:suppressAutoHyphens/> and no <w:bidi/>.
    let mut ltr_state = super::DocxBuildState::new(&opts, &[]);
    ltr_state
        .append_paragraph(&make_para("\\textcolor{ins}"), false, None)
        .unwrap();
    assert!(ltr_state.body_xml.contains("<w:suppressAutoHyphens/>"));
    assert!(!ltr_state.body_xml.contains("<w:bidi/>"));

    // 3. Plain borderless table keeps default cell margins and widens spare evenly up to 216 twips.
    let borderless = DocTable {
        ruled: false,
        border_color: Rgba8::BLACK,
        indent_left_pt: 0.0,
        col_widths_pt: vec![60.0, 60.0],
        rows: vec![DocTableRow {
            cells: vec![
                DocTableCell {
                    col_span: 1,
                    v_merge: None,
                    paragraphs: vec![make_para("186")],
                    top_border: None,
                    bottom_border: None,
                },
                DocTableCell {
                    col_span: 1,
                    v_merge: None,
                    paragraphs: vec![make_para("5.3")],
                    top_border: None,
                    bottom_border: None,
                },
            ],
        }],
    };
    let mut tbl_state = super::DocxBuildState::new(&opts, &[]);
    tbl_state.append_table(&borderless, &opts, 612.0).unwrap();
    let bdr_pos = tbl_state.body_xml.find("<w:tblBorders>").unwrap();
    let mar_pos = tbl_state
        .body_xml
        .find(r#"<w:tblCellMar><w:left w:w="40" w:type="dxa"/><w:right w:w="40" w:type="dxa"/></w:tblCellMar>"#)
        .unwrap();
    let look_pos = tbl_state.body_xml.find("<w:tblLook").unwrap();
    assert!(bdr_pos < mar_pos && mar_pos < look_pos);
    assert!(
        tbl_state.body_xml.contains(r#"<w:gridCol w:w="1280"/>"#),
        "expected 1200 + 80 twips: {}",
        tbl_state.body_xml
    );

    // 3b. Full-width borderless table with spare == 0 is unchanged.
    let mut tight_cols = vec![4_680_u32, 4_680_u32];
    super::widen_borderless_cols_for_cell_margins(&mut tight_cols, 612.0);
    assert_eq!(tight_cols, vec![4_680, 4_680]);

    // 3c. styles.xml disables synthetic CJK autoSpaceDE/autoSpaceDN.
    let styles = super::build_styles_xml();
    assert!(styles.contains(r#"<w:autoSpaceDE w:val="0"/><w:autoSpaceDN w:val="0"/><w:spacing "#));

    // 3d. Boundary spacing emits w:after >= 1.6 * fs on ambiguous pairs, not clean prose.
    let mut p_slash = make_para("and/");
    p_slash.runs[0].font_size_pt = 10.0;
    let p_or = make_para("or");
    let p_log = make_para("Logdatei.log");
    let p_pdf = make_para(".pdf");
    let p_cmt = make_para("attr[] */");
    let p_uns = make_para("unsigned");
    assert!(super::paragraph_needs_boundary_gap(&p_slash, Some(&p_or)));
    assert!(super::paragraph_needs_boundary_gap(&p_log, Some(&p_pdf)));
    assert!(super::paragraph_needs_boundary_gap(&p_cmt, Some(&p_uns)));
    assert!(!super::paragraph_needs_boundary_gap(
        &make_para("Hello."),
        Some(&make_para("World."))
    ));

    let mut gap_state = super::DocxBuildState::new(&opts, &[]);
    gap_state.append_paragraph(&p_slash, true, None).unwrap();
    assert!(gap_state.body_xml.contains(r#"w:after="320""#));

    // 4. Ruled and signature-border tables omit <w:tblCellMar>.
    let mut ruled = borderless.clone();
    ruled.ruled = true;
    let mut ruled_state = super::DocxBuildState::new(&opts, &[]);
    ruled_state.append_table(&ruled, &opts, 612.0).unwrap();
    assert!(!ruled_state.body_xml.contains("<w:tblCellMar>"));

    let mut sig = borderless;
    sig.rows[0].cells[0].top_border = Some(DocBorder {
        thickness_pt: 0.75,
        color: Rgba8::BLACK,
    });
    let mut sig_state = super::DocxBuildState::new(&opts, &[]);
    sig_state.append_table(&sig, &opts, 612.0).unwrap();
    assert!(!sig_state.body_xml.contains("<w:tblCellMar>"));
}

#[test]
fn mixed_size_and_orientation_pdf_round_trips_per_section_page_sizes() {
    use hayro_syntax::Pdf;
    use rocx_fonts::{DiscoveryMode, FontRegistry};

    use crate::pdf_export::export_document_to_pdf;
    use crate::{ExportContext, ExportOptions};

    let p1 = "BT /F1 12 Tf 72 720 Td (Portrait One) Tj ET";
    let p2 = "BT /F1 12 Tf 72 540 Td (Landscape Two) Tj ET";
    let p3 = "BT /F1 12 Tf 72 760 Td (A4 Three) Tj ET";
    let s1 = format!("<< /Length {} >>\nstream\n{p1}\nendstream", p1.len());
    let s2 = format!("<< /Length {} >>\nstream\n{p2}\nendstream", p2.len());
    let s3 = format!("<< /Length {} >>\nstream\n{p3}\nendstream", p3.len());
    let objs = [
        "<< /Type /Catalog /Pages 2 0 R >>",
        "<< /Type /Pages /Kids [3 0 R 4 0 R 5 0 R] /Count 3 >>",
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Resources << /Font << /F1 9 0 R >> >> /Contents 6 0 R >>",
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 792 612] /Resources << /Font << /F1 9 0 R >> >> /Contents 7 0 R >>",
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 595 842] /Resources << /Font << /F1 9 0 R >> >> /Contents 8 0 R >>",
        &s1,
        &s2,
        &s3,
        "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /Encoding /WinAnsiEncoding >>",
    ];
    let mut pdf_bytes = Vec::from(b"%PDF-1.7\n".as_slice());
    let mut offsets = Vec::with_capacity(objs.len());
    for (i, body) in objs.iter().enumerate() {
        offsets.push(pdf_bytes.len());
        pdf_bytes.extend_from_slice(format!("{} 0 obj\n{body}\nendobj\n", i + 1).as_bytes());
    }
    let xref = pdf_bytes.len();
    pdf_bytes.extend_from_slice(
        format!("xref\n0 {}\n0000000000 65535 f\r\n", objs.len() + 1).as_bytes(),
    );
    for off in offsets {
        pdf_bytes.extend_from_slice(format!("{off:010} 00000 n\r\n").as_bytes());
    }
    pdf_bytes.extend_from_slice(
        format!(
            "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n",
            objs.len() + 1
        )
        .as_bytes(),
    );

    let imported =
        import_pdf_to_docx(&pdf_bytes, &ImportOptions::default()).expect("import mixed-size pdf");
    imported
        .package
        .validate_invariants()
        .expect("valid mixed-size OPC invariants");
    let doc_xml =
        String::from_utf8(rocx_store::serialize_ooxml_part(imported.package.main_part()).unwrap())
            .unwrap();
    assert_eq!(doc_xml.matches("<w:sectPr>").count(), 3, "{doc_xml}");
    assert!(
        doc_xml.contains(r#"<w:pgSz w:w="12240" w:h="15840"/>"#),
        "{doc_xml}"
    );
    assert!(
        doc_xml.contains(
            r#"<w:type w:val="nextPage"/><w:pgSz w:w="15840" w:h="12240" w:orient="landscape"/>"#
        ),
        "{doc_xml}"
    );
    assert!(
        doc_xml.contains(r#"<w:type w:val="nextPage"/><w:pgSz w:w="11900" w:h="16840"/>"#),
        "{doc_xml}"
    );

    let fonts = FontRegistry::new(DiscoveryMode::BundledOnly);
    let ctx = ExportContext {
        package: &imported.package,
        layout: None,
        fonts: Some(&fonts),
    };
    let (exported, _) =
        export_document_to_pdf(&ctx, &ExportOptions::default()).expect("export mixed-size pdf");
    let parsed = Pdf::new(exported).expect("re-parse exported pdf");
    let dims: Vec<(f32, f32)> = parsed
        .pages()
        .iter()
        .map(|p| p.render_dimensions())
        .collect();
    let expected = [(612.0_f32, 792.0_f32), (792.0, 612.0), (595.0, 842.0)];
    assert_eq!(dims.len(), expected.len(), "dims={dims:?}");
    for (i, ((gw, gh), (ew, eh))) in dims.iter().zip(expected).enumerate() {
        assert!(
            (gw - ew).abs() <= 2.0 && (gh - eh).abs() <= 2.0,
            "page {i}: got {gw}x{gh}, expected {ew}x{eh}"
        );
    }
}

#[test]
fn jpeg_bytes_emit_jpg_extension_and_jpeg_content_type() {
    use image::ExtendedColorType;
    use image::codecs::jpeg::JpegEncoder;

    use crate::pdf_import::structure::DocImage;

    let mut jpeg = Vec::new();
    JpegEncoder::new_with_quality(&mut jpeg, 85)
        .encode(&[200_u8; 8 * 8 * 3], 8, 8, ExtendedColorType::Rgb8)
        .expect("encode jpeg");
    let doc = StructuredDocument {
        page_width_pt: 612.0,
        page_height_pt: 792.0,
        margins_pt: None,
        blocks: vec![DocBlock::Image(DocImage {
            width_pt: 100.0,
            height_pt: 100.0,
            width_px: 8,
            height_px: 8,
            png_bytes: jpeg,
        })],
        warnings: Vec::new(),
    };
    let built = build_docx_from_structure(&doc, &ImportOptions::default()).expect("build docx");
    built
        .package
        .validate_invariants()
        .expect("valid jpeg OPC invariants");
    let jpg_id = rocx_contracts::PartId::new("word/media/pdf_img_001.jpg").expect("part id");
    assert!(built.package.raw_part(&jpg_id).is_some());
    assert_eq!(
        built.package.content_types().resolve(jpg_id.as_str()),
        Some("image/jpeg")
    );
}

#[test]
fn duplicate_images_reuse_single_media_part_and_rel_with_distinct_doc_pr_ids() {
    use crate::pdf_import::structure::DocImage;

    let mut png = Vec::new();
    image::DynamicImage::ImageRgb8(image::RgbImage::from_pixel(4, 4, image::Rgb([10, 20, 30])))
        .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
        .expect("encode png");
    let doc = StructuredDocument {
        page_width_pt: 612.0,
        page_height_pt: 792.0,
        margins_pt: None,
        blocks: vec![
            DocBlock::Image(DocImage {
                width_pt: 100.0,
                height_pt: 100.0,
                width_px: 4,
                height_px: 4,
                png_bytes: png.clone(),
            }),
            DocBlock::Image(DocImage {
                width_pt: 50.0,
                height_pt: 50.0,
                width_px: 4,
                height_px: 4,
                png_bytes: png,
            }),
        ],
        warnings: Vec::new(),
    };
    let built = build_docx_from_structure(&doc, &ImportOptions::default()).expect("build docx");
    built
        .package
        .validate_invariants()
        .expect("valid deduplicated OPC invariants");
    let media_parts: Vec<_> = built
        .package
        .raw_parts()
        .keys()
        .filter(|id| id.as_str().starts_with("word/media/"))
        .collect();
    assert_eq!(
        media_parts.len(),
        1,
        "expected 1 media part: {media_parts:?}"
    );
    let doc_xml =
        String::from_utf8(rocx_store::serialize_ooxml_part(built.package.main_part()).unwrap())
            .unwrap();
    assert_eq!(doc_xml.matches(r#"r:embed="rId3""#).count(), 2, "{doc_xml}");
    assert!(doc_xml.contains(r#"wp:docPr id="1""#), "{doc_xml}");
    assert!(doc_xml.contains(r#"wp:docPr id="2""#), "{doc_xml}");
    assert!(
        doc_xml.contains(r#"cx="1270000" cy="1270000""#),
        "{doc_xml}"
    );
    assert!(doc_xml.contains(r#"cx="635000" cy="635000""#), "{doc_xml}");
}
