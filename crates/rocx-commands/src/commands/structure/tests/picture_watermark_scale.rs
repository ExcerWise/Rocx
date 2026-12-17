use super::*;

#[test]
fn picture_watermark_respects_scale_pct_and_auto() {
    let png = make_png_header_bytes(100, 100);
    let extract_style = |scale: serde_json::Value| -> String {
        let mut s = blank_session();
        exec(
            &mut s,
            "insert.watermark",
            json!({
                "kind": "picture",
                "bytes": png,
                "contentType": "image/png",
                "washout": true,
                "scalePct": scale,
            }),
        )
        .expect("insert picture watermark");
        let hdr_id = rocx_contracts::PartId::new("word/header1.xml").unwrap();
        let hdr = s.package().part(&hdr_id).expect("header1.xml");
        String::from_utf8(rocx_store::serialize_ooxml_part(hdr).unwrap()).unwrap()
    };

    let xml_50 = extract_style(json!(50));
    let xml_200 = extract_style(json!(200));
    let xml_auto = extract_style(json!("auto"));

    assert!(
        xml_50.contains("width:234pt;height:234pt"),
        "50% must scale to 234pt: {xml_50}"
    );
    assert!(
        xml_200.contains("width:936pt;height:936pt"),
        "200% must scale to 936pt: {xml_200}"
    );
    assert!(
        xml_auto.contains("width:468pt;height:468pt"),
        "auto must keep 468pt: {xml_auto}"
    );
    assert_ne!(xml_50, xml_200);
}

#[test]
fn table_row_height_and_edit_move_range_atomic_undo_redo() {
    let mut s = blank_session();
    verify_table_row_height_roundtrip_and_undo(&mut s);

    let mut edit_s = blank_session();
    verify_edit_move_range_atomic_undo_redo(&mut edit_s);

    let body_paras = crate::commands::collect_story_paragraphs(edit_s.package().main_part());
    let p0 = body_paras[0];
    let p1 = body_paras[1];
    exec(
        &mut edit_s,
        "review.setDocumentProtection",
        json!({ "edit": "readOnly", "enforced": true }),
    )
    .unwrap();
    let move_prot_err = exec(
        &mut edit_s,
        "edit.moveRange",
        json!({
            "sourceStartParagraphId": p0.0,
            "sourceStartOffset": 0,
            "sourceEndParagraphId": p0.0,
            "sourceEndOffset": 5,
            "targetParagraphId": p1.0,
            "targetOffset": 0,
            "copy": false
        }),
    )
    .expect_err("ReadOnly protection must reject edit.moveRange");
    assert!(matches!(
        move_prot_err,
        CommandError::Rejected(rocx_store::StoreRejection::DocumentProtected)
    ));

    exec(
        &mut s,
        "review.setDocumentProtection",
        json!({ "edit": "readOnly", "enforced": true }),
    )
    .unwrap();
    let row_prot_err = exec(
        &mut s,
        "table.rowHeight",
        json!({ "heightTwips": 600, "rule": "exact" }),
    )
    .expect_err("ReadOnly protection must reject table.rowHeight");
    assert!(matches!(
        row_prot_err,
        CommandError::Rejected(rocx_store::StoreRejection::DocumentProtected)
    ));
}

#[test]
fn m14_forms_protection_and_multiparagraph_target_end_roundtrip() {
    // 1. Multi-paragraph moveRange across intermediate Forms-protected paragraph must reject.
    let ct = format!(
        r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/></Types>"#
    );
    let root_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let doc_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="r1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="r2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/></Relationships>"#
    );
    let doc_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p><w:pPr><w:sectPr><w:formProt w:val="0"/></w:sectPr></w:pPr><w:r><w:t>Sec1Open</w:t></w:r></w:p>
                <w:p><w:pPr><w:sectPr/></w:pPr><w:r><w:t>Sec2Protected</w:t></w:r></w:p>
                <w:tbl><w:tblGrid><w:gridCol w:w="4680"/></w:tblGrid><w:tr><w:tc><w:p><w:r><w:t>LockedRow</w:t></w:r></w:p></w:tc></w:tr></w:tbl>
                <w:p><w:pPr><w:sectPr/></w:pPr><w:r><w:t>Sec3Protected</w:t></w:r></w:p>
                <w:p><w:r><w:t>Sec4Open</w:t></w:r></w:p>
                <w:sectPr><w:formProt w:val="0"/></w:sectPr>
            </w:body></w:document>"#
    );
    let settings_xml = format!(
        r#"<w:settings xmlns:w="{WML_NS}"><w:documentProtection w:edit="forms" w:enforcement="1"/></w:settings>"#
    );
    let styles_xml = format!(r#"<w:styles xmlns:w="{WML_NS}"/>"#);
    let zip = write_zip_deterministic(&[
        ("[Content_Types].xml".to_owned(), ct.as_bytes()),
        ("_rels/.rels".to_owned(), root_rels.as_bytes()),
        (
            "word/_rels/document.xml.rels".to_owned(),
            doc_rels.as_bytes(),
        ),
        ("word/document.xml".to_owned(), doc_xml.as_bytes()),
        ("word/styles.xml".to_owned(), styles_xml.as_bytes()),
        ("word/settings.xml".to_owned(), settings_xml.as_bytes()),
    ])
    .unwrap();
    let pkg = OoxmlPackage::from_bytes(&zip, &ResourceLimits::DEFAULT)
        .unwrap()
        .0;
    let mut forms_s = EditorSession::from_package(pkg, None, SessionConfig::default()).unwrap();
    let paras = crate::commands::collect_story_paragraphs(forms_s.package().main_part());
    assert_eq!(paras.len(), 5);
    let p_open_start = paras[0];
    let p_open_end = paras[4];
    let part_id = forms_s.package().main_part_id().clone();
    forms_s
        .set_selection(DocumentSelection::collapsed(
            StoryScope::Body,
            CaretPosition {
                part_id,
                paragraph_id: p_open_start,
                utf16_offset: 0,
            },
        ))
        .unwrap();

    let move_forms_err = exec(
        &mut forms_s,
        "edit.moveRange",
        json!({
            "sourceStartParagraphId": p_open_start.0,
            "sourceStartOffset": 2,
            "sourceEndParagraphId": p_open_end.0,
            "sourceEndOffset": 4,
            "targetParagraphId": p_open_end.0,
            "targetOffset": 6,
            "copy": false
        }),
    )
    .expect_err("moveRange spanning intermediate Forms-protected paragraphs must reject");
    assert!(matches!(
        move_forms_err,
        CommandError::Rejected(rocx_store::StoreRejection::DocumentProtected)
    ));

    // 2. Explicit rowId targeting a Forms-protected row from an unprotected caret must reject.
    fn find_first_tr(elem: &OoxmlElement) -> Option<rocx_contracts::NodeId> {
        if elem.is_wml("tr") {
            return Some(elem.id);
        }
        for child in &elem.children {
            if let Some(ce) = child.as_element()
                && let Some(found) = find_first_tr(ce)
            {
                return Some(found);
            }
        }
        None
    }
    let tbl_row_id = find_first_tr(&forms_s.package().main_part().root).expect("table row id");
    let row_forms_err = exec(
        &mut forms_s,
        "table.rowHeight",
        json!({ "rowId": tbl_row_id.0, "heightTwips": 720, "rule": "exact" }),
    )
    .expect_err("table.rowHeight with explicit Forms-protected rowId must reject");
    assert!(matches!(
        row_forms_err,
        CommandError::Rejected(rocx_store::StoreRejection::DocumentProtected)
    ));

    // 3. Unprotected multi-paragraph moveRange with target_idx == end_idx roundtrip.
    let mut multi_s = blank_session();
    exec(
        &mut multi_s,
        "edit.insertText",
        json!({ "text": "Hello World" }),
    )
    .unwrap();
    exec(&mut multi_s, "edit.splitParagraph", json!({})).unwrap();
    exec(
        &mut multi_s,
        "edit.insertText",
        json!({ "text": "Foo Bar" }),
    )
    .unwrap();
    let mparas = crate::commands::collect_story_paragraphs(multi_s.package().main_part());
    assert_eq!(mparas.len(), 2);
    let mp0 = mparas[0];
    let mp1 = mparas[1];
    exec(
        &mut multi_s,
        "edit.moveRange",
        json!({
            "sourceStartParagraphId": mp0.0,
            "sourceStartOffset": 6,
            "sourceEndParagraphId": mp1.0,
            "sourceEndOffset": 4,
            "targetParagraphId": mp1.0,
            "targetOffset": 7,
            "copy": false
        }),
    )
    .unwrap();
    let after_paras = crate::commands::collect_story_paragraphs(multi_s.package().main_part());
    assert_eq!(after_paras.len(), 2);
    let ap0 = rocx_store::ops::find_element_in_part(multi_s.package().main_part(), after_paras[0])
        .unwrap();
    let ap1 = rocx_store::ops::find_element_in_part(multi_s.package().main_part(), after_paras[1])
        .unwrap();
    assert_eq!(
        rocx_store::project_final_paragraph_text(ap0),
        "Hello BarWorld"
    );
    assert_eq!(rocx_store::project_final_paragraph_text(ap1), "Foo ");
    exec(&mut multi_s, "edit.undo", json!({})).unwrap();
    let undo_p0 =
        rocx_store::ops::find_element_in_part(multi_s.package().main_part(), mp0).unwrap();
    let undo_p1 =
        rocx_store::ops::find_element_in_part(multi_s.package().main_part(), mp1).unwrap();
    assert_eq!(
        rocx_store::project_final_paragraph_text(undo_p0),
        "Hello World"
    );
    assert_eq!(rocx_store::project_final_paragraph_text(undo_p1), "Foo Bar");
}

#[test]
fn header_footer_enter_navigate_distances_and_close_round_trip() {
    use crate::slots::{ContextKind, RIBBON_TABS, execute_slot, slot_state};

    let mut session = blank_session();
    exec(&mut session, "edit.insertText", json!({ "text": "Sec 1" })).unwrap();
    exec(&mut session, "section.pageBreak", json!({})).unwrap();
    exec(&mut session, "edit.insertText", json!({ "text": "Sec 2" })).unwrap();

    exec(
        &mut session,
        "insert.headerFooter",
        json!({
            "action": "enter",
            "kind": "header",
            "type": "default",
            "sectionIndex": 0,
            "createIfMissing": true
        }),
    )
    .unwrap();
    assert!(matches!(
        session.selection().story(),
        StoryScope::HeaderFooter { .. }
    ));

    let st = exec(&mut session, "headerFooter.state", json!({})).unwrap();
    assert_eq!(st.data["sectionCount"], 2);
    assert_eq!(st.data["sectionIndex"], 0);
    assert_eq!(st.data["activeKind"], "header");
    assert_eq!(st.data["activeType"], "default");
    assert_eq!(st.data["inHeaderFooter"], true);

    execute_slot(&mut session, "headerFooter.insertDate", None).unwrap();
    exec(
        &mut session,
        "insert.headerFooter",
        json!({
            "action": "setDistances",
            "sectionIndex": 0,
            "headerDistanceTwips": 500,
            "footerDistanceTwips": 850
        }),
    )
    .unwrap();
    let st_dist = exec(
        &mut session,
        "headerFooter.state",
        json!({ "sectionIndex": 0 }),
    )
    .unwrap();
    assert_eq!(st_dist.data["headerDistanceTwips"], 500);
    assert_eq!(st_dist.data["footerDistanceTwips"], 850);

    assert_hf_navigation_and_slots(&mut session);

    let hf_tab = RIBBON_TABS
        .iter()
        .find(|t| t.context == Some(ContextKind::HeaderFooter))
        .expect("headerFooter tab");
    assert_eq!(hf_tab.groups.len(), 5);

    exec(
        &mut session,
        "insert.headerFooter",
        json!({ "action": "close" }),
    )
    .unwrap();
    assert_eq!(session.selection().story(), &StoryScope::Body);
    assert!(!slot_state(&session, "headerFooter.close").enabled);
}

#[test]
fn header_footer_set_distances_targets_empty_trailing_section_without_clobbering_section_one() {
    use rocx_store::{SectionBreakType, TransactionOptions, TreeDocOp};
    let mut session = blank_session();
    let p0 = session.store().body().index().paragraphs()[0];
    // Place a section break directly on the sole paragraph so section 1 (trailing) has 0 paragraphs.
    session
        .transact_story(
            StoryScope::Body,
            [TreeDocOp::SetSectionMark {
                paragraph_id: p0,
                break_type: Some(SectionBreakType::NextPage),
            }],
            TransactionOptions::interactive(),
        )
        .unwrap();

    exec(
        &mut session,
        "insert.headerFooter",
        json!({
            "action": "setDistances",
            "sectionIndex": 1,
            "headerDistanceTwips": 480,
            "footerDistanceTwips": 960
        }),
    )
    .unwrap();

    let s0 = exec(
        &mut session,
        "headerFooter.state",
        json!({ "sectionIndex": 0 }),
    )
    .unwrap();
    let s1 = exec(
        &mut session,
        "headerFooter.state",
        json!({ "sectionIndex": 1 }),
    )
    .unwrap();
    assert_eq!(s0.data["headerDistanceTwips"], 720);
    assert_eq!(s0.data["footerDistanceTwips"], 720);
    assert_eq!(s1.data["headerDistanceTwips"], 480);
    assert_eq!(s1.data["footerDistanceTwips"], 960);
}

#[test]
fn table_formula_layout_and_command_refresh_round_trip() {
    use crate::slots::{ContextKind, RIBBON_TABS, slot_descriptor, slot_state};
    use rocx_store::{TransactionOptions, TreeDocOp, validate_package_invariants};

    let mut session = blank_session();
    let tbl = exec(
        &mut session,
        "table.insert",
        json!({ "rows": 3, "cols": 2, "columnWidthsTwips": [2400, 2400] }),
    )
    .expect("insert table");
    let table_id = rocx_contracts::NodeId(tbl.data["tableId"].as_u64().unwrap());
    let cell_ids: Vec<rocx_contracts::NodeId> = tbl.data["cellIds"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| rocx_contracts::NodeId(v.as_u64().unwrap()))
        .collect();
    let part_id = session.package().main_part_id().clone();

    let p00 = super::super::first_paragraph_inside(
        rocx_store::ops::find_element_in_part(session.package().main_part(), cell_ids[0]).unwrap(),
    )
    .unwrap();
    let p10 = super::super::first_paragraph_inside(
        rocx_store::ops::find_element_in_part(session.package().main_part(), cell_ids[2]).unwrap(),
    )
    .unwrap();
    let p20 = super::super::first_paragraph_inside(
        rocx_store::ops::find_element_in_part(session.package().main_part(), cell_ids[4]).unwrap(),
    )
    .unwrap();

    session
        .transact_story(
            StoryScope::Body,
            [
                TreeDocOp::InsertText {
                    paragraph_id: p00,
                    offset: 0,
                    text: "10".to_owned(),
                },
                TreeDocOp::InsertText {
                    paragraph_id: p10,
                    offset: 0,
                    text: "25".to_owned(),
                },
            ],
            TransactionOptions::interactive(),
        )
        .unwrap();

    session
        .set_selection(DocumentSelection::collapsed(
            StoryScope::Body,
            CaretPosition {
                part_id: part_id.clone(),
                paragraph_id: p20,
                utf16_offset: 0,
            },
        ))
        .unwrap();

    assert!(slot_descriptor("table.formula").is_some());
    assert!(slot_state(&session, "table.formula").enabled);
    let table_tab = RIBBON_TABS
        .iter()
        .find(|t| t.context == Some(ContextKind::Table))
        .expect("contextual Table tab");
    assert!(
        table_tab
            .groups
            .iter()
            .any(|g| g.id == "table.data" && g.slots.contains(&"table.formula"))
    );

    let res = exec(
        &mut session,
        "table.formula",
        json!({ "formula": "=SUM(ABOVE)", "numberFormat": "$#,##0.00" }),
    )
    .expect("table.formula executes");
    assert_eq!(res.data["result"], "$35.00");

    // Update cell (1,0) and verify table.refreshFormulas updates the cached result.
    session
        .transact_story(
            StoryScope::Body,
            [TreeDocOp::InsertText {
                paragraph_id: p10,
                offset: 2,
                text: "0".to_owned(),
            }],
            TransactionOptions::interactive(),
        )
        .unwrap();
    let refreshed = exec(
        &mut session,
        "table.refreshFormulas",
        json!({ "tableId": table_id.0 }),
    )
    .expect("table.refreshFormulas executes");
    assert_eq!(refreshed.data["tableId"], table_id.0);
    let updated_p20 =
        rocx_store::ops::find_element_in_part(session.package().main_part(), p20).unwrap();
    assert_eq!(
        rocx_store::project_final_paragraph_text(updated_p20),
        "$260.00"
    );

    // Layout reflects evaluated value immediately even before refresh if edited again.
    let root_p = session.store().body().index().paragraphs()[0];
    session
        .transact_story(
            StoryScope::Body,
            [
                TreeDocOp::InsertText {
                    paragraph_id: p00,
                    offset: 2,
                    text: "0".to_owned(),
                },
                TreeDocOp::InsertText {
                    paragraph_id: root_p,
                    offset: 0,
                    text: "$350.00".to_owned(),
                },
            ],
            TransactionOptions::interactive(),
        )
        .unwrap();
    let doc = session.ensure_layout().expect("layout snapshot");
    let tbl_box = doc
        .pages
        .iter()
        .flat_map(|p| p.columns.iter())
        .flat_map(|c| c.blocks.iter())
        .find_map(|b| match b {
            rocx_layout::BlockBox::Table(t) => Some(t),
            _ => None,
        })
        .expect("laid-out table");
    let ref_glyphs: Vec<u32> = doc.pages[0].columns[0]
        .blocks
        .iter()
        .filter_map(|b| match b {
            rocx_layout::BlockBox::Paragraph(p) if p.paragraph_id == root_p => Some(p),
            _ => None,
        })
        .flat_map(|p| p.lines.iter())
        .flat_map(|l| l.runs.iter())
        .flat_map(|r| r.glyphs.iter().map(|g| g.glyph_id))
        .collect();
    let laid_out_cell_glyphs: Vec<u32> = tbl_box.rows[2].cells[0]
        .blocks
        .iter()
        .filter_map(|b| match b {
            rocx_layout::BlockBox::Paragraph(p) => Some(p),
            _ => None,
        })
        .flat_map(|p| p.lines.iter())
        .flat_map(|l| l.runs.iter())
        .flat_map(|r| r.glyphs.iter().map(|g| g.glyph_id))
        .collect();
    assert!(!ref_glyphs.is_empty());
    assert_eq!(laid_out_cell_glyphs, ref_glyphs);

    validate_package_invariants(session.package()).expect("valid package invariants");
    assert!(session.undo().is_some());
    assert!(session.redo().is_some());
}

#[test]
fn table_sort_and_convert_commands_update_selection_and_respect_readonly() {
    use rocx_contracts::NodeId;
    use rocx_store::{NodeKind, OoxmlNode, TransactionOptions, TreeDocOp};

    use crate::{ContextKind, RIBBON_TABS, slot_descriptor, slot_state};

    let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    let part_id = session.package().main_part_id().clone();
    let p0 = session.store().body().index().paragraphs()[0];
    session
        .transact_story(
            StoryScope::Body,
            [
                TreeDocOp::InsertText {
                    paragraph_id: p0,
                    offset: 0,
                    text: "Item,Score".to_owned(),
                },
                TreeDocOp::SplitParagraph {
                    paragraph_id: p0,
                    offset: "Item,Score".len(),
                    tail_style_id: None,
                },
            ],
            TransactionOptions::interactive(),
        )
        .unwrap();
    let p1 = session.store().body().index().paragraphs()[1];
    session
        .transact_story(
            StoryScope::Body,
            [
                TreeDocOp::InsertText {
                    paragraph_id: p1,
                    offset: 0,
                    text: "Zebra,10".to_owned(),
                },
                TreeDocOp::SplitParagraph {
                    paragraph_id: p1,
                    offset: "Zebra,10".len(),
                    tail_style_id: None,
                },
            ],
            TransactionOptions::interactive(),
        )
        .unwrap();
    let p2 = session.store().body().index().paragraphs()[2];
    session
        .transact_story(
            StoryScope::Body,
            [TreeDocOp::InsertText {
                paragraph_id: p2,
                offset: 0,
                text: "Apple,20".to_owned(),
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
                    part_id: part_id.clone(),
                    paragraph_id: p2,
                    utf16_offset: 8,
                },
            )
            .unwrap(),
        )
        .unwrap();

    // Slot and Ribbon group wiring checks.
    assert!(slot_descriptor("table.convertTextToTable").is_some());
    assert!(slot_descriptor("table.sort").is_some());
    assert!(slot_descriptor("table.convertTableToText").is_some());
    let insert_tab = RIBBON_TABS.iter().find(|t| t.id == "insert").unwrap();
    assert!(
        insert_tab
            .groups
            .iter()
            .any(|g| g.id == "insert.tables" && g.slots.contains(&"table.convertTextToTable"))
    );
    let table_tab = RIBBON_TABS
        .iter()
        .find(|t| t.context == Some(ContextKind::Table))
        .unwrap();
    assert!(table_tab.groups.iter().any(|g| {
        g.id == "table.data"
            && g.slots.contains(&"table.sort")
            && g.slots.contains(&"table.convertTableToText")
    }));

    assert!(slot_state(&session, "table.convertTextToTable").enabled);
    assert!(!slot_state(&session, "table.sort").enabled);

    let conv_res = exec(
        &mut session,
        "table.convertTextToTable",
        json!({ "separator": "comma" }),
    )
    .expect("table.convertTextToTable executes");
    let tbl_id = NodeId(conv_res.data["tableId"].as_u64().unwrap());
    assert_eq!(session.store().body().index().tables().len(), 1);
    // Selection moved inside newly created table's first cell.
    let sel_para = session.ordered_selection().start.paragraph_id;
    assert!(
        rocx_store::ops::find_element_in_part(session.package().main_part(), sel_para).is_some()
    );
    assert!(slot_state(&session, "table.sort").enabled);
    assert!(slot_state(&session, "table.convertTableToText").enabled);

    exec(
        &mut session,
        "table.sort",
        json!({
            "tableId": tbl_id.0,
            "hasHeaderRow": true,
            "caseSensitive": false,
            "keys": [{ "columnIndex": 0, "sortType": "text", "direction": "asc" }]
        }),
    )
    .expect("table.sort executes");

    let tbl = rocx_store::ops::find_element_in_part(session.package().main_part(), tbl_id).unwrap();
    let row1_cell0 = tbl
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .filter(|e| e.kind == NodeKind::TableRow)
        .nth(1)
        .and_then(|tr| {
            tr.children
                .iter()
                .filter_map(OoxmlNode::as_element)
                .find(|e| e.kind == NodeKind::TableCell)
        })
        .and_then(|tc| super::super::first_paragraph_inside(tc))
        .unwrap();
    assert_eq!(
        rocx_store::project_final_paragraph_text(
            rocx_store::ops::find_element_in_part(session.package().main_part(), row1_cell0)
                .unwrap()
        ),
        "Apple"
    );

    let to_text_res = exec(
        &mut session,
        "table.convertTableToText",
        json!({ "tableId": tbl_id.0, "separator": "tab" }),
    )
    .expect("table.convertTableToText executes");
    assert!(session.store().body().index().tables().is_empty());
    let first_new_p = NodeId(to_text_res.data["paragraphIds"][0].as_u64().unwrap());
    assert_eq!(session.ordered_selection().start.paragraph_id, first_new_p);

    // Read-only protection disables slots and rejects command execution.
    exec(
        &mut session,
        "review.setDocumentProtection",
        json!({ "edit": "readOnly", "enforced": true }),
    )
    .unwrap();
    assert!(!slot_state(&session, "table.convertTextToTable").enabled);
    assert!(!slot_state(&session, "table.sort").enabled);
    let err = exec(
        &mut session,
        "table.convertTextToTable",
        json!({ "separator": "tab" }),
    )
    .expect_err("readOnly rejects table.convertTextToTable");
    assert!(matches!(
        err,
        CommandError::Rejected(rocx_store::StoreRejection::DocumentProtected)
    ));
}
