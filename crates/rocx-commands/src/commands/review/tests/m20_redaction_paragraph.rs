use super::*;

#[test]
fn m20_redaction_paragraph_range_remaps_across_markup_mode_and_filter_changes() {
    let dir = M20TempDir::new("remap_markup");
    let write_dir = dir.path().join("write");
    std::fs::create_dir_all(&write_dir).expect("create write_dir");

    let pkg = build_pkg(
        r#"<w:p><w:r><w:t xml:space="preserve">Prefix </w:t></w:r><w:del w:id="1" w:author="Bob" w:date="2026-01-01T00:00:00Z"><w:r><w:delText xml:space="preserve">REMOVED_TEXT </w:delText></w:r></w:del><w:r><w:t xml:space="preserve">SSN 123-45-6789 end</w:t></w:r></w:p><w:p><w:del w:id="2" w:author="Bob" w:date="2026-01-01T00:00:00Z"><w:r><w:delText xml:space="preserve">OLD </w:delText></w:r></w:del><w:r><w:t>TAIL_SECRET</w:t></w:r></w:p><w:p><w:ins w:id="3" w:author="Alice" w:date="2026-01-01T00:00:00Z"><w:r><w:t xml:space="preserve">ADDED_ONLY </w:t></w:r></w:ins><w:r><w:t>KeepLive</w:t></w:r></w:p>"#,
        "",
    );
    let mut session = EditorSession::from_package(
        pkg,
        None,
        SessionConfig {
            sandbox: crate::PathSandbox::confined(Vec::new(), vec![write_dir.clone()]),
            ..SessionConfig::default()
        },
    )
    .expect("session");
    let paras = session.store().body().index().paragraphs().to_vec();
    assert_eq!(paras.len(), 3);

    exec(
        &mut session,
        "review.setMarkupMode",
        json!({ "mode": "allMarkup" }),
    )
    .expect("set allMarkup");
    exec(
        &mut session,
        "redact.findAndMark",
        json!({ "query": "123-45-6789", "matchCase": true }),
    )
    .expect("mark 123-45-6789");
    exec(
        &mut session,
        "redact.findAndMark",
        json!({ "query": "REMOVED_TEXT", "matchCase": true }),
    )
    .expect("mark deleted span");
    exec(
        &mut session,
        "redact.findAndMark",
        json!({ "query": "TAIL_SECRET", "matchCase": true }),
    )
    .expect("mark tail after del");

    assert_eq!(session.redaction_marks().len(), 3);
    assert_eq!(
        session.redaction_marks()[0].target,
        rocx_contracts::RedactionTarget::ParagraphRange {
            part_id: session.package().main_part_id().clone(),
            paragraph_id: paras[0],
            utf16_start: 24,
            utf16_end: 35,
        }
    );

    exec(
        &mut session,
        "review.setMarkupMode",
        json!({ "mode": "noMarkup" }),
    )
    .expect("switch to noMarkup");

    assert_eq!(
        session.redaction_marks().len(),
        2,
        "deleted-only span must drop when switching to noMarkup"
    );
    assert_eq!(
        session.redaction_marks()[0].target,
        rocx_contracts::RedactionTarget::ParagraphRange {
            part_id: session.package().main_part_id().clone(),
            paragraph_id: paras[0],
            utf16_start: 11,
            utf16_end: 22,
        }
    );
    assert_eq!(
        session.redaction_marks()[1].target,
        rocx_contracts::RedactionTarget::ParagraphRange {
            part_id: session.package().main_part_id().clone(),
            paragraph_id: paras[1],
            utf16_start: 0,
            utf16_end: 11,
        }
    );

    let pdf_path = write_dir.join("nomarkup_redacted.pdf");
    exec(
        &mut session,
        "redact.exportFlattenedPdf",
        json!({ "outputPath": pdf_path.to_string_lossy(), "dpi": 100 }),
    )
    .expect("export flattened PDF in noMarkup");
    let pdf_bytes = std::fs::read(&pdf_path).expect("read pdf");
    assert!(pdf_bytes.starts_with(b"%PDF-1."));
    assert!(!contains_subslice(&pdf_bytes, b"123-45-6789"));
    assert!(!contains_subslice(&pdf_bytes, b"TAIL_SECRET"));
    let imported = rocx_io::DocumentImporter::import(
        &rocx_io::PdfImporter,
        &pdf_bytes,
        &rocx_io::ImportOptions::default(),
    )
    .expect("PdfImporter parses flattened PDF");
    assert_eq!(collect_text_chars(&imported.package.main_part().root), 0);

    let boundary_mark_id = session.redaction_marks()[1].id;
    exec(
        &mut session,
        "redact.removeMark",
        json!({ "id": boundary_mark_id }),
    )
    .expect("remove mark sitting directly on <w:del> boundary before untracked store edit");

    let applied = exec(&mut session, "redact.applyToDocument", json!({}))
        .expect("apply remapped redaction in noMarkup");
    assert_eq!(applied.data["appliedCount"], json!(1));
    let p0 = find_element_in_part(session.package().main_part(), paras[0]).expect("p0");
    assert_eq!(
        project_final_paragraph_text(p0),
        "Prefix SSN [REDACTED] end"
    );

    assert!(session.undo().is_some(), "undo redaction");
    exec(&mut session, "redact.clearMarks", json!({})).expect("clear marks");

    exec(
        &mut session,
        "review.setMarkupMode",
        json!({ "mode": "allMarkup" }),
    )
    .expect("back to allMarkup");
    exec(
        &mut session,
        "redact.findAndMark",
        json!({ "query": "123-45-6789", "matchCase": true }),
    )
    .expect("mark 123-45-6789 again");
    exec(
        &mut session,
        "redact.findAndMark",
        json!({ "query": "TAIL_SECRET", "matchCase": true }),
    )
    .expect("mark TAIL_SECRET again");

    exec(
        &mut session,
        "review.setMarkupFilter",
        json!({ "hiddenAuthors": ["Bob"] }),
    )
    .expect("hide Bob");
    assert_eq!(
        session.redaction_marks()[0].target,
        rocx_contracts::RedactionTarget::ParagraphRange {
            part_id: session.package().main_part_id().clone(),
            paragraph_id: paras[0],
            utf16_start: 11,
            utf16_end: 22,
        }
    );
    assert_eq!(
        session.redaction_marks()[1].target,
        rocx_contracts::RedactionTarget::ParagraphRange {
            part_id: session.package().main_part_id().clone(),
            paragraph_id: paras[1],
            utf16_start: 0,
            utf16_end: 11,
        }
    );

    exec(
        &mut session,
        "review.setMarkupFilter",
        json!({ "hiddenAuthors": [] }),
    )
    .expect("restore Bob");
    assert_eq!(
        session.redaction_marks()[0].target,
        rocx_contracts::RedactionTarget::ParagraphRange {
            part_id: session.package().main_part_id().clone(),
            paragraph_id: paras[0],
            utf16_start: 24,
            utf16_end: 35,
        }
    );
    assert_eq!(
        session.redaction_marks()[1].target,
        rocx_contracts::RedactionTarget::ParagraphRange {
            part_id: session.package().main_part_id().clone(),
            paragraph_id: paras[1],
            utf16_start: 4,
            utf16_end: 15,
        }
    );

    exec(&mut session, "redact.clearMarks", json!({})).expect("clear marks");
    exec(
        &mut session,
        "redact.findAndMark",
        json!({ "query": "ADDED_ONLY", "matchCase": true }),
    )
    .expect("mark ins-only span");
    exec(
        &mut session,
        "redact.findAndMark",
        json!({ "query": "KeepLive", "matchCase": true }),
    )
    .expect("mark live span after ins");
    exec(
        &mut session,
        "review.setMarkupMode",
        json!({ "mode": "original" }),
    )
    .expect("switch to original");
    assert_eq!(
        session.redaction_marks().len(),
        1,
        "insertion-only span must drop in Original mode"
    );
    assert_eq!(
        session.redaction_marks()[0].target,
        rocx_contracts::RedactionTarget::ParagraphRange {
            part_id: session.package().main_part_id().clone(),
            paragraph_id: paras[2],
            utf16_start: 0,
            utf16_end: 8,
        }
    );
}

#[test]
fn m20_redact_apply_to_document_removes_selected_drawing_and_supports_undo_redo() {
    const TINY_PNG: &[u8] = &[
        0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44,
        0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1F,
        0x15, 0xC4, 0x89, 0x00, 0x00, 0x00, 0x0A, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9C, 0x63, 0x00,
        0x01, 0x00, 0x00, 0x05, 0x00, 0x01, 0x0D, 0x0A, 0x2D, 0xB4, 0x00, 0x00, 0x00, 0x00, 0x49,
        0x45, 0x4E, 0x44, 0xAE, 0x42, 0x60, 0x82,
    ];

    let mut session = EditorSession::new_blank(SessionConfig::default()).expect("blank");
    let p0 = session.store().body().index().paragraphs()[0];
    let part_id = session.package().main_part_id().clone();

    let change = session
        .transact_story(
            rocx_store::StoryScope::Body,
            [rocx_store::TreeDocOp::InsertDrawing {
                paragraph_id: p0,
                offset: 0,
                width_emu: 914_400,
                height_emu: 914_400,
                content_type: "image/png".to_owned(),
                bytes: TINY_PNG.to_vec(),
                name: "ConfidentialPic".to_owned(),
                alt_text: None,
                anchor: None,
            }],
            rocx_store::TransactionOptions::interactive(),
        )
        .expect("insert drawing");
    let drawing_id = *change
        .created_nodes
        .iter()
        .find(|&&id| {
            find_element_in_part(session.package().main_part(), id)
                .is_some_and(|e| e.kind == rocx_store::NodeKind::Drawing)
        })
        .expect("created drawing");
    assert_eq!(session.store().body().index().drawings(), &[drawing_id]);

    let mut sel = DocumentSelection::collapsed(
        rocx_store::StoryScope::Body,
        CaretPosition {
            part_id: part_id.clone(),
            paragraph_id: p0,
            utf16_offset: 0,
        },
    );
    sel.set_selected_drawing(Some(drawing_id));
    session.set_selection(sel).expect("select drawing");

    let marked = exec(
        &mut session,
        "redact.addSelection",
        json!({ "style": "black", "label": "SecretPic" }),
    )
    .expect("redact.addSelection drawing");
    assert!(marked.changed);
    assert_eq!(session.redaction_marks().len(), 1);
    assert_eq!(
        session.redaction_marks()[0].target,
        rocx_contracts::RedactionTarget::BlockNode {
            part_id: part_id.clone(),
            node_id: drawing_id,
        }
    );

    let applied =
        exec(&mut session, "redact.applyToDocument", json!({})).expect("redact.applyToDocument");
    assert!(applied.changed, "drawing redaction must modify document");
    assert_eq!(applied.data["appliedCount"], json!(1));
    assert_eq!(applied.data["skippedNodes"], json!(0));
    assert!(
        find_element_in_part(session.package().main_part(), drawing_id).is_none(),
        "drawing node must be removed from main part"
    );
    assert!(
        session.store().body().index().drawings().is_empty(),
        "drawing index must be updated"
    );
    assert!(
        session.selection().selected_drawing().is_none(),
        "selected_drawing must clear after removal"
    );
    rocx_store::validate_package_invariants(session.package())
        .expect("package invariants remain valid after drawing redaction");

    assert_eq!(session.redaction_eligibility().unwrap(), (false, 0, 1));

    // Applying again with the stale drawing mark reports it instead of silently succeeding.
    let second = exec(&mut session, "redact.applyToDocument", json!({}))
        .expect("re-apply with stale drawing mark");
    assert!(!second.changed);
    assert_eq!(second.data["appliedCount"], json!(0));
    assert_eq!(second.data["skippedNodes"], json!(1));
    assert_eq!(second.data["unremovableNodes"], json!([drawing_id.0]));

    assert!(session.undo().is_some(), "undo must restore drawing");
    assert!(
        find_element_in_part(session.package().main_part(), drawing_id).is_some(),
        "drawing must be restored on undo"
    );
    rocx_store::validate_package_invariants(session.package())
        .expect("package invariants valid after undo");

    assert!(session.redo().is_some(), "redo must remove drawing again");
    assert!(
        find_element_in_part(session.package().main_part(), drawing_id).is_none(),
        "drawing must be removed again on redo"
    );
    rocx_store::validate_package_invariants(session.package())
        .expect("package invariants valid after redo");
}

#[test]
fn m20_redaction_preserves_deleted_and_inserted_marks_across_view_transitions_and_pdf_export() {
    let dir = M20TempDir::new("preserve_marks");
    let write_dir = dir.path().join("write");
    std::fs::create_dir_all(&write_dir).expect("create write_dir");

    let pkg = build_pkg(
        r#"<w:p><w:r><w:t xml:space="preserve">Prefix </w:t></w:r><w:del w:id="1" w:author="Bob" w:date="2026-01-01T00:00:00Z"><w:r><w:delText xml:space="preserve">DELETED_SECRET </w:delText></w:r></w:del><w:ins w:id="2" w:author="Alice" w:date="2026-01-01T00:00:00Z"><w:r><w:t xml:space="preserve">INSERTED_SECRET </w:t></w:r></w:ins><w:r><w:t>Live</w:t></w:r></w:p>"#,
        "",
    );
    let mut session = EditorSession::from_package(
        pkg,
        None,
        SessionConfig {
            sandbox: crate::PathSandbox::confined(Vec::new(), vec![write_dir.clone()]),
            ..SessionConfig::default()
        },
    )
    .expect("session");

    exec(
        &mut session,
        "review.setMarkupMode",
        json!({ "mode": "allMarkup" }),
    )
    .expect("set allMarkup");
    exec(
        &mut session,
        "redact.findAndMark",
        json!({ "query": "DELETED_SECRET", "matchCase": true }),
    )
    .expect("mark deleted secret");
    exec(
        &mut session,
        "redact.findAndMark",
        json!({ "query": "INSERTED_SECRET", "matchCase": true }),
    )
    .expect("mark inserted secret");

    assert_eq!(session.redaction_marks().len(), 2);
    let del_mark = session.redaction_marks()[0].clone();
    let ins_mark = session.redaction_marks()[1].clone();

    exec(
        &mut session,
        "review.setMarkupMode",
        json!({ "mode": "noMarkup" }),
    )
    .expect("switch to noMarkup");
    assert_eq!(session.redaction_marks().len(), 1);

    exec(
        &mut session,
        "review.setMarkupMode",
        json!({ "mode": "original" }),
    )
    .expect("switch to original");
    assert!(session.redaction_marks().is_empty());

    exec(
        &mut session,
        "review.setMarkupMode",
        json!({ "mode": "allMarkup" }),
    )
    .expect("switch back to allMarkup");
    assert_eq!(session.redaction_marks().len(), 2);
    assert_eq!(session.redaction_marks()[0], del_mark);
    assert_eq!(session.redaction_marks()[1], ins_mark);

    exec(
        &mut session,
        "review.setMarkupFilter",
        json!({ "hiddenAuthors": ["Bob"] }),
    )
    .expect("hide Bob");
    assert_eq!(session.redaction_marks().len(), 1);
    exec(
        &mut session,
        "review.setMarkupFilter",
        json!({ "hiddenAuthors": [] }),
    )
    .expect("restore Bob");
    assert_eq!(session.redaction_marks().len(), 2);
    assert_eq!(session.redaction_marks()[0], del_mark);
    assert_eq!(session.redaction_marks()[1], ins_mark);

    let pdf_path = write_dir.join("restored_allmarkup_redacted.pdf");
    exec(
        &mut session,
        "redact.exportFlattenedPdf",
        json!({ "outputPath": pdf_path.to_string_lossy(), "dpi": 100 }),
    )
    .expect("export flattened pdf");
    let pdf_bytes = std::fs::read(&pdf_path).expect("read pdf");
    assert!(pdf_bytes.starts_with(b"%PDF-1."));
    assert!(!contains_subslice(&pdf_bytes, b"DELETED_SECRET"));
    assert!(!contains_subslice(&pdf_bytes, b"INSERTED_SECRET"));
    let imported = rocx_io::DocumentImporter::import(
        &rocx_io::PdfImporter,
        &pdf_bytes,
        &rocx_io::ImportOptions::default(),
    )
    .expect("parse flattened pdf");
    assert_eq!(collect_text_chars(&imported.package.main_part().root), 0);

    // Removing a suspended mark by ID or clearing all marks keeps hidden marks from resurrecting.
    exec(
        &mut session,
        "review.setMarkupMode",
        json!({ "mode": "noMarkup" }),
    )
    .expect("switch to noMarkup");
    let rm = exec(
        &mut session,
        "redact.removeMark",
        json!({ "id": del_mark.id }),
    )
    .expect("remove suspended mark by id");
    assert_eq!(rm.data["removed"], json!(true));
    exec(
        &mut session,
        "review.setMarkupMode",
        json!({ "mode": "allMarkup" }),
    )
    .expect("back to allMarkup after removeMark");
    assert_eq!(session.redaction_marks(), &[ins_mark]);
}

#[test]
fn comment_create_switches_no_markup_to_simple_markup_preserving_explicit_modes() {
    let pkg = build_pkg(r#"<w:p><w:r><w:t>Hello</w:t></w:r></w:p>"#, "");
    let mut session =
        EditorSession::from_package(pkg, None, SessionConfig::default()).expect("session");
    assert_eq!(session.markup_mode(), MarkupViewMode::NoMarkup);

    exec(
        &mut session,
        "comment.create",
        json!({ "text": "Show comments" }),
    )
    .expect("create comment in NoMarkup");
    assert_eq!(session.markup_mode(), MarkupViewMode::SimpleMarkup);

    for explicit in [MarkupViewMode::AllMarkup, MarkupViewMode::Original] {
        session.set_markup_mode(explicit);
        exec(
            &mut session,
            "comment.create",
            json!({ "text": "Explicit mode" }),
        )
        .expect("create comment in explicit mode");
        assert_eq!(session.markup_mode(), explicit);
    }
}
