use super::*;

#[test]
fn header_footer_canvas_pills_hit_test_and_double_click_toggle_story() {
    use super::super::{
        HeaderFooterPillAction, compute_header_footer_pill_rects,
        handle_header_footer_double_click, hit_test_header_footer_pill,
    };
    use rocx_commands::{EditorSession, SessionConfig};
    use rocx_store::{HeaderFooterKind, HeaderFooterType, StoryScope, read_section_hf_state};

    let mut s = EditorSession::new_blank(SessionConfig::default()).unwrap();
    s.execute_command(CommandRequest::new(
        CommandId::new("edit.insertText").unwrap(),
        json!({ "text": "Body Line" }),
    ))
    .unwrap();
    let layout = s.ensure_layout().unwrap().clone();
    let page = &layout.pages[0];
    let summary = read_section_hf_state(s.package(), page.section_index);

    let overlay = compute_header_footer_pill_rects(page, s.selection().story(), &summary);
    let hdr_pill = overlay.header_pill.as_ref().expect("header pill");
    let ftr_pill = overlay.footer_pill.as_ref().expect("footer pill");
    assert!(hdr_pill.label.contains("Header"));
    assert!(hdr_pill.label.contains("Section 1"));
    assert!(ftr_pill.label.contains("Footer"));

    let hdr_center = (
        (hdr_pill.primary_rect_pt.x0 + hdr_pill.primary_rect_pt.x1) * 0.5,
        (hdr_pill.primary_rect_pt.y0 + hdr_pill.primary_rect_pt.y1) * 0.5,
    );
    assert_eq!(
        hit_test_header_footer_pill(&overlay, hdr_center),
        Some(HeaderFooterPillAction::EnterOrCreate {
            kind: HeaderFooterKind::Header,
            hf_type: HeaderFooterType::Default,
            section_index: 0,
        })
    );

    // Double-click top page margin enters/creates Header story.
    let top_margin_pt = (page.content_rect.x0 + 10.0, page.content_rect.y0 * 0.5);
    assert!(handle_header_footer_double_click(&mut s, 0, top_margin_pt));
    assert!(matches!(
        s.selection().story(),
        StoryScope::HeaderFooter { .. }
    ));

    // While editing Header, pill hit test exposes Close action.
    let layout_hf = s.ensure_layout().unwrap().clone();
    let page_hf = &layout_hf.pages[0];
    let summary_hf = read_section_hf_state(s.package(), page_hf.section_index);
    let overlay_hf = compute_header_footer_pill_rects(page_hf, s.selection().story(), &summary_hf);
    assert!(overlay_hf.in_header_footer);
    let active_hdr = overlay_hf.header_pill.as_ref().expect("active header pill");
    let close_rect = active_hdr
        .secondary_rect_pt
        .unwrap_or(active_hdr.primary_rect_pt);
    let close_center = (
        (close_rect.x0 + close_rect.x1) * 0.5,
        (close_rect.y0 + close_rect.y1) * 0.5,
    );
    assert_eq!(
        hit_test_header_footer_pill(&overlay_hf, close_center),
        Some(HeaderFooterPillAction::Close)
    );

    // Double-click body region while editing Header closes back to StoryScope::Body.
    let body_pt = (
        page_hf.content_rect.x0 + 10.0,
        (page_hf.content_rect.y0 + page_hf.content_rect.y1) * 0.5,
    );
    assert!(handle_header_footer_double_click(&mut s, 0, body_pt));
    assert_eq!(s.selection().story(), &StoryScope::Body);

    // Verify Remove hit target when section owns its own header part.
    let layout_after = s.ensure_layout().unwrap().clone();
    let page_after = &layout_after.pages[0];
    let summary_after = read_section_hf_state(s.package(), 0);
    let overlay_after =
        compute_header_footer_pill_rects(page_after, s.selection().story(), &summary_after);
    let rem_rect = overlay_after
        .header_pill
        .as_ref()
        .and_then(|p| p.remove_rect_pt)
        .expect("remove hit rect when header part exists");
    let rem_center = (
        (rem_rect.x0 + rem_rect.x1) * 0.5,
        (rem_rect.y0 + rem_rect.y1) * 0.5,
    );
    assert_eq!(
        hit_test_header_footer_pill(&overlay_after, rem_center),
        Some(HeaderFooterPillAction::Remove {
            kind: HeaderFooterKind::Header,
            hf_type: HeaderFooterType::Default,
            section_index: 0,
        })
    );

    // WebLayout / PrintPreview never trigger margin double-click toggle.
    rocx_commands::execute_slot(&mut s, "view.webLayout", None).unwrap();
    assert!(!handle_header_footer_double_click(&mut s, 0, top_margin_pt));
}

#[test]
fn shape_handles_and_drag_commit_reuse_resize_rotate_and_anchor_without_crop() {
    let mut s = EditorSession::new_blank(SessionConfig::default()).unwrap();
    let out = s
        .execute_command(CommandRequest::new(
            CommandId::new("insert.shape").unwrap(),
            json!({
                "preset": "roundRect",
                "widthEmu": 1_828_800,
                "heightEmu": 914_400,
                "anchor": {
                    "mode": "square",
                    "relativeFromH": "page",
                    "offsetXEmu": 914_400,
                    "relativeFromV": "page",
                    "offsetYEmu": 914_400
                }
            }),
        ))
        .expect("insert floating shape");
    let shape_id = NodeId(out.data["drawingId"].as_u64().unwrap());
    let layout = s.ensure_layout().unwrap().clone();
    let (page_idx, rect, is_floating) =
        selected_drawing_rect(&layout, shape_id).expect("shape rect");
    assert_eq!(page_idx, 0);
    assert!(is_floating);

    let handles =
        super::super::drawing_handle_positions_for_drawing(rect, is_floating, 1.0, false, true);
    assert_eq!(handles.len(), 10);
    assert!(!handles.iter().any(|(k, _)| k.is_crop_handle()));
    assert!(handles.iter().any(|(k, _)| *k == DrawingHandleKind::Rotate));
    assert!(handles.iter().any(|(k, _)| *k == DrawingHandleKind::Anchor));

    let hit = super::super::hit_test_drawing_at_page_point(
        &layout,
        0,
        ((rect.x0 + rect.x1) * 0.5, (rect.y0 + rect.y1) * 0.5),
    )
    .expect("hit shape");
    assert_eq!(hit.drawing_id, shape_id);

    assert!(
        commit_drawing_drag(
            &mut s,
            shape_id,
            DrawingHandleKind::BottomRight,
            rect,
            (24.0, 12.0)
        )
        .unwrap()
    );
    assert!(
        commit_drawing_drag(
            &mut s,
            shape_id,
            DrawingHandleKind::Rotate,
            rect,
            (30.0, 0.0)
        )
        .unwrap()
    );
    assert!(
        commit_drawing_drag(
            &mut s,
            shape_id,
            DrawingHandleKind::Anchor,
            rect,
            (18.0, 24.0)
        )
        .unwrap()
    );
}

#[test]
fn hit_test_equation_at_page_point_identifies_clicked_equation() {
    use rocx_layout::{BlockBox, InlineSpacerKind};

    let mut s = EditorSession::new_blank(SessionConfig::default()).unwrap();
    let ins = s
        .execute_command(CommandRequest::new(
            CommandId::new("insert.equation").unwrap(),
            json!({ "latex": r"\frac{a}{b} + \sqrt{x}", "display": true }),
        ))
        .expect("insert display equation");
    let eq_id = NodeId(ins.data["equationId"].as_u64().unwrap());
    let layout = s.ensure_layout().unwrap().clone();
    let page = &layout.pages[0];
    let mut eq_rect = None;
    for col in page.columns.iter() {
        for block in col.blocks.iter() {
            if let BlockBox::Paragraph(p) = block {
                for line in p.lines.iter() {
                    for sp in line.spacers.iter() {
                        if let InlineSpacerKind::Equation(Some(mb)) = &sp.kind {
                            eq_rect = Some(mb.rect);
                        }
                    }
                }
            }
        }
    }
    let rect = eq_rect.expect("laid out equation rect");
    let center = ((rect.x0 + rect.x1) * 0.5, (rect.y0 + rect.y1) * 0.5);
    let hit = super::super::hit_test_equation_at_page_point(&layout, 0, center)
        .expect("hit equation at center");
    assert_eq!(hit.equation_id, eq_id);
    assert!(super::super::hit_test_equation_at_page_point(&layout, 0, (1.0, 1.0)).is_none());
}

#[test]
fn embedded_object_counts_as_one_utf16_unit_in_hyperlink_and_revision_walks() {
    let mut s = EditorSession::new_blank(SessionConfig::default()).unwrap();
    s.execute_command(CommandRequest::new(
        CommandId::new("edit.insertText").unwrap(),
        json!({ "text": "ABCD" }),
    ))
    .unwrap();
    let ordered = s.ordered_selection();
    let part_id = ordered.start.part_id.clone();
    let para1_id = ordered.start.paragraph_id;
    let story = s.selection().story().clone();

    s.execute_command(CommandRequest::new(
        CommandId::new("insert.oleObject").unwrap(),
        json!({
            "filename": "memo.pdf",
            "bytesBase64": "JVBERi0xLjQK",
            "paragraphId": para1_id.0,
            "offset": 2,
        }),
    ))
    .unwrap();

    // Paragraph 1 now has "AB" (0..2) + <w:object> (2..3) + "CD" (3..5). Wrap "CD" in hyperlink.
    s.set_selection(
        rocx_commands::DocumentSelection::new(
            story.clone(),
            rocx_layout::CaretPosition {
                part_id: part_id.clone(),
                paragraph_id: para1_id,
                utf16_offset: 3,
            },
            rocx_layout::CaretPosition {
                part_id: part_id.clone(),
                paragraph_id: para1_id,
                utf16_offset: 5,
            },
        )
        .unwrap(),
    )
    .unwrap();
    s.execute_command(CommandRequest::new(
        CommandId::new("insert.hyperlink").unwrap(),
        json!({ "url": "https://example.com" }),
    ))
    .unwrap();

    let part = s.package().part(&part_id).unwrap();
    let para1 = rocx_store::ops::find_element_in_part(part, para1_id).unwrap();
    assert!(
        super::super::find_hyperlink_in_element_for_test(para1, 1).is_none(),
        "offset before <w:object> must not hit hyperlink"
    );
    assert!(
        super::super::find_hyperlink_in_element_for_test(para1, 4).is_some(),
        "offset 4 inside \"CD\" after <w:object> must hit hyperlink without UTF-16 drift"
    );

    // Verify tracked <w:ins> after <w:object> resolves without UTF-16 drift.
    let mut s2 = EditorSession::new_blank(SessionConfig::default()).unwrap();
    s2.execute_command(CommandRequest::new(
        CommandId::new("edit.insertText").unwrap(),
        json!({ "text": "AB" }),
    ))
    .unwrap();
    let o2 = s2.ordered_selection();
    let part2_id = o2.start.part_id.clone();
    let para2_id = o2.start.paragraph_id;
    let story2 = s2.selection().story().clone();
    s2.execute_command(CommandRequest::new(
        CommandId::new("insert.oleObject").unwrap(),
        json!({
            "filename": "memo2.pdf",
            "bytesBase64": "JVBERi0xLjQK",
            "paragraphId": para2_id.0,
            "offset": 2,
        }),
    ))
    .unwrap();
    s2.execute_command(CommandRequest::new(
        CommandId::new("review.toggleTrackChanges").unwrap(),
        json!({ "enabled": true }),
    ))
    .unwrap();
    s2.set_selection(rocx_commands::DocumentSelection::collapsed(
        story2.clone(),
        rocx_layout::CaretPosition {
            part_id: part2_id.clone(),
            paragraph_id: para2_id,
            utf16_offset: 3,
        },
    ))
    .unwrap();
    s2.execute_command(CommandRequest::new(
        CommandId::new("edit.insertText").unwrap(),
        json!({ "text": "XY" }),
    ))
    .unwrap();

    s2.set_selection(rocx_commands::DocumentSelection::collapsed(
        story2.clone(),
        rocx_layout::CaretPosition {
            part_id: part2_id.clone(),
            paragraph_id: para2_id,
            utf16_offset: 1,
        },
    ))
    .unwrap();
    assert!(super::super::active_revision_node_at_selection(&s2).is_none());

    s2.set_selection(rocx_commands::DocumentSelection::collapsed(
        story2,
        rocx_layout::CaretPosition {
            part_id: part2_id,
            paragraph_id: para2_id,
            utf16_offset: 3,
        },
    ))
    .unwrap();
    assert!(
        super::super::active_revision_node_at_selection(&s2).is_some(),
        "offset 3 after <w:object> must resolve tracked <w:ins>"
    );
}

#[test]
fn canvas_form_click_protection_combobox_date_and_tab_edge_cases() {
    use rocx_store::{
        DocumentProtectionEdit, LifecycleOp, TransactionOptions, list_document_content_controls,
    };

    let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    let p0 = session.store().body().index().paragraphs()[0];
    let part_id = session.package().main_part_id().clone();

    // Tab outside any SDT in normal doc returns Ok(false) so edit.insertTab proceeds.
    assert!(!super::super::try_handle_form_tab_key(&mut session, true).unwrap());

    // Insert checkbox (contentLocked), comboBox (unlocked), and date (sdtLocked) + plain inline SDT.
    session
        .execute_command(CommandRequest::new(
            CommandId::new("insert.contentControl").unwrap(),
            json!({
                "kind": "checkbox",
                "alias": "LockedBox",
                "lock": "contentLocked",
                "tabIndex": 1,
                "inline": false
            }),
        ))
        .unwrap();
    session
        .execute_command(CommandRequest::new(
            CommandId::new("insert.contentControl").unwrap(),
            json!({
                "kind": "comboBox",
                "alias": "TitleCombo",
                "tabIndex": 2,
                "items": [{ "displayText": "Dr.", "value": "Dr." }],
                "inline": false
            }),
        ))
        .unwrap();
    session
        .execute_command(CommandRequest::new(
            CommandId::new("insert.contentControl").unwrap(),
            json!({
                "kind": "date",
                "alias": "SignedOn",
                "format": "MMMM d, yyyy",
                "lock": "sdtLocked",
                "tabIndex": 3,
                "inline": false
            }),
        ))
        .unwrap();

    // Insert inline plainText SDT in first paragraph with text "Hello" -> wrap [0..5).
    session
        .set_selection(rocx_commands::DocumentSelection::collapsed(
            rocx_store::StoryScope::Body,
            rocx_layout::CaretPosition {
                part_id: part_id.clone(),
                paragraph_id: p0,
                utf16_offset: 0,
            },
        ))
        .unwrap();
    session
        .execute_command(CommandRequest::new(
            CommandId::new("edit.insertText").unwrap(),
            json!({ "text": "Hello" }),
        ))
        .unwrap();
    session
        .execute_command(CommandRequest::new(
            CommandId::new("insert.contentControl").unwrap(),
            json!({
                "kind": "plainText",
                "alias": "InlineName",
                "anchorId": p0.0,
                "start": 0,
                "end": 5,
                "tabIndex": 4,
                "inline": true
            }),
        ))
        .unwrap();

    let controls = list_document_content_controls(session.package());
    let locked_chk = controls[0].sdt_id;
    let combo_id = controls[1].sdt_id;
    let date_id = controls[2].sdt_id;
    let inline_id = controls[3].sdt_id;

    // ContentLocked checkbox click is blocked and does not toggle.
    let layout = session.ensure_layout().unwrap().clone();
    let (p_chk, pt_chk) = super::super::sdt_control_center_on_page(&layout, locked_chk).unwrap();
    let blocked = super::super::apply_canvas_form_click(&mut session, p_chk, pt_chk);
    assert!(matches!(
        blocked,
        Some(super::super::CanvasFormClickOutcome::Blocked {
            reason_key: "disabledReason.contentLocked",
            ..
        })
    ));

    // Enforce Forms protection: checkbox/combo/date interactions still work for unlocked/sdtLocked controls!
    session
        .store_mut()
        .apply_lifecycle_op(
            &LifecycleOp::SetDocumentProtection {
                edit: DocumentProtectionEdit::Forms,
                enforced: true,
                formatting_restrictions: None,
            },
            TransactionOptions::interactive(),
        )
        .unwrap();

    // In Forms protection, clicking comboBox opens picker and accepts custom value.
    let layout2 = session.ensure_layout().unwrap().clone();
    let (p_cmb, pt_cmb) = super::super::sdt_control_center_on_page(&layout2, combo_id).unwrap();
    let Some(super::super::CanvasFormClickOutcome::OpenPicker(picker)) =
        super::super::apply_canvas_form_click(&mut session, p_cmb, pt_cmb)
    else {
        panic!("expected ComboBox picker under Forms protection");
    };
    super::super::apply_inline_form_picker_choice(&mut session, &picker, "Prof.").unwrap();
    assert_eq!(
        list_document_content_controls(session.package())[1].current_value,
        "Prof."
    );

    // Date picker validates ISO format and applies MMMM d, yyyy formatting.
    let layout3 = session.ensure_layout().unwrap().clone();
    let (p_dt, pt_dt) = super::super::sdt_control_center_on_page(&layout3, date_id).unwrap();
    let Some(super::super::CanvasFormClickOutcome::OpenPicker(dt_picker)) =
        super::super::apply_canvas_form_click(&mut session, p_dt, pt_dt)
    else {
        panic!("expected Date picker");
    };
    assert!(
        super::super::apply_inline_form_picker_date(&mut session, &dt_picker, "not-a-date")
            .is_err()
    );
    super::super::apply_inline_form_picker_date(&mut session, &dt_picker, "2026-11-27").unwrap();
    let updated_dt = &list_document_content_controls(session.package())[2];
    assert_eq!(updated_dt.current_value, "November 27, 2026");
    assert_eq!(updated_dt.full_date.as_deref(), Some("2026-11-27"));

    // Caret inside inline SDT without selected_sdt detects active_sdt_for_session & navigates on Tab.
    session
        .set_selection(rocx_commands::DocumentSelection::collapsed(
            rocx_store::StoryScope::Body,
            rocx_layout::CaretPosition {
                part_id: part_id.clone(),
                paragraph_id: p0,
                utf16_offset: 2,
            },
        ))
        .unwrap();
    assert_eq!(session.selection().selected_sdt(), None);
    assert_eq!(
        super::super::active_sdt_for_session(&session),
        Some(inline_id)
    );
    assert!(super::super::try_handle_form_tab_key(&mut session, true).unwrap());
    assert_eq!(session.selection().selected_sdt(), Some(locked_chk));

    // ReadOnly protection blocks form click AND blocks Tab form traversal.
    session
        .store_mut()
        .apply_lifecycle_op(
            &LifecycleOp::SetDocumentProtection {
                edit: DocumentProtectionEdit::ReadOnly,
                enforced: true,
                formatting_restrictions: None,
            },
            TransactionOptions::interactive(),
        )
        .unwrap();
    assert!(matches!(
        super::super::apply_canvas_form_click(&mut session, p_cmb, pt_cmb),
        Some(super::super::CanvasFormClickOutcome::Blocked {
            reason_key: "disabledReason.viewing",
            ..
        })
    ));
    assert!(!super::super::try_handle_form_tab_key(&mut session, true).unwrap());
}

#[test]
fn legacy_checkbox_toggles_under_forms_protection_without_setting_selected_sdt() {
    use rocx_store::{
        CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_RELS, CONTENT_TYPE_SETTINGS, CONTENT_TYPE_STYLES,
        OPC_CONTENT_TYPES_NS, OPC_RELS_NS, REL_TYPE_OFFICE_DOCUMENT, REL_TYPE_SETTINGS,
        REL_TYPE_STYLES, WML_NS, write_zip_deterministic,
    };

    let doc_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
              <w:p>
                <w:r><w:fldChar w:fldCharType="begin"><w:ffData><w:name w:val="chkEnabled"/><w:enabled/><w:checkBox><w:checked w:val="0"/></w:checkBox></w:ffData></w:fldChar></w:r>
                <w:r><w:instrText> FORMCHECKBOX </w:instrText></w:r>
                <w:r><w:fldChar w:fldCharType="end"/></w:r>
              </w:p>
              <w:p>
                <w:r><w:fldChar w:fldCharType="begin"><w:ffData><w:name w:val="chkDisabled"/><w:enabled w:val="0"/><w:checkBox><w:checked w:val="0"/></w:checkBox></w:ffData></w:fldChar></w:r>
                <w:r><w:instrText> FORMCHECKBOX </w:instrText></w:r>
                <w:r><w:fldChar w:fldCharType="end"/></w:r>
              </w:p>
              <w:p>
                <w:r><w:fldChar w:fldCharType="begin"><w:ffData><w:name w:val="ddLegacy"/><w:enabled/><w:ddList><w:result w:val="0"/><w:listEntry w:val="A"/></w:ddList></w:ffData></w:fldChar></w:r>
                <w:r><w:instrText> FORMDROPDOWN </w:instrText></w:r>
                <w:r><w:fldChar w:fldCharType="separate"/></w:r>
                <w:r><w:t>A</w:t></w:r>
                <w:r><w:fldChar w:fldCharType="end"/></w:r>
              </w:p>
              <w:sectPr/></w:body></w:document>"#
    );
    let settings_xml = format!(
        r#"<w:settings xmlns:w="{WML_NS}"><w:documentProtection w:edit="forms" w:enforcement="1"/></w:settings>"#
    );
    let ct_xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/></Types>"#
    );
    let root_rels = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let doc_rels = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="r1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="r2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/></Relationships>"#
    );
    let zip = write_zip_deterministic(&[
        ("[Content_Types].xml".to_owned(), ct_xml.as_bytes()),
        ("_rels/.rels".to_owned(), root_rels.as_bytes()),
        (
            "word/_rels/document.xml.rels".to_owned(),
            doc_rels.as_bytes(),
        ),
        ("word/document.xml".to_owned(), doc_xml.as_bytes()),
        (
            "word/styles.xml".to_owned(),
            format!(r#"<w:styles xmlns:w="{WML_NS}"/>"#).as_bytes(),
        ),
        ("word/settings.xml".to_owned(), settings_xml.as_bytes()),
    ])
    .unwrap();
    let pkg = OoxmlPackage::from_bytes(&zip, &ResourceLimits::DEFAULT)
        .unwrap()
        .0;
    let mut session = EditorSession::from_package(pkg, None, SessionConfig::default()).unwrap();

    let layout = session.ensure_layout().unwrap().clone();
    let mut fld_ids = Vec::new();
    for ctl in layout.pages[0].columns[0].blocks.iter() {
        if let rocx_layout::BlockBox::Paragraph(p) = ctl {
            for box_ctl in p.sdt_controls.iter() {
                fld_ids.push(box_ctl.node_id);
            }
        }
    }
    assert_eq!(fld_ids.len(), 3);
    let enabled_id = fld_ids[0];
    let disabled_id = fld_ids[1];
    let legacy_dd_id = fld_ids[2];

    assert!(super::super::is_legacy_form_control_kind("legacyCheckBox"));
    assert!(super::super::is_legacy_form_control_kind("legacyDropDown"));
    assert!(super::super::is_legacy_form_control_kind("legacyTextInput"));
    assert!(!super::super::is_legacy_form_control_kind("checkbox"));

    let (p0, pt0) = super::super::sdt_control_center_on_page(&layout, enabled_id).unwrap();
    let out = super::super::apply_canvas_form_click(&mut session, p0, pt0);
    assert_eq!(
        out,
        Some(super::super::CanvasFormClickOutcome::CheckboxToggled {
            sdt_id: enabled_id,
            checked: true,
        })
    );
    assert_eq!(session.selection().selected_sdt(), None);

    // Second click toggles back to false cleanly under Forms protection.
    let layout_t2 = session.ensure_layout().unwrap().clone();
    let (p0b, pt0b) = super::super::sdt_control_center_on_page(&layout_t2, enabled_id).unwrap();
    let out2 = super::super::apply_canvas_form_click(&mut session, p0b, pt0b);
    assert_eq!(
        out2,
        Some(super::super::CanvasFormClickOutcome::CheckboxToggled {
            sdt_id: enabled_id,
            checked: false,
        })
    );
    assert_eq!(session.selection().selected_sdt(), None);

    let layout2 = session.ensure_layout().unwrap().clone();
    let (p1, pt1) = super::super::sdt_control_center_on_page(&layout2, disabled_id).unwrap();
    let blocked = super::super::apply_canvas_form_click(&mut session, p1, pt1);
    assert!(matches!(
        blocked,
        Some(super::super::CanvasFormClickOutcome::Blocked {
            sdt_id,
            reason_key: "disabledReason.unavailable",
        }) if sdt_id == disabled_id
    ));
    assert_eq!(session.selection().selected_sdt(), None);

    let (p2, pt2) = super::super::sdt_control_center_on_page(&layout2, legacy_dd_id).unwrap();
    assert_eq!(
        super::super::apply_canvas_form_click(&mut session, p2, pt2),
        Some(super::super::CanvasFormClickOutcome::Focused {
            sdt_id: legacy_dd_id,
        })
    );
    assert_eq!(session.selection().selected_sdt(), None);
}

#[test]
fn canvas_form_click_in_design_mode_focuses_without_toggling_or_opening_pickers() {
    use rocx_store::{ContentControlKind, list_document_content_controls};

    let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    let chk_res = session
        .execute_command(CommandRequest::new(
            CommandId::new("insert.contentControl").unwrap(),
            json!({ "kind": "checkbox", "alias": "Chk", "inline": false }),
        ))
        .unwrap();
    let cmb_res = session
        .execute_command(CommandRequest::new(
            CommandId::new("insert.contentControl").unwrap(),
            json!({
                "kind": "comboBox",
                "alias": "Cmb",
                "items": [{ "displayText": "One", "value": "1" }],
                "inline": false
            }),
        ))
        .unwrap();
    let dt_res = session
        .execute_command(CommandRequest::new(
            CommandId::new("insert.contentControl").unwrap(),
            json!({ "kind": "date", "alias": "Dt", "inline": false }),
        ))
        .unwrap();

    let chk_id = rocx_contracts::NodeId(chk_res.data["sdtId"].as_u64().unwrap());
    let cmb_id = rocx_contracts::NodeId(cmb_res.data["sdtId"].as_u64().unwrap());
    let dt_id = rocx_contracts::NodeId(dt_res.data["sdtId"].as_u64().unwrap());

    session.set_form_design_mode(true);
    let layout = session.ensure_layout().unwrap().clone();

    let (p_chk, pt_chk) = super::super::sdt_control_center_on_page(&layout, chk_id).unwrap();
    assert_eq!(
        super::super::apply_canvas_form_click(&mut session, p_chk, pt_chk),
        Some(super::super::CanvasFormClickOutcome::Focused { sdt_id: chk_id })
    );
    assert_eq!(session.selection().selected_sdt(), Some(chk_id));
    assert_eq!(
        list_document_content_controls(session.package())
            .into_iter()
            .find(|c| c.sdt_id == chk_id)
            .map(|c| c.kind),
        Some(ContentControlKind::Checkbox { checked: false })
    );

    let (p_cmb, pt_cmb) = super::super::sdt_control_center_on_page(&layout, cmb_id).unwrap();
    assert_eq!(
        super::super::apply_canvas_form_click(&mut session, p_cmb, pt_cmb),
        Some(super::super::CanvasFormClickOutcome::Focused { sdt_id: cmb_id })
    );
    assert_eq!(session.selection().selected_sdt(), Some(cmb_id));

    let (p_dt, pt_dt) = super::super::sdt_control_center_on_page(&layout, dt_id).unwrap();
    assert_eq!(
        super::super::apply_canvas_form_click(&mut session, p_dt, pt_dt),
        Some(super::super::CanvasFormClickOutcome::Focused { sdt_id: dt_id })
    );
    assert_eq!(session.selection().selected_sdt(), Some(dt_id));

    // Disabling Design Mode restores interactive checkbox toggling and inline picker opening.
    session.set_form_design_mode(false);
    assert_eq!(
        super::super::apply_canvas_form_click(&mut session, p_chk, pt_chk),
        Some(super::super::CanvasFormClickOutcome::CheckboxToggled {
            sdt_id: chk_id,
            checked: true,
        })
    );
    assert!(matches!(
        super::super::apply_canvas_form_click(&mut session, p_cmb, pt_cmb),
        Some(super::super::CanvasFormClickOutcome::OpenPicker(_))
    ));
}
