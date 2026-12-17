use super::*;

#[test]
fn original_mode_copy_and_cut_never_leak_hidden_insertions() {
    let ct = format!(
        r#"<Types xmlns="{}"><Default Extension="rels" ContentType="{}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{}"/><Override PartName="/word/styles.xml" ContentType="{}"/><Override PartName="/word/settings.xml" ContentType="{}"/></Types>"#,
        rocx_store::OPC_CONTENT_TYPES_NS,
        rocx_store::CONTENT_TYPE_RELS,
        rocx_store::CONTENT_TYPE_DOCUMENT_MAIN,
        rocx_store::CONTENT_TYPE_STYLES,
        rocx_store::CONTENT_TYPE_SETTINGS
    );
    let root_rels = format!(
        r#"<Relationships xmlns="{}"><Relationship Id="rId1" Type="{}" Target="word/document.xml"/></Relationships>"#,
        rocx_store::OPC_RELS_NS,
        rocx_store::REL_TYPE_OFFICE_DOCUMENT
    );
    let doc_rels = format!(
        r#"<Relationships xmlns="{}"><Relationship Id="rId1" Type="{}" Target="styles.xml"/><Relationship Id="rId2" Type="{}" Target="settings.xml"/></Relationships>"#,
        rocx_store::OPC_RELS_NS,
        rocx_store::REL_TYPE_STYLES,
        rocx_store::REL_TYPE_SETTINGS
    );
    let doc_xml = format!(
        r#"<w:document xmlns:w="{}"><w:body><w:p>
              <w:r><w:t xml:space="preserve">Hello </w:t></w:r>
              <w:ins w:id="1" w:author="Bob" w:date="2026-11-22T00:00:00Z"><w:r><w:t xml:space="preserve">NEW </w:t></w:r></w:ins>
              <w:r><w:t>world</w:t></w:r>
            </w:p><w:sectPr/></w:body></w:document>"#,
        rocx_store::WML_NS
    );
    let bytes = rocx_store::write_zip_deterministic(&[
        ("[Content_Types].xml".to_owned(), ct.as_bytes()),
        ("_rels/.rels".to_owned(), root_rels.as_bytes()),
        (
            "word/_rels/document.xml.rels".to_owned(),
            doc_rels.as_bytes(),
        ),
        ("word/document.xml".to_owned(), doc_xml.as_bytes()),
        (
            "word/styles.xml".to_owned(),
            format!(r#"<w:styles xmlns:w="{}"/>"#, rocx_store::WML_NS).as_bytes(),
        ),
        (
            "word/settings.xml".to_owned(),
            format!(
                r#"<w:settings xmlns:w="{}"><w:trackRevisions/></w:settings>"#,
                rocx_store::WML_NS
            )
            .as_bytes(),
        ),
    ])
    .expect("zip");
    let (pkg, _) =
        OoxmlPackage::from_bytes(&bytes, &rocx_contracts::ResourceLimits::DEFAULT).expect("pkg");
    let mut session = EditorSession::from_package(
        pkg,
        None,
        SessionConfig {
            markup_mode: rocx_contracts::MarkupViewMode::Original,
            ..SessionConfig::default()
        },
    )
    .expect("session");
    let p0 = body_para_ids(&session)[0];
    let part_id = session.package().main_part_id().clone();
    let para = rocx_store::ops::find_element_in_part(session.package().main_part(), p0).unwrap();
    assert_eq!(session.project_paragraph_text(para), "Hello world");

    session
        .set_selection(
            DocumentSelection::new(
                StoryScope::Body,
                CaretPosition {
                    part_id: part_id.clone(),
                    paragraph_id: p0,
                    utf16_offset: 0,
                },
                CaretPosition {
                    part_id,
                    paragraph_id: p0,
                    utf16_offset: 11,
                },
            )
            .expect("selection"),
        )
        .expect("set selection");

    // 1. Copy in Original mode must export only "Hello world" (never hidden "NEW ").
    let copied = export_selection_to_clipboard(&session).expect("copy in Original");
    assert_eq!(copied.plain_text.as_deref(), Some("Hello world"));
    assert!(
        !copied.word_html.as_deref().unwrap_or("").contains("NEW"),
        "wordHtml leaked hidden insertion: {:?}",
        copied.word_html
    );
    assert!(
        !copied
            .ooxml_fragment
            .as_deref()
            .unwrap_or("")
            .contains("NEW"),
        "ooxmlFragment leaked hidden insertion: {:?}",
        copied.ooxml_fragment
    );

    // 2. Cut in Original mode exports "Hello world" and preserves hidden <w:ins>"NEW "</w:ins>.
    let cut_outcome = session
        .execute_command(crate::commands::CommandRequest::new(
            rocx_contracts::CommandId::new("edit.cut").unwrap(),
            serde_json::json!({}),
        ))
        .expect("cut in Original");
    assert_eq!(cut_outcome.data["plainText"].as_str(), Some("Hello world"));
    assert!(
        !cut_outcome.data["wordHtml"]
            .as_str()
            .unwrap_or("")
            .contains("NEW")
    );
    assert_eq!(body_para_text(&session, 0), "NEW ");
}

#[test]
fn decode_bounded_base64_and_empty_or_collapsed_clipboard_edge_cases() {
    let ok = super::super::decode_bounded_base64_labeled("SGVs\n bG8=\r\n", 16, "test")
        .expect("valid base64");
    assert_eq!(ok, b"Hello");

    assert!(matches!(
        super::super::decode_bounded_base64_labeled("!!!not-base64!!!", 64, "test"),
        Err(CommandError::BadRequest(_))
    ));
    assert!(matches!(
        super::super::decode_bounded_base64_labeled("QUJDREVGRw==", 3, "test"),
        Err(CommandError::PayloadTooLarge(_))
    ));

    let mut session = blank_session();
    let pid = body_para_ids(&session)[0];
    let part_id = session.package().main_part_id().clone();
    session
        .store_mut()
        .transact_story(
            StoryScope::Body,
            [TreeDocOp::InsertText {
                paragraph_id: pid,
                offset: 0,
                text: "Sample".to_owned(),
            }],
            TransactionOptions::interactive(),
        )
        .unwrap();
    session
        .set_selection(DocumentSelection::collapsed(
            StoryScope::Body,
            CaretPosition {
                part_id: part_id.clone(),
                paragraph_id: pid,
                utf16_offset: 3,
            },
        ))
        .unwrap();
    let collapsed_copy = export_selection_to_clipboard(&session).expect("collapsed copy");
    assert_eq!(collapsed_copy.plain_text, None);

    let empty_payload = ClipboardPayload::default();
    let changed = super::super::import_clipboard_payload_changed(
        &mut session,
        &empty_payload,
        PasteMode::KeepSourceFormatting,
    )
    .expect("empty payload ok");
    assert!(!changed);
    assert_eq!(body_para_text(&session, 0), "Sample");
}

#[test]
fn html_entities_css_cf_fragment_and_plain_text_sanitization() {
    let mut s = blank_session();
    let bad_payload = ClipboardPayload {
        word_html: Some("<p>Bad &customEntity;</p>".to_owned()),
        ..Default::default()
    };
    assert!(matches!(
        import_clipboard_payload(&mut s, &bad_payload, PasteMode::KeepSourceFormatting),
        Err(CommandError::BadRequest(_))
    ));

    let bad_num = ClipboardPayload {
        word_html: Some("<p>&#x110000;</p>".to_owned()),
        ..Default::default()
    };
    assert!(matches!(
        import_clipboard_payload(&mut s, &bad_num, PasteMode::KeepSourceFormatting),
        Err(CommandError::BadRequest(_))
    ));

    let truncated_cf = "Version:0.9\r\n<!--StartFragment--><p style=\"color:#abc;font-size:12px;font-family:'Calibri';text-align:justify;background:url(x)\">\
             A&nbsp;B&#x2014;&#169;&hellip;&amp;&lt;&gt;&quot;&apos;</p><style>.x{}</style>";
    import_clipboard_payload(
        &mut s,
        &ClipboardPayload {
            word_html: Some(truncated_cf.to_owned()),
            ..Default::default()
        },
        PasteMode::KeepSourceFormatting,
    )
    .expect("truncated cf html");
    let all_text = body_para_ids(&s)
        .iter()
        .enumerate()
        .map(|(i, _)| body_para_text(&s, i))
        .collect::<Vec<_>>()
        .join("\n");
    assert!(all_text.contains("A\u{00A0}B\u{2014}\u{00A9}\u{2026}&<>\"'"));

    let mut plain_dst = blank_session();
    import_clipboard_payload(
        &mut plain_dst,
        &ClipboardPayload {
            plain_text: Some("Line1\r\n\tTabbed\x00Clean\rLine3".to_owned()),
            ..Default::default()
        },
        PasteMode::KeepTextOnly,
    )
    .expect("plain text sanitize");
    assert_eq!(body_para_ids(&plain_dst).len(), 3);
    assert_eq!(body_para_text(&plain_dst, 0), "Line1");
    assert!(body_para_text(&plain_dst, 1).contains("TabbedClean"));
    assert_eq!(body_para_text(&plain_dst, 2), "Line3");
}

#[test]
fn corrupt_png_malformed_ooxml_and_clear_table_cells_preserve_invariants() {
    let mut session = blank_session();
    let pid = body_para_ids(&session)[0];
    session
        .store_mut()
        .transact_story(
            StoryScope::Body,
            [TreeDocOp::InsertText {
                paragraph_id: pid,
                offset: 0,
                text: "Untouched".to_owned(),
            }],
            TransactionOptions::interactive(),
        )
        .unwrap();

    assert!(
        import_clipboard_payload(
            &mut session,
            &ClipboardPayload {
                png_bytes: Some(vec![1, 2, 3, 4]),
                ..Default::default()
            },
            PasteMode::KeepSourceFormatting,
        )
        .is_err()
    );
    assert_eq!(body_para_text(&session, 0), "Untouched");

    assert!(
        import_clipboard_payload(
            &mut session,
            &ClipboardPayload {
                ooxml_fragment: Some("<unclosed><w:p>".to_owned()),
                ..Default::default()
            },
            PasteMode::KeepSourceFormatting,
        )
        .is_err()
    );
    assert_eq!(body_para_text(&session, 0), "Untouched");

    // Build 2x2 table via HTML paste, then clear its cells with clear_table_cells_contents.
    let mut tbl_session = blank_session();
    import_clipboard_payload(
        &mut tbl_session,
        &ClipboardPayload {
            word_html: Some(
                "<table><tr><td>C1</td><td>C2</td></tr><tr><td>C3</td><td>C4</td></tr></table>"
                    .to_owned(),
            ),
            ..Default::default()
        },
        PasteMode::KeepSourceFormatting,
    )
    .expect("html table");
    let tbl_elem = tbl_session
        .package()
        .main_part()
        .root
        .children
        .iter()
        .filter_map(rocx_store::OoxmlNode::as_element)
        .find(|e| e.is_wml("body"))
        .and_then(|b| {
            b.children
                .iter()
                .filter_map(rocx_store::OoxmlNode::as_element)
                .find(|e| e.is_wml("tbl"))
        })
        .expect("table");
    let mut tc_ids = Vec::new();
    for tr_n in &tbl_elem.children {
        if let Some(tr) = tr_n.as_element().filter(|e| e.is_wml("tr")) {
            for tc_n in &tr.children {
                if let Some(tc) = tc_n.as_element().filter(|e| e.is_wml("tc")) {
                    tc_ids.push(tc.id);
                }
            }
        }
    }
    assert_eq!(tc_ids.len(), 4);
    super::super::clear_table_cells_contents(&mut tbl_session, &StoryScope::Body, &tc_ids)
        .expect("clear cells");
}
