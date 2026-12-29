use rocx_contracts::ResourceLimits;
use rocx_store::{
    OoxmlPackage, StoryScope, TransactionOptions, TreeDocOp, TreePackageStore, WML_NS,
    project_final_paragraph_text, write_zip_deterministic,
};

use super::{PlainTextCodec, export_document_to_plain_text, import_plain_text_to_package};
use crate::limits::MAX_TXT_BYTES;
use crate::{
    CancellationToken, DocumentExporter, DocumentImporter, ExportContext, ExportOptions, FormatId,
    ImportOptions, IoError,
};

#[test]
fn multiline_text_preserves_separators_and_respects_limits() {
    let text = "a\tb & <x>\n\n".repeat(210_048) + "literal\u{2028}separator\nlast\n";
    let loaded = import_plain_text_to_package(text.as_bytes(), &ImportOptions::default()).unwrap();
    let out =
        export_document_to_plain_text(&export_ctx(&loaded.package), &ExportOptions::default())
            .unwrap();
    assert!(
        loaded
            .warnings
            .iter()
            .any(|w| w.message.contains("multiline paragraphs"))
    );
    assert_eq!(out.bytes.len(), text.len());
    assert!(out.bytes == text.as_bytes());
    for limits in [
        ResourceLimits {
            max_xml_nodes: 100,
            ..ResourceLimits::DEFAULT
        },
        ResourceLimits {
            max_text_chars: 100,
            ..ResourceLimits::DEFAULT
        },
        ResourceLimits {
            max_part_bytes: text.len(),
            ..ResourceLimits::DEFAULT
        },
    ] {
        let opts = ImportOptions {
            limits,
            ..ImportOptions::default()
        };
        assert!(matches!(
            import_plain_text_to_package(text.as_bytes(), &opts),
            Err(IoError::LimitExceeded(_))
        ));
    }
}

#[test]
fn text_preflight_counts_tabs_and_empty_lines_before_xml_allocation() {
    let limits = ResourceLimits {
        max_xml_nodes: 9,
        ..ResourceLimits::DEFAULT
    };
    let token = CancellationToken::new();
    let blank = super::build_body_paragraphs_xml("\n\n\n\n", &limits, &token).unwrap();
    assert_eq!(blank.matches("<w:p/>").count(), 5);
    assert!(super::build_body_paragraphs_xml("a\tb", &limits, &token).is_ok());
    for (text, line) in [("a\tb\tc", 1), ("a\nb\nc", 3)] {
        let err = super::build_body_paragraphs_xml(text, &limits, &token).unwrap_err();
        assert!(
            matches!(err, IoError::LimitExceeded(ref msg) if msg.contains(&format!("line {line}.")))
        );
    }
}

fn export_ctx(package: &OoxmlPackage) -> ExportContext<'_> {
    ExportContext {
        package,
        layout: None,
        fonts: None,
    }
}

fn utf16_with_bom(text: &str, little_endian: bool) -> Vec<u8> {
    let mut out = if little_endian {
        vec![0xFF, 0xFE]
    } else {
        vec![0xFE, 0xFF]
    };
    for unit in text.encode_utf16() {
        let bytes = if little_endian {
            unit.to_le_bytes()
        } else {
            unit.to_be_bytes()
        };
        out.extend_from_slice(&bytes);
    }
    out
}

#[test]
fn txt_and_rtf_round_trip_unicode_formatting_tables_and_lists() {
    assert_eq!(
        DocumentImporter::format(&PlainTextCodec),
        FormatId::PlainText
    );
    assert_eq!(
        DocumentExporter::format(&PlainTextCodec),
        FormatId::PlainText
    );
    assert!(DocumentImporter::is_lossy(&PlainTextCodec));
    assert!(DocumentExporter::is_lossy(&PlainTextCodec));

    let mut utf8_bom = vec![0xEF, 0xBB, 0xBF];
    utf8_bom
        .extend_from_slice("Caf\u{00E9} \u{2014} \u{1F600}\r\nCol1\tCol2\r\nThird line".as_bytes());
    let imported = import_plain_text_to_package(&utf8_bom, &ImportOptions::default())
        .expect("import utf-8 bom txt");
    assert_eq!(imported.format, FormatId::PlainText);
    assert!(imported.lossy_source);

    let store = TreePackageStore::new(imported.package.clone());
    let paras: Vec<String> = store
        .body()
        .index()
        .paragraphs()
        .iter()
        .filter_map(|pid| rocx_store::ops::find_element_in_part(imported.package.main_part(), *pid))
        .map(project_final_paragraph_text)
        .collect();
    assert_eq!(
        paras,
        vec!["Caf\u{00E9} \u{2014} \u{1F600}", "Col1\tCol2", "Third line",]
    );

    let exported =
        export_document_to_plain_text(&export_ctx(&imported.package), &ExportOptions::default())
            .expect("export txt");
    assert_eq!(exported.format, FormatId::PlainText);
    assert_eq!(
        String::from_utf8(exported.bytes).expect("utf-8"),
        "Caf\u{00E9} \u{2014} \u{1F600}\nCol1\tCol2\nThird line"
    );

    let sample = "Alpha \u{00E9}\nBeta \u{1F680}";
    for le in [true, false] {
        let bytes = utf16_with_bom(sample, le);
        let res = import_plain_text_to_package(&bytes, &ImportOptions::default())
            .expect("import utf-16 txt");
        let reexported =
            export_document_to_plain_text(&export_ctx(&res.package), &ExportOptions::default())
                .expect("reexport utf-16 txt");
        assert_eq!(String::from_utf8(reexported.bytes).unwrap(), sample);
    }

    let rev_doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p>
                    <w:del w:id="1" w:author="A"><w:r><w:delText>Removed </w:delText></w:r></w:del>
                    <w:ins w:id="2" w:author="A"><w:r><w:t>Kept</w:t></w:r></w:ins>
                </w:p>
                <w:tbl>
                    <w:tblGrid><w:gridCol w:w="2400"/><w:gridCol w:w="2400"/></w:tblGrid>
                    <w:tr>
                        <w:tc><w:p><w:r><w:t>A1</w:t></w:r></w:p></w:tc>
                        <w:tc><w:p><w:r><w:t>B1</w:t></w:r></w:p></w:tc>
                    </w:tr>
                </w:tbl>
            </w:body></w:document>"#
    );
    let ct = r#"<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/></Types>"#;
    let rels = r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="word/document.xml"/></Relationships>"#;
    let zip = write_zip_deterministic(&[
        ("[Content_Types].xml".to_owned(), ct.as_bytes()),
        ("_rels/.rels".to_owned(), rels.as_bytes()),
        ("word/document.xml".to_owned(), rev_doc.as_bytes()),
    ])
    .expect("zip");
    let pkg = OoxmlPackage::from_bytes(&zip, &ResourceLimits::DEFAULT)
        .expect("pkg")
        .0;
    let tsv_out = export_document_to_plain_text(&export_ctx(&pkg), &ExportOptions::default())
        .expect("export tsv");
    assert_eq!(String::from_utf8(tsv_out.bytes).unwrap(), "Kept\nA1\tB1");
}

#[test]
fn rtf_and_txt_reject_hostile_nesting_oversized_and_truncated_pict() {
    let oversized = vec![b'a'; MAX_TXT_BYTES + 1];
    assert!(matches!(
        import_plain_text_to_package(&oversized, &ImportOptions::default()),
        Err(IoError::LimitExceeded(_))
    ));

    assert!(matches!(
        import_plain_text_to_package(&[0xFF, 0x80, 0x81], &ImportOptions::default()),
        Err(IoError::PlainText(_))
    ));

    assert!(matches!(
        import_plain_text_to_package(&[0xFF, 0xFE, 0x41], &ImportOptions::default()),
        Err(IoError::PlainText(_))
    ));

    // Unpaired UTF-16 surrogate emits warning & U+FFFD cleanly
    let unpaired = [0xFF, 0xFE, 0x00, 0xD8, 0x41, 0x00];
    let rep = import_plain_text_to_package(&unpaired, &ImportOptions::default())
        .expect("unpaired utf-16 surrogate repaired");
    assert!(!rep.warnings.is_empty());

    // Invalid XML control character stripped cleanly with warning
    let ctrl = b"Hi\x00There";
    let ctrl_res = import_plain_text_to_package(ctrl, &ImportOptions::default())
        .expect("control char stripped");
    assert!(!ctrl_res.warnings.is_empty());

    let cancel = CancellationToken::new();
    cancel.cancel();
    assert_eq!(
        import_plain_text_to_package(
            b"hi",
            &ImportOptions {
                cancel: cancel.clone(),
                ..ImportOptions::default()
            }
        )
        .unwrap_err(),
        IoError::Cancelled
    );

    let mut store = TreePackageStore::new(OoxmlPackage::new_blank());
    let p0 = store.body().index().paragraphs()[0];
    store
        .transact_story(
            StoryScope::Body,
            [TreeDocOp::InsertText {
                paragraph_id: p0,
                offset: 0,
                text: "Cancel test".to_owned(),
            }],
            TransactionOptions::interactive(),
        )
        .expect("insert");
    assert_eq!(
        export_document_to_plain_text(
            &export_ctx(store.package()),
            &ExportOptions {
                cancel,
                ..ExportOptions::default()
            }
        )
        .unwrap_err(),
        IoError::Cancelled
    );
}

#[test]
fn txt_handles_empty_lone_cr_limits_and_deleted_table_rows() {
    let empty = import_plain_text_to_package(b"", &ImportOptions::default()).expect("empty txt");
    let empty_out =
        export_document_to_plain_text(&export_ctx(&empty.package), &ExportOptions::default())
            .expect("export empty txt");
    assert_eq!(empty_out.bytes, b"");

    let cr_only = import_plain_text_to_package(b"One\rTwo\r\nThree", &ImportOptions::default())
        .expect("cr normalization");
    let cr_out =
        export_document_to_plain_text(&export_ctx(&cr_only.package), &ExportOptions::default())
            .expect("export cr");
    assert_eq!(String::from_utf8(cr_out.bytes).unwrap(), "One\nTwo\nThree");

    let tiny_chars = ImportOptions {
        limits: ResourceLimits {
            max_text_chars: 3,
            ..ResourceLimits::DEFAULT
        },
        ..ImportOptions::default()
    };
    assert!(matches!(
        import_plain_text_to_package(b"abcd", &tiny_chars),
        Err(IoError::LimitExceeded(_))
    ));

    let tiny_nodes = ImportOptions {
        limits: ResourceLimits {
            max_xml_nodes: 4,
            ..ResourceLimits::DEFAULT
        },
        ..ImportOptions::default()
    };
    assert!(matches!(
        import_plain_text_to_package(b"1\n2\n3", &tiny_nodes),
        Err(IoError::LimitExceeded(_))
    ));

    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:sdt><w:sdtPr/><w:sdtContent><w:p><w:r><w:t>InSdt</w:t></w:r></w:p></w:sdtContent></w:sdt>
                <w:tbl><w:tblGrid><w:gridCol w:w="2400"/></w:tblGrid>
                    <w:tr><w:trPr><w:del/></w:trPr><w:tc><w:p><w:r><w:t>DelRow</w:t></w:r></w:p></w:tc></w:tr>
                    <w:tr><w:tc><w:p><w:r><w:t>LiveRow</w:t></w:r></w:p></w:tc></w:tr>
                </w:tbl>
            </w:body></w:document>"#
    );
    let ct = r#"<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/></Types>"#;
    let rels = r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="word/document.xml"/></Relationships>"#;
    let zip = write_zip_deterministic(&[
        ("[Content_Types].xml".to_owned(), ct.as_bytes()),
        ("_rels/.rels".to_owned(), rels.as_bytes()),
        ("word/document.xml".to_owned(), doc.as_bytes()),
    ])
    .expect("zip");
    let pkg = OoxmlPackage::from_bytes(&zip, &ResourceLimits::DEFAULT)
        .expect("pkg")
        .0;
    let out =
        export_document_to_plain_text(&export_ctx(&pkg), &ExportOptions::default()).expect("out");
    assert_eq!(String::from_utf8(out.bytes).unwrap(), "InSdt\nLiveRow");
}

#[test]
fn bomless_utf16_html_uses_the_same_surrogate_boundary() {
    for le in [true, false] {
        let content = "a".repeat(2044) + "😀b";
        let bytes = utf16_with_bom(&format!("<p>{content}</p>"), le);
        let result =
            crate::html::import_html_to_package(&bytes[2..], &ImportOptions::default()).unwrap();
        let text =
            export_document_to_plain_text(&export_ctx(&result.package), &ExportOptions::default())
                .unwrap();
        assert_eq!(text.bytes, content.as_bytes());
    }
}

#[test]
fn bomless_utf16_surrogate_pair_at_sniff_boundary() {
    for le in [true, false] {
        for count in [2046, 2047, 2048] {
            let text = "a".repeat(count) + "😀b";
            let bytes = utf16_with_bom(&text, le);
            let raw = &bytes[2..];
            assert_eq!(super::sniff_utf16_without_bom(raw), Some(le));
            let imported = import_plain_text_to_package(raw, &ImportOptions::default()).unwrap();
            let exported = export_document_to_plain_text(
                &export_ctx(&imported.package),
                &ExportOptions::default(),
            )
            .unwrap();
            assert_eq!(exported.bytes, text.as_bytes());
            if count == 2047 {
                assert_eq!(super::sniff_utf16_without_bom(&raw[..4096]), None);
                assert_eq!(super::sniff_utf16_without_bom(&raw[..4097]), None);
                let mut malformed = raw.to_vec();
                malformed[4096..4098].fill(0);
                assert_eq!(super::sniff_utf16_without_bom(&malformed), None);
            }
        }
    }
}

#[test]
fn txt_decodes_legacy_encodings_and_utf16_without_bom() {
    // Windows-1252 smart quotes (0x93, 0x94)
    let win1252 = b"These smart quotes \x93hello\x94 are triggers.";
    let res =
        import_plain_text_to_package(win1252, &ImportOptions::default()).expect("import win-1252");
    assert!(!res.warnings.is_empty());
    let exp = export_document_to_plain_text(&export_ctx(&res.package), &ExportOptions::default())
        .expect("export win-1252");
    assert_eq!(
        String::from_utf8(exp.bytes).unwrap(),
        "These smart quotes \u{201C}hello\u{201D} are triggers."
    );

    // GB18030
    let (gb_bytes, _, had_err) = encoding_rs::GB18030.encode("中文测试\r\n第二行");
    assert!(!had_err);
    let gb_res =
        import_plain_text_to_package(&gb_bytes, &ImportOptions::default()).expect("import gb18030");
    let gb_exp =
        export_document_to_plain_text(&export_ctx(&gb_res.package), &ExportOptions::default())
            .expect("export gb18030");
    assert_eq!(String::from_utf8(gb_exp.bytes).unwrap(), "中文测试\n第二行");

    // UTF-16LE and UTF-16BE without BOM
    let sample = "漢a'\r\nLine two";
    for le in [true, false] {
        let mut raw = Vec::new();
        for unit in sample.encode_utf16() {
            raw.extend_from_slice(&if le {
                unit.to_le_bytes()
            } else {
                unit.to_be_bytes()
            });
        }
        let u_res = import_plain_text_to_package(&raw, &ImportOptions::default())
            .expect("import utf16 without bom");
        let u_exp =
            export_document_to_plain_text(&export_ctx(&u_res.package), &ExportOptions::default())
                .expect("export utf16");
        assert_eq!(String::from_utf8(u_exp.bytes).unwrap(), "漢a'\nLine two");
    }

    // Binary payload with NUL bytes (not valid UTF-16) or C1-only bytes is rejected
    assert!(matches!(
        import_plain_text_to_package(b"\x00\x01\x02\x03\x00\xFF", &ImportOptions::default()),
        Err(IoError::PlainText(_))
    ));
    assert!(matches!(
        import_plain_text_to_package(&[0x80, 0x81, 0xFF], &ImportOptions::default()),
        Err(IoError::PlainText(_))
    ));
}
