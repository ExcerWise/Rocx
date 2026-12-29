use super::*;

#[test]
fn formatting_preserves_d8_props_and_section_and_list_commands_work() {
    let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    let part_id = session.package().main_part_id().clone();
    let p0 = session.store().body().index().paragraphs()[0];

    exec(&mut session, "text.bold", json!({ "value": true })).unwrap();
    assert!(session.can_execute(&cmd("text.bold")).active);
    exec(
        &mut session,
        "edit.insertText",
        json!({ "text": "BoldText" }),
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
                    part_id: part_id.clone(),
                    paragraph_id: p0,
                    utf16_offset: 4,
                },
            )
            .unwrap(),
        )
        .unwrap();
    exec(&mut session, "text.fontSize", json!({ "sizePt": 16.0 })).unwrap();
    exec(
        &mut session,
        "text.fontFamily",
        json!({ "family": "Calibri" }),
    )
    .unwrap();
    exec(&mut session, "text.color", json!({ "color": "#1A2B3C" })).unwrap();
    exec(&mut session, "text.highlight", json!({ "color": "yellow" })).unwrap();
    exec(&mut session, "text.underline", json!({ "value": "double" })).unwrap();
    exec(&mut session, "text.italic", json!({})).unwrap();
    exec(&mut session, "text.strike", json!({})).unwrap();
    exec(&mut session, "text.subscript", json!({})).unwrap();
    exec(&mut session, "text.superscript", json!({ "value": false })).unwrap();
    assert!(session.can_execute(&cmd("text.bold")).active);

    exec(
        &mut session,
        "paragraph.lineSpacing",
        json!({ "multiple": 1.5 }),
    )
    .unwrap();
    exec(
        &mut session,
        "paragraph.indent",
        json!({ "leftTwips": 720 }),
    )
    .unwrap();
    exec(
        &mut session,
        "paragraph.shading",
        json!({ "fill": "EEEEEE" }),
    )
    .unwrap();
    exec(&mut session, "paragraph.contextualSpacing", json!({})).unwrap();
    exec(
        &mut session,
        "paragraph.borders",
        json!({
            "edges": [{ "edge": "bottom", "val": "single", "sizeEighthsPt": 6 }]
        }),
    )
    .unwrap();

    exec(
        &mut session,
        "paragraph.listToggle",
        json!({ "kind": "bullet" }),
    )
    .unwrap();
    assert_eq!(
        session
            .can_execute(&cmd("paragraph.listLevelUp"))
            .reason_key,
        Some("disabledReason.outermostLevel")
    );
    exec(&mut session, "paragraph.listLevelDown", json!({})).unwrap();
    exec(&mut session, "paragraph.listLevelUp", json!({})).unwrap();
    exec(&mut session, "paragraph.listToggle", json!({})).unwrap();

    exec(&mut session, "section.pageSize", json!({ "preset": "a4" })).unwrap();
    exec(
        &mut session,
        "section.orientation",
        json!({ "orientation": "landscape" }),
    )
    .unwrap();
    exec(
        &mut session,
        "section.margins",
        json!({ "topTwips": 720, "leftTwips": 1440 }),
    )
    .unwrap();
    exec(&mut session, "section.continuousBreak", json!({})).unwrap();
    exec(&mut session, "section.pageBreak", json!({})).unwrap();
    exec(&mut session, "text.clearFormatting", json!({})).unwrap();
}

#[test]
fn editing_navigation_ime_and_format_painter_commands_succeed() {
    let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    let part_id = session.package().main_part_id().clone();
    let p0 = session.store().body().index().paragraphs()[0];

    exec(&mut session, "edit.insertText", json!({ "text": "Alpha" })).unwrap();
    exec(&mut session, "edit.insertTab", json!({})).unwrap();
    exec(&mut session, "edit.insertHardBreak", json!({})).unwrap();
    let sp = exec(&mut session, "edit.splitParagraph", json!({})).unwrap();
    assert!(sp.data["paragraphId"].as_u64().is_some());
    exec(&mut session, "edit.insertText", json!({ "text": "Beta" })).unwrap();
    exec(&mut session, "edit.deleteForward", json!({})).unwrap();
    exec(
        &mut session,
        "edit.moveCaret",
        json!({ "unit": "word", "direction": "left" }),
    )
    .unwrap();
    exec(&mut session, "edit.deleteBackward", json!({})).unwrap();
    exec(&mut session, "edit.insertPageBreak", json!({})).unwrap();
    exec(&mut session, "edit.selectAll", json!({})).unwrap();

    assert_eq!(
        session
            .can_execute(&cmd("edit.formatPainterApply"))
            .reason_key,
        Some("disabledReason.noCopiedFormatting")
    );
    session
        .set_selection(DocumentSelection::collapsed(
            StoryScope::Body,
            CaretPosition {
                part_id,
                paragraph_id: p0,
                utf16_offset: 0,
            },
        ))
        .unwrap();
    exec(&mut session, "edit.formatPainterToggle", json!({})).unwrap();
    exec(&mut session, "edit.formatPainterApply", json!({})).unwrap();

    exec(&mut session, "ime.start", json!({})).unwrap();
    exec(
        &mut session,
        "ime.update",
        json!({ "text": "ni", "cursorUtf16": 2 }),
    )
    .unwrap();
    exec(&mut session, "ime.commit", json!({ "text": "你好" })).unwrap();
    exec(&mut session, "ime.start", json!({})).unwrap();
    exec(&mut session, "ime.cancel", json!({})).unwrap();
}

#[test]
fn structure_table_insert_and_image_commands_succeed() {
    let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    exec(&mut session, "edit.insertText", json!({ "text": "Anchor" })).unwrap();
    let p0 = session.store().body().index().paragraphs()[0];
    let part_id = session.package().main_part_id().clone();

    let tbl = exec(
        &mut session,
        "table.insert",
        json!({ "rows": 2, "cols": 2 }),
    )
    .unwrap();
    let table_id = tbl.data["tableId"].as_u64().unwrap();
    let cells: Vec<u64> = tbl.data["cellIds"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_u64().unwrap())
        .collect();
    exec(
        &mut session,
        "table.insertRow",
        json!({ "tableId": table_id, "rowIndex": 1 }),
    )
    .unwrap();
    exec(
        &mut session,
        "table.insertColumn",
        json!({ "tableId": table_id, "colIndex": 1 }),
    )
    .unwrap();
    exec(
        &mut session,
        "table.columnWidths",
        json!({ "tableId": table_id, "widthsTwips": [2000, 2000, 2000] }),
    )
    .unwrap();
    exec(
        &mut session,
        "table.cellFill",
        json!({ "cellIds": [cells[0]], "fillHex": "FAFAFA" }),
    )
    .unwrap();
    exec(
        &mut session,
        "table.cellAlign",
        json!({ "cellIds": [cells[0]], "align": "center" }),
    )
    .unwrap();
    exec(
        &mut session,
        "table.properties",
        json!({ "tableId": table_id, "alignment": "center", "headerRowCount": 1 }),
    )
    .unwrap();
    exec(
        &mut session,
        "table.splitCell",
        json!({ "cellId": cells[2], "rows": 1, "cols": 2 }),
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
                    part_id: part_id.clone(),
                    paragraph_id: p0,
                    utf16_offset: 6,
                },
            )
            .unwrap(),
        )
        .unwrap();
    let link = exec(
        &mut session,
        "insert.hyperlink",
        json!({ "url": "https://example.org" }),
    )
    .unwrap();
    exec(
        &mut session,
        "insert.removeHyperlink",
        json!({ "hyperlinkId": link.data["hyperlinkId"] }),
    )
    .unwrap();
    exec(
        &mut session,
        "insert.bookmark",
        json!({ "name": "sec_one" }),
    )
    .unwrap();
    exec(
        &mut session,
        "insert.deleteBookmark",
        json!({ "name": "sec_one" }),
    )
    .unwrap();

    session
        .set_selection(DocumentSelection::collapsed(
            StoryScope::Body,
            CaretPosition {
                part_id,
                paragraph_id: p0,
                utf16_offset: 6,
            },
        ))
        .unwrap();
    exec(&mut session, "insert.pageField", json!({ "kind": "page" })).unwrap();
    let eq = exec(
        &mut session,
        "insert.equation",
        json!({ "linearText": "a+b=c" }),
    )
    .unwrap();
    exec(
        &mut session,
        "insert.removeEquation",
        json!({ "equationId": eq.data["equationId"] }),
    )
    .unwrap();
    exec(&mut session, "insert.toc", json!({ "headingMaxLevel": 2 })).unwrap();
    exec(
        &mut session,
        "insert.watermark",
        json!({ "spec": "text", "text": "DRAFT" }),
    )
    .unwrap();
    exec(
        &mut session,
        "insert.headerFooter",
        json!({ "action": "create", "kind": "footer", "type": "default" }),
    )
    .unwrap();
    exec(
        &mut session,
        "insert.footnote",
        json!({ "text": "Footnote note" }),
    )
    .unwrap();
    exec(
        &mut session,
        "insert.endnote",
        json!({ "text": "Endnote note" }),
    )
    .unwrap();
    exec(
        &mut session,
        "insert.contentControl",
        json!({ "kind": "plainText", "alias": "Title", "inline": false }),
    )
    .unwrap();
    exec(
        &mut session,
        "insert.setContentControlValue",
        json!({ "value": "Updated" }),
    )
    .unwrap();

    // 1x1 PNG in base64
    let png_b64 = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNkYAAAAAYAAjCB0C8AAAAASUVORK5CYII=";
    let img = exec(
        &mut session,
        "image.insert",
        json!({ "bytesBase64": png_b64, "contentType": "image/png" }),
    )
    .unwrap();
    let drawing_id = img.data["drawingId"].as_u64().unwrap();
    exec(
        &mut session,
        "image.resize",
        json!({ "drawingId": drawing_id, "widthEmu": 1_828_800, "heightEmu": 914_400 }),
    )
    .unwrap();
    exec(
        &mut session,
        "image.crop",
        json!({ "drawingId": drawing_id, "left": 5000, "top": 0, "right": 5000, "bottom": 0 }),
    )
    .unwrap();
    exec(
        &mut session,
        "image.wrap",
        json!({ "drawingId": drawing_id, "mode": "square" }),
    )
    .unwrap();
    exec(
        &mut session,
        "image.transform",
        json!({ "drawingId": drawing_id, "flipH": true }),
    )
    .unwrap();
    assert_eq!(
        exec(
            &mut session,
            "image.metadata",
            json!({ "drawingId": drawing_id, "hyperlink": "javascript:alert(1)" })
        )
        .expect_err("unsafe drawing link rejected")
        .control_error_code(),
        ControlErrorCode::Rejected
    );
    exec(
        &mut session,
        "image.delete",
        json!({ "drawingId": drawing_id }),
    )
    .unwrap();
}

#[test]
fn style_proofing_r9_r10_and_lifecycle_view_commands_succeed() {
    let dir = TempDirGuard::new("style_view");
    let tpl_path = dir.path().join("Extra.dotx");
    let mut tpl = rocx_store::TreePackageStore::new(embedded_default_normal_dotx());
    tpl.apply_style_op(StyleOp::CreateStyle(StyleDefinition::new(
        StyleKind::Paragraph,
        "BrandBody",
        "Brand Body",
    )))
    .unwrap();
    std::fs::write(&tpl_path, tpl.package().to_bytes().unwrap()).unwrap();

    let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    exec(
        &mut session,
        "style.importFromTemplate",
        json!({ "path": tpl_path.to_string_lossy() }),
    )
    .unwrap();
    exec(
        &mut session,
        "style.rename",
        json!({ "styleId": "BrandBody", "newName": "Brand Text" }),
    )
    .unwrap();
    let got = exec(&mut session, "style.get", json!({ "styleId": "BrandBody" })).unwrap();
    assert_eq!(got.data["style"]["name"], "Brand Text");
    let list = exec(&mut session, "style.list", json!({ "kind": "paragraph" })).unwrap();
    assert!(!list.data["styles"].as_array().unwrap().is_empty());
    exec(
        &mut session,
        "style.delete",
        json!({ "styleId": "BrandBody" }),
    )
    .unwrap();

    exec(&mut session, "edit.insertText", json!({ "text": "Hllo" })).unwrap();
    let p0 = session.store().body().index().paragraphs()[0];
    let sugg = exec(&mut session, "proof.suggestionsAtCaret", json!({})).unwrap();
    assert!(!sugg.data["suggestions"].as_array().unwrap().is_empty());
    exec(
        &mut session,
        "proof.addCustomWord",
        json!({ "word": "Hllo" }),
    )
    .unwrap();
    assert!(session.proof().custom_dictionary().contains("hllo"));

    let bad_lang = exec(
        &mut session,
        "proof.setRunLanguage",
        json!({
            "paragraphId": p0.0, "start": 0, "end": 4, "lang": "123_invalid"
        }),
    )
    .expect_err("invalid BCP-47 rejected");
    assert_eq!(bad_lang.control_error_code(), ControlErrorCode::BadRequest);

    exec(
        &mut session,
        "view.chrome_mode",
        json!({ "mode": "classicMenus" }),
    )
    .unwrap();
    assert_eq!(session.chrome_mode(), ChromeMode::ClassicMenus);
    exec(
        &mut session,
        "view.direction",
        json!({ "direction": "rtl" }),
    )
    .unwrap();
    exec(&mut session, "view.set_zoom", json!({ "zoom": 1.25 })).unwrap();
    exec(&mut session, "view.zoom_in", json!({})).unwrap();
    exec(&mut session, "view.zoom_out", json!({})).unwrap();
    let clamped = exec(&mut session, "view.set_zoom", json!({ "zoom": 99.0 })).unwrap();
    assert!((clamped.snapshot.zoom - 6.0).abs() < f64::EPSILON);
    assert_eq!(
        exec(&mut session, "view.set_zoom", json!({ "zoom": "invalid" }))
            .expect_err("non-numeric zoom")
            .control_error_code(),
        ControlErrorCode::BadRequest
    );
    exec(&mut session, "file.newFromTemplate", json!({})).unwrap();
    exec(&mut session, "file.newBlank", json!({})).unwrap();
}

#[test]
fn builtin_registry_metadata_is_deterministic_and_handles_all_commands_cleanly() {
    let registry = CommandRegistry::default_builtin();
    let ids: Vec<&'static str> = registry.iter_meta().map(|m| m.id).collect();
    let mut sorted = ids.clone();
    sorted.sort_unstable();
    assert_eq!(ids, sorted);
    assert!(ids.len() >= 90);

    let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    for id in &ids {
        let _state = session.can_execute(&cmd(id));
        let err = exec(&mut session, id, json!([1, 2, 3])).expect_err("non-object params rejected");
        assert_eq!(err.control_error_code(), ControlErrorCode::BadRequest);
    }
    assert_eq!(
        session.can_execute(&cmd("nonexistent.action")).reason_key,
        Some("disabledReason.notWired")
    );
    assert_eq!(validate_fs_path_unc_check(), ControlErrorCode::Rejected);
}

#[test]
fn file_new_from_template_and_open_dotx_and_pdf_lifecycle_work() {
    let dir = TempDirGuard::new("open_dotx_pdf");
    let dotx_path = dir.path().join("Letter.dotx");
    write_test_dotx(&dotx_path, "TemplateMark");

    let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    exec(
        &mut session,
        "edit.insertText",
        json!({ "text": "Hello PDF" }),
    )
    .unwrap();
    let pdf_path = dir.path().join("sample.pdf");
    exec(
        &mut session,
        "file.export",
        json!({ "path": pdf_path.to_string_lossy(), "format": "pdf" }),
    )
    .unwrap();

    // Explicit .dotx path in file.newFromTemplate preserves PackageKind::Template on import.
    exec(
        &mut session,
        "file.newFromTemplate",
        json!({ "path": dotx_path.to_string_lossy() }),
    )
    .unwrap();
    assert!(session.requires_save_as());
    assert_eq!(session.lifecycle().source_path, None);
    assert_eq!(session.lifecycle().opened_format, FormatId::Docx);
    assert_eq!(
        session.package().package_kind(),
        rocx_store::PackageKind::Document
    );
    assert!(get_style(session.package(), "TemplateMark").is_some());
    let save_new = exec(&mut session, "file.save", json!({})).expect_err("must require Save As");
    assert_eq!(save_new.control_error_code(), ControlErrorCode::Rejected);

    // Opening .pdf produces a lossy document requiring Save As (.docx).
    let open_pdf = exec(
        &mut session,
        "file.open",
        json!({ "path": pdf_path.to_string_lossy(), "format": "pdf" }),
    )
    .unwrap();
    assert!(open_pdf.snapshot.lossy_source);
    assert!(open_pdf.snapshot.requires_save_as);
    assert_eq!(open_pdf.snapshot.source_path, None);
    assert_eq!(session.lifecycle().opened_format, FormatId::Pdf);
    let save_pdf = exec(&mut session, "file.save", json!({})).expect_err("pdf save blocked");
    assert_eq!(save_pdf.control_error_code(), ControlErrorCode::Rejected);

    // Default file.open on .dotx edits the template directly.
    exec(
        &mut session,
        "file.open",
        json!({ "path": dotx_path.to_string_lossy() }),
    )
    .unwrap();
    assert!(!session.requires_save_as());
    assert_eq!(session.lifecycle().opened_format, FormatId::Dotx);
    assert_eq!(session.lifecycle().source_path, Some(dotx_path.clone()));
    assert_eq!(
        session.package().package_kind(),
        rocx_store::PackageKind::Template
    );

    // Explicit templateMode: "newDocument" starts an untitled .docx from the template.
    exec(
        &mut session,
        "file.open",
        json!({
            "path": dotx_path.to_string_lossy(),
            "templateMode": "newDocument"
        }),
    )
    .unwrap();
    assert!(session.requires_save_as());
    assert_eq!(session.lifecycle().source_path, None);
    assert_eq!(session.lifecycle().opened_format, FormatId::Docx);
    assert_eq!(
        session.package().package_kind(),
        rocx_store::PackageKind::Document
    );

    let bad_mode = exec(
        &mut session,
        "file.open",
        json!({ "path": dotx_path.to_string_lossy(), "templateMode": "invalid" }),
    )
    .expect_err("invalid templateMode rejected");
    assert_eq!(bad_mode.control_error_code(), ControlErrorCode::BadRequest);
}

#[test]
fn attached_template_symlink_escape_rejected_under_auto_update() {
    let root = TempDirGuard::new("tpl_escape");
    let trusted_dir = root.path().join("Trusted");
    let outside_dir = root.path().join("Outside");
    std::fs::create_dir_all(&trusted_dir).unwrap();
    std::fs::create_dir_all(&outside_dir).unwrap();

    let outside_tpl = outside_dir.join("Secret.dotx");
    write_test_dotx(&outside_tpl, "EscapeStyle");

    let link_dir = trusted_dir.join("escape_link");
    create_dir_link(&outside_dir, &link_dir);
    let escape_tpl = link_dir.join("Secret.dotx");

    let reg = FormatRegistry::with_builtin_codecs();
    let imported = reg
        .import_bytes(
            &FormatId::Dotx,
            &std::fs::read(&outside_tpl).unwrap(),
            &ImportOptions {
                source_path: Some(escape_tpl),
                ..ImportOptions::default()
            },
        )
        .unwrap();
    let mut doc_store = rocx_store::TreePackageStore::new(imported.package);
    let _ = doc_store.apply_style_op(StyleOp::DeleteStyle {
        style_id: "EscapeStyle".to_owned(),
    });

    let mut session =
        EditorSession::from_package(doc_store.snapshot(), None, SessionConfig::default()).unwrap();
    let err = exec(
        &mut session,
        "file.updateAttachedTemplate",
        json!({ "templatesDir": trusted_dir.to_string_lossy() }),
    )
    .expect_err("junction/symlink escape must reject even under AllowAutoUpdate");
    assert_eq!(err.control_error_code(), ControlErrorCode::Rejected);
    assert!(get_style(session.package(), "EscapeStyle").is_none());
}

#[test]
fn restricted_to_tracked_changes_and_readonly_block_ime_start_and_mutations() {
    let registry = CommandRegistry::default_builtin();
    assert!(registry.meta("ime.start").unwrap().mutates_document);

    let mut tracked_session = build_session_with_settings(
        "Protected",
        r#"<w:documentProtection w:edit="trackedChanges" w:enforcement="1"/>"#,
    );
    for tracked_ok in ["edit.insertText", "text.bold", "ime.start"] {
        assert!(
            tracked_session.can_execute(&cmd(tracked_ok)).enabled,
            "trackedChanges protection allows tracked `{tracked_ok}`"
        );
    }
    exec(&mut tracked_session, "ime.start", json!({})).unwrap();
    exec(
        &mut tracked_session,
        "ime.update",
        json!({ "text": "に", "cursorUtf16": 1 }),
    )
    .unwrap();
    exec(&mut tracked_session, "ime.commit", json!({ "text": "日" })).unwrap();
    assert!(
        rocx_review::RevisionInventory::scan(tracked_session.package())
            .unwrap()
            .groups
            .iter()
            .any(|g| g.primary_kind == rocx_contracts::RevisionKind::Insertion)
    );
    exec(&mut tracked_session, "edit.undo", json!({})).unwrap();
    assert_eq!(
        rocx_store::project_final_paragraph_text(
            rocx_store::ops::find_element_in_part(
                tracked_session.package().main_part(),
                tracked_session.store().body().index().paragraphs()[0],
            )
            .unwrap(),
        ),
        "Protected"
    );

    for id_str in ["table.insertRow", "edit.insertPageBreak"] {
        let state = tracked_session.can_execute(&cmd(id_str));
        assert!(!state.enabled);
        assert_eq!(state.reason_key, Some("disabledReason.trackedOnly"));
        let err = exec(&mut tracked_session, id_str, json!({}))
            .expect_err("documentProtection trackedChanges blocks structural ops");
        assert_eq!(err.control_error_code(), ControlErrorCode::Rejected);
    }

    for blocked_mode in ["readOnly", "comments", "forms"] {
        let mut ro_session = build_session_with_settings(
            "Viewing",
            &format!(r#"<w:documentProtection w:edit="{blocked_mode}" w:enforcement="1"/>"#),
        );
        assert_eq!(
            ro_session.can_execute(&cmd("ime.start")).reason_key,
            Some("disabledReason.viewing"),
            "{blocked_mode} must report disabledReason.viewing for ime.start"
        );
        let err_collapsed = exec(&mut ro_session, "ime.start", json!({}))
            .expect_err("collapsed ime.start blocked under protected mode");
        assert_eq!(
            err_collapsed.control_error_code(),
            ControlErrorCode::Rejected
        );

        let part_id = ro_session.package().main_part_id().clone();
        let p0 = ro_session.store().body().index().paragraphs()[0];
        ro_session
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
                        utf16_offset: 4,
                    },
                )
                .unwrap(),
            )
            .unwrap();
        let err_ranged = exec(&mut ro_session, "ime.start", json!({}))
            .expect_err("ranged ime.start blocked under protected mode");
        assert_eq!(err_ranged.control_error_code(), ControlErrorCode::Rejected);
    }
}

#[test]
fn page_setup_snapshot_prevents_stale_edits_and_preserves_untouched_values() {
    let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    exec(&mut session, "section.pageSize", json!({"preset":"a4"})).unwrap();
    exec(
        &mut session,
        "section.pageSetupExtended",
        json!({"columns":{"count":2},"marginLeftPt":54}),
    )
    .unwrap();
    let before = session
        .execute_command(crate::CommandRequest::new(
            cmd("section.readPageSetup"),
            json!({}),
        ))
        .unwrap()
        .data;
    let edit = json!({"orientation":"landscape","expectedAnchor":before["anchor"],"expectedRevision":before["revision"]});
    exec(&mut session, "section.pageSetupExtended", edit.clone()).unwrap();
    let after = session
        .execute_command(crate::CommandRequest::new(
            cmd("section.readPageSetup"),
            json!({}),
        ))
        .unwrap()
        .data;
    assert_eq!(after["width"], before["height"]);
    assert_eq!(after["height"], before["width"]);
    assert_eq!(after["columns"], 2);
    assert_eq!(after["left"], 1080);
    assert!(exec(&mut session, "section.pageSetupExtended", edit).is_err());
}
