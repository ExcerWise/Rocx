use super::*;

#[test]
fn issue14_barcode_renders_non_empty_pixels_on_blank_and_sandboxed_sessions() {
    use rocx_contracts::PartId;
    use rocx_layout::MediaProbeMap;
    use rocx_paint_ir::{PaintOptions, PredecodedMediaCache, paint_single_page_layout};
    use rocx_render::{FontRegistryGlyphProvider, TileRequest, rasterize_page_tile};
    use std::collections::BTreeMap;
    use std::sync::Arc;

    for sandboxed in [false, true] {
        let mut session = blank_session();
        if sandboxed {
            session.install_sandboxed_media_and_fonts(
                Arc::new(PredecodedMediaCache::new()),
                Arc::new(MediaProbeMap::new()),
                &BTreeMap::new(),
            );
        }

        let ins = exec(
            &mut session,
            "insert.barcode",
            json!({
                "symbology": "qrCode",
                "payload": "https://rocx.example/qr",
                "ecLevel": "M",
                "fgHex": "000000",
                "bgHex": "FFFFFF",
                "showHumanText": false,
                "widthEmu": 1_828_800,
                "heightEmu": 1_828_800,
            }),
        )
        .expect("insert qrCode");
        let did = ins.data["drawingId"].as_u64().expect("drawingId");

        let layout = session.ensure_layout().expect("layout").clone();
        let mut opts = PaintOptions::default();
        session.apply_sandbox_media_to_paint_options(&mut opts);
        let list = paint_single_page_layout(&layout, 0, session.package(), session.fonts(), &opts)
            .expect("paint qr page");
        assert!(
            list.commands
                .iter()
                .any(|c| matches!(c, rocx_paint_ir::DisplayCommand::FillPath { .. })),
            "expected barcode vector FillPath commands (sandboxed={sandboxed})"
        );
        let page = &layout.pages[0];
        let tile = rasterize_page_tile(
            &list,
            &TileRequest {
                scale_factor: 1.0,
                origin_px: (0, 0),
                width_px: page.width_pt.ceil() as u32,
                height_px: page.height_pt.ceil() as u32,
            },
            &FontRegistryGlyphProvider(session.fonts()),
        )
        .expect("rasterize qr page");
        assert!(
            count_dark_pixels_in_tile(&tile) > 200,
            "QR code must render dark pixels, not an empty image (sandboxed={sandboxed})"
        );

        // Update to Code128 and verify new SVG part is also predecoded and rasterized.
        exec(
            &mut session,
            "barcode.update",
            json!({
                "drawingId": did,
                "symbology": "code128",
                "payload": "ROCX-128",
                "fgHex": "000000",
                "bgHex": "FFFFFF",
                "showHumanText": true,
                "widthEmu": 2_743_200,
                "heightEmu": 914_400,
            }),
        )
        .expect("update code128");
        let layout2 = session.ensure_layout().expect("layout2").clone();
        let mut opts2 = PaintOptions::default();
        session.apply_sandbox_media_to_paint_options(&mut opts2);
        let list2 =
            paint_single_page_layout(&layout2, 0, session.package(), session.fonts(), &opts2)
                .expect("paint code128 page");
        let tile2 = rasterize_page_tile(
            &list2,
            &TileRequest {
                scale_factor: 1.0,
                origin_px: (0, 0),
                width_px: layout2.pages[0].width_pt.ceil() as u32,
                height_px: layout2.pages[0].height_pt.ceil() as u32,
            },
            &FontRegistryGlyphProvider(session.fonts()),
        )
        .expect("rasterize code128 page");
        assert!(
            count_dark_pixels_in_tile(&tile2) > 200,
            "Code128 must render dark pixels (sandboxed={sandboxed})"
        );

        // Undo back to QR code and verify image1.svg still paints cleanly under strict sandbox.
        exec(&mut session, "edit.undo", json!({})).expect("undo update");
        let media1 = PartId::new("word/media/image1.svg").unwrap();
        assert!(session.package().raw_part(&media1).is_some());
        let layout3 = session.ensure_layout().expect("layout3").clone();
        let mut opts3 = PaintOptions::default();
        session.apply_sandbox_media_to_paint_options(&mut opts3);
        let list3 =
            paint_single_page_layout(&layout3, 0, session.package(), session.fonts(), &opts3)
                .expect("paint undo page");
        assert!(
            list3
                .commands
                .iter()
                .any(|c| matches!(c, rocx_paint_ir::DisplayCommand::FillPath { .. })),
            "undo should restore predecoded media (sandboxed={sandboxed})"
        );
    }
}

#[test]
fn issue6_sequential_inline_image_inserts_preserve_forward_order() {
    let mut session = blank_session();
    let png1 = make_png_header_bytes(12, 12);
    let png2 = make_png_header_bytes(24, 12);
    let png3 = make_png_header_bytes(36, 12);

    let mut inserted_ids = Vec::new();
    for (name, bytes) in [("img1", png1), ("img2", png2), ("img3", png3)] {
        let out = exec(
                &mut session,
                "image.insert",
                json!({
                    "bytesBase64": base64::Engine::encode(&base64::engine::general_purpose::STANDARD, bytes),
                    "contentType": "image/png",
                    "name": name,
                }),
            )
            .expect("image.insert");
        inserted_ids.push(rocx_contracts::NodeId(
            out.data["drawingId"].as_u64().expect("drawingId"),
        ));
    }

    let part = session.package().main_part();
    let para_id = session.store().body().index().paragraphs()[0];
    let para = rocx_store::ops::find_element_in_part(part, para_id).expect("paragraph");
    let mut doc_order = Vec::new();
    fn collect_drawings(elem: &OoxmlElement, out: &mut Vec<rocx_contracts::NodeId>) {
        if elem.kind == rocx_store::NodeKind::Drawing {
            out.push(elem.id);
            return;
        }
        for child in &elem.children {
            if let OoxmlNode::Element(ce) = child {
                collect_drawings(ce, out);
            }
        }
    }
    collect_drawings(para, &mut doc_order);
    assert_eq!(
        doc_order, inserted_ids,
        "sequential inline image.insert calls must keep forward [img1, img2, img3] order"
    );
}

#[test]
fn insert_shape_supports_arrow_heads_and_expanded_preset_categories() {
    let mut session = blank_session();
    let arrow = exec(
        &mut session,
        "insert.shape",
        json!({
            "preset": "line",
            "widthEmu": 914_400,
            "heightEmu": 914_400,
            "fillHex": null,
            "headEnd": "triangle",
            "tailEnd": "triangle",
        }),
    )
    .expect("insert double arrow line");
    let doc_xml = String::from_utf8(
        rocx_store::serialize_ooxml_part(session.package().main_part()).expect("serialize xml"),
    )
    .expect("utf8 xml");
    assert!(arrow.data["drawingId"].is_u64());
    assert!(doc_xml.contains(r#"<a:headEnd type="triangle"/>"#));
    assert!(doc_xml.contains(r#"<a:tailEnd type="triangle"/>"#));

    for prst in ["flowChartDecision", "mathPlus", "actionButtonHome"] {
        let out = exec(&mut session, "insert.shape", json!({ "preset": prst }))
            .expect("insert expanded shape");
        assert_eq!(out.data["preset"], prst);
    }

    assert!(
        exec(
            &mut session,
            "insert.shape",
            json!({ "preset": "line", "headEnd": "invalid" })
        )
        .is_err()
    );
}

#[test]
fn master_doc_expand_unified_layout_toc_find_pdf_edit_and_save_preserves_links() {
    let guard = MasterTestDirGuard::new("expand_save");
    let dir = guard.path();
    let ch1_path = dir.join("ch1.docx");
    let ch2_path = dir.join("ch2.docx");
    write_headed_chapter_docx(&ch1_path, "Chapter One Alpha", &["First chapter body."]);
    write_headed_chapter_docx(&ch2_path, "Chapter Two Beta", &["Second chapter body."]);

    let mut session = new_confined_master_session(dir);
    let master_path = dir.join("master.docx");
    exec(
        &mut session,
        "file.saveAs",
        json!({ "path": master_path.to_string_lossy() }),
    )
    .unwrap();

    exec(
        &mut session,
        "edit.insertText",
        json!({ "text": "Book Preface" }),
    )
    .unwrap();
    exec(&mut session, "insert.toc", json!({ "insertAfter": true })).unwrap();
    exec(
        &mut session,
        "master.insertSubDocument",
        json!({ "targetPath": "ch1.docx" }),
    )
    .unwrap();
    exec(
        &mut session,
        "master.insertSubDocument",
        json!({ "targetPath": "ch2.docx" }),
    )
    .unwrap();
    exec(&mut session, "file.save", json!({})).unwrap();

    let expanded = exec(&mut session, "master.expandSubDocuments", json!({})).unwrap();
    assert_eq!(expanded.data["expanded"], json!(true));
    assert_eq!(expanded.data["chapterCount"], json!(2));
    assert!(session.is_master_expanded());

    let listed = exec(&mut session, "master.listSubDocuments", json!({})).unwrap();
    assert_eq!(listed.data["expanded"], json!(true));
    assert_eq!(listed.data["count"], json!(2));
    assert_eq!(listed.data["subDocuments"][0]["locked"], json!(false));
    assert_eq!(listed.data["subDocuments"][0]["dirty"], json!(false));

    // Unified TOC, Find, Layout, and PDF Export.
    exec(&mut session, "fields.updateAll", json!({})).unwrap();
    let find_res = exec(
        &mut session,
        "doc.find",
        json!({ "query": "Chapter Two Beta" }),
    )
    .unwrap();
    assert!(find_res.data["totalMatches"].as_u64().unwrap_or(0) >= 1);
    let layout = session
        .ensure_print_layout_arc()
        .expect("unified print layout");
    assert!(!layout.pages.is_empty());

    let pdf_path = dir.join("book.pdf");
    session
        .export_to_path_with_format(&pdf_path, rocx_io::FormatId::Pdf)
        .expect("export pdf");
    let pdf_bytes = std::fs::read(&pdf_path).expect("read pdf");
    assert!(pdf_bytes.starts_with(b"%PDF-"));

    // Edit inside Chapter 1's second block ("First chapter body.").
    let ch1_body_id = session.master_expansion_state().entries[0].owned_block_ids[1];
    move_caret_to_para(&mut session, ch1_body_id, 0);
    exec(
        &mut session,
        "edit.insertText",
        json!({ "text": "EDITED " }),
    )
    .unwrap();

    let listed_dirty = exec(&mut session, "master.listSubDocuments", json!({})).unwrap();
    assert_eq!(listed_dirty.data["subDocuments"][0]["dirty"], json!(true));
    assert_eq!(listed_dirty.data["subDocuments"][1]["dirty"], json!(false));

    // Save keeps expanded in-memory view, writes collapsed <w:subDoc> master & updated ch1 on disk.
    exec(&mut session, "file.save", json!({})).unwrap();
    assert!(session.is_master_expanded());
    assert!(!session.master_expansion_state().entries[0].dirty);

    let disk_master_bytes = std::fs::read(&master_path).unwrap();
    let (disk_master_pkg, _) =
        OoxmlPackage::from_bytes(&disk_master_bytes, &ResourceLimits::default()).unwrap();
    let disk_links = rocx_store::list_master_subdocs(&disk_master_pkg);
    assert_eq!(disk_links.len(), 2);
    assert_eq!(disk_links[0].target_path, "ch1.docx");
    assert_eq!(disk_links[1].target_path, "ch2.docx");

    let ch1_disk_text = read_docx_all_text(&ch1_path);
    assert!(
        ch1_disk_text.contains("EDITED First chapter body."),
        "expected saved ch1 text, got `{ch1_disk_text}`"
    );
}

#[test]
fn master_doc_collapse_save_discard_and_dirty_error() {
    let guard = MasterTestDirGuard::new("collapse_dirty");
    let dir = guard.path();
    let ch1_path = dir.join("ch1.docx");
    write_headed_chapter_docx(&ch1_path, "Ch1 Title", &["Original body"]);

    let mut session = new_confined_master_session(dir);
    let master_path = dir.join("master.docx");
    exec(
        &mut session,
        "file.saveAs",
        json!({ "path": master_path.to_string_lossy() }),
    )
    .unwrap();
    exec(
        &mut session,
        "master.insertSubDocument",
        json!({ "targetPath": "ch1.docx" }),
    )
    .unwrap();
    exec(&mut session, "master.expandSubDocuments", json!({})).unwrap();

    let ch1_body_id = session.master_expansion_state().entries[0].owned_block_ids[1];
    move_caret_to_para(&mut session, ch1_body_id, 0);
    exec(
        &mut session,
        "edit.insertText",
        json!({ "text": "DISCARD_ME " }),
    )
    .unwrap();

    let err = exec(
        &mut session,
        "master.collapseSubDocuments",
        json!({ "saveChanges": false, "discardChanges": false }),
    )
    .expect_err("dirty subdoc without save or discard must fail");
    assert_eq!(err.control_error_code(), ControlErrorCode::Rejected);
    assert!(session.is_master_expanded());

    let discarded = exec(
        &mut session,
        "master.collapseSubDocuments",
        json!({ "saveChanges": false, "discardChanges": true }),
    )
    .unwrap();
    assert_eq!(discarded.data["expanded"], json!(false));
    assert_eq!(discarded.data["savedCount"], json!(0));
    assert!(!session.is_master_expanded());
    assert!(!read_docx_all_text(&ch1_path).contains("DISCARD_ME"));

    // Re-expand, edit, and collapse with default saveChanges=true.
    exec(&mut session, "master.expandSubDocuments", json!({})).unwrap();
    let ch1_body_id2 = session.master_expansion_state().entries[0].owned_block_ids[1];
    move_caret_to_para(&mut session, ch1_body_id2, 0);
    exec(
        &mut session,
        "edit.insertText",
        json!({ "text": "PERSIST_ME " }),
    )
    .unwrap();

    let saved = exec(&mut session, "master.collapseSubDocuments", json!({})).unwrap();
    assert_eq!(saved.data["expanded"], json!(false));
    assert_eq!(saved.data["savedCount"], json!(1));
    assert!(read_docx_all_text(&ch1_path).contains("PERSIST_ME Original body"));
}

#[test]
fn master_doc_locks_os_readonly_and_cross_boundary_guards() {
    let guard = MasterTestDirGuard::new("locks_guards");
    let dir = guard.path();
    let ch1_path = dir.join("ch1.docx");
    let ch2_path = dir.join("ch2.docx");
    write_headed_chapter_docx(&ch1_path, "Ch1", &["Ch1 para 2"]);
    write_headed_chapter_docx(&ch2_path, "Ch2", &["Ch2 para 2"]);

    // Mark ch2.docx OS read-only before expanding.
    let _read_only = ReadOnlyFixture::new(&ch2_path);

    let mut session = new_confined_master_session(dir);
    let master_path = dir.join("master.docx");
    exec(
        &mut session,
        "file.saveAs",
        json!({ "path": master_path.to_string_lossy() }),
    )
    .unwrap();
    let ins1 = exec(
        &mut session,
        "master.insertSubDocument",
        json!({ "targetPath": "ch1.docx" }),
    )
    .unwrap();
    let ins2 = exec(
        &mut session,
        "master.insertSubDocument",
        json!({ "targetPath": "ch2.docx" }),
    )
    .unwrap();
    let r1 = ins1.data["relId"].as_str().unwrap().to_owned();
    let r2 = ins2.data["relId"].as_str().unwrap().to_owned();

    exec(&mut session, "master.expandSubDocuments", json!({})).unwrap();
    assert!(!session.subdoc_lock_state(&r1));
    assert!(session.subdoc_lock_state(&r2));
    assert!(session.master_expansion_state().entries[1].os_read_only);
    assert!(
        session
            .print_layout_options()
            .locked_subdoc_rel_ids
            .contains(&r2)
    );
    assert!(
        !session
            .print_layout_options()
            .locked_subdoc_rel_ids
            .contains(&r1)
    );

    // Caret inside locked Ch2 blocks editing, formatting, delete, and check_selection_editable.
    let ch2_p0 = session.master_expansion_state().entries[1].owned_block_ids[0];
    let ch2_p1 = session.master_expansion_state().entries[1].owned_block_ids[1];
    move_caret_to_para(&mut session, ch2_p0, 0);
    assert_eq!(
        crate::commands::check_selection_editable(&session),
        Some("disabledReason.viewing")
    );
    assert_eq!(
        exec(&mut session, "edit.insertText", json!({ "text": "x" }))
            .unwrap_err()
            .control_error_code(),
        ControlErrorCode::Rejected
    );
    assert_eq!(
        exec(&mut session, "text.bold", json!({}))
            .unwrap_err()
            .control_error_code(),
        ControlErrorCode::Rejected
    );
    assert_eq!(
        exec(&mut session, "edit.deleteBackward", json!({}))
            .unwrap_err()
            .control_error_code(),
        ControlErrorCode::Rejected
    );

    // Locking Ch1 via master.setSubDocumentLock blocks edits in Ch1 too.
    exec(
        &mut session,
        "master.setSubDocumentLock",
        json!({ "relId": r1, "locked": true }),
    )
    .unwrap();
    let ch1_p0 = session.master_expansion_state().entries[0].owned_block_ids[0];
    let ch1_p1 = session.master_expansion_state().entries[0].owned_block_ids[1];
    move_caret_to_para(&mut session, ch1_p0, 0);
    assert_eq!(
        exec(
            &mut session,
            "edit.insertText",
            json!({ "text": "blocked" })
        )
        .unwrap_err()
        .control_error_code(),
        ControlErrorCode::Rejected
    );

    // Unlock Ch1 and Ch2 (with syncFileReadOnly=true).
    exec(
        &mut session,
        "master.setSubDocumentLock",
        json!({ "relId": r1, "locked": false }),
    )
    .unwrap();
    let unlock2 = exec(
        &mut session,
        "master.setSubDocumentLock",
        json!({ "relId": r2, "locked": false, "syncFileReadOnly": true }),
    )
    .unwrap();
    assert_eq!(unlock2.data["osReadOnly"], json!(false));
    assert!(
        !std::fs::metadata(&ch2_path)
            .unwrap()
            .permissions()
            .readonly()
    );

    // Cross-boundary selection delete must reject cleanly.
    let part_id = session.package().main_part_id().clone();
    session
        .set_selection(
            DocumentSelection::new(
                StoryScope::Body,
                CaretPosition {
                    part_id: part_id.clone(),
                    paragraph_id: ch1_p1,
                    utf16_offset: 0,
                },
                CaretPosition {
                    part_id,
                    paragraph_id: ch2_p0,
                    utf16_offset: 1,
                },
            )
            .unwrap(),
        )
        .unwrap();
    assert_eq!(
        exec(&mut session, "edit.deleteBackward", json!({}))
            .unwrap_err()
            .control_error_code(),
        ControlErrorCode::Rejected
    );

    // Deleting all blocks of Ch1 or joining across boundary must reject cleanly.
    let del_all_err = session.transact_story(
        StoryScope::Body,
        vec![
            rocx_store::TreeDocOp::DeleteBlock { block_id: ch1_p0 },
            rocx_store::TreeDocOp::DeleteBlock { block_id: ch1_p1 },
        ],
        rocx_store::TransactionOptions::interactive(),
    );
    assert!(del_all_err.is_err());

    let join_err = session.transact_story(
        StoryScope::Body,
        vec![rocx_store::TreeDocOp::JoinParagraphs {
            first_id: ch1_p1,
            second_id: ch2_p0,
        }],
        rocx_store::TransactionOptions::interactive(),
    );
    assert!(join_err.is_err());

    // Unlocked Ch2 is now editable!
    move_caret_to_para(&mut session, ch2_p1, 0);
    exec(
        &mut session,
        "edit.insertText",
        json!({ "text": "Unlocked " }),
    )
    .unwrap();
    assert!(session.master_expansion_state().entries[1].dirty);
}

#[test]
fn master_doc_undo_redo_across_expand_edit_collapse() {
    let guard = MasterTestDirGuard::new("undo_redo");
    let dir = guard.path();
    let ch1_path = dir.join("ch1.docx");
    write_headed_chapter_docx(&ch1_path, "Undo Chapter", &["Initial line"]);

    let mut session = new_confined_master_session(dir);
    let master_path = dir.join("master.docx");
    exec(
        &mut session,
        "file.saveAs",
        json!({ "path": master_path.to_string_lossy() }),
    )
    .unwrap();
    exec(
        &mut session,
        "master.insertSubDocument",
        json!({ "targetPath": "ch1.docx" }),
    )
    .unwrap();

    assert!(!session.is_master_expanded());
    exec(&mut session, "master.expandSubDocuments", json!({})).unwrap();
    assert!(session.is_master_expanded());

    let ch1_body = session.master_expansion_state().entries[0].owned_block_ids[1];
    move_caret_to_para(&mut session, ch1_body, 0);
    exec(
        &mut session,
        "edit.insertText",
        json!({ "text": "Updated " }),
    )
    .unwrap();
    assert!(session.master_expansion_state().entries[0].dirty);

    exec(
        &mut session,
        "master.collapseSubDocuments",
        json!({ "saveChanges": false, "discardChanges": true }),
    )
    .unwrap();
    assert!(!session.is_master_expanded());

    // Undo collapse -> expanded + dirty.
    assert!(session.undo().is_some());
    assert!(session.is_master_expanded());
    assert!(session.master_expansion_state().entries[0].dirty);

    // Undo edit -> expanded + clean.
    assert!(session.undo().is_some());
    assert!(session.is_master_expanded());
    assert!(!session.master_expansion_state().entries[0].dirty);

    // Undo expand -> collapsed + link intact.
    assert!(session.undo().is_some());
    assert!(!session.is_master_expanded());
    assert_eq!(rocx_store::list_master_subdocs(session.package()).len(), 1);

    // Redo expand -> edit -> collapse.
    assert!(session.redo().is_some());
    assert!(session.is_master_expanded());
    assert!(!session.master_expansion_state().entries[0].dirty);

    assert!(session.redo().is_some());
    assert!(session.is_master_expanded());
    assert!(session.master_expansion_state().entries[0].dirty);

    assert!(session.redo().is_some());
    assert!(!session.is_master_expanded());
    assert_eq!(rocx_store::list_master_subdocs(session.package()).len(), 1);
}
