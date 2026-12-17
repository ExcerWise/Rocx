use super::*;

#[test]
fn master_document_dialog_state_reorders_unlinks_and_computes_relative_paths() {
    use crate::ui::dialogs::cmd_req;
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let dir = std::env::temp_dir().join(format!("rocx_master_dlg_{}_{nanos}", std::process::id()));
    let sub_dir = dir.join("chapters");
    std::fs::create_dir_all(&sub_dir).unwrap();
    let ch1 = sub_dir.join("ch1.docx");
    let ch2 = sub_dir.join("ch2.docx");
    let master = dir.join("book.docx");
    for path in [&ch1, &ch2] {
        let mut s = EditorSession::new_blank(SessionConfig::default()).unwrap();
        s.execute_command(cmd_req(
            "edit.insertText",
            json!({ "text": "Chapter body" }),
        ))
        .unwrap();
        std::fs::write(path, s.package().to_bytes().unwrap()).unwrap();
    }

    let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    session
        .execute_command(cmd_req(
            "file.saveAs",
            json!({ "path": master.to_string_lossy() }),
        ))
        .unwrap();
    let rel1 =
        super::super::MasterDocumentDialogState::format_picked_chapter_target(&session, &ch1);
    let rel2 =
        super::super::MasterDocumentDialogState::format_picked_chapter_target(&session, &ch2);
    assert_eq!(rel1, "chapters/ch1.docx");
    assert_eq!(rel2, "chapters/ch2.docx");

    session
        .execute_command(cmd_req(
            "master.insertSubDocument",
            json!({ "targetPath": rel1 }),
        ))
        .unwrap();
    session
        .execute_command(cmd_req(
            "master.insertSubDocument",
            json!({ "targetPath": rel2 }),
        ))
        .unwrap();

    let mut st = super::super::MasterDocumentDialogState::from_session(&session);
    assert_eq!(st.subdocs.len(), 2);
    assert!(!st.can_move_up());
    assert!(st.can_move_down());

    let (down_cmd, moved_rid) = st.reorder_step_command(1).expect("move down");
    session.execute_command(down_cmd).unwrap();
    st.refresh_from_session(&session, Some(&moved_rid));
    assert_eq!(st.subdocs[1].target_path, "chapters/ch1.docx");
    assert!(st.can_move_up());

    let rm_cmd = st.remove_link_command().expect("remove link");
    session.execute_command(rm_cmd).unwrap();
    st.refresh_from_session(&session, None);
    assert_eq!(st.subdocs.len(), 1);

    let compile_cmd = st.compile_book_command();
    let out = session.execute_command(compile_cmd).unwrap();
    assert_eq!(out.data["chapterCount"], json!(1));

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn master_document_batch_insert_handles_multiple_chapters_partial_errors_and_limit() {
    use crate::ui::dialogs::cmd_req;
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let dir =
        std::env::temp_dir().join(format!("rocx_master_batch_{}_{nanos}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let ch1 = dir.join("ch1.docx");
    let ch2 = dir.join("ch2.docx");
    let master = dir.join("book.docx");
    for path in [&ch1, &ch2] {
        let s = EditorSession::new_blank(SessionConfig::default()).unwrap();
        std::fs::write(path, s.package().to_bytes().unwrap()).unwrap();
    }
    let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    session
        .execute_command(cmd_req(
            "file.saveAs",
            json!({ "path": master.to_string_lossy() }),
        ))
        .unwrap();

    let mut st = super::super::MasterDocumentDialogState::from_session(&session);
    // Batch with 2 valid chapters + 1 invalid extension path (which fails)
    let bad_ext = dir.join("notes.txt");
    let inserted = super::super::insert_picked_master_subdocs_batch(
        &mut session,
        &mut st,
        &[ch1.clone(), bad_ext, ch2.clone()],
    );
    assert_eq!(inserted, 2);
    assert_eq!(st.subdocs.len(), 2);
    assert!(st.selected_rel_id.is_some());
    assert!(st.status_summary.is_some());
    assert!(st.validation_error.is_some());

    // Empty batch is a safe no-op.
    assert_eq!(
        super::super::insert_picked_master_subdocs_batch(&mut session, &mut st, &[]),
        0
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn master_document_dialog_supports_parent_relative_uri_cursor_insert_multiselect_lock_and_expand() {
    use rocx_commands::DocumentSelection;
    use rocx_layout::CaretPosition;
    use rocx_store::{StoryScope, list_master_subdocs};

    use crate::ui::dialogs::cmd_req;

    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let dir = std::env::temp_dir().join(format!("rocx_master_w3_{}_{nanos}", std::process::id()));
    let vol_dir = dir.join("vol1");
    let shared_dir = dir.join("shared docs");
    std::fs::create_dir_all(&vol_dir).unwrap();
    std::fs::create_dir_all(&shared_dir).unwrap();

    let ch_a = shared_dir.join("Chapter A.docx");
    let ch_b = vol_dir.join("Chapter B.docx");
    let master = vol_dir.join("book.docx");
    for (path, text) in [(&ch_a, "Alpha text"), (&ch_b, "Beta text")] {
        let mut s = EditorSession::new_blank(SessionConfig::default()).unwrap();
        s.execute_command(cmd_req("edit.insertText", json!({ "text": text })))
            .unwrap();
        std::fs::write(path, s.package().to_bytes().unwrap()).unwrap();
    }

    let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    session
        .execute_command(cmd_req("edit.insertText", json!({ "text": "Lead" })))
        .unwrap();
    session
        .execute_command(cmd_req("edit.splitParagraph", json!({})))
        .unwrap();
    session
        .execute_command(cmd_req("edit.insertText", json!({ "text": "Tail" })))
        .unwrap();
    session
        .execute_command(cmd_req(
            "file.saveAs",
            json!({ "path": master.to_string_lossy() }),
        ))
        .unwrap();

    // 1. Relative target path computation with `../` + `%20` URI encoding.
    let rel_a =
        super::super::MasterDocumentDialogState::format_picked_chapter_target(&session, &ch_a);
    assert_eq!(rel_a, "../shared%20docs/Chapter%20A.docx");
    let rel_b =
        super::super::MasterDocumentDialogState::format_picked_chapter_target(&session, &ch_b);
    assert_eq!(rel_b, "Chapter%20B.docx");

    // 2. Capture cursor anchor on first paragraph ("Lead") and batch-insert at cursor.
    let paras = session.store().body().index().paragraphs().to_vec();
    let part_id = session.package().main_part_id().clone();
    session
        .set_selection(DocumentSelection::collapsed(
            StoryScope::Body,
            CaretPosition {
                part_id,
                paragraph_id: paras[0],
                utf16_offset: 0,
            },
        ))
        .unwrap();

    let mut st = super::super::MasterDocumentDialogState::from_session(&session);
    assert_eq!(st.insert_after_block_id, Some(paras[0]));
    let inserted = super::super::insert_picked_master_subdocs_batch(
        &mut session,
        &mut st,
        &[ch_a.clone(), ch_b.clone()],
    );
    assert_eq!(inserted, 2);
    let listed = list_master_subdocs(session.package());
    assert_eq!(listed.len(), 2);
    assert_eq!(listed[0].target_path, "../shared%20docs/Chapter%20A.docx");
    assert_eq!(listed[1].target_path, "Chapter%20B.docx");
    // Both subdocuments must appear BEFORE the trailing paragraph ("Tail").
    let body_paras = session.store().body().index().paragraphs().to_vec();
    assert_eq!(body_paras.last().copied(), Some(paras[1]));

    // 3. Multi-select + lock blocks merge until unlocked.
    let rid_a = st.subdocs[0].rel_id.clone();
    let rid_b = st.subdocs[1].rel_id.clone();
    st.select_row(&rid_a, false, false);
    st.select_row(&rid_b, false, true);
    assert_eq!(st.selected_rel_ids.len(), 2);
    assert!(st.can_merge());

    // Lock first subdoc via toggle_lock_command -> can_merge becomes false.
    st.select_row(&rid_a, false, false);
    let lock_cmd = st.toggle_lock_command().expect("lock cmd");
    session.execute_command(lock_cmd).unwrap();
    st.refresh_from_session(&session, Some(&rid_a));
    assert!(st.is_selected_locked());
    st.select_row(&rid_b, true, false);
    assert!(!st.can_merge());

    // 4. Expand All populates expanded metadata (locked + dirty), Collapse All restores collapsed.
    let exp_cmd = st.expand_all_command();
    session.execute_command(exp_cmd).unwrap();
    st.refresh_from_session(&session, None);
    assert!(st.expanded);
    assert_eq!(st.subdocs.len(), 2);
    assert!(st.entry_meta(&rid_a).locked);
    assert!(!st.can_move_up());

    let col_cmd = st.collapse_all_command();
    session.execute_command(col_cmd).unwrap();
    st.refresh_from_session(&session, None);
    assert!(!st.expanded);
    assert_eq!(st.subdocs.len(), 2);

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn convert_text_table_dialog_fallback_projects_start_text_and_breaks_at_subdoc() {
    use rocx_contracts::ResourceLimits;
    use rocx_store::{
        CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_RELS, CONTENT_TYPE_SETTINGS, CONTENT_TYPE_STYLES,
        OPC_CONTENT_TYPES_NS, OPC_RELS_NS, OoxmlPackage, REL_TYPE_OFFICE_DOCUMENT,
        REL_TYPE_SETTINGS, REL_TYPE_STYLES, REL_TYPE_SUBDOCUMENT, RELS_NS, StoryScope, WML_NS,
        write_zip_deterministic,
    };

    use super::super::{ConvertSeparatorKind, ConvertTextTableDialogState};

    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:r="{RELS_NS}">
                <w:body>
                    <w:p><w:r><w:t>Alpha</w:t><w:tab/><w:t>Beta</w:t></w:r></w:p>
                    <w:subDoc r:id="rIdSub1"/>
                    <w:p><w:r><w:t>Gamma</w:t><w:tab/><w:t>Delta</w:t></w:r></w:p>
                    <w:tbl>
                        <w:tblGrid><w:gridCol w:w="2400"/></w:tblGrid>
                        <w:tr><w:tc><w:p><w:r><w:t>CellPara</w:t></w:r></w:p></w:tc></w:tr>
                    </w:tbl>
                    <w:p/>
                </w:body>
            </w:document>"#
    );
    let ct = format!(
        r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/></Types>"#
    );
    let root_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let doc_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="r1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="r2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/><Relationship Id="rIdSub1" Type="{REL_TYPE_SUBDOCUMENT}" Target="ch1.docx" TargetMode="External"/></Relationships>"#
    );
    let styles = format!(
        r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style></w:styles>"#
    );
    let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let zip = write_zip_deterministic(&[
        ("[Content_Types].xml".to_owned(), ct.as_bytes()),
        ("_rels/.rels".to_owned(), root_rels.as_bytes()),
        (
            "word/_rels/document.xml.rels".to_owned(),
            doc_rels.as_bytes(),
        ),
        ("word/document.xml".to_owned(), doc.as_bytes()),
        ("word/styles.xml".to_owned(), styles.as_bytes()),
        ("word/settings.xml".to_owned(), settings.as_bytes()),
    ])
    .unwrap();
    let pkg = OoxmlPackage::from_bytes(&zip, &ResourceLimits::DEFAULT)
        .unwrap()
        .0;
    let mut session = EditorSession::from_package(pkg, None, SessionConfig::default()).unwrap();
    let part_id = session.package().main_part_id().clone();
    let paras = session.store().body().index().paragraphs().to_vec();
    let p_first = paras[0];
    let p_after_subdoc = paras[1];
    let p_in_cell = paras[2];

    // 1. Selection spanning <w:subDoc/> must break at NodeKind::SubDoc and only include p_first.
    session
        .set_selection(
            rocx_commands::DocumentSelection::new(
                StoryScope::Body,
                rocx_layout::CaretPosition {
                    part_id: part_id.clone(),
                    paragraph_id: p_first,
                    utf16_offset: 0,
                },
                rocx_layout::CaretPosition {
                    part_id: part_id.clone(),
                    paragraph_id: p_after_subdoc,
                    utf16_offset: 2,
                },
            )
            .unwrap(),
        )
        .unwrap();
    let subdoc_st = ConvertTextTableDialogState::from_session(&session, false);
    assert_eq!(subdoc_st.paragraph_ids, vec![p_first]);
    assert_eq!(subdoc_st.detected_rows, 1);
    assert_eq!(subdoc_st.detected_cols, 2);

    // 2. Cross-container selection (body -> cell) must project start_id text via fallback.
    session
        .set_selection(
            rocx_commands::DocumentSelection::new(
                StoryScope::Body,
                rocx_layout::CaretPosition {
                    part_id: part_id.clone(),
                    paragraph_id: p_first,
                    utf16_offset: 0,
                },
                rocx_layout::CaretPosition {
                    part_id,
                    paragraph_id: p_in_cell,
                    utf16_offset: 1,
                },
            )
            .unwrap(),
        )
        .unwrap();
    let fallback_st = ConvertTextTableDialogState::from_session(&session, false);
    assert_eq!(fallback_st.paragraph_ids, vec![p_first]);
    assert_eq!(fallback_st.paragraph_texts, vec!["Alpha\tBeta".to_owned()]);
    assert_eq!(fallback_st.separator_kind, ConvertSeparatorKind::Tab);
    assert_eq!(fallback_st.detected_cols, 2);
}

#[test]
fn compress_image_dialog_state_validates_previews_and_builds_command() {
    use image::{ImageBuffer, ImageFormat, Rgba};
    use rocx_contracts::{ImageCompressionFormat, ImageCompressionPreset};

    use super::super::CompressImageDialogState;

    let mut big_img = ImageBuffer::<Rgba<u8>, Vec<u8>>::new(640, 480);
    for (x, y, px) in big_img.enumerate_pixels_mut() {
        let a = ((x.wrapping_mul(31) ^ y.wrapping_mul(73)) & 0xFF) as u8;
        let b = ((x.wrapping_mul(17) + y.wrapping_mul(41)) & 0xFF) as u8;
        *px = Rgba([a, b, a ^ b, 255]);
    }
    let mut png_cur = std::io::Cursor::new(Vec::new());
    big_img
        .write_to(&mut png_cur, ImageFormat::Png)
        .expect("encode png");
    let png_bytes = png_cur.into_inner();

    let mut session = EditorSession::new_blank(SessionConfig::default()).expect("session");
    let out = session
        .execute_command(CommandRequest::new(
            CommandId::new("image.insert").expect("id"),
            json!({
                "bytes": png_bytes,
                "contentType": "image/png",
            }),
        ))
        .expect("insert image");
    let did = NodeId(out.data["drawingId"].as_u64().expect("drawing id"));
    let mut sel = session.selection().clone();
    sel.set_selected_drawing(Some(did));
    session.set_selection(sel).expect("select drawing");

    let cat = catalog(Locale::En);
    let mut st = CompressImageDialogState::from_session(&session);
    assert!(st.has_selected_drawing);
    assert!(st.apply_only_to_selected);
    let preview = st.preview.expect("live preview computed");
    assert_eq!(preview.target_count, 1);
    assert!(preview.saved_bytes() > 0);
    let banner = st.format_preview_banner(cat);
    assert!(!banner.contains("{after}"));

    st.preset = ImageCompressionPreset::Custom;
    st.custom_ppi_text = "3000".to_owned();
    assert!(st.validate_and_commands(cat).is_err());

    st.custom_ppi_text = "96".to_owned();
    st.jpeg_quality_text = "5".to_owned();
    assert!(st.validate_and_commands(cat).is_err());

    st.jpeg_quality_text = "72".to_owned();
    st.format = ImageCompressionFormat::Jpeg;
    st.delete_cropped_areas = true;
    st.apply_only_to_selected = false;
    let cmds = st
        .validate_and_commands(cat)
        .expect("valid compress command");
    assert_eq!(cmds.len(), 1);
    assert_eq!(cmds[0].command.as_str(), "image.compress");
    assert_eq!(cmds[0].params["preset"], "custom");
    assert_eq!(cmds[0].params["targetPpi"], 96);
    assert_eq!(cmds[0].params["jpegQuality"], 72);
    assert_eq!(cmds[0].params["format"], "jpeg");
    assert_eq!(cmds[0].params["deleteCroppedAreas"], true);
    assert_eq!(cmds[0].params["applyToAll"], true);

    // JPEG XL format with selectable compression rate presets & live preview differences.
    st.preset = ImageCompressionPreset::Print220;
    st.format = ImageCompressionFormat::Jxl;
    st.apply_jxl_rate(55);
    st.refresh_preview(&session);
    let jxl_compact_preview = st.preview.expect("jxl compact preview");
    assert_eq!(jxl_compact_preview.target_count, 1);

    st.apply_jxl_rate(90);
    st.refresh_preview(&session);
    let jxl_high_preview = st.preview.expect("jxl high preview");
    assert_eq!(jxl_high_preview.target_count, 1);
    assert!(jxl_compact_preview.compressed_bytes < jxl_high_preview.compressed_bytes);

    let jxl_cmds = st
        .validate_and_commands(cat)
        .expect("valid jxl compress command");
    assert_eq!(jxl_cmds[0].params["format"], "jxl");
    assert_eq!(jxl_cmds[0].params["jxlQuality"], 90);

    st.apply_jxl_rate(100);
    let jxl_lossless_cmds = st
        .validate_and_commands(cat)
        .expect("valid jxl lossless command");
    assert_eq!(jxl_lossless_cmds[0].params["format"], "jxl");
    assert_eq!(jxl_lossless_cmds[0].params["jxlQuality"], 100);
}

#[test]
fn shape_dialogs_and_linked_textbox_canvas_badges_round_trip() {
    use std::sync::Arc;

    use rocx_contracts::{ShapePresetKind, ShapeStrokeDash};
    use rocx_layout::{CropRectFraction, DrawingBox, RgbColor};
    use rocx_store::ShapeVerticalAnchor;

    use crate::ui::canvas_interaction::{
        compute_textbox_badge_geometry, extract_visible_textbox_badges,
    };

    use rocx_contracts::{ShapeTemplateCategory, shape_template_catalog};

    use super::super::{
        InsertShapeDialogState, SHAPE_PRESET_COLOR_SWATCHES, ShapePropertiesDialogState,
    };

    // 1. All 9 template categories are populated in the JSON+SVG shape template catalog.
    let shape_catalog = shape_template_catalog();
    assert_eq!(ShapeTemplateCategory::ALL.len(), 9);
    for cat_kind in ShapeTemplateCategory::ALL {
        assert!(
            shape_catalog.by_category(cat_kind).next().is_some(),
            "category {cat_kind:?} must contain at least one template"
        );
    }
    assert!(!SHAPE_PRESET_COLOR_SWATCHES.is_empty());

    let cat = catalog(Locale::En);
    let mut session = EditorSession::new_blank(SessionConfig::default()).expect("session");

    // 2. InsertShapeDialogState emits valid `insert.shape` command.
    let insert_st = InsertShapeDialogState {
        preset: ShapePresetKind::Star5,
        fill_hex: Some("ED7D31".to_owned()),
        stroke_hex: Some("AE5A21".to_owned()),
        ..Default::default()
    };
    let insert_cmd = insert_st.to_command(cat).expect("valid insert.shape cmd");
    assert_eq!(insert_cmd.command.as_str(), "insert.shape");
    let shp_res = session.execute_command(insert_cmd).expect("insert shape");
    let shape_id = shp_res.data["drawingId"].as_u64().expect("shape id");

    // Insert two text boxes to test linking via ShapePropertiesDialogState.
    let tb1_res = session
            .execute_command(CommandRequest::new(
                CommandId::new("insert.textBox").expect("id"),
                json!({
                    "widthEmu": 1_828_800,
                    "heightEmu": 457_200,
                    "text": "One two three four five six seven eight nine ten eleven twelve thirteen fourteen fifteen"
                }),
            ))
            .expect("insert tb1");
    let tb1_id = NodeId(tb1_res.data["drawingId"].as_u64().expect("tb1 id"));

    let tb2_res = session
        .execute_command(CommandRequest::new(
            CommandId::new("insert.textBox").expect("id"),
            json!({
                "widthEmu": 1_828_800,
                "heightEmu": 914_400
            }),
        ))
        .expect("insert tb2");
    let tb2_id = NodeId(tb2_res.data["drawingId"].as_u64().expect("tb2 id"));

    // Select tb1 and load ShapePropertiesDialogState.
    let mut sel = session.selection().clone();
    sel.set_selected_drawing(Some(tb1_id));
    session.set_selection(sel).expect("select tb1");

    let mut props_st = ShapePropertiesDialogState::from_session(&session);
    assert_eq!(props_st.drawing_id, Some(tb1_id.0));
    assert!(props_st.is_textbox);
    assert!(
        props_st
            .available_link_targets
            .iter()
            .any(|(id, _)| *id == tb2_id.0 && *id != shape_id)
            || props_st
                .available_link_targets
                .iter()
                .any(|(id, _)| *id == tb2_id.0)
    );
    props_st.preset = ShapePresetKind::RoundRect;
    props_st.fill_hex_text = "DDEBF7".to_owned();
    props_st.stroke_hex_text = "2F5597".to_owned();
    props_st.stroke_width_pt_text = "2 pt".to_owned();
    props_st.stroke_dash = ShapeStrokeDash::DashDot;
    props_st.vertical_anchor = ShapeVerticalAnchor::Center;
    props_st.margin_left_pt_text = "10 pt".to_owned();
    props_st.selected_link_target_id = Some(tb2_id.0);

    let cmds = props_st
        .validate_and_commands(cat)
        .expect("valid shape properties commands");
    assert!(cmds.iter().any(|c| c.command.as_str() == "shape.style"));
    assert!(
        cmds.iter()
            .any(|c| c.command.as_str() == "shape.linkTextBox")
    );
    for cmd in cmds {
        session
            .execute_command(cmd)
            .expect("execute shape property command");
    }

    // Verify unlink emits `shape.unlinkTextBox`.
    let mut props_linked = ShapePropertiesDialogState::from_session(&session);
    assert!(props_linked.linked_txbx_id.is_some());
    assert_eq!(props_linked.linked_txbx_seq, Some(0));
    props_linked.unlink_requested = true;
    let unlink_cmds = props_linked
        .validate_and_commands(cat)
        .expect("valid unlink commands");
    assert!(
        unlink_cmds
            .iter()
            .any(|c| c.command.as_str() == "shape.unlinkTextBox")
    );

    // 3. Linked-textbox badge geometry computes overflow indicator ONLY when `has_overflow` is true.
    let part_id = session.package().main_part_id().clone();
    let rect = kurbo::Rect::new(72.0, 120.0, 216.0, 156.0);
    let plain_box = DrawingBox {
        node_id: NodeId(shape_id),
        part_id: part_id.clone(),
        embed_rel_id: None,
        rect,
        rotation_deg: 0.0,
        flip_h: false,
        flip_v: false,
        opacity: 1.0,
        crop: CropRectFraction::default(),
        vector_path: None,
        fill_color: Some(RgbColor::new(0x4F, 0x81, 0xBD)),
        stroke_color: None,
        stroke_width_pt: 1.0,
        textbox_blocks: Arc::from([]),
        image_effects: None,
        stroke_dash: ShapeStrokeDash::Solid,
        linked_txbx_id: None,
        linked_txbx_seq: None,
        has_overflow: false,
        diagram_shapes: Arc::from([]),
        attachment_card: None,
        shape_fill: None,
        text_warp: None,
        style_extras: None,
    };
    assert!(compute_textbox_badge_geometry(0, &plain_box, rect, 1.0).is_none());

    let linked_no_overflow = DrawingBox {
        node_id: tb1_id,
        linked_txbx_id: Some(7),
        linked_txbx_seq: Some(0),
        has_overflow: false,
        ..plain_box.clone()
    };
    let badge_ok = compute_textbox_badge_geometry(0, &linked_no_overflow, rect, 1.0)
        .expect("linked badge present");
    assert_eq!(badge_ok.linked_txbx_id, Some(7));
    assert_eq!(badge_ok.linked_txbx_seq, Some(0));
    assert!(badge_ok.chain_badge_rect_pt.is_some());
    assert!(badge_ok.overflow_badge_rect_pt.is_none());

    let linked_with_overflow = DrawingBox {
        has_overflow: true,
        ..linked_no_overflow
    };
    let badge_ov = compute_textbox_badge_geometry(0, &linked_with_overflow, rect, 1.0)
        .expect("overflow badge present");
    assert!(badge_ov.chain_badge_rect_pt.is_some());
    assert!(badge_ov.overflow_badge_rect_pt.is_some());

    let layout = session.ensure_layout().expect("layout").clone();
    let badges = extract_visible_textbox_badges(
        &layout,
        &[0],
        &std::collections::BTreeMap::from([(0usize, (0.0, 792.0))]),
        1.0,
    );
    // After linking above, tb1 had overflowing text; verify layout badge extraction works deterministically.
    assert!(
        badges
            .iter()
            .all(|b| { b.chain_badge_rect_pt.is_some() || b.overflow_badge_rect_pt.is_some() })
    );
}

#[test]
fn shape_gallery_presets_resolve_to_localized_i18n_keys() {
    use rocx_contracts::{ShapeTemplateCategory, shape_template_catalog};

    let cat_en = catalog(Locale::En);
    let cat_de = catalog(Locale::De);
    for cat_kind in ShapeTemplateCategory::ALL {
        let key = cat_kind.label_key();
        let en = cat_en.translate(key);
        let de = cat_de.translate(key);
        assert_ne!(en, key, "missing EN translation for `{key}`");
        assert_ne!(de, key, "missing DE translation for `{key}`");
        assert_ne!(en, de, "DE translation for `{key}` must differ from EN");
    }
    for entry in shape_template_catalog().entries() {
        let label_key = entry.label_key.as_str();
        assert!(
            label_key.starts_with("dialogs.insertShape."),
            "template `{}` must use localized i18n key, found `{label_key}`",
            entry.id
        );
        let en = cat_en.translate(label_key);
        let de = cat_de.translate(label_key);
        assert_ne!(en, label_key, "missing EN translation for `{label_key}`");
        assert_ne!(de, label_key, "missing DE translation for `{label_key}`");
        assert_ne!(
            en, de,
            "DE translation for `{label_key}` must differ from EN"
        );
    }
}

#[test]
fn shape_catalog_and_insert_dialog_template_selection() {
    use rocx_contracts::{ShapePresetKind, shape_template_catalog};

    use super::super::InsertShapeDialogState;

    let catalog_ref = shape_template_catalog();
    let line_arrow = catalog_ref
        .find_by_id("line_arrow")
        .expect("line_arrow template exists");
    let text_box = catalog_ref
        .find_by_id("text_box")
        .expect("text_box template exists");
    let rect = catalog_ref
        .find_by_id("rect")
        .expect("rect template exists");

    let mut st = InsertShapeDialogState::default();
    st.select_template(line_arrow);
    assert_eq!(st.template_id, "line_arrow");
    assert_eq!(st.preset, ShapePresetKind::Line);
    assert!(st.fill_hex.is_none());
    assert!(st.tail_end.is_some());
    assert!(!st.is_textbox);

    st.select_template(text_box);
    assert!(st.is_textbox);
    let cmd_tb = st.to_command(catalog(Locale::En)).expect("textBox command");
    assert_eq!(cmd_tb.command.as_str(), "insert.shape");
    assert_eq!(cmd_tb.params["isTextbox"], serde_json::json!(true));

    st.select_template(rect);
    assert!(!st.is_textbox);
    assert!(st.fill_hex.is_some());
    let cmd_shp = st.to_command(catalog(Locale::En)).expect("shape command");
    assert_eq!(cmd_shp.command.as_str(), "insert.shape");
    assert_eq!(cmd_shp.params["isTextbox"], serde_json::json!(false));
}

#[test]
fn paragraph_six_tab_dirty_tracking_paddings_and_default_tab_stop_roundtrip() {
    use super::super::{ParagraphDialogState, ParagraphDialogTab};

    let mut session = EditorSession::new_blank(SessionConfig::default()).expect("blank");
    let cat = catalog(Locale::En);
    let mut st = ParagraphDialogState::from_session(&session);
    assert_eq!(st.active_tab, ParagraphDialogTab::IndentsAndSpacing);
    assert!(!st.font_dirty);
    assert!(!st.borders_dirty);
    assert!(!st.tabs_dirty);
    assert!(!st.paddings_dirty);
    assert!(!st.default_tab_stop_dirty);

    st.paddings_dirty = true;
    st.pad_top_pt_text = "6 pt".to_owned();
    st.pad_left_pt_text = "8 pt".to_owned();
    st.default_tab_stop_dirty = true;
    st.default_tab_stop_text = "24 pt".to_owned();

    let cmds = st.validate_and_commands(cat).expect("valid commands");
    assert!(
        cmds.iter()
            .any(|c| c.command.as_str() == "paragraph.borders")
    );
    assert!(
        cmds.iter()
            .any(|c| c.command.as_str() == "doc.setDefaultTabStop")
    );
    for cmd in cmds {
        session
            .execute_command(cmd)
            .expect("exec paragraph command");
    }

    let reloaded = ParagraphDialogState::from_session(&session);
    assert_eq!(reloaded.pad_top_pt_text, "6 pt");
    assert_eq!(reloaded.pad_left_pt_text, "8 pt");
    assert!(!reloaded.paddings_dirty);
    assert!(!reloaded.default_tab_stop_dirty);
}
