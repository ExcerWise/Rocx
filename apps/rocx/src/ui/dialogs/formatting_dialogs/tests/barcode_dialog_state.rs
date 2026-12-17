use super::*;

#[test]
fn barcode_dialog_state_preview_validation_and_round_trip() {
    use super::super::BarcodeDialogState;
    use crate::measurement::MeasurementSystem;
    use rocx_contracts::{BarcodeSymbology, QrErrorCorrection};

    let mut session = EditorSession::new_blank(SessionConfig::default()).expect("blank");
    let cat = rocx_i18n::catalog(rocx_i18n::Locale::En);
    let mut st =
        BarcodeDialogState::from_session_with_system(&session, MeasurementSystem::Imperial);
    assert!(st.editing_drawing_id.is_none());
    assert_eq!(st.symbology, BarcodeSymbology::QrCode);

    // Live preview tile rasterizes offline for every symbology without fonts.
    let mut drops = Vec::new();
    for sym in [
        BarcodeSymbology::QrCode,
        BarcodeSymbology::Code128,
        BarcodeSymbology::Ean13,
        BarcodeSymbology::Code39,
    ] {
        let _ = st.select_symbology(sym);
        st.refresh_preview_image(session.fonts(), false, 220, 200, cat, &mut drops);
        assert!(
            st.preview_error.is_none(),
            "preview error for {sym:?}: {:?}",
            st.preview_error
        );
        assert!(st.preview_image.is_some(), "missing preview for {sym:?}");
    }
    assert_eq!(drops.len(), 3);

    // Bad EAN-13 check digit clears preview and rejects command.
    st.payload = "4006381333930".to_owned();
    let _ = st.select_symbology(BarcodeSymbology::Ean13);
    st.refresh_preview_image(session.fonts(), false, 220, 200, cat, &mut drops);
    assert!(st.preview_image.is_none());
    assert!(st.preview_error.is_some());
    assert!(st.to_command(cat).is_err());

    // Fix payload, confirm insert.barcode, and re-open from session in edit mode.
    st.payload = "4006381333931".to_owned();
    st.transparent_bg = true;
    let cmd = st.to_command(cat).expect("insert.barcode cmd");
    assert_eq!(cmd.command.as_str(), "insert.barcode");
    let out = session.execute_command(cmd).expect("exec insert.barcode");
    let did = out.data["drawingId"].as_u64().expect("drawingId");

    let mut edit_st =
        BarcodeDialogState::from_session_with_system(&session, MeasurementSystem::Metric);
    assert_eq!(edit_st.editing_drawing_id, Some(did));
    assert_eq!(edit_st.symbology, BarcodeSymbology::Ean13);
    assert_eq!(edit_st.payload, "4006381333931");
    assert!(edit_st.transparent_bg);

    edit_st.symbology = BarcodeSymbology::QrCode;
    edit_st.ec_level = QrErrorCorrection::H;
    edit_st.payload = "UPDATED".to_owned();
    edit_st.transparent_bg = false;
    edit_st.bg_hex_text = "F8FAFC".to_owned();
    let upd_cmd = edit_st.to_command(cat).expect("barcode.update cmd");
    assert_eq!(upd_cmd.command.as_str(), "barcode.update");
    let upd_out = session
        .execute_command(upd_cmd)
        .expect("exec barcode.update");
    assert_eq!(upd_out.data["symbology"].as_str(), Some("qrCode"));
    assert_eq!(upd_out.data["ecLevel"].as_str(), Some("H"));
    assert_eq!(upd_out.data["bgHex"].as_str(), Some("F8FAFC"));

    edit_st.replace_preview_image(None, &mut drops);
}

#[test]
fn media_ole_dialog_state_roundtrips_tabs_sandbox_urls_and_commands() {
    use rocx_commands::{EditorSession, SessionConfig, selected_drawing_is_media_or_ole};
    use rocx_i18n::{Locale, catalog};
    use rocx_store::EmbeddedObjectKind;

    use super::super::{MediaOleDialogState, MediaOleTab};

    let mut session = EditorSession::new_blank(SessionConfig::default()).expect("blank");
    let cat = catalog(Locale::En);
    let st = MediaOleDialogState::from_session(&session, MediaOleTab::Ole);
    assert!(st.editing_node_id.is_none());
    assert_eq!(st.active_tab, MediaOleTab::Ole);
    assert!(st.display_as_icon);
    assert!(st.to_commands(cat).is_err());

    let mut st_content = MediaOleDialogState::from_session(&session, MediaOleTab::Ole);
    st_content.ole_path = "report.pdf".to_owned();
    st_content.display_as_icon = false;
    let ole_insert_cmds = st_content.to_commands(cat).expect("ole insert command");
    assert_eq!(ole_insert_cmds[0].command.as_str(), "insert.oleObject");
    assert_eq!(ole_insert_cmds[0].params["displayAsIcon"], json!(false));

    let mut media_st = MediaOleDialogState::from_session(&session, MediaOleTab::Media);
    assert_eq!(media_st.active_tab, MediaOleTab::Media);
    media_st.media_path = "clip.mp4".to_owned();
    media_st.display_label = "Launch Video".to_owned();
    media_st.poster_path = "poster.png".to_owned();
    let cmds = media_st.to_commands(cat).expect("media commands");
    assert_eq!(cmds.len(), 1);
    assert_eq!(cmds[0].command.as_str(), "insert.media");
    assert_eq!(cmds[0].params["posterPath"].as_str(), Some("poster.png"));

    let mut online_st = MediaOleDialogState::from_session(&session, MediaOleTab::Online);
    online_st.online_url = "javascript:alert(1)".to_owned();
    assert!(online_st.to_commands(cat).is_err());
    online_st.online_url = "https://example.com/watch?v=123".to_owned();
    online_st.display_label = "Product Keynote".to_owned();
    let online_cmds = online_st.to_commands(cat).expect("online commands");
    assert_eq!(online_cmds[0].command.as_str(), "insert.media");
    let out = session
        .execute_command(online_cmds.into_iter().next().unwrap())
        .expect("exec online media");
    assert!(selected_drawing_is_media_or_ole(&session));
    let mut edit_online = MediaOleDialogState::from_session(&session, MediaOleTab::Ole);
    assert_eq!(edit_online.active_tab, MediaOleTab::Online);
    assert_eq!(
        edit_online.editing_summary.as_ref().map(|s| s.kind),
        Some(EmbeddedObjectKind::OnlineMedia)
    );
    assert_eq!(out.data["kind"].as_str(), Some("onlineMedia"));
    assert!(edit_online.to_commands(cat).expect("inspect ok").is_empty());

    // Editing online URL/label emits media.update (not a duplicate insert.media).
    edit_online.online_url = "https://media.example.org/watch?v=456".to_owned();
    edit_online.display_label = "Keynote Part 2".to_owned();
    let online_upd_cmds = edit_online.to_commands(cat).expect("online update cmd");
    assert_eq!(online_upd_cmds.len(), 1);
    assert_eq!(online_upd_cmds[0].command.as_str(), "media.update");
    session
        .execute_command(online_upd_cmds.into_iter().next().unwrap())
        .expect("exec online media.update");
    assert_eq!(
        rocx_store::list_embedded_objects(session.package()).len(),
        1
    );
}

#[test]
fn media_ole_dialog_state_edits_existing_local_media_and_ole_in_place() {
    use rocx_commands::{EditorSession, SessionConfig, selected_drawing_is_media_or_ole};
    use rocx_i18n::{Locale, catalog};
    use rocx_store::TreeDocOp;

    use super::super::{MediaOleDialogState, MediaOleTab};

    let mut session = EditorSession::new_blank(SessionConfig::default()).expect("blank");
    let cat = catalog(Locale::En);
    let p0 = session.ordered_selection().start.paragraph_id;
    let local_ch = session
        .transact_story(
            rocx_store::StoryScope::Body,
            [TreeDocOp::InsertEmbeddedMedia {
                paragraph_id: p0,
                offset: 0,
                spec: rocx_store::EmbeddedMediaSpec::LocalMedia {
                    filename: "clip.mp4".to_owned(),
                    bytes: b"\x00\x00\x00\x18ftypmp42".to_vec(),
                    label: Some("Original Label".to_owned()),
                    width_emu: None,
                    height_emu: None,
                    poster_image: None,
                    anchor: None,
                },
            }],
            rocx_store::TransactionOptions::interactive(),
        )
        .expect("insert local clip");
    let local_id = local_ch.created_nodes[0];
    let mut sel_local = session.selection().clone();
    sel_local.set_selected_drawing(Some(local_id));
    session.set_selection(sel_local).expect("select local clip");
    let mut edit_local = MediaOleDialogState::from_session(&session, MediaOleTab::Ole);
    assert_eq!(edit_local.active_tab, MediaOleTab::Media);
    assert!(
        edit_local
            .to_commands(cat)
            .expect("unchanged local")
            .is_empty()
    );
    edit_local.display_label = "Updated Clip Title".to_owned();
    let local_upd_cmds = edit_local.to_commands(cat).expect("local update cmd");
    assert_eq!(local_upd_cmds.len(), 1);
    assert_eq!(local_upd_cmds[0].command.as_str(), "media.update");
    assert_eq!(
        local_upd_cmds[0].params["label"],
        json!("Updated Clip Title")
    );
    session
        .execute_command(local_upd_cmds.into_iter().next().unwrap())
        .expect("exec local media.update");
    assert_eq!(
        rocx_store::list_embedded_objects(session.package()).len(),
        1
    );

    let ole_ch = session
        .transact_story(
            rocx_store::StoryScope::Body,
            [TreeDocOp::InsertOleObject {
                paragraph_id: p0,
                offset: 0,
                filename: "budget.pdf".to_owned(),
                bytes: b"%PDF-1.7\n".to_vec(),
                prog_id: None,
                display_as_icon: true,
            }],
            rocx_store::TransactionOptions::interactive(),
        )
        .expect("insert pdf");
    let ole_id = ole_ch.created_nodes[0];
    let mut sel = session.selection().clone();
    sel.set_selected_drawing(Some(ole_id));
    session.set_selection(sel).expect("select ole");
    assert!(selected_drawing_is_media_or_ole(&session));
    let mut edit_ole = MediaOleDialogState::from_session(&session, MediaOleTab::Media);
    assert_eq!(edit_ole.active_tab, MediaOleTab::Ole);
    assert_eq!(edit_ole.editing_node_id, Some(ole_id.0));
    assert!(edit_ole.display_as_icon);
    assert!(edit_ole.to_commands(cat).expect("unchanged ole").is_empty());
    edit_ole.display_as_icon = false;
    let ole_upd_cmds = edit_ole.to_commands(cat).expect("ole update cmd");
    assert_eq!(ole_upd_cmds.len(), 1);
    assert_eq!(ole_upd_cmds[0].command.as_str(), "media.update");
    assert_eq!(ole_upd_cmds[0].params["displayAsIcon"], json!(false));
}

#[test]
fn content_control_dialog_validation_rules_and_list_items_editor() {
    use super::super::{
        ContentControlDialogKind, ContentControlDialogState, ContentControlValidationKind,
    };

    let session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    let cat = catalog(Locale::En);

    let mut st = ContentControlDialogState::from_session(&session, None);
    st.kind = ContentControlDialogKind::PlainText;
    st.validation_kind = ContentControlValidationKind::NumberRange;
    st.val_min_text = "100".to_owned();
    st.val_max_text = "10".to_owned();
    assert!(st.live_validation_error().is_some());
    assert!(st.to_commands(cat).is_err());

    st.val_min_text = "10".to_owned();
    st.val_max_text = "100".to_owned();
    st.sample_value = "5".to_owned();
    assert!(st.live_validation_error().is_some());
    st.sample_value = "50".to_owned();
    assert!(st.live_validation_error().is_none());

    st.validation_kind = ContentControlValidationKind::Regex;
    st.val_pattern = "".to_owned();
    assert!(st.live_validation_error().is_some());
    st.val_pattern = "^[A-Z]{3}$".to_owned();
    st.sample_value = "ab".to_owned();
    assert!(st.live_validation_error().is_some());
    st.sample_value = "XYZ".to_owned();
    assert!(st.live_validation_error().is_none());

    st.kind = ContentControlDialogKind::ComboBox;
    assert!(!super::super::cc_list_update_button_enabled(&st));
    st.item_display_input = "Alpha".to_owned();
    st.item_value_input = "a".to_owned();
    assert!(st.append_new_item());
    assert!(super::super::cc_list_update_button_enabled(&st));
    st.item_display_input = "Beta".to_owned();
    st.item_value_input = "".to_owned();
    assert!(st.append_new_item());
    assert_eq!(st.items.len(), 2);
    assert_eq!(st.items[1].value, "Beta");
    assert!(st.move_selected_item(-1));
    assert_eq!(st.items[0].display_text, "Beta");
    st.item_display_input = "Beta Updated".to_owned();
    assert!(st.add_or_update_item());
    assert_eq!(st.items[0].display_text, "Beta Updated");
    assert!(st.remove_selected_item());
    assert_eq!(st.items.len(), 1);
    assert!(st.remove_selected_item());
    assert!(!super::super::cc_list_update_button_enabled(&st));
}

#[test]
fn content_control_dialog_inserts_all_seven_kinds_and_clears_optional_fields() {
    use super::super::{ContentControlDialogKind, ContentControlDialogState};
    use rocx_store::{ContentControlLock, list_document_content_controls};

    let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    let cat = catalog(Locale::En);

    for (idx, kind) in ContentControlDialogKind::ALL.iter().copied().enumerate() {
        let mut ins = ContentControlDialogState::from_session(&session, None);
        ins.kind = kind;
        ins.alias = format!("Field {idx}");
        ins.tag = format!("tag_{idx}");
        ins.placeholder = "Type here".to_owned();
        ins.tab_index_text = (idx + 1).to_string();
        ins.lock = ContentControlLock::Unlocked;
        if matches!(
            kind,
            ContentControlDialogKind::DropDownList | ContentControlDialogKind::ComboBox
        ) {
            ins.item_display_input = "One".to_owned();
            ins.item_value_input = "1".to_owned();
            ins.append_new_item();
        }
        if kind == ContentControlDialogKind::Date {
            ins.date_format = "dd/MM/yyyy".to_owned();
            ins.date_locale = "en-GB".to_owned();
        }
        for cmd in ins.to_commands(cat).expect("valid insert commands") {
            session.execute_command(cmd).expect("exec insert");
        }
    }
    let all = list_document_content_controls(session.package());
    assert_eq!(all.len(), 7);

    let target_id = all[0].sdt_id;
    let mut edit = ContentControlDialogState::from_session(&session, Some(target_id));
    assert_eq!(edit.alias, "Field 0");
    assert_eq!(edit.tab_index_text, "1");
    edit.alias.clear();
    edit.tag.clear();
    edit.tab_index_text.clear();
    edit.lock = ContentControlLock::SdtLocked;
    for cmd in edit.to_commands(cat).expect("edit commands") {
        session.execute_command(cmd).expect("exec edit");
    }
    let reloaded = list_document_content_controls(session.package());
    let updated = reloaded
        .iter()
        .find(|c| c.sdt_id == target_id)
        .expect("updated target control");
    assert_eq!(updated.lock, ContentControlLock::SdtLocked);
    assert!(updated.alias.is_none());
    assert!(updated.tag.is_none());
    assert!(updated.tab_index.is_none());
}

#[test]
fn content_control_dialog_reads_and_updates_picture_alt_without_re_upload() {
    use rocx_store::list_document_content_controls;

    use super::super::{ContentControlDialogKind, ContentControlDialogState};

    let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    let cat = catalog(Locale::En);
    let ins = session
        .execute_command(CommandRequest::new(
            CommandId::new("insert.contentControl").unwrap(),
            json!({ "kind": "picture", "alias": "Avatar", "inline": false }),
        ))
        .expect("insert picture sdt");
    let sdt_id = rocx_contracts::NodeId(ins.data["sdtId"].as_u64().unwrap());

    let png_bytes: &[u8] = b"\x89PNG\r\n\x1a\n\x00\x00\x00\rIHDR\x00\x00\x00\x01\x00\x00\x00\x01\x08\x06\x00\x00\x00\x1f\x15\xc4\x89\x00\x00\x00\nIDATx\x9cc\x00\x01\x00\x00\x05\x00\x01\r\n-\xb4\x00\x00\x00\x00IEND\xaeB`\x82";
    session
        .execute_command(CommandRequest::new(
            CommandId::new("insert.setContentControlValue").unwrap(),
            json!({
                "sdtId": sdt_id.0,
                "kind": "picture",
                "bytes": png_bytes,
                "contentType": "image/png",
                "altText": "Initial Alt"
            }),
        ))
        .expect("populate picture sdt");

    let mut st = ContentControlDialogState::from_session(&session, Some(sdt_id));
    assert_eq!(st.kind, ContentControlDialogKind::Picture);
    assert_eq!(st.picture_alt, "Initial Alt");
    assert!(st.picture_path.is_empty());

    st.picture_alt = "Updated Alt".to_owned();
    let cmds = st.to_commands(cat).expect("picture alt update commands");
    assert!(
        cmds.iter()
            .any(|c| c.command.as_str() == "insert.setContentControlValue"),
        "expected insert.setContentControlValue for standalone picture_alt edit: {cmds:?}"
    );
    for cmd in cmds {
        session.execute_command(cmd).expect("exec alt update");
    }
    let reloaded = ContentControlDialogState::from_session(&session, Some(sdt_id));
    assert_eq!(reloaded.picture_alt, "Updated Alt");
    assert_eq!(
        list_document_content_controls(session.package())
            .iter()
            .find(|c| c.sdt_id == sdt_id)
            .and_then(|c| c.picture_alt.as_deref()),
        Some("Updated Alt")
    );
    assert_eq!(
        session
            .package()
            .raw_parts()
            .keys()
            .filter(|p| p.as_str().starts_with("word/media/"))
            .count(),
        1,
        "standalone picture_alt update must preserve existing media part without re-upload"
    );

    // Clearing picture_alt clears wp:docPr/@descr cleanly without re-picking file.
    let mut cleared = ContentControlDialogState::from_session(&session, Some(sdt_id));
    cleared.picture_alt.clear();
    for cmd in cleared.to_commands(cat).expect("clear picture alt") {
        session.execute_command(cmd).expect("exec clear alt");
    }
    let after_clear = ContentControlDialogState::from_session(&session, Some(sdt_id));
    assert_eq!(after_clear.picture_alt, "");
}

#[test]
fn paragraph_dialog_under_track_changes_skips_unchanged_suppress_auto_hyphens_without_partial_mutations()
 {
    let mut session = EditorSession::new_blank(SessionConfig::default()).expect("blank");
    session
        .execute_command(CommandRequest::new(
            CommandId::new("edit.insertText").unwrap(),
            json!({ "text": "Tracked paragraph text" }),
        ))
        .expect("insert text");
    session
        .execute_command(CommandRequest::new(
            CommandId::new("review.toggleTrackChanges").unwrap(),
            json!({ "enabled": true }),
        ))
        .expect("enable track changes");

    let cat = catalog(Locale::En);
    let mut para = ParagraphDialogState::from_session(&session);
    assert!(
        !para.suppress_auto_hyphens_editable,
        "Don't hyphenate checkbox must be disabled under Track Changes"
    );
    assert!(!para.composer_editable);
    assert_eq!(
        para.initial_suppress_auto_hyphens,
        para.suppress_auto_hyphens
    );
    para.alignment = "center".to_owned();
    para.keep_next = true;
    para.widow_control = false;
    let cmds = para.validate_and_commands(cat).expect("valid para cmds");
    assert!(
        !cmds
            .iter()
            .any(|c| c.command.as_str() == "paragraph.suppressAutoHyphens"),
        "unchanged suppress_auto_hyphens must not emit paragraph.suppressAutoHyphens: {cmds:?}"
    );
    for req in cmds {
        session
            .execute_command(req)
            .expect("paragraph dialog commands must succeed under track changes");
    }
    let reloaded = ParagraphDialogState::from_session(&session);
    assert_eq!(reloaded.alignment, "center");
    assert!(reloaded.keep_next);
    assert!(!reloaded.widow_control);

    // Enforced TrackedChanges documentProtection also disables Don't hyphenate and succeeds.
    let mut prot_session = EditorSession::new_blank(SessionConfig::default()).expect("blank prot");
    prot_session
        .execute_command(CommandRequest::new(
            CommandId::new("edit.insertText").unwrap(),
            json!({ "text": "Protected tracked text" }),
        ))
        .expect("insert");
    prot_session
        .execute_command(CommandRequest::new(
            CommandId::new("review.setDocumentProtection").unwrap(),
            json!({ "edit": "trackedChanges", "enforced": true }),
        ))
        .expect("protect trackedChanges");
    let mut prot_para = ParagraphDialogState::from_session(&prot_session);
    assert!(!prot_para.suppress_auto_hyphens_editable);
    prot_para.keep_lines = true;
    let prot_cmds = prot_para
        .validate_and_commands(cat)
        .expect("prot para cmds");
    assert!(
        !prot_cmds
            .iter()
            .any(|c| c.command.as_str() == "paragraph.suppressAutoHyphens")
    );
    for req in prot_cmds {
        prot_session
            .execute_command(req)
            .expect("apply under trackedChanges protection");
    }
    assert!(ParagraphDialogState::from_session(&prot_session).keep_lines);

    // When Track Changes is turned off on a clean session, Don't hyphenate is editable and emits only on change.
    let mut clean_session =
        EditorSession::new_blank(SessionConfig::default()).expect("clean blank");
    let mut unlocked = ParagraphDialogState::from_session(&clean_session);
    assert!(unlocked.suppress_auto_hyphens_editable);
    assert!(!unlocked.suppress_auto_hyphens);
    unlocked.suppress_auto_hyphens = true;
    let toggle_cmds = unlocked.validate_and_commands(cat).expect("toggle cmds");
    assert!(
        toggle_cmds
            .iter()
            .any(|c| c.command.as_str() == "paragraph.suppressAutoHyphens")
    );
    for req in toggle_cmds {
        clean_session.execute_command(req).expect("apply toggle");
    }
    assert!(ParagraphDialogState::from_session(&clean_session).suppress_auto_hyphens);
}

#[test]
fn insert_table_options_and_insert_shape_section_roundtrip() {
    let cat = catalog(Locale::En);
    let mut custom_tbl =
        InsertTableDialogState::from_system(super::super::MeasurementSystem::Metric);
    custom_tbl.rows_text = "3".to_owned();
    custom_tbl.cols_text = "4".to_owned();
    custom_tbl.size_mode = super::super::InsertTableSizeMode::FixedWidth;
    custom_tbl.width_pt_text = "400 pt".to_owned();
    custom_tbl.alignment = "center".to_owned();
    custom_tbl.border_preset = super::super::InsertTableBorderPreset::Box;
    custom_tbl.border_style = "double".to_owned();
    custom_tbl.border_color_hex = "1F4E79".to_owned();
    let custom_cmds = custom_tbl.to_commands(cat).expect("custom table commands");
    assert_eq!(custom_cmds.len(), 2);
    assert_eq!(custom_cmds[0].command.as_str(), "table.insert");
    assert_eq!(
        custom_cmds[0].params["columnWidthsTwips"],
        json!([2000, 2000, 2000, 2000])
    );
    assert_eq!(custom_cmds[1].command.as_str(), "table.advancedProperties");
    assert_eq!(custom_cmds[1].params["alignment"], "center");
    assert_eq!(custom_cmds[1].params["autoFit"], false);
    assert_eq!(custom_cmds[1].params["widthVal"], 8000);
    assert_eq!(custom_cmds[1].params["widthUnit"], "dxa");
    let mut custom_session = EditorSession::new_blank(SessionConfig::default()).expect("blank");
    for cmd in custom_cmds {
        custom_session
            .execute_command(cmd)
            .expect("exec custom table cmd");
    }
    let custom_props = TablePropertiesDialogState::from_session(&custom_session);
    assert_eq!(custom_props.table_alignment, "center");
    assert!(!custom_props.auto_fit);

    // Borderless preset emits "none" for all edges.
    custom_tbl.border_preset = super::super::InsertTableBorderPreset::None;
    let none_cmds = custom_tbl.to_commands(cat).expect("borderless cmds");
    assert_eq!(none_cmds[1].params["borders"][0]["val"], "none");

    // Invalid width rejects cleanly.
    custom_tbl.width_pt_text = "bad".to_owned();
    assert!(custom_tbl.to_commands(cat).is_err());

    // InsertShapeSection defaults based on whether recent shapes exist.
    assert_eq!(
        super::super::InsertShapeSection::default_for_recent(false),
        super::super::InsertShapeSection::Category(super::super::ShapeTemplateCategory::Lines)
    );
    assert_eq!(
        super::super::InsertShapeSection::default_for_recent(true),
        super::super::InsertShapeSection::Recent
    );
}

#[test]
fn table_properties_dialog_advanced_tabs_and_alignments_roundtrip() {
    let mut session = EditorSession::new_blank(SessionConfig::default()).expect("blank");
    let cat = catalog(Locale::En);
    let ins = InsertTableDialogState {
        rows_text: "2".to_owned(),
        cols_text: "2".to_owned(),
        ..InsertTableDialogState::default()
    };
    session
        .execute_command(ins.to_command(cat).expect("ins cmd"))
        .expect("insert table");

    let mut st = TablePropertiesDialogState::from_session(&session);
    assert!(st.has_table);
    assert_eq!(st.row_ids.len(), 2);
    assert!(!st.wrap_around);
    assert!(st.cell_use_default_margins);
    assert!(st.cell_wrap_text);

    // Mark row, column, cell, and advanced table properties dirty and verify commands execute cleanly.
    st.advanced_table_dirty = true;
    st.auto_fit = false;
    st.wrap_around = true;
    st.alt_title = "Quarterly".to_owned();

    st.row_dirty = true;
    st.row_height_enabled = true;
    st.row_height_text = "24 pt".to_owned();
    st.row_height_rule = "exact".to_owned();
    st.row_allow_break = false;
    st.row_h_align = "right".to_owned();
    st.row_v_align = "center".to_owned();

    st.col_dirty = true;
    st.col_width_text = "144 pt".to_owned();
    st.col_h_align = "center".to_owned();

    st.cell_dirty = true;
    st.cell_use_default_margins = false;
    st.cell_mar_top_text = "4 pt".to_owned();
    st.cell_wrap_text = false;
    st.cell_h_align = "both".to_owned();
    st.cell_valign = "bottom".to_owned();

    let cmds = st.validate_and_commands(cat).expect("advanced table cmds");
    assert!(
        cmds.iter()
            .any(|c| c.command.as_str() == "table.advancedProperties")
    );
    assert!(
        cmds.iter()
            .any(|c| c.command.as_str() == "table.rowProperties")
    );
    assert!(
        cmds.iter()
            .any(|c| c.command.as_str() == "table.columnProperties")
    );
    assert!(
        cmds.iter()
            .any(|c| c.command.as_str() == "table.cellProperties")
    );
    for cmd in cmds {
        session
            .execute_command(cmd)
            .expect("exec advanced table cmd");
    }

    let reloaded = TablePropertiesDialogState::from_session(&session);
    assert!(!reloaded.auto_fit);
    assert!(reloaded.wrap_around);
    assert_eq!(reloaded.alt_title, "Quarterly");
    assert!(!reloaded.cell_use_default_margins);
    assert!(!reloaded.cell_wrap_text);
    assert_eq!(reloaded.cell_h_align, "both");
    assert_eq!(reloaded.cell_valign, "bottom");
}

#[test]
fn smartart_layout_cards_and_toc_level_options_work() {
    let cat = rocx_i18n::catalog(rocx_i18n::Locale::En);
    let cards = super::super::smartart_layout_card_descriptors(cat);
    assert_eq!(cards.len(), 11);
    let mut ids = std::collections::BTreeSet::new();
    for card in &cards {
        assert!(!card.label.is_empty());
        assert!(ids.insert(card.id.as_str()));
    }

    let toc_levels = super::super::mark_toc_level_options();
    assert_eq!(toc_levels.len(), 9);
    assert_eq!(toc_levels[0], (1, "1".to_owned()));
    assert_eq!(toc_levels[8], (9, "9".to_owned()));
    assert!(super::super::super::dropdown_scroll_max_height(toc_levels.len()).is_some());
}

#[test]
fn paper_formats_detect_and_default_by_language() {
    use crate::measurement::MeasurementSystem;
    let cat = rocx_i18n::catalog(rocx_i18n::Locale::En);
    assert_eq!(
        super::super::orientation_icon("portrait"),
        gpui_kit::assets::IconName::RectangleVertical
    );
    assert_eq!(
        super::super::orientation_icon("landscape"),
        gpui_kit::assets::IconName::RectangleHorizontal
    );

    assert_eq!(
        PageSetupDialogState::default_for_lang("en-US", MeasurementSystem::Imperial).preset,
        "letter"
    );
    assert_eq!(
        PageSetupDialogState::default_for_lang("en", MeasurementSystem::Imperial).preset,
        "letter"
    );
    for lang in [
        "en-GB", "ar", "de-DE", "es-ES", "fr-FR", "he-IL", "hi-IN", "id-ID", "ja-JP", "ko-KR",
        "pl-PL", "pt-BR", "ru-RU", "tr-TR", "zh-CN",
    ] {
        let st = PageSetupDialogState::default_for_lang(lang, MeasurementSystem::Metric);
        assert_eq!(st.preset, "a4", "expected A4 default for {lang}");
    }

    let imperial = PageSetupDialogState::default_for_lang("en-US", MeasurementSystem::Imperial);
    let (ids, labels, selected_idx) = super::super::paper_format_dropdown_options(&imperial, cat);
    assert_eq!(ids.len(), rocx_store::PAPER_FORMATS.len() + 1);
    assert_eq!(ids[selected_idx], "letter");
    assert!(super::super::super::dropdown_scroll_max_height(labels.len()).is_some());
    for ((spec, id), label) in rocx_store::PAPER_FORMATS
        .iter()
        .zip(ids.iter())
        .zip(labels.iter())
    {
        assert_eq!(*id, spec.id);
        assert!(!label.starts_with('['));
        assert!(
            label.contains(" × "),
            "missing dimension separator: {label}"
        );
    }

    for locale in rocx_i18n::Locale::ALL {
        let loc_cat = rocx_i18n::catalog(locale);
        let (_, loc_labels, _) = super::super::paper_format_dropdown_options(&imperial, loc_cat);
        for label in &loc_labels[..rocx_store::PAPER_FORMATS.len()] {
            assert!(
                label.contains(" × "),
                "missing dimension separator in {:?}: {label}",
                locale
            );
            assert_eq!(
                label.matches('(').count(),
                1,
                "expected exactly one '(' in {:?} option label: {label}",
                locale
            );
            assert!(
                !label.contains('（'),
                "unexpected full-width paren in {:?}: {label}",
                locale
            );
        }
    }

    let mut custom = PageSetupDialogState::default_for_lang("en-GB", MeasurementSystem::Metric);
    custom.select_preset("jisB5");
    assert_eq!(custom.preset, "jisB5");
    let cmds = custom.validate_and_commands(cat).expect("jisB5 command");
    assert_eq!(cmds[0].params["pageWidthTwips"], 10_318);
    assert_eq!(cmds[0].params["pageHeightTwips"], 14_570);

    custom.select_preset("custom");
    let (_, _, custom_idx) = super::super::paper_format_dropdown_options(&custom, cat);
    assert_eq!(ids[custom_idx], "custom");
}

#[test]
fn insert_shape_preset_swatch_active_and_checkmark_contrast() {
    use gpui_kit::AssetSource as _;
    use gpui_kit::assets::IconName;

    let default_st = super::super::InsertShapeDialogState::default();
    let active_defaults: Vec<&str> = super::super::SHAPE_PRESET_COLOR_SWATCHES
        .iter()
        .filter(|sw| super::super::is_shape_color_preset_active(&default_st, sw))
        .map(|sw| sw.id)
        .collect();
    assert_eq!(active_defaults, vec!["blue"]);

    for swatch in super::super::SHAPE_PRESET_COLOR_SWATCHES {
        let st = super::super::InsertShapeDialogState {
            fill_hex: swatch.fill_hex.map(str::to_owned),
            stroke_hex: swatch.stroke_hex.map(str::to_owned),
            ..Default::default()
        };
        let matched: Vec<&str> = super::super::SHAPE_PRESET_COLOR_SWATCHES
            .iter()
            .filter(|sw| super::super::is_shape_color_preset_active(&st, sw))
            .map(|sw| sw.id)
            .collect();
        assert_eq!(matched, vec![swatch.id]);
    }

    let no_fill = super::super::InsertShapeDialogState {
        fill_hex: None,
        ..Default::default()
    };
    assert!(
        super::super::SHAPE_PRESET_COLOR_SWATCHES
            .iter()
            .all(|sw| !super::super::is_shape_color_preset_active(&no_fill, sw))
    );

    let no_stroke = super::super::InsertShapeDialogState {
        stroke_hex: None,
        ..Default::default()
    };
    assert!(
        super::super::SHAPE_PRESET_COLOR_SWATCHES
            .iter()
            .all(|sw| !super::super::is_shape_color_preset_active(&no_stroke, sw))
    );

    for swatch in super::super::SHAPE_PRESET_COLOR_SWATCHES {
        let fill_rgb =
            crate::ui::slot_widgets::parse_rgb_hex_u24(swatch.fill_hex.unwrap_or("FFFFFF"));
        let expected = match swatch.id {
            "yellow" | "lightBlue" | "lightGray" => 0x111827,
            _ => 0xFFFFFF,
        };
        assert_eq!(
            super::super::swatch_checkmark_rgb(fill_rgb),
            expected,
            "unexpected checkmark contrast for swatch {}",
            swatch.id
        );
    }
    assert_eq!(super::super::swatch_checkmark_rgb(0x000000), 0xFFFFFF);
    assert_eq!(super::super::swatch_checkmark_rgb(0xFFFFFF), 0x111827);

    let check_path = crate::branding::lucide_icon_15px_path(IconName::Check);
    let bytes = crate::branding::RocxAssets
        .load(&check_path)
        .expect("load check svg")
        .expect("check svg present");
    let svg = std::str::from_utf8(&bytes).expect("utf8 svg");
    assert!(svg.contains("<svg"));
}
