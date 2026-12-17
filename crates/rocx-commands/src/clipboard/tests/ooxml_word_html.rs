use super::*;

#[test]
fn ooxml_and_word_html_copy_paste_preserves_formatting_and_strips_hostile_html() {
    let mut src = blank_session();
    let p0 = body_para_ids(&src)[0];
    let main_part_id = src.package().main_part_id().clone();
    src.transact_story(
        StoryScope::Body,
        vec![
            TreeDocOp::InsertText {
                paragraph_id: p0,
                offset: 0,
                text: "BoldItalic Link".to_owned(),
            },
            TreeDocOp::SetRunProperties {
                paragraph_id: p0,
                start: 0,
                end: 4,
                properties: vec![OoxmlProperty::flag("b")],
            },
            TreeDocOp::SetRunProperties {
                paragraph_id: p0,
                start: 4,
                end: 10,
                properties: vec![OoxmlProperty::flag("i")],
            },
            TreeDocOp::InsertHyperlink {
                paragraph_id: p0,
                start: 11,
                end: 15,
                url: Some("https://example.org/docs".to_owned()),
                anchor: None,
                tooltip: None,
            },
            TreeDocOp::InsertTable {
                anchor_block_id: p0,
                insert_after: true,
                rows: 1,
                cols: 2,
                column_widths_twips: None,
                style_id: None,
            },
        ],
        TransactionOptions::interactive(),
    )
    .expect("populate source doc");

    let tbl_paras = body_para_ids(&src);
    let cell0_p = tbl_paras[1];
    let cell1_p = tbl_paras[2];
    src.transact_story(
        StoryScope::Body,
        vec![
            TreeDocOp::InsertText {
                paragraph_id: cell0_p,
                offset: 0,
                text: "A1".to_owned(),
            },
            TreeDocOp::InsertText {
                paragraph_id: cell1_p,
                offset: 0,
                text: "B1".to_owned(),
            },
        ],
        TransactionOptions::interactive(),
    )
    .expect("fill cells");

    src.set_selection(
        DocumentSelection::new(
            StoryScope::Body,
            CaretPosition {
                part_id: main_part_id.clone(),
                paragraph_id: p0,
                utf16_offset: 0,
            },
            CaretPosition {
                part_id: main_part_id,
                paragraph_id: cell1_p,
                utf16_offset: 2,
            },
        )
        .expect("selection"),
    )
    .expect("set multi-block selection");
    let payload = export_selection_to_clipboard(&src).expect("export clipboard");
    assert!(
        payload
            .plain_text
            .as_deref()
            .unwrap_or("")
            .contains("BoldItalic Link")
    );
    let html = payload.word_html.as_deref().expect("word_html");
    assert!(html.contains("<!--StartFragment-->"));
    assert!(html.contains("<!--EndFragment-->"));
    assert!(html.contains("https://example.org/docs"));
    assert!(html.contains("<table"));
    let ooxml = payload.ooxml_fragment.as_deref().expect("ooxml_fragment");
    assert!(ooxml.contains("<w:b/>"));
    assert!(ooxml.contains("<w:i/>"));
    assert!(ooxml.contains("<w:tbl"));
    assert!(ooxml.contains("https://example.org/docs"));

    let mut dst = blank_session();
    import_clipboard_payload(&mut dst, &payload, PasteMode::KeepSourceFormatting)
        .expect("paste ooxml");
    assert!(body_para_text(&dst, 0).contains("BoldItalic Link"));
    assert!(!dst.store().body().index().tables().is_empty());

    assert_hostile_html_sanitized();

    let mut img_dst = blank_session();
    import_clipboard_payload(
        &mut img_dst,
        &ClipboardPayload {
            png_bytes: Some(TINY_PNG_BYTES.to_vec()),
            ..Default::default()
        },
        PasteMode::KeepSourceFormatting,
    )
    .expect("paste raw png");
    assert_eq!(img_dst.store().body().index().drawings().len(), 1);
}

#[test]
fn table_cell_selection_copy_merged_html_table_and_mid_para_paste_work() {
    let mut session = blank_session();
    let p0 = body_para_ids(&session)[0];
    session
        .transact_story(
            StoryScope::Body,
            vec![TreeDocOp::InsertTable {
                anchor_block_id: p0,
                insert_after: true,
                rows: 1,
                cols: 2,
                column_widths_twips: None,
                style_id: None,
            }],
            TransactionOptions::interactive(),
        )
        .expect("insert table");
    let tbl_id = session.store().body().index().tables()[0];
    let part = session.package().main_part();
    let tbl = rocx_store::ops::find_element_in_part(part, tbl_id).expect("table");
    let mut tc_ids = Vec::new();
    for child in &tbl.children {
        if let Some(tr) = child.as_element() {
            for tc in &tr.children {
                if let Some(tce) = tc
                    .as_element()
                    .filter(|e| e.kind == rocx_store::NodeKind::TableCell)
                {
                    tc_ids.push(tce.id);
                }
            }
        }
    }
    let paras = body_para_ids(&session);
    session
        .transact_story(
            StoryScope::Body,
            vec![
                TreeDocOp::InsertText {
                    paragraph_id: paras[1],
                    offset: 0,
                    text: "Left".to_owned(),
                },
                TreeDocOp::InsertText {
                    paragraph_id: paras[2],
                    offset: 0,
                    text: "Right".to_owned(),
                },
            ],
            TransactionOptions::interactive(),
        )
        .expect("fill cells");
    session.selection_mut_direct().set_table_cells(tc_ids);
    let clip = export_selection_to_clipboard(&session).expect("export cells");
    assert_eq!(clip.plain_text.as_deref(), Some("Left\tRight"));

    let mut merged_dst = blank_session();
    let merged_html = "<!--StartFragment--><table><tr><td colspan=\"2\" style=\"background-color:#AABBCC;\">Merged</td></tr><tr><td>X</td><td>Y</td></tr></table><!--EndFragment-->".to_owned();
    import_clipboard_payload(
        &mut merged_dst,
        &ClipboardPayload {
            word_html: Some(merged_html),
            ..Default::default()
        },
        PasteMode::KeepSourceFormatting,
    )
    .expect("paste merged html table");
    let xml = String::from_utf8(
        rocx_store::serialize_ooxml_part(merged_dst.package().main_part()).expect("serialize"),
    )
    .expect("utf8");
    assert!(xml.contains("gridSpan"));
    assert!(xml.contains("AABBCC"));

    let mut mid = blank_session();
    let mp0 = body_para_ids(&mid)[0];
    let part_id = mid.package().main_part_id().clone();
    mid.transact_story(
        StoryScope::Body,
        vec![TreeDocOp::InsertText {
            paragraph_id: mp0,
            offset: 0,
            text: "HelloWorld".to_owned(),
        }],
        TransactionOptions::interactive(),
    )
    .expect("insert HelloWorld");
    mid.set_selection(DocumentSelection::collapsed(
        StoryScope::Body,
        CaretPosition {
            part_id,
            paragraph_id: mp0,
            utf16_offset: 5,
        },
    ))
    .expect("mid caret");
    import_clipboard_payload(
        &mut mid,
        &ClipboardPayload {
            plain_text: Some("A\nB".to_owned()),
            ..Default::default()
        },
        PasteMode::KeepTextOnly,
    )
    .expect("mid-para multiline paste");
    assert_eq!(body_para_text(&mid, 0), "HelloA");
    assert_eq!(body_para_text(&mid, 1), "BWorld");
}

#[test]
fn clipboard_blocks_html_bombs_xxe_fragments_and_oversized_payloads() {
    let mut session = blank_session();

    // 1. Deeply nested HTML bomb (> MAX_CLIPBOARD_HTML_DEPTH = 64).
    let open = "<div>".repeat(MAX_CLIPBOARD_HTML_DEPTH + 5);
    let close = "</div>".repeat(MAX_CLIPBOARD_HTML_DEPTH + 5);
    let deep_html = format!("<!--StartFragment-->{open}boom{close}<!--EndFragment-->");
    let err = import_clipboard_payload(
        &mut session,
        &ClipboardPayload {
            word_html: Some(deep_html),
            ..Default::default()
        },
        PasteMode::KeepSourceFormatting,
    )
    .unwrap_err();
    assert!(matches!(
        err,
        CommandError::PayloadTooLarge(_) | CommandError::BadRequest(_)
    ));

    // 2. Excess HTML node bomb (> MAX_CLIPBOARD_NODES = 50_000).
    let many_nodes = "<span>x</span>".repeat(MAX_CLIPBOARD_NODES + 5);
    let err = import_clipboard_payload(
        &mut session,
        &ClipboardPayload {
            word_html: Some(many_nodes),
            ..Default::default()
        },
        PasteMode::KeepSourceFormatting,
    )
    .unwrap_err();
    assert!(matches!(
        err,
        CommandError::PayloadTooLarge(_) | CommandError::BadRequest(_)
    ));

    // 3. DTD / XXE OOXML fragment and HTML entity bomb.
    let xxe_ooxml = r#"<?xml version="1.0"?>
            <!DOCTYPE foo [<!ENTITY xxe SYSTEM "file:///etc/passwd">]>
            <w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">
              <w:body><w:p><w:r><w:t>&xxe;</w:t></w:r></w:p></w:body>
            </w:document>"#;
    let err = import_clipboard_payload(
        &mut session,
        &ClipboardPayload {
            ooxml_fragment: Some(xxe_ooxml.to_owned()),
            ..Default::default()
        },
        PasteMode::KeepSourceFormatting,
    )
    .unwrap_err();
    assert!(matches!(
        err,
        CommandError::BadRequest(_) | CommandError::Rejected(_) | CommandError::Engine(_)
    ));

    let entity_html = "<!DOCTYPE html [<!ENTITY a 'aaaaaaaa'>]><p>&a;</p>";
    let err = import_clipboard_payload(
        &mut session,
        &ClipboardPayload {
            word_html: Some(entity_html.to_owned()),
            ..Default::default()
        },
        PasteMode::KeepSourceFormatting,
    )
    .unwrap_err();
    assert!(matches!(
        err,
        CommandError::BadRequest(_) | CommandError::PayloadTooLarge(_)
    ));

    // 4. Oversized payload (> MAX_CLIPBOARD_BYTES).
    let huge = "a".repeat(MAX_CLIPBOARD_BYTES + 1);
    let err = import_clipboard_payload(
        &mut session,
        &ClipboardPayload {
            plain_text: Some(huge),
            ..Default::default()
        },
        PasteMode::KeepTextOnly,
    )
    .unwrap_err();
    assert!(matches!(err, CommandError::PayloadTooLarge(_)));
}

#[test]
fn paste_modes_respect_source_merge_and_keep_text_only() {
    let mut session = blank_session();
    let p0 = body_para_ids(&session)[0];
    let main_part_id = session.package().main_part_id().clone();
    session
        .transact_story(
            StoryScope::Body,
            vec![
                TreeDocOp::InsertText {
                    paragraph_id: p0,
                    offset: 0,
                    text: "Dest".to_owned(),
                },
                TreeDocOp::SetRunProperties {
                    paragraph_id: p0,
                    start: 0,
                    end: 4,
                    properties: vec![
                        OoxmlProperty::with_attrs(
                            "rFonts",
                            [("ascii", "Georgia"), ("hAnsi", "Georgia")],
                        ),
                        OoxmlProperty::val("sz", "28"),
                    ],
                },
            ],
            TransactionOptions::interactive(),
        )
        .expect("setup dest");
    session
        .set_selection(DocumentSelection::collapsed(
            StoryScope::Body,
            CaretPosition {
                part_id: main_part_id,
                paragraph_id: p0,
                utf16_offset: 4,
            },
        ))
        .expect("caret at end");

    let payload = ClipboardPayload {
            plain_text: Some("Src".to_owned()),
            word_html: Some(
                "<!--StartFragment--><p><span style=\"font-family: Impact; font-size: 20pt; font-weight: bold;\">Src</span></p><!--EndFragment-->".to_owned(),
            ),
            ..Default::default()
        };

    import_clipboard_payload(&mut session, &payload, PasteMode::KeepTextOnly)
        .expect("paste keep text only");
    assert_eq!(body_para_text(&session, 0), "DestSrc");
    let xml = String::from_utf8(
        rocx_store::serialize_ooxml_part(session.package().main_part()).expect("serialize"),
    )
    .expect("utf8");
    assert!(!xml.contains("Impact"));

    assert!(session.undo().is_some());
    import_clipboard_payload(&mut session, &payload, PasteMode::MergeFormatting)
        .expect("paste merge formatting");
    let xml_merge = String::from_utf8(
        rocx_store::serialize_ooxml_part(session.package().main_part()).expect("serialize"),
    )
    .expect("utf8");
    assert!(xml_merge.contains("Georgia"));
    assert!(!xml_merge.contains("Impact"));
    assert!(xml_merge.contains("<w:b/>") || xml_merge.contains("<w:b "));
}

#[test]
fn single_image_copy_exports_png_and_paste_embeds_media_and_single_undo() {
    let mut session = blank_session();
    let p0 = body_para_ids(&session)[0];
    let change = session
        .transact_story(
            StoryScope::Body,
            vec![TreeDocOp::InsertDrawing {
                paragraph_id: p0,
                offset: 0,
                width_emu: 914_400,
                height_emu: 914_400,
                content_type: "image/png".to_owned(),
                bytes: TINY_PNG_BYTES.to_vec(),
                name: "Pic1".to_owned(),
                alt_text: Some("Pixel".to_owned()),
                anchor: None,
            }],
            TransactionOptions::interactive(),
        )
        .expect("insert png");
    let drawing_id = *change
        .created_nodes
        .iter()
        .find(|&&id| {
            rocx_store::ops::find_element_in_part(session.package().main_part(), id)
                .is_some_and(|e| e.kind == rocx_store::NodeKind::Drawing)
        })
        .expect("drawing id");
    session
        .selection_mut_direct()
        .set_selected_drawing(Some(drawing_id));
    let exported = export_selection_to_clipboard(&session).expect("export drawing");
    assert_eq!(exported.png_bytes.as_deref(), Some(TINY_PNG_BYTES));

    let mut dst = blank_session();
    import_clipboard_payload(
        &mut dst,
        &ClipboardPayload {
            plain_text: Some("Line1\r\nLine2😀".to_owned()),
            ..Default::default()
        },
        PasteMode::KeepTextOnly,
    )
    .expect("multiline paste");
    assert_eq!(body_para_text(&dst, 0), "Line1");
    assert_eq!(body_para_text(&dst, 1), "Line2😀");
    assert!(
        dst.undo().is_some(),
        "single undo step must undo multi-paragraph paste"
    );
    assert_eq!(body_para_ids(&dst).len(), 1);
    assert_eq!(body_para_text(&dst, 0), "");
}

#[test]
fn single_undo_reverts_rich_image_and_multipara_link_pastes_and_direct_errors_roll_back() {
    assert_single_undo_image_paste();
    assert_single_undo_multipara_link_paste();
    assert_direct_import_error_rollback();
    assert_mid_materialization_error_rollback();
}

#[test]
fn merged_table_paste_leaves_surviving_caret_for_insert_text() {
    let mut session = blank_session();
    let html = "<!--StartFragment--><table><tr><td>A</td><td>B</td></tr><tr><td colspan=\"2\">C</td></tr></table><!--EndFragment-->".to_owned();
    import_clipboard_payload(
        &mut session,
        &ClipboardPayload {
            word_html: Some(html),
            ..Default::default()
        },
        PasteMode::KeepSourceFormatting,
    )
    .expect("paste merged table");

    session
        .execute_command(crate::commands::CommandRequest::new(
            rocx_contracts::CommandId::new("edit.insertText").unwrap(),
            serde_json::json!({ "text": "!" }),
        ))
        .expect("insert text after merged table paste must use surviving cell paragraph");

    let focus_pid = session.selection().focus().paragraph_id;
    let p = rocx_store::ops::find_element_in_part(session.package().main_part(), focus_pid)
        .expect("surviving paragraph");
    assert_eq!(project_final_paragraph_text(p), "C!");
}

#[test]
fn hyperlink_paste_allows_unlinked_offsets_and_avoids_nested_links() {
    let mut session = blank_session();
    let p0 = body_para_ids(&session)[0];
    let part_id = session.package().main_part_id().clone();
    session
        .transact_story(
            StoryScope::Body,
            vec![
                TreeDocOp::InsertText {
                    paragraph_id: p0,
                    offset: 0,
                    text: "Existing and tail".to_owned(),
                },
                TreeDocOp::InsertHyperlink {
                    paragraph_id: p0,
                    start: 0,
                    end: 8,
                    url: Some("https://first.example".to_owned()),
                    anchor: None,
                    tooltip: None,
                },
            ],
            TransactionOptions::interactive(),
        )
        .expect("setup existing hyperlink");

    // 1. Paste hyperlink at unlinked offset 17 (end of "Existing and tail") -> BOTH links exist!
    session
        .set_selection(DocumentSelection::collapsed(
            StoryScope::Body,
            CaretPosition {
                part_id: part_id.clone(),
                paragraph_id: p0,
                utf16_offset: 17,
            },
        ))
        .expect("unlinked caret");
    import_clipboard_payload(
            &mut session,
            &ClipboardPayload {
                word_html: Some(
                    "<!--StartFragment--><p> <a href=\"https://example.org\">Link</a></p><!--EndFragment-->".to_owned(),
                ),
                ..Default::default()
            },
            PasteMode::KeepSourceFormatting,
        )
        .expect("paste link at unlinked offset");
    let xml = String::from_utf8(
        rocx_store::serialize_ooxml_part(session.package().main_part()).expect("serialize"),
    )
    .expect("utf8");
    assert_eq!(xml.matches("<w:hyperlink").count(), 2);
    let ext_rels: Vec<_> = session
        .package()
        .relationships()
        .for_owner(Some(&part_id))
        .iter()
        .filter(|r| r.target_mode == rocx_store::TargetMode::External)
        .collect();
    assert_eq!(ext_rels.len(), 2);

    // 2. Paste hyperlink INSIDE existing hyperlink [0..8) at offset 4 -> avoids nested <w:hyperlink>.
    session
        .set_selection(DocumentSelection::collapsed(
            StoryScope::Body,
            CaretPosition {
                part_id,
                paragraph_id: p0,
                utf16_offset: 4,
            },
        ))
        .expect("inside existing hyperlink");
    import_clipboard_payload(
            &mut session,
            &ClipboardPayload {
                word_html: Some(
                    "<!--StartFragment--><p><a href=\"https://nested.example\">Inner</a></p><!--EndFragment-->".to_owned(),
                ),
                ..Default::default()
            },
            PasteMode::KeepSourceFormatting,
        )
        .expect("paste inside existing hyperlink without nesting error");
    assert!(body_para_text(&session, 0).contains("ExisInnerting"));
    let xml2 = String::from_utf8(
        rocx_store::serialize_ooxml_part(session.package().main_part()).expect("serialize"),
    )
    .expect("utf8");
    assert_eq!(xml2.matches("<w:hyperlink").count(), 2);
}

#[test]
fn html_nested_tables_case_insensitive_and_corrupt_data_img_and_ooxml_edge_cases() {
    let tiny_b64 =
        base64::Engine::encode(&base64::engine::general_purpose::STANDARD, TINY_PNG_BYTES);

    // 1. Nested <table>...</table> does not close outer table early; DATA: case-insensitive;
    //    corrupt base64 <img> stripped cleanly; extreme height clamped.
    let mut session = blank_session();
    let html = format!(
        "<!--StartFragment--><table><tr><td>Outer<table><tr><td>Inner</td></tr></table>Tail</td></tr></table>\
             <p><img src=\"DATA:IMAGE/PNG;base64,{tiny_b64}\" width=\"10\" height=\"999999999\"/>\
             <img src=\"data:image/png;base64,!!!corrupt!!!\"/>KeepText</p><!--EndFragment-->"
    );
    import_clipboard_payload(
        &mut session,
        &ClipboardPayload {
            word_html: Some(html),
            ..Default::default()
        },
        PasteMode::KeepSourceFormatting,
    )
    .expect("nested table + case-insensitive data + corrupt img stripped");
    assert_eq!(session.store().body().index().tables().len(), 1);
    assert_eq!(session.store().body().index().drawings().len(), 1);
    let xml = String::from_utf8(
        rocx_store::serialize_ooxml_part(session.package().main_part()).expect("serialize"),
    )
    .expect("utf8");
    assert!(xml.contains("Outer"));
    assert!(xml.contains("Inner"));
    assert!(xml.contains("Tail"));
    assert!(xml.contains("KeepText"));

    // 2. OOXML fragment with duplicate <w:b/> in <w:rPr> and invalid <w:gridCol w:w="0"/> falls back cleanly.
    let mut ooxml_session = blank_session();
    let ooxml = format!(
        r#"<w:document xmlns:w="{}"><w:body>
              <w:p><w:r><w:rPr><w:b/><w:b/></w:rPr><w:t>DupBold</w:t></w:r></w:p>
              <w:tbl><w:tblGrid><w:gridCol w:w="0"/><w:gridCol w:w="999999"/></w:tblGrid>
                <w:tr><w:tc><w:p><w:r><w:t>C1</w:t></w:r></w:p></w:tc><w:tc><w:p><w:r><w:t>C2</w:t></w:r></w:p></w:tc></w:tr>
              </w:tbl>
            </w:body></w:document>"#,
        rocx_store::WML_NS
    );
    import_clipboard_payload(
        &mut ooxml_session,
        &ClipboardPayload {
            ooxml_fragment: Some(ooxml),
            ..Default::default()
        },
        PasteMode::KeepSourceFormatting,
    )
    .expect("dedup props and invalid gridCol fallback succeed");
    assert_eq!(body_para_text(&ooxml_session, 0), "DupBold");
    assert_eq!(ooxml_session.store().body().index().tables().len(), 1);

    // 3. Multi-byte UTF-8 crossing byte 4096 in HTML prefix scan works cleanly.
    let prefix = "é".repeat(2100); // 4200 bytes; byte 4096 lies inside a 2-byte UTF-8 sequence.
    let mut utf8_session = blank_session();
    import_clipboard_payload(
        &mut utf8_session,
        &ClipboardPayload {
            word_html: Some(format!("<p>{prefix}</p>")),
            ..Default::default()
        },
        PasteMode::KeepSourceFormatting,
    )
    .expect("multibyte boundary prefix scan");
    assert_eq!(body_para_text(&utf8_session, 0), prefix);
}

#[test]
fn html_table_colspan_63_with_trailing_cells_and_excess_rows_do_not_underflow() {
    let mut session = blank_session();
    let html = "<table><tr><td colspan=\"63\">First</td><td>Second</td><td>Third</td></tr></table>";
    import_clipboard_payload(
        &mut session,
        &ClipboardPayload {
            word_html: Some(html.to_owned()),
            ..Default::default()
        },
        PasteMode::KeepSourceFormatting,
    )
    .expect("colspan=63 + trailing cells must not panic or underflow");
    assert_eq!(session.store().body().index().tables().len(), 1);

    let mut many_rows = super::super::ClipTable::default();
    for _ in 0..(super::super::MAX_TABLE_ROWS + 5) {
        many_rows.rows.push(vec![super::super::ClipCell {
            colspan: 1,
            rowspan: 1,
            ..Default::default()
        }]);
    }
    let grid = super::super::compute_html_grid_layout(&many_rows);
    assert_eq!(grid.rows, super::super::MAX_TABLE_ROWS);
    assert_eq!(grid.placements.len(), super::super::MAX_TABLE_ROWS);
}
