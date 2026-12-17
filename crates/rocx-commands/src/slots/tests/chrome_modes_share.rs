use super::*;

#[test]
fn both_chrome_modes_share_valid_slot_ids_commands_and_14_locale_labels() {
    assert!(!SLOT_REGISTRY.is_empty(), "SLOT_REGISTRY must not be empty");
    assert!(!RIBBON_TABS.is_empty(), "RIBBON_TABS must not be empty");
    assert!(!CLASSIC_MENUS.is_empty(), "CLASSIC_MENUS must not be empty");
    assert!(
        !CLASSIC_TOOLBARS.is_empty(),
        "CLASSIC_TOOLBARS must not be empty"
    );

    let mut all_label_keys: Vec<&'static str> = Vec::new();
    collect_and_validate_registry(&mut all_label_keys);
    collect_and_validate_chrome_layouts(&mut all_label_keys);
    verify_labels_across_all_locales(&all_label_keys);

    let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    let shared_slots = [
        "text.bold",
        "text.italic",
        "edit.undo",
        "edit.redo",
        "file.save",
        "paragraph.alignLeft",
        "paragraph.listBullet",
        "table.insertRowAbove",
        "image.wrap",
        "edit.cut",
        "file.print",
    ];

    assert_eq!(session.chrome_mode(), ChromeMode::ModernRibbon);
    let ribbon_states: Vec<_> = shared_slots
        .iter()
        .map(|id| slot_state(&session, id))
        .collect();

    execute_slot(&mut session, "view.chrome_mode", None).unwrap();
    assert_eq!(session.chrome_mode(), ChromeMode::ClassicMenus);
    let classic_states: Vec<_> = shared_slots
        .iter()
        .map(|id| slot_state(&session, id))
        .collect();

    assert_eq!(ribbon_states, classic_states);
}

#[test]
fn unwired_slots_render_disabled_with_engine_reason() {
    let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    for unwired in [
        "file.print",
        "styles.inspector",
        "view.ruler",
        "view.paragraphMarks",
        "view.navigationPane",
        "window.newWindow",
        "help.about",
        "slot.nonExistent",
    ] {
        let state = slot_state(&session, unwired);
        assert!(!state.enabled, "expected `{unwired}` disabled");
        assert!(!state.active);
        assert_eq!(state.reason_key, Some("disabledReason.notWired"));
        assert!(!state.disabled_reason.is_empty());

        let err = execute_slot(&mut session, unwired, None)
            .expect_err("unwired slot execution must fail cleanly");
        assert_eq!(err.control_error_code(), ControlErrorCode::UnknownCommand);
    }

    // Wired style gallery, design, pasteSpecial, and format.tabs slots resolve enabled and execute cleanly.
    assert!(slot_state(&session, "styles.gallery").enabled);
    assert!(slot_state(&session, "format.tabs").enabled);
    assert!(slot_state(&session, "design.themes").enabled);
    assert!(slot_state(&session, "design.colors").enabled);
    assert!(slot_state(&session, "design.fonts").enabled);
    assert!(slot_state(&session, "edit.pasteSpecial").enabled);
    execute_slot(&mut session, "styles.gallery", Some(json!("Normal"))).unwrap();
    execute_slot(
        &mut session,
        "format.tabs",
        Some(json!({ "stops": [{ "positionTwips": 1440, "alignment": "left" }] })),
    )
    .unwrap();
}

#[test]
fn execute_slot_drives_real_session_formatting_lists_tables_and_mode_toggles() {
    let dir = TempDirGuard::new("exec");
    let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    let p0 = session.store().body().index().paragraphs()[0];
    let part_id = session.package().main_part_id().clone();

    session
        .transact_story(
            StoryScope::Body,
            [TreeDocOp::InsertText {
                paragraph_id: p0,
                offset: 0,
                text: "Chrome text".to_owned(),
            }],
            TransactionOptions::interactive(),
        )
        .unwrap();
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
                    utf16_offset: 6,
                },
            )
            .unwrap(),
        )
        .unwrap();

    assert!(!slot_state(&session, "text.bold").active);
    execute_slot(&mut session, "text.bold", None).unwrap();
    assert!(slot_state(&session, "text.bold").active);

    execute_slot(&mut session, "font.family", Some(json!("Georgia"))).unwrap();
    execute_slot(&mut session, "font.size", Some(json!(14.0))).unwrap();
    execute_slot(&mut session, "text.color", Some(json!("1F4E79"))).unwrap();
    execute_slot(&mut session, "text.highlight", Some(json!("yellow"))).unwrap();

    assert!(slot_state(&session, "paragraph.alignLeft").active);
    assert!(!slot_state(&session, "paragraph.alignCenter").active);
    execute_slot(&mut session, "paragraph.alignCenter", None).unwrap();
    assert!(slot_state(&session, "paragraph.alignCenter").active);
    assert!(!slot_state(&session, "paragraph.alignLeft").active);
    execute_slot(&mut session, "paragraph.alignJustify", None).unwrap();
    assert!(slot_state(&session, "paragraph.alignJustify").active);

    execute_slot(&mut session, "paragraph.lineSpacing", Some(json!(1.5))).unwrap();
    execute_slot(&mut session, "paragraph.increaseIndent", None).unwrap();
    execute_slot(&mut session, "paragraph.decreaseIndent", None).unwrap();
    execute_slot(&mut session, "paragraph.contextualSpacing", None).unwrap();
    assert!(slot_state(&session, "paragraph.contextualSpacing").active);

    assert!(!slot_state(&session, "paragraph.listBullet").active);
    execute_slot(&mut session, "paragraph.listBullet", None).unwrap();
    assert!(slot_state(&session, "paragraph.listBullet").active);
    assert!(!slot_state(&session, "paragraph.listOrdered").active);
    execute_slot(&mut session, "paragraph.listBullet", None).unwrap();
    assert!(!slot_state(&session, "paragraph.listBullet").active);

    execute_slot(&mut session, "paragraph.listOrdered", None).unwrap();
    assert!(slot_state(&session, "paragraph.listOrdered").active);
    assert!(!slot_state(&session, "paragraph.listBullet").active);

    // Contextual table slots start disabled outside table and become enabled after insert.
    assert!(!slot_state(&session, "table.insertRowBelow").enabled);
    execute_slot(&mut session, "insert.table", None).unwrap();
    assert!(slot_state(&session, "table.insertRowBelow").enabled);
    execute_slot(&mut session, "table.insertRowBelow", None).unwrap();
    execute_slot(&mut session, "table.cellFill", Some(json!("D9E1F2"))).unwrap();

    // Mode toggles, zoom, locale, saveAs, and export.
    execute_slot(&mut session, "view.direction", None).unwrap();
    assert_eq!(session.direction(), TextDirection::Rtl);
    assert!(slot_state(&session, "view.direction").active);
    execute_slot(&mut session, "view.setLocale", Some(json!("de"))).unwrap();
    assert_eq!(session.locale(), Locale::De);
    assert_eq!(session.direction(), TextDirection::Ltr);

    execute_slot(&mut session, "view.zoom", Some(json!(1.25))).unwrap();
    assert!((session.zoom() - 1.25).abs() < 1e-6);

    let save_path = dir.0.join("chrome_out.docx");
    execute_slot(
        &mut session,
        "file.saveAs",
        Some(json!({ "path": save_path.to_string_lossy() })),
    )
    .unwrap();
    assert!(save_path.exists());

    let md_path = dir.0.join("chrome_out.md");
    execute_slot(
        &mut session,
        "file.exportMarkdown",
        Some(json!(md_path.to_string_lossy())),
    )
    .unwrap();
    assert!(md_path.exists());

    let bad_type = execute_slot(&mut session, "font.family", Some(json!(123)));
    assert!(bad_type.is_err());
}

#[test]
fn export_odt_slot_writes_valid_odt_without_rebinding_session() {
    let dir = TempDirGuard::new("export_odt_slot");
    let desc = slot_descriptor("file.exportOdt").expect("file.exportOdt descriptor");
    assert_eq!(desc.label_key, "toolbar.exportOdt");
    assert_eq!(desc.command, Some("file.export"));
    assert_eq!(desc.dispatch, SlotDispatchKind::Export);

    let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    let p0 = session.store().body().index().paragraphs()[0];
    session
        .transact_story(
            StoryScope::Body,
            [TreeDocOp::InsertText {
                paragraph_id: p0,
                offset: 0,
                text: "Slot export ODT".to_owned(),
            }],
            TransactionOptions::interactive(),
        )
        .unwrap();

    let save_path = dir.0.join("bound.docx");
    execute_slot(
        &mut session,
        "file.saveAs",
        Some(json!({ "path": save_path.to_string_lossy() })),
    )
    .unwrap();

    let odt_path = dir.0.join("chrome_out.odt");
    execute_slot(
        &mut session,
        "file.exportOdt",
        Some(json!(odt_path.to_string_lossy())),
    )
    .unwrap();
    assert!(odt_path.exists());

    let odt_bytes = std::fs::read(&odt_path).unwrap();
    let odt_zip = rocx_store::read_zip_bounded(&odt_bytes, &ResourceLimits::DEFAULT).unwrap();
    assert_eq!(
        odt_zip.get("mimetype").map(|e| e.bytes.as_slice()),
        Some(b"application/vnd.oasis.opendocument.text".as_slice())
    );
    assert!(odt_zip.get("content.xml").is_some());
    assert_eq!(session.lifecycle().source_path, Some(save_path));
    assert_eq!(session.lifecycle().opened_format, rocx_io::FormatId::Docx);
}

#[test]
fn tracked_changes_mode_disables_mutating_slots_with_localized_engine_reason() {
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
    let bytes = rocx_store::write_zip_deterministic(&[
            ("[Content_Types].xml".to_owned(), ct.as_bytes()),
            ("_rels/.rels".to_owned(), root_rels.as_bytes()),
            (
                "word/_rels/document.xml.rels".to_owned(),
                doc_rels.as_bytes(),
            ),
            (
                "word/document.xml".to_owned(),
                format!(
                    r#"<w:document xmlns:w="{WML_NS}"><w:body><w:p><w:r><w:t>Hello</w:t></w:r></w:p></w:body></w:document>"#
                )
                .as_bytes(),
            ),
            (
                "word/styles.xml".to_owned(),
                format!(r#"<w:styles xmlns:w="{WML_NS}"/>"#).as_bytes(),
            ),
            (
                "word/settings.xml".to_owned(),
                format!(r#"<w:settings xmlns:w="{WML_NS}"><w:trackRevisions/></w:settings>"#)
                    .as_bytes(),
            ),
        ])
        .unwrap();
    let (pkg, _) = OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT).unwrap();
    let mut session = EditorSession::from_package(pkg, None, SessionConfig::default()).unwrap();

    // Structural controls remain disabled under trackRevisions with localized trackedOnly reason.
    let pb_state = slot_state(&session, "insert.pageBreak");
    assert!(!pb_state.enabled);
    assert_eq!(pb_state.reason_key, Some("disabledReason.trackedOnly"));
    assert!(!pb_state.disabled_reason.is_empty());

    execute_slot(&mut session, "view.setLocale", Some(json!("fr"))).unwrap();
    let fr_pb = slot_state(&session, "insert.pageBreak");
    assert_eq!(fr_pb.reason_key, Some("disabledReason.trackedOnly"));
    assert_ne!(fr_pb.disabled_reason, pb_state.disabled_reason);

    for structural_slot in ["insert.table", "table.insertRowBelow", "styles.new"] {
        assert_eq!(
            slot_state(&session, structural_slot).reason_key,
            Some("disabledReason.trackedOnly"),
            "`{structural_slot}` must remain disabled under trackRevisions"
        );
    }

    // Non-mutating chrome controls remain enabled under trackRevisions.
    assert!(slot_state(&session, "view.chrome_mode").enabled);
    assert!(slot_state(&session, "view.zoom_in").enabled);
    assert!(slot_state(&session, "tools.spelling").enabled);
    assert!(slot_state(&session, "edit.find").enabled);
    assert!(slot_state(&session, "tools.wordCount").enabled);

    // Text formatting, paste, replace, and selected cut now execute through TrackedAuthoringEngine.
    assert!(slot_state(&session, "text.bold").enabled);
    assert!(slot_state(&session, "edit.paste").enabled);
    assert!(slot_state(&session, "edit.pastePlain").enabled);
    assert!(slot_state(&session, "edit.replace").enabled);
    let p0 = session.store().body().index().paragraphs()[0];
    let part_id = session.package().main_part_id().clone();
    session
        .set_selection(
            DocumentSelection::new(
                StoryScope::Body,
                rocx_layout::CaretPosition {
                    part_id: part_id.clone(),
                    paragraph_id: p0,
                    utf16_offset: 0,
                },
                rocx_layout::CaretPosition {
                    part_id,
                    paragraph_id: p0,
                    utf16_offset: 5,
                },
            )
            .unwrap(),
        )
        .unwrap();
    assert!(slot_state(&session, "edit.cut").enabled);
}

#[test]
fn task6_clipboard_find_replace_and_word_count_slots_execute_cleanly() {
    let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    let p0 = session.store().body().index().paragraphs()[0];
    let part_id = session.package().main_part_id().clone();

    execute_slot(
        &mut session,
        "edit.pastePlain",
        Some(json!({
            "plainText": "Hello World",
            "wordHtml": "<p><b>Hello World</b></p>"
        })),
    )
    .unwrap();
    let elem = rocx_store::ops::find_element_in_part(session.package().main_part(), p0).unwrap();
    assert_eq!(
        rocx_store::project_final_paragraph_text(elem),
        "Hello World"
    );
    let xml =
        String::from_utf8(rocx_store::serialize_ooxml_part(session.package().main_part()).unwrap())
            .unwrap();
    assert!(!xml.contains("<w:b/") && !xml.contains("<w:b "));

    let wc = execute_slot(&mut session, "tools.wordCount", None).unwrap();
    assert_eq!(wc.data["words"], 2);

    // Missing query on edit.find / edit.replace returns BadRequest cleanly (no panic).
    let find_empty = execute_slot(&mut session, "edit.find", None).unwrap_err();
    assert_eq!(
        find_empty.control_error_code(),
        ControlErrorCode::BadRequest
    );
    let replace_empty = execute_slot(&mut session, "edit.replace", None).unwrap_err();
    assert_eq!(
        replace_empty.control_error_code(),
        ControlErrorCode::BadRequest
    );

    let found = execute_slot(&mut session, "edit.find", Some(json!("World"))).unwrap();
    assert_eq!(found.data["totalMatches"], 1);

    let replaced = execute_slot(
        &mut session,
        "edit.replace",
        Some(json!({ "query": "World", "replacement": "Rust" })),
    )
    .unwrap();
    assert_eq!(replaced.data["replaced"], true);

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
                    utf16_offset: 5,
                },
            )
            .unwrap(),
        )
        .unwrap();
    let cut = execute_slot(&mut session, "edit.cut", None).unwrap();
    assert_eq!(cut.data["plainText"], "Hello");
    let paste = execute_slot(&mut session, "edit.paste", None).unwrap();
    assert_eq!(paste.data["pasted"], true);
}

#[test]
fn contextual_picture_slots_follow_drawing_selection_and_execute() {
    let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    let before = slot_state(&session, "image.wrap");
    assert!(!before.enabled);
    assert_eq!(before.reason_key, Some("disabledReason.noDrawing"));

    let png_b64 = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNkYAAAAAYAAjCB0C8AAAAASUVORK5CYII=";
    execute_slot(
        &mut session,
        "insert.image",
        Some(json!({ "bytesBase64": png_b64, "contentType": "image/png" })),
    )
    .unwrap();

    assert!(slot_state(&session, "image.wrap").enabled);
    assert!(slot_state(&session, "image.rotateClockwise").enabled);
    assert!(slot_state(&session, "image.flipHorizontal").enabled);
    assert!(slot_state(&session, "image.flipVertical").enabled);
    assert!(slot_state(&session, "image.delete").enabled);

    // Inline drawing (<wp:inline>): 4-step 90-deg rotation wrap and flipH/flipV toggles.
    for expected_rot in ["5400000", "10800000", "16200000", "0"] {
        execute_slot(&mut session, "image.rotateClockwise", None).unwrap();
        assert_eq!(
            selected_drawing_xfrm_attrs(&session).0.as_deref(),
            Some(expected_rot)
        );
    }
    for expected_h in ["1", "0", "1"] {
        execute_slot(&mut session, "image.flipHorizontal", None).unwrap();
        assert_eq!(
            selected_drawing_xfrm_attrs(&session).1.as_deref(),
            Some(expected_h)
        );
    }
    for expected_v in ["1", "0", "1"] {
        execute_slot(&mut session, "image.flipVertical", None).unwrap();
        assert_eq!(
            selected_drawing_xfrm_attrs(&session).2.as_deref(),
            Some(expected_v)
        );
    }

    // Convert to floating (<wp:anchor>) and verify rotation wrap + flip toggles still work.
    execute_slot(&mut session, "image.wrap", Some(json!("square"))).unwrap();
    for expected_rot in ["5400000", "10800000", "16200000", "0"] {
        execute_slot(&mut session, "image.rotateClockwise", None).unwrap();
        assert_eq!(
            selected_drawing_xfrm_attrs(&session).0.as_deref(),
            Some(expected_rot)
        );
    }
    for expected_h in ["0", "1"] {
        execute_slot(&mut session, "image.flipHorizontal", None).unwrap();
        assert_eq!(
            selected_drawing_xfrm_attrs(&session).1.as_deref(),
            Some(expected_h)
        );
    }
    for expected_v in ["0", "1"] {
        execute_slot(&mut session, "image.flipVertical", None).unwrap();
        assert_eq!(
            selected_drawing_xfrm_attrs(&session).2.as_deref(),
            Some(expected_v)
        );
    }

    // Explicit parameter overrides still apply directly.
    execute_slot(
        &mut session,
        "image.rotateClockwise",
        Some(json!({ "rotation60k": 2_700_000, "flipH": false })),
    )
    .unwrap();
    assert_eq!(
        selected_drawing_xfrm_attrs(&session),
        (
            Some("2700000".to_owned()),
            Some("0".to_owned()),
            Some("1".to_owned())
        )
    );

    execute_slot(
        &mut session,
        "image.properties",
        Some(json!({ "altText": "Diagram" })),
    )
    .unwrap();
    execute_slot(&mut session, "image.delete", None).unwrap();

    let after_delete = slot_state(&session, "image.wrap");
    assert!(!after_delete.enabled);
    assert_eq!(after_delete.reason_key, Some("disabledReason.noDrawing"));
}

#[test]
fn parameter_requiring_dialog_slots_reject_none_without_stripping_formatting() {
    let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    let p0 = session.store().body().index().paragraphs()[0];
    let part_id = session.package().main_part_id().clone();

    session
        .transact_story(
            StoryScope::Body,
            [TreeDocOp::InsertText {
                paragraph_id: p0,
                offset: 0,
                text: "Styled text".to_owned(),
            }],
            TransactionOptions::interactive(),
        )
        .unwrap();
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
            .unwrap(),
        )
        .unwrap();

    execute_slot(
        &mut session,
        "format.font",
        Some(json!({ "family": "Georgia" })),
    )
    .unwrap();
    execute_slot(
        &mut session,
        "format.bordersAndShading",
        Some(json!({
            "edges": [{ "edge": "top", "val": "single", "sizeEighthsPt": 8, "color": "1F4E79" }]
        })),
    )
    .unwrap();

    let rev_before = session.snapshot().revision;
    let xml_before =
        String::from_utf8(rocx_store::serialize_ooxml_part(session.package().main_part()).unwrap())
            .unwrap();
    assert!(xml_before.contains("w:rFonts"));
    assert!(xml_before.contains("Georgia"));
    assert!(xml_before.contains("w:pBdr"));

    for slot_id in [
        "format.font",
        "format.bordersAndShading",
        "paragraph.borders",
        "format.paragraph",
        "format.tabs",
        "edit.find",
        "edit.replace",
        "file.open",
        "file.saveAs",
        "styles.new",
        "styles.modify",
        "insert.hyperlink",
        "insert.bookmark",
        "insert.equation",
        "insert.watermark",
        "design.pageColor",
        "design.pageBorders",
        "layout.columns",
        "layout.lineNumbers",
        "layout.pageSetup",
        "tools.language",
        "insert.image",
    ] {
        let err = execute_slot(&mut session, slot_id, None)
            .expect_err(&format!("`{slot_id}` must reject None"));
        assert!(
            matches!(err, CommandError::BadRequest(_)),
            "expected BadRequest for `{slot_id}` with None, got {err:?}"
        );
        assert_eq!(err.control_error_code(), ControlErrorCode::BadRequest);
    }

    // Preserve <w:rFonts> and <w:pBdr> and revision across rejected parameterless calls.
    assert_eq!(session.snapshot().revision, rev_before);
    let xml_after_text_slots =
        String::from_utf8(rocx_store::serialize_ooxml_part(session.package().main_part()).unwrap())
            .unwrap();
    assert_eq!(xml_after_text_slots, xml_before);

    // Table context: table.properties and table.cellBorders reject None without empty edits.
    execute_slot(&mut session, "insert.table", None).unwrap();
    let rev_table = session.snapshot().revision;
    for table_slot in ["table.properties", "table.cellBorders"] {
        let err = execute_slot(&mut session, table_slot, None)
            .expect_err(&format!("`{table_slot}` must reject None"));
        assert_eq!(err.control_error_code(), ControlErrorCode::BadRequest);
    }
    assert_eq!(session.snapshot().revision, rev_table);
    execute_slot(&mut session, "table.splitCell", None).unwrap();

    // Picture context: image.properties, image.crop, and image.resize reject None.
    let png_b64 = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNkYAAAAAYAAjCB0C8AAAAASUVORK5CYII=";
    execute_slot(
        &mut session,
        "insert.image",
        Some(json!({ "bytesBase64": png_b64, "contentType": "image/png" })),
    )
    .unwrap();
    let rev_img = session.snapshot().revision;
    for img_slot in ["image.properties", "image.crop", "image.resize"] {
        let err = execute_slot(&mut session, img_slot, None)
            .expect_err(&format!("`{img_slot}` must reject None"));
        assert_eq!(err.control_error_code(), ControlErrorCode::BadRequest);
    }
    assert_eq!(session.snapshot().revision, rev_img);

    // Intentionally parameterless Dialog/Command slots remain operational on None.
    assert!(execute_slot(&mut session, "tools.wordCount", None).is_ok());
    assert!(execute_slot(&mut session, "tools.spelling", None).is_ok());
    assert!(execute_slot(&mut session, "styles.manage", None).is_ok());
    assert!(execute_slot(&mut session, "file.updateAttachedTemplate", None).is_ok());
}

#[test]
fn value_slots_reject_none_and_null_without_stripping_formatting() {
    let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    let p0 = session.store().body().index().paragraphs()[0];
    let part_id = session.package().main_part_id().clone();

    session
        .transact_story(
            StoryScope::Body,
            [TreeDocOp::InsertText {
                paragraph_id: p0,
                offset: 0,
                text: "Styled text".to_owned(),
            }],
            TransactionOptions::interactive(),
        )
        .unwrap();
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
            .unwrap(),
        )
        .unwrap();

    execute_slot(&mut session, "font.family", Some(json!("Georgia"))).unwrap();
    execute_slot(&mut session, "font.size", Some(json!(14.0))).unwrap();
    execute_slot(&mut session, "text.color", Some(json!("1F4E79"))).unwrap();
    execute_slot(&mut session, "text.highlight", Some(json!("yellow"))).unwrap();
    execute_slot(&mut session, "paragraph.lineSpacing", Some(json!(1.5))).unwrap();
    execute_slot(&mut session, "paragraph.shading", Some(json!("EDEDED"))).unwrap();

    let rev_before = session.snapshot().revision;
    let xml_before =
        String::from_utf8(rocx_store::serialize_ooxml_part(session.package().main_part()).unwrap())
            .unwrap();
    assert!(xml_before.contains("w:rFonts"));
    assert!(xml_before.contains("w:sz"));
    assert!(xml_before.contains("w:color"));
    assert!(xml_before.contains("w:highlight"));
    assert!(xml_before.contains("w:spacing"));
    assert!(xml_before.contains("w:shd"));

    assert_slots_reject_none_and_null(
        &mut session,
        &[
            "edit.find",
            "font.family",
            "font.size",
            "text.color",
            "text.highlight",
            "paragraph.lineSpacing",
            "paragraph.shading",
            "styles.gallery",
            "layout.margins",
            "layout.orientation",
            "layout.pageSize",
            "view.zoom",
            "view.setLocale",
        ],
    );

    assert_eq!(session.snapshot().revision, rev_before);
    let xml_after_text =
        String::from_utf8(rocx_store::serialize_ooxml_part(session.package().main_part()).unwrap())
            .unwrap();
    assert_eq!(xml_after_text, xml_before);

    // Table context: table.cellFill and table.cellAlign reject None and Value::Null.
    execute_slot(&mut session, "insert.table", None).unwrap();
    execute_slot(&mut session, "table.cellFill", Some(json!("D9E1F2"))).unwrap();
    execute_slot(&mut session, "table.cellAlign", Some(json!("center"))).unwrap();
    let rev_table = session.snapshot().revision;
    let xml_table_before =
        String::from_utf8(rocx_store::serialize_ooxml_part(session.package().main_part()).unwrap())
            .unwrap();
    assert!(xml_table_before.contains("D9E1F2"));
    assert!(xml_table_before.contains("w:vAlign"));

    assert_slots_reject_none_and_null(&mut session, &["table.cellFill", "table.cellAlign"]);
    assert_eq!(session.snapshot().revision, rev_table);
    let xml_table_after =
        String::from_utf8(rocx_store::serialize_ooxml_part(session.package().main_part()).unwrap())
            .unwrap();
    assert_eq!(xml_table_after, xml_table_before);

    // Picture context: image.wrap rejects None and Value::Null.
    let png_b64 = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNkYAAAAAYAAjCB0C8AAAAASUVORK5CYII=";
    execute_slot(
        &mut session,
        "insert.image",
        Some(json!({ "bytesBase64": png_b64, "contentType": "image/png" })),
    )
    .unwrap();
    execute_slot(&mut session, "image.wrap", Some(json!("square"))).unwrap();
    let rev_img = session.snapshot().revision;
    let xml_img_before =
        String::from_utf8(rocx_store::serialize_ooxml_part(session.package().main_part()).unwrap())
            .unwrap();

    assert_slots_reject_none_and_null(&mut session, &["image.wrap"]);
    assert_eq!(session.snapshot().revision, rev_img);
    let xml_img_after =
        String::from_utf8(rocx_store::serialize_ooxml_part(session.package().main_part()).unwrap())
            .unwrap();
    assert_eq!(xml_img_after, xml_img_before);
}
