use super::*;

#[test]
fn master_inserts_between_owned_blocks_respect_locks_and_boundaries() {
    let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    for _ in 0..2 {
        session
            .execute_command(crate::CommandRequest::new(
                rocx_contracts::CommandId::new("edit.splitParagraph").unwrap(),
                serde_json::json!({}),
            ))
            .unwrap();
    }
    let pkg = session.package();
    let blocks = super::super::capture_body_top_blocks(pkg);
    let before = [blocks[0].clone(), blocks[2].clone()];
    let first = blocks[0].0;
    let inserted = blocks[1].0;
    let last = blocks[2].0;
    let mut master = super::super::MasterExpansionState {
        expanded: true,
        entries: vec![super::super::ExpandedSubdocState {
            rel_id: "rId1".into(),
            target_path: "chapter.docx".into(),
            resolved_path: PathBuf::from("chapter.docx"),
            locked: true,
            os_read_only: false,
            dirty: false,
            original_package: pkg.clone(),
            owned_block_ids: vec![first, last],
            leading_break_id: None,
            trailing_break_id: None,
        }],
        ..Default::default()
    };
    assert!(
        super::super::reconcile_master_expansion_after_body_edit(
            &mut master,
            &before,
            pkg,
            None,
            true
        )
        .is_err()
    );
    assert!(!master.entries[0].dirty);
    master.entries[0].locked = false;
    super::super::reconcile_master_expansion_after_body_edit(&mut master, &before, pkg, None, true)
        .unwrap();
    assert_eq!(master.entries[0].owned_block_ids, [first, inserted, last]);
    assert!(master.entries[0].dirty);

    master.entries[0].owned_block_ids = vec![first];
    master.entries[0].trailing_break_id = Some(last);
    super::super::reconcile_master_expansion_after_body_edit(&mut master, &before, pkg, None, true)
        .unwrap();
    assert_eq!(master.entries[0].owned_block_ids, [first, inserted]);

    assert!(super::super::validate_expanded_block_owners(&[vec![]], &[]).is_err());
    assert!(
        super::super::validate_expanded_block_owners(
            &[vec![first, last]],
            &[Some(0), None, Some(0)]
        )
        .is_err()
    );
}

#[test]
fn session_syncs_incremental_layout_hit_tests_and_tracks_lossy_save_as() {
    assert_blank_session_layout_and_hit_test();
    assert_import_save_as_rules();
}

#[test]
fn session_line_navigation_and_ime_selection_replacement_work_accurately() {
    let mut session = EditorSession::from_package(
        OoxmlPackage::new_blank(),
        Some(PathBuf::from("lines.docx")),
        SessionConfig::default(),
    )
    .unwrap();
    let p0 = session.store().body().index().paragraphs()[0];
    let part_id = session.store().package().main_part_id().clone();
    session
        .transact_story(
            StoryScope::Body,
            [
                TreeDocOp::InsertText {
                    paragraph_id: p0,
                    offset: 0,
                    text: "First line".to_owned(),
                },
                TreeDocOp::SplitParagraph {
                    paragraph_id: p0,
                    offset: 10,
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
            [TreeDocOp::InsertText {
                paragraph_id: p1,
                offset: 0,
                text: "Second line".to_owned(),
            }],
            TransactionOptions::interactive(),
        )
        .unwrap();

    session
        .set_selection(DocumentSelection::collapsed(
            StoryScope::Body,
            CaretPosition {
                part_id: part_id.clone(),
                paragraph_id: p0,
                utf16_offset: 3,
            },
        ))
        .unwrap();
    session
        .move_caret(
            crate::selection::CaretMoveUnit::Line,
            crate::selection::CaretDirection::Down,
            false,
        )
        .unwrap();
    assert_eq!(session.selection().focus().paragraph_id, p1);
    session
        .move_caret(
            crate::selection::CaretMoveUnit::Line,
            crate::selection::CaretDirection::Up,
            false,
        )
        .unwrap();
    assert_eq!(session.selection().focus().paragraph_id, p0);

    // Non-collapsed IME start + cancel restores original text & selection.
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
    session.begin_ime_composition().unwrap();
    session.update_ime_composition("Draft", 5).unwrap();
    session.cancel_ime_composition().unwrap();
    assert_eq!(session.snapshot().word_count, 4);
    assert_eq!(session.selection().ordered_range().end.utf16_offset, 5);
}

#[test]
fn session_ime_lifecycle_commits_and_rolls_back_and_excludes_vanish_from_counts() {
    let mut session = EditorSession::from_package(
        OoxmlPackage::new_blank(),
        Some(PathBuf::from("clean.docx")),
        SessionConfig::default(),
    )
    .unwrap();
    let p0 = session.store().body().index().paragraphs()[0];
    let part_id = session.store().package().main_part_id().clone();

    session.begin_ime_composition().unwrap();
    session.update_ime_composition("ni", 2).unwrap();
    session.update_ime_composition("你好", 2).unwrap();
    session.commit_ime_composition(None).unwrap();
    assert!(!session.ime().is_active());
    assert!(session.snapshot().dirty);
    assert_eq!(session.snapshot().char_count, 2);

    // Cancelled IME composition rolls back to pre-composition text.
    session.begin_ime_composition().unwrap();
    session.update_ime_composition("TMP", 3).unwrap();
    assert!(session.snapshot().is_composing);
    session.cancel_ime_composition().unwrap();
    assert!(!session.snapshot().is_composing);
    assert_eq!(session.snapshot().char_count, 2);

    // Vanished runs are excluded from snapshot word/char totals.
    let vanished_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body><w:p><w:r><w:t>Visible</w:t></w:r><w:r><w:rPr><w:vanish/></w:rPr><w:t>Secret</w:t></w:r></w:p></w:body></w:document>"#
    );
    let _ = (p0, part_id);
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
    let styles = format!(r#"<w:styles xmlns:w="{WML_NS}"/>"#);
    let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let bytes = rocx_store::write_zip_deterministic(&[
        ("[Content_Types].xml".to_owned(), ct.as_bytes()),
        ("_rels/.rels".to_owned(), root_rels.as_bytes()),
        (
            "word/_rels/document.xml.rels".to_owned(),
            doc_rels.as_bytes(),
        ),
        ("word/document.xml".to_owned(), vanished_xml.as_bytes()),
        ("word/styles.xml".to_owned(), styles.as_bytes()),
        ("word/settings.xml".to_owned(), settings.as_bytes()),
    ])
    .unwrap();
    let (vanish_pkg, _) = OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT).unwrap();
    let vanish_session =
        EditorSession::from_package(vanish_pkg, None, SessionConfig::default()).unwrap();
    let vsnap = vanish_session.snapshot();
    assert_eq!(vsnap.word_count, 1);
    assert_eq!(vsnap.char_count, 7);
}

#[test]
fn session_cross_story_undo_redo_without_selection_mark_preserves_story_part_parity() {
    let mut session = EditorSession::from_package(
        OoxmlPackage::new_blank(),
        Some(PathBuf::from("cross.docx")),
        SessionConfig::default(),
    )
    .unwrap();
    let body_p = session.store().body().index().paragraphs()[0];
    let body_part = session.package().main_part_id().clone();
    session
        .transact_story(
            StoryScope::Body,
            [TreeDocOp::InsertText {
                paragraph_id: body_p,
                offset: 0,
                text: "Body text".to_owned(),
            }],
            TransactionOptions::interactive(),
        )
        .unwrap();

    let hdr_mc = session
        .apply_lifecycle_op(
            &LifecycleOp::CreateHeaderFooter {
                section_index: 0,
                kind: HeaderFooterKind::Header,
                hf_type: HeaderFooterType::Default,
            },
            TransactionOptions::interactive(),
        )
        .unwrap();
    let hdr_scope = hdr_mc.story.expect("header story");
    let hdr_p = session
        .store_mut()
        .story_store(hdr_scope.clone())
        .unwrap()
        .index()
        .paragraphs()[0];
    session
        .transact_story(
            hdr_scope.clone(),
            [TreeDocOp::InsertText {
                paragraph_id: hdr_p,
                offset: 0,
                text: "Header".to_owned(),
            }],
            TransactionOptions::interactive(),
        )
        .unwrap();

    // Caret stays in Body while undoing a HeaderFooter tx that has selection: None.
    let undone = session.undo().expect("undo header edit");
    assert_eq!(undone.selection, None);
    assert_eq!(session.selection().story(), &StoryScope::Body);
    assert_eq!(session.selection().part_id(), &body_part);
    session
        .move_caret(CaretMoveUnit::Char, CaretDirection::Right, false)
        .unwrap();
    session.begin_ime_composition().unwrap();
    session.commit_ime_composition(Some("!")).unwrap();
    assert_eq!(session.selection().story(), &StoryScope::Body);

    // Redoing or undoing while body was active remains consistent.
    assert!(session.undo().is_some());
    let redone = session.redo().unwrap();
    assert_eq!(redone.story, Some(StoryScope::Body));
    assert_eq!(session.selection().part_id(), &body_part);

    // Move caret into header; undoing a Body tx (selection: None) preserves HeaderFooter story,
    // and undoing CreateHeaderFooter itself falls back cleanly to Body.
    session.set_story_and_collapse(hdr_scope.clone()).unwrap();
    assert_eq!(session.selection().story(), &hdr_scope);
    session
        .transact_story(
            StoryScope::Body,
            [TreeDocOp::InsertText {
                paragraph_id: body_p,
                offset: 0,
                text: "X".to_owned(),
            }],
            TransactionOptions::interactive(),
        )
        .unwrap();
    let _ = session.undo().unwrap();
    assert_eq!(session.selection().story(), &hdr_scope);
    session
        .move_caret(CaretMoveUnit::Char, CaretDirection::Right, false)
        .unwrap();

    // Undo the prior Body IME commit -> still stays in header.
    let _ = session.undo().unwrap();
    assert_eq!(session.selection().story(), &hdr_scope);

    // Undo header creation while caret sits in header -> falls back to Body.
    let _ = session.undo().unwrap();
    assert_eq!(session.selection().story(), &StoryScope::Body);
    assert_eq!(session.selection().part_id(), &body_part);
}

#[test]
fn session_ime_syncs_across_non_ime_mutations_and_multi_para_selection() {
    assert_non_ime_mutation_clears_active_ime();
    assert_clean_non_collapsed_commit_and_cancel();
    assert_non_collapsed_commit_empty_sets_dirty_and_multi_para_replace();
}

#[test]
fn session_text_summary_treats_inline_drawing_textboxes_as_word_separators() {
    let body_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:wp="http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" xmlns:wps="http://schemas.microsoft.com/office/word/2010/wordprocessingShape"><w:body><w:p><w:r><w:t>Hello</w:t></w:r><w:r><w:drawing><wp:inline><wp:extent cx="1828800" cy="914400"/><wp:docPr id="1" name="Box"/><a:graphic><a:graphicData uri="http://schemas.microsoft.com/office/word/2010/wordprocessingShape"><wps:wsp><wps:cNvSpPr/><wps:spPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="1828800" cy="914400"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom></wps:spPr><wps:txbx><w:txbxContent><w:p><w:r><w:t>Box</w:t></w:r></w:p></w:txbxContent></wps:txbx><wps:bodyPr/></wps:wsp></a:graphicData></a:graphic></wp:inline></w:drawing></w:r><w:r><w:t>World</w:t></w:r><w:r><w:footnoteReference w:id="1"/></w:r></w:p></w:body></w:document>"#
    );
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
        ("word/document.xml".to_owned(), body_xml.as_bytes()),
        (
            "word/styles.xml".to_owned(),
            format!(r#"<w:styles xmlns:w="{WML_NS}"/>"#).as_bytes(),
        ),
        (
            "word/settings.xml".to_owned(),
            format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#).as_bytes(),
        ),
    ])
    .unwrap();
    let (pkg, _) = OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT).unwrap();
    let summary = compute_package_text_summary(&pkg);
    assert_eq!(summary.word_count, 2);
    assert_eq!(summary.char_count, 10);
}

#[test]
fn empty_undo_stack_clears_zero_edit_active_ime_composition() {
    let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    assert!(!session.store().can_undo());
    session.begin_ime_composition().unwrap();
    assert!(session.ime().is_active());
    assert!(session.undo().is_none());
    assert!(!session.ime().is_active());
    assert!(!session.snapshot().is_composing);
}

#[test]
fn empty_redo_stack_clears_zero_edit_active_ime_composition() {
    let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    assert!(!session.store().can_redo());
    session.begin_ime_composition().unwrap();
    assert!(session.ime().is_active());
    assert!(session.redo().is_none());
    assert!(!session.ime().is_active());
    assert!(!session.snapshot().is_composing);
}

#[test]
fn tracked_ime_supports_cjk_commit_cancel_undo_and_all_markup_offsets() {
    use rocx_contracts::{MarkupViewMode, ResourceLimits};
    use rocx_store::{ops::find_element_in_part, project_final_paragraph_text};

    let doc_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body><w:p><w:del w:id="1" w:author="Bob" w:date="2026-11-22T00:00:00Z"><w:r><w:delText xml:space="preserve">old </w:delText></w:r></w:del><w:r><w:t>Hello</w:t></w:r></w:p></w:body></w:document>"#
    );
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
    let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"><w:trackRevisions/></w:settings>"#);
    let styles = format!(r#"<w:styles xmlns:w="{WML_NS}"/>"#);
    let bytes = rocx_store::write_zip_deterministic(&[
        ("[Content_Types].xml".to_owned(), ct.as_bytes()),
        ("_rels/.rels".to_owned(), root_rels.as_bytes()),
        (
            "word/_rels/document.xml.rels".to_owned(),
            doc_rels.as_bytes(),
        ),
        ("word/document.xml".to_owned(), doc_xml.as_bytes()),
        ("word/styles.xml".to_owned(), styles.as_bytes()),
        ("word/settings.xml".to_owned(), settings.as_bytes()),
    ])
    .unwrap();
    let (pkg, _) = OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT).unwrap();
    let mut session = EditorSession::from_package(pkg, None, SessionConfig::default()).unwrap();
    let p0 = session.store().body().index().paragraphs()[0];
    let part_id = session.package().main_part_id().clone();

    session.set_markup_mode(MarkupViewMode::AllMarkup);
    session
        .set_selection(DocumentSelection::collapsed(
            StoryScope::Body,
            CaretPosition {
                part_id: part_id.clone(),
                paragraph_id: p0,
                utf16_offset: 9,
            },
        ))
        .unwrap();
    session.begin_ime_composition().unwrap();
    session.update_ime_composition("に", 1).unwrap();
    assert_eq!(session.ime().active().unwrap().start_utf16, 9);
    assert_eq!(session.ime().active().unwrap().preedit_utf16_len, 1);
    assert_eq!(
        session.project_paragraph_text(
            find_element_in_part(session.package().main_part(), p0).unwrap()
        ),
        "old Helloに"
    );
    session.cancel_ime_composition().unwrap();
    assert!(!session.snapshot().dirty);
    assert_eq!(
        session.project_paragraph_text(
            find_element_in_part(session.package().main_part(), p0).unwrap()
        ),
        "old Hello"
    );

    session.begin_ime_composition().unwrap();
    session.update_ime_composition("にほん", 3).unwrap();
    assert_eq!(session.ime().active().unwrap().start_utf16, 9);
    assert_eq!(session.ime().active().unwrap().preedit_utf16_len, 3);
    session.commit_ime_composition(Some("日本")).unwrap();
    assert!(!session.ime().is_active());
    assert_eq!(
        project_final_paragraph_text(
            find_element_in_part(session.package().main_part(), p0).unwrap()
        ),
        "Hello日本"
    );
    assert_eq!(
        session.project_paragraph_text(
            find_element_in_part(session.package().main_part(), p0).unwrap()
        ),
        "old Hello日本"
    );
    assert_eq!(session.selection().focus().utf16_offset, 11);

    // Single undo reverts tracked IME commit cleanly.
    assert!(session.undo().is_some());
    assert_eq!(
        project_final_paragraph_text(
            find_element_in_part(session.package().main_part(), p0).unwrap()
        ),
        "Hello"
    );
    assert_eq!(session.selection().focus().utf16_offset, 9);

    // Non-collapsed selection replacement via IME in AllMarkup tracks both <w:del> and <w:ins> atomically.
    session
        .set_selection(
            DocumentSelection::new(
                StoryScope::Body,
                CaretPosition {
                    part_id: part_id.clone(),
                    paragraph_id: p0,
                    utf16_offset: 4,
                },
                CaretPosition {
                    part_id,
                    paragraph_id: p0,
                    utf16_offset: 9,
                },
            )
            .unwrap(),
        )
        .unwrap();
    session.begin_ime_composition().unwrap();
    session.update_ime_composition("せかい", 3).unwrap();
    session.commit_ime_composition(Some("世界")).unwrap();
    assert_eq!(
        project_final_paragraph_text(
            find_element_in_part(session.package().main_part(), p0).unwrap()
        ),
        "世界"
    );
    assert!(session.undo().is_some());
    assert_eq!(
        project_final_paragraph_text(
            find_element_in_part(session.package().main_part(), p0).unwrap()
        ),
        "Hello"
    );
}

#[test]
fn odt_save_records_canonical_docx_bytes_in_version_store_never_odt_bytes() {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicU64, Ordering};

    use rocx_contracts::CommandId;
    use rocx_versioning::{VersionKind, VersionStore, VersionStoreConfig};

    static SEQ: AtomicU64 = AtomicU64::new(1);
    let root = std::env::temp_dir().join(format!(
        "rust_docx_session_odt_vstore_{}_{}",
        std::process::id(),
        SEQ.fetch_add(1, Ordering::Relaxed)
    ));
    let versions_root = root.join("versions");
    std::fs::create_dir_all(&root).unwrap();
    let vstore = Arc::new(
        VersionStore::new(VersionStoreConfig::with_versions_root(&versions_root)).unwrap(),
    );

    let mut session = EditorSession::new_blank(SessionConfig {
        version_store: Some(Arc::clone(&vstore)),
        ..SessionConfig::default()
    })
    .unwrap();
    let p0 = session.store().body().index().paragraphs()[0];
    session
        .transact_story(
            StoryScope::Body,
            [TreeDocOp::InsertText {
                paragraph_id: p0,
                offset: 0,
                text: "Clean ODT content".to_owned(),
            }],
            TransactionOptions::interactive(),
        )
        .unwrap();

    let clean_odt = root.join("clean.odt");
    let saved_clean = session.save_to_path(&clean_odt).unwrap();
    let disk_clean = std::fs::read(&saved_clean).unwrap();
    let disk_clean_zip =
        rocx_store::read_zip_bounded(&disk_clean, &ResourceLimits::DEFAULT).unwrap();
    assert!(disk_clean_zip.get("mimetype").is_some());
    assert!(disk_clean_zip.get("content.xml").is_some());
    assert!(disk_clean_zip.get("word/document.xml").is_none());

    let clean_key = session.version_doc_key().unwrap();
    let clean_versions = vstore.list_versions(&clean_key).unwrap();
    assert_eq!(clean_versions.len(), 1);
    assert_eq!(clean_versions[0].kind(), VersionKind::AutoSave);
    let clean_snap_bytes = vstore
        .load_version_bytes(&clean_key, clean_versions[0].version_id())
        .unwrap();
    assert!(clean_snap_bytes.starts_with(b"PK\x03\x04"));
    let clean_snap_zip =
        rocx_store::read_zip_bounded(&clean_snap_bytes, &ResourceLimits::DEFAULT).unwrap();
    assert!(clean_snap_zip.get("word/document.xml").is_some());
    assert!(clean_snap_zip.get("mimetype").is_none());
    assert!(clean_snap_zip.get("content.xml").is_none());

    // Add an OMML equation so saving to a new .odt triggers lossy re-import sync.
    session
        .execute_command(crate::commands::CommandRequest::new(
            CommandId::new("insert.equation").unwrap(),
            serde_json::json!({ "linearText": "a+b=c" }),
        ))
        .unwrap();
    assert!(session.inspect_odt_save_loss().has_unsupported_formatting());

    let lossy_odt = root.join("lossy.odt");
    let lossy_out = session
        .save_to_path_with_format_detailed(&lossy_odt, FormatId::Odt, true)
        .unwrap();
    assert_eq!(lossy_out.stripped_categories, vec!["mathEquations"]);
    assert!(lossy_out.synced_from_odt);
    assert!(!lossy_out.synced_from_markdown);
    assert!(!session.inspect_odt_save_loss().has_unsupported_formatting());

    let lossy_key = session.version_doc_key().unwrap();
    assert_ne!(lossy_key, clean_key);
    let lossy_versions = vstore.list_versions(&lossy_key).unwrap();
    assert_eq!(lossy_versions.len(), 1);
    let lossy_snap_bytes = vstore
        .load_version_bytes(&lossy_key, lossy_versions[0].version_id())
        .unwrap();
    assert!(lossy_snap_bytes.starts_with(b"PK\x03\x04"));
    let lossy_snap_zip =
        rocx_store::read_zip_bounded(&lossy_snap_bytes, &ResourceLimits::DEFAULT).unwrap();
    assert!(lossy_snap_zip.get("word/document.xml").is_some());
    assert!(lossy_snap_zip.get("mimetype").is_none());
    let (snap_pkg, _) =
        OoxmlPackage::from_bytes(&lossy_snap_bytes, &ResourceLimits::DEFAULT).unwrap();
    assert!(
        !crate::session::inspect_odt_save_loss(&snap_pkg)
            .categories
            .is_empty(),
        "pre-reimport canonical .docx snapshot should preserve pre-strip OMML equation"
    );

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn m20_resolve_redaction_rects_matches_direct_no_markup_after_mode_switch() {
    let xml = format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:xml="http://www.w3.org/XML/1998/namespace"><w:body><w:p><w:r><w:t xml:space="preserve">Prefix </w:t></w:r><w:del w:id="1" w:author="Bob" w:date="2026-01-01T00:00:00Z"><w:r><w:delText xml:space="preserve">DELETED_SPAN </w:delText></w:r></w:del><w:r><w:t>SECRET</w:t></w:r></w:p><w:sectPr/></w:body></w:document>"#
    );
    let blank_bytes = OoxmlPackage::new_blank().to_bytes().expect("blank bytes");
    let zip_map =
        rocx_store::read_zip_bounded(&blank_bytes, &ResourceLimits::DEFAULT).expect("zip");
    let xml_bytes = xml.into_bytes();
    let entries: Vec<(String, &[u8])> = zip_map
        .entries
        .iter()
        .map(|entry| {
            let bytes = if entry.raw_zip_name == "word/document.xml" {
                xml_bytes.as_slice()
            } else {
                entry.bytes.as_slice()
            };
            (entry.raw_zip_name.clone(), bytes)
        })
        .collect();
    let pkg_bytes = rocx_store::write_zip_deterministic(&entries).expect("rezip");
    let (pkg, _) =
        OoxmlPackage::from_bytes(&pkg_bytes, &ResourceLimits::DEFAULT).expect("parse pkg");
    let main_id = pkg.main_part_id().clone();

    let mut switched = EditorSession::from_package(pkg.clone(), None, SessionConfig::default())
        .expect("switched session");
    let para_id = switched.store().body().index().paragraphs()[0];
    switched.set_markup_mode(rocx_contracts::MarkupViewMode::AllMarkup);
    switched
        .add_redaction_mark(
            rocx_contracts::RedactionTarget::ParagraphRange {
                part_id: main_id.clone(),
                paragraph_id: para_id,
                utf16_start: 20,
                utf16_end: 26,
            },
            rocx_contracts::RedactionStyle::Black,
            None,
        )
        .expect("add mark in AllMarkup");
    switched.set_markup_mode(rocx_contracts::MarkupViewMode::NoMarkup);
    let switched_layout = switched.ensure_print_layout_arc().expect("switched layout");
    let switched_rects = super::super::resolve_redaction_rects_for_layout(
        &switched_layout,
        &main_id,
        switched.redaction_marks(),
    );

    let mut direct =
        EditorSession::from_package(pkg, None, SessionConfig::default()).expect("direct");
    direct.set_markup_mode(rocx_contracts::MarkupViewMode::NoMarkup);
    direct
        .add_redaction_mark(
            rocx_contracts::RedactionTarget::ParagraphRange {
                part_id: main_id.clone(),
                paragraph_id: para_id,
                utf16_start: 7,
                utf16_end: 13,
            },
            rocx_contracts::RedactionStyle::Black,
            None,
        )
        .expect("add mark in NoMarkup");
    let direct_layout = direct.ensure_print_layout_arc().expect("direct layout");
    let direct_rects = super::super::resolve_redaction_rects_for_layout(
        &direct_layout,
        &main_id,
        direct.redaction_marks(),
    );

    assert!(!direct_rects.is_empty());
    assert_eq!(switched_rects, direct_rects);
}
