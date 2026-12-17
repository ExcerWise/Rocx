use super::*;

#[test]
fn zoom_bounds_allow_20_to_600_and_fit_commands_compute_clamped_factors() {
    let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    session.set_zoom(0.20).unwrap();
    assert!((session.zoom() - 0.20).abs() < 1e-9);
    session.set_zoom(6.0).unwrap();
    assert!((session.zoom() - 6.0).abs() < 1e-9);

    let clamped_low = exec(&mut session, "view.set_zoom", json!({ "zoom": 0.05 })).unwrap();
    assert!((clamped_low.snapshot.zoom - 0.20).abs() < 1e-9);
    let clamped_high = exec(&mut session, "view.set_zoom", json!({ "zoom": 9.0 })).unwrap();
    assert!((clamped_high.snapshot.zoom - 6.0).abs() < 1e-9);

    let layout = session.ensure_layout().unwrap();
    let page = &layout.pages[0];
    let content_w = page.content_rect.width().max(72.0);
    let expected_fit_width = (1000.0 / (page.width_pt + 32.0)).clamp(0.20, 6.0);
    let expected_fit_page =
        ((1000.0 / (page.width_pt + 32.0)).min(800.0 / (page.height_pt + 32.0))).clamp(0.20, 6.0);
    let expected_optimal = ((1000.0 - 32.0) / content_w).clamp(0.20, 6.0);

    let fw = exec(
        &mut session,
        "view.zoom_fit_width",
        json!({ "viewportWidthPt": 1000.0 }),
    )
    .unwrap();
    assert!((fw.data["zoom"].as_f64().unwrap() - expected_fit_width).abs() < 1e-6);
    assert!((session.zoom() - expected_fit_width).abs() < 1e-6);

    let fp = exec(
        &mut session,
        "view.zoom_fit_page",
        json!({ "viewportWidthPt": 1000.0, "viewportHeightPt": 800.0 }),
    )
    .unwrap();
    assert!((fp.data["zoom"].as_f64().unwrap() - expected_fit_page).abs() < 1e-6);
    assert!((session.zoom() - expected_fit_page).abs() < 1e-6);

    let opt = exec(
        &mut session,
        "view.zoom_optimal",
        json!({ "viewportWidthPt": 1000.0 }),
    )
    .unwrap();
    assert!((opt.data["zoom"].as_f64().unwrap() - expected_optimal).abs() < 1e-6);
    assert!((session.zoom() - expected_optimal).abs() < 1e-6);

    // Extreme viewport bounds clamp cleanly to 0.20..=6.0.
    let tiny = exec(
        &mut session,
        "view.zoom_fit_width",
        json!({ "viewportWidthPt": 40.0 }),
    )
    .unwrap();
    assert!((tiny.data["zoom"].as_f64().unwrap() - 0.20).abs() < 1e-9);
    let huge = exec(
        &mut session,
        "view.zoom_optimal",
        json!({ "viewportWidthPt": 10_000.0 }),
    )
    .unwrap();
    assert!((huge.data["zoom"].as_f64().unwrap() - 6.0).abs() < 1e-9);

    // Reject zero/negative/missing viewport sizes cleanly.
    for bad_cmd in [
        "view.zoom_fit_width",
        "view.zoom_fit_page",
        "view.zoom_optimal",
    ] {
        assert_eq!(
            exec(&mut session, bad_cmd, json!({}))
                .unwrap_err()
                .control_error_code(),
            ControlErrorCode::BadRequest
        );
        assert_eq!(
            exec(
                &mut session,
                bad_cmd,
                json!({ "viewportWidthPt": 0.0, "viewportHeightPt": 800.0 })
            )
            .unwrap_err()
            .control_error_code(),
            ControlErrorCode::BadRequest
        );
        assert_eq!(
            exec(
                &mut session,
                bad_cmd,
                json!({ "viewportWidthPt": -100.0, "viewportHeightPt": 800.0 })
            )
            .unwrap_err()
            .control_error_code(),
            ControlErrorCode::BadRequest
        );
    }
    assert_eq!(
        exec(
            &mut session,
            "view.zoom_fit_page",
            json!({ "viewportWidthPt": 1000.0, "viewportHeightPt": 0.0 })
        )
        .unwrap_err()
        .control_error_code(),
        ControlErrorCode::BadRequest
    );
}

#[test]
fn page_layout_and_picture_watermark_commands_validate_bounds() {
    let dir = TempDirGuard::new("page_layout_bounds");
    let valid_png = dir.path().join("wm.png");
    let tiny_png: &[u8] = &[
        0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44,
        0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x04, 0x00, 0x00, 0x00, 0xB5,
        0x1C, 0x0C, 0x02, 0x00, 0x00, 0x00, 0x0B, 0x49, 0x44, 0x41, 0x54, 0x78, 0xDA, 0x63, 0x64,
        0x60, 0x00, 0x00, 0x00, 0x06, 0x00, 0x02, 0x30, 0x81, 0xD0, 0x2F, 0x00, 0x00, 0x00, 0x00,
        0x49, 0x45, 0x4E, 0x44, 0xAE, 0x42, 0x60, 0x82,
    ];
    std::fs::write(&valid_png, tiny_png).unwrap();
    let bad_txt = dir.path().join("not_an_image.txt");
    std::fs::write(&bad_txt, b"plain text").unwrap();

    let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    exec(
        &mut session,
        "edit.insertText",
        json!({ "text": "OneTwoThree" }),
    )
    .unwrap();

    // Valid extended page setup, columns, even/odd breaks, page borders, page color, and picture watermark.
    exec(
        &mut session,
        "section.pageSetupExtended",
        json!({
            "gutterTwips": 720,
            "rtlGutter": true,
            "mirrorMargins": true,
            "verticalAlign": "center",
        }),
    )
    .unwrap();
    exec(
        &mut session,
        "section.columns",
        json!({ "count": 3, "spaceTwips": 360, "equalWidth": true, "separator": true }),
    )
    .unwrap();
    exec(&mut session, "section.evenPageBreak", json!({})).unwrap();
    exec(&mut session, "section.oddPageBreak", json!({})).unwrap();
    exec(
            &mut session,
            "section.pageBorders",
            json!({
                "offsetFrom": "page",
                "display": "allPages",
                "zOrder": "front",
                "edges": [
                    { "edge": "top", "val": "single", "sizeEighthsPt": 12, "spacePt": 24, "color": "112233" },
                    { "edge": "bottom", "val": "single", "sizeEighthsPt": 12, "spacePt": 24, "color": "112233" }
                ]
            }),
        )
        .unwrap();
    exec(
        &mut session,
        "design.pageColor",
        json!({ "color": "#DDEBF7" }),
    )
    .unwrap();
    exec(
        &mut session,
        "insert.watermark",
        json!({
            "spec": "picture",
            "path": valid_png.to_string_lossy(),
            "washout": true,
            "scalePct": 150
        }),
    )
    .unwrap();
    exec(
        &mut session,
        "design.pageColor",
        json!({ "color": "clear" }),
    )
    .unwrap();

    // Bounds rejections:
    for bad_color in ["ZZZZZZ", "#123", "", "red"] {
        assert_eq!(
            exec(
                &mut session,
                "design.pageColor",
                json!({ "color": bad_color })
            )
            .unwrap_err()
            .control_error_code(),
            ControlErrorCode::BadRequest
        );
        assert_eq!(
            exec(
                &mut session,
                "section.pageBorders",
                json!({
                    "edges": [{ "edge": "top", "val": "single", "color": bad_color }]
                })
            )
            .unwrap_err()
            .control_error_code(),
            ControlErrorCode::BadRequest
        );
    }
    for bad_count in [0, 46] {
        assert_eq!(
            exec(
                &mut session,
                "section.columns",
                json!({ "count": bad_count })
            )
            .unwrap_err()
            .control_error_code(),
            ControlErrorCode::BadRequest
        );
    }
    assert_eq!(
        exec(
            &mut session,
            "section.pageSetupExtended",
            json!({ "gutterTwips": -10 })
        )
        .unwrap_err()
        .control_error_code(),
        ControlErrorCode::BadRequest
    );
    assert_eq!(
        exec(
            &mut session,
            "section.pageSetupExtended",
            json!({ "gutterPt": -2.0 })
        )
        .unwrap_err()
        .control_error_code(),
        ControlErrorCode::BadRequest
    );
    assert!(
        exec(
            &mut session,
            "insert.watermark",
            json!({ "spec": "picture", "path": dir.path().join("missing.png").to_string_lossy() })
        )
        .is_err()
    );
    assert!(
        exec(
            &mut session,
            "insert.watermark",
            json!({ "spec": "picture", "path": bad_txt.to_string_lossy() })
        )
        .is_err()
    );
}

#[test]
fn m15_shell_properties_objects_goto_symbol_and_whole_doc_language_commands() {
    let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    m15_assert_shell_view_commands(&mut session);
    m15_assert_core_properties_commands(&mut session);
    m15_assert_symbol_and_doc_language(&mut session);
    m15_assert_objects_goto_and_readonly(&mut session);
}

#[test]
fn multilevel_and_chapter_numbering_commands_dispatch_and_list_styles() {
    let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    exec(&mut session, "edit.insertText", json!({ "text": "Item 1" })).unwrap();
    exec(&mut session, "edit.splitParagraph", json!({})).unwrap();
    exec(&mut session, "edit.insertText", json!({ "text": "Item 2" })).unwrap();
    exec(&mut session, "edit.splitParagraph", json!({})).unwrap();
    exec(&mut session, "edit.insertText", json!({ "text": "Item 3" })).unwrap();

    let p0 = session.store().body().index().paragraphs()[0];
    let p2 = session.store().body().index().paragraphs()[2];
    let part_id = session.package().main_part_id().clone();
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
                    paragraph_id: p2,
                    utf16_offset: 0,
                },
            )
            .unwrap(),
        )
        .unwrap();

    let ml = exec(
        &mut session,
        "list.multilevel",
        json!({
            "preset": "decimalOutline",
            "styleId": "OutlineStyle",
            "name": "Outline Style",
            "applyToSelection": true
        }),
    )
    .unwrap();
    assert!(ml.changed);
    assert!(ml.data["numId"].as_str().is_some());

    // Move caret to p2 and restart / set value / continue.
    session
        .set_selection(DocumentSelection::collapsed(
            StoryScope::Body,
            CaretPosition {
                part_id: part_id.clone(),
                paragraph_id: p2,
                utf16_offset: 0,
            },
        ))
        .unwrap();
    let set_val = exec(
        &mut session,
        "list.setNumberingValue",
        json!({ "startAt": 7, "restart": true }),
    )
    .unwrap();
    assert!(set_val.changed);

    let cont = exec(&mut session, "list.continueNumbering", json!({})).unwrap();
    assert!(cont.changed);

    let restart = exec(&mut session, "list.restartNumbering", json!({})).unwrap();
    assert!(restart.changed);

    // Chapter numbering links Heading1..Heading9.
    let ch = exec(
        &mut session,
        "list.chapterNumbering",
        json!({ "preset": "chapterPrefix" }),
    )
    .unwrap();
    assert!(ch.changed);

    let styles = exec(&mut session, "list.listStyles", json!({})).unwrap();
    assert!(!styles.changed);
    let defs = styles.data["definitions"]
        .as_array()
        .expect("definitions array");
    assert!(defs.len() >= 2);
    assert!(
        styles.data["listStyles"]
            .as_array()
            .expect("listStyles array")
            .iter()
            .any(|s| s["styleId"] == "OutlineStyle")
    );

    let registry = CommandRegistry::default_builtin();
    let list_meta = registry.meta("list.listStyles").unwrap();
    assert!(!crate::control::is_non_idempotent_command(
        "list.listStyles",
        list_meta
    ));
}

#[test]
fn issue1_content_lock_early_exit_and_session_query_cache_invalidation() {
    let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    let para_id = session.store().body().index().paragraphs()[0];
    assert!(super::super::check_selection_editable(&session).is_none());
    assert!(!super::super::is_node_content_locked(
        &session.package().main_part().root,
        para_id,
        false
    ));

    // Populate revision-keyed caches on initial revision.
    assert!(!session.cached_has_comments());
    assert!(!session.cached_has_any_picture_drawing());
    assert!(
        session
            .cached_revision_inventory()
            .unwrap()
            .groups
            .is_empty()
    );
    assert!(session.story_has_any_paragraph(&StoryScope::Body));

    // Add a comment and verify cache invalidates immediately on revision bump.
    session
        .execute_command(CommandRequest::new(
            CommandId::new("comment.create").unwrap(),
            serde_json::json!({ "text": "Review note" }),
        ))
        .unwrap();
    assert!(session.cached_has_comments());

    // Add a locked SDT around text and verify indexed lock check catches it.
    session
        .execute_command(CommandRequest::new(
            CommandId::new("insert.contentControl").unwrap(),
            serde_json::json!({
                "kind": "plainText",
                "tag": "locked-tag",
                "lock": "contentLocked"
            }),
        ))
        .unwrap();
    let sdts = rocx_store::list_document_content_controls(session.package());
    assert_eq!(sdts.len(), 1);
    assert!(super::super::is_node_content_locked(
        &session.package().main_part().root,
        sdts[0].sdt_id,
        false
    ));
}
