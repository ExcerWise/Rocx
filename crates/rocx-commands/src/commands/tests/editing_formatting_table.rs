use super::*;

#[test]
fn editing_formatting_table_style_and_proofing_commands_execute_and_undo() {
    let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    let part_id = session.package().main_part_id().clone();
    let p0 = session.store().body().index().paragraphs()[0];
    verify_editing_formatting_proofing(&mut session, &part_id, p0);

    let tbl_out = exec(
        &mut session,
        "table.insert",
        json!({ "rows": 2, "cols": 2, "insertAfter": true }),
    )
    .unwrap();
    assert!(tbl_out.changed);
    let table_id = tbl_out.data["tableId"].as_u64().expect("tableId");
    let cell_ids: Vec<u64> = tbl_out.data["cellIds"]
        .as_array()
        .expect("cellIds")
        .iter()
        .map(|v| v.as_u64().unwrap())
        .collect();
    assert_eq!(cell_ids.len(), 4);

    let merge_out = exec(
        &mut session,
        "table.mergeCells",
        json!({ "tableId": table_id, "cellIds": [cell_ids[0], cell_ids[1]] }),
    )
    .unwrap();
    assert!(merge_out.changed);

    let create_style = exec(
        &mut session,
        "style.create",
        json!({
            "styleId": "Callout",
            "name": "Callout",
            "kind": "paragraph",
            "basedOn": "Normal",
            "rPr": [{ "local_name": "b", "attributes": {} }]
        }),
    )
    .unwrap();
    assert!(create_style.changed && get_style(session.package(), "Callout").is_some());

    let modify_style = exec(
        &mut session,
        "style.modify",
        json!({
            "styleId": "Callout",
            "name": "Callout Updated",
            "rPr": [{ "local_name": "i", "attributes": {} }]
        }),
    )
    .unwrap();
    assert!(modify_style.changed);
    assert_eq!(
        get_style(session.package(), "Callout").unwrap().name,
        "Callout Updated"
    );

    let rev_before_undo = session.snapshot().revision;
    assert!(session.can_execute(&cmd("edit.undo")).enabled);
    let undo_out = exec(&mut session, "edit.undo", json!({})).unwrap();
    assert!(undo_out.changed && undo_out.revision > rev_before_undo);
    assert_eq!(
        get_style(session.package(), "Callout").unwrap().name,
        "Callout"
    );
    assert!(session.can_execute(&cmd("edit.redo")).enabled);

    let redo_out = exec(&mut session, "edit.redo", json!({})).unwrap();
    assert!(redo_out.changed);
    assert_eq!(
        get_style(session.package(), "Callout").unwrap().name,
        "Callout Updated"
    );
}

#[test]
fn tracked_changes_document_refuses_mutations_with_localized_reason() {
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
    let doc_xml = format!(
        r#"<w:document xmlns:w="{}"><w:body><w:p><w:r><w:t>Tracked</w:t></w:r></w:p></w:body></w:document>"#,
        rocx_store::WML_NS
    );
    let styles = format!(r#"<w:styles xmlns:w="{}"/>"#, rocx_store::WML_NS);
    let settings = format!(
        r#"<w:settings xmlns:w="{}"><w:trackRevisions/></w:settings>"#,
        rocx_store::WML_NS
    );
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
    let hash_before = canonical_ooxml_hash(
        session
            .package()
            .part(session.package().main_part_id())
            .unwrap(),
    );

    let registry = CommandRegistry::default_builtin();
    let mutating_ids: Vec<&'static str> = registry
        .iter_meta()
        .filter(|m| m.mutates_document)
        .map(|m| m.id)
        .collect();
    assert!(!mutating_ids.is_empty());

    // Tracked authoring supports text editing, formatting, clipboard, and find/replace.
    for tracked_ok in [
        "edit.insertText",
        "text.bold",
        "paragraph.align",
        "edit.paste",
        "doc.replace",
        "doc.replaceAll",
    ] {
        let state = session.can_execute(&cmd(tracked_ok));
        assert!(
            state.enabled,
            "expected {tracked_ok} enabled for tracked authoring"
        );
    }
    // Selecting non-empty text enables edit.cut under trackRevisions.
    exec(&mut session, "edit.selectAll", json!({})).unwrap();
    assert!(
        session.can_execute(&cmd("edit.cut")).enabled,
        "expected edit.cut enabled for non-collapsed selection under trackRevisions"
    );

    // Structural / non-tracked ops remain disabled under trackRevisions.
    for id_str in [
        "edit.insertPageBreak",
        "section.margins",
        "table.insert",
        "style.create",
        "proof.replaceMisspelling",
        "proof.setRunLanguage",
    ] {
        let state = session.can_execute(&cmd(id_str));
        assert!(
            !state.enabled,
            "expected {id_str} disabled under trackRevisions"
        );
        assert_eq!(state.reason_key, Some("disabledReason.trackedOnly"));
        assert!(!state.reason.is_empty());

        let err = exec(&mut session, id_str, json!({})).expect_err("must reject mutation");
        assert_eq!(err.control_error_code(), ControlErrorCode::Rejected);
    }

    // Locale change updates disabled reason localization cleanly.
    exec(&mut session, "view.set_locale", json!({ "locale": "de" })).unwrap();
    let de_state = session.can_execute(&cmd("table.insert"));
    assert_eq!(de_state.reason_key, Some("disabledReason.trackedOnly"));
    assert_ne!(
        de_state.reason,
        "This document permits edits only as tracked changes"
    );

    // Non-mutating commands remain enabled.
    assert!(session.can_execute(&cmd("proof.checkDocument")).enabled);
    assert!(session.can_execute(&cmd("view.zoom_in")).enabled);
    assert_eq!(
        canonical_ooxml_hash(
            session
                .package()
                .part(session.package().main_part_id())
                .unwrap()
        ),
        hash_before
    );
}

#[test]
fn lossy_import_blocks_overwrite_save_and_requires_save_as() {
    let dir = TempDirGuard::new("lossy_save");
    let rec_dir = TempDirGuard::new("lossy_rec");
    let rec_store = RecoveryStore::new(rec_dir.path(), RecoveryConfig::default()).unwrap();
    let worker = RecoveryWorker::spawn(rec_store).unwrap();
    let handle = worker.handle();

    let mut seed_session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    exec(
        &mut seed_session,
        "edit.insertText",
        json!({ "text": "Lossy source content" }),
    )
    .unwrap();
    let pdf_path = dir.path().join("notes.pdf");
    exec(
        &mut seed_session,
        "file.export",
        json!({ "path": pdf_path.to_string_lossy(), "format": "pdf" }),
    )
    .unwrap();
    let original_pdf = std::fs::read(&pdf_path).unwrap();

    let mut session = EditorSession::new_blank(SessionConfig {
        document_id: Some(DocumentId::new("lossy-doc").unwrap()),
        recovery: Some(handle.clone()),
        ..SessionConfig::default()
    })
    .unwrap();

    let open_out = exec(
        &mut session,
        "file.open",
        json!({ "path": pdf_path.to_string_lossy() }),
    )
    .unwrap();
    assert!(open_out.snapshot.lossy_source);
    assert!(open_out.snapshot.requires_save_as);
    assert_eq!(open_out.snapshot.source_path, None);

    exec(
        &mut session,
        "edit.insertText",
        json!({ "text": "Edited " }),
    )
    .unwrap();
    assert!(session.snapshot().dirty);

    // file.save must fail cleanly instructing Save As (.docx) without overwriting notes.pdf.
    let save_err = exec(&mut session, "file.save", json!({})).expect_err("save must fail");
    assert_eq!(save_err.control_error_code(), ControlErrorCode::Rejected);
    assert!(save_err.to_string().contains("Save As"));
    assert_eq!(std::fs::read(&pdf_path).unwrap(), original_pdf);

    // file.export writes .md and .pdf without binding source_path or clearing requires_save_as.
    let exported_md = dir.path().join("out.md");
    exec(
        &mut session,
        "file.export",
        json!({ "path": exported_md.to_string_lossy(), "format": "md" }),
    )
    .unwrap();
    assert!(exported_md.exists());
    assert!(session.requires_save_as());

    let exported_pdf = dir.path().join("out.pdf");
    exec(
        &mut session,
        "file.export",
        json!({ "path": exported_pdf.to_string_lossy(), "format": "pdf" }),
    )
    .unwrap();
    assert!(std::fs::read(&exported_pdf).unwrap().starts_with(b"%PDF-"));

    // file.saveAs binds .docx, clears dirty & lossy_source, and calls mark_saved_and_clear.
    let docx_path = dir.path().join("saved.docx");
    let save_as_out = exec(
        &mut session,
        "file.saveAs",
        json!({ "path": docx_path.to_string_lossy() }),
    )
    .unwrap();
    assert!(!save_as_out.snapshot.requires_save_as);
    assert!(!save_as_out.snapshot.lossy_source);
    assert!(!save_as_out.snapshot.dirty);
    assert_eq!(save_as_out.snapshot.source_path, Some(docx_path.clone()));
    assert!(docx_path.exists());

    // Subsequent edit + file.save succeeds directly to saved.docx.
    exec(&mut session, "edit.insertText", json!({ "text": "More " })).unwrap();
    let save_out = exec(&mut session, "file.save", json!({})).unwrap();
    assert!(!save_out.snapshot.dirty);

    drop(session);
    worker.shutdown();
}

#[test]
fn native_markdown_open_edit_save_strips_unsupported_formatting_and_syncs_session() {
    let dir = TempDirGuard::new("native_md_save");
    let md_path = dir.path().join("notes.md");
    std::fs::write(&md_path, b"# Title\n\nBody text.").unwrap();

    let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    let open_out = exec(
        &mut session,
        "file.open",
        json!({ "path": md_path.to_string_lossy() }),
    )
    .unwrap();
    assert!(!open_out.snapshot.lossy_source);
    assert!(!open_out.snapshot.requires_save_as);
    assert_eq!(open_out.snapshot.source_path, Some(md_path.clone()));
    assert_eq!(session.lifecycle().opened_format, FormatId::Markdown);
    assert!(
        !session
            .inspect_markdown_save_loss()
            .has_unsupported_formatting()
    );

    // Clean Markdown edit saves directly without re-importing or stripping.
    exec(
        &mut session,
        "edit.insertText",
        json!({ "text": "Edited " }),
    )
    .unwrap();
    let clean_save = exec(&mut session, "file.save", json!({})).unwrap();
    assert!(!clean_save.snapshot.dirty);
    assert_eq!(clean_save.data["syncedFromMarkdown"], false);
    assert_eq!(clean_save.data["strippedCategories"], json!([]));
    let disk_clean = std::fs::read_to_string(&md_path).unwrap();
    assert!(disk_clean.contains("Edited Title"), "{disk_clean}");

    // Applying unsupported formatting marks Markdown save lossy.
    exec(&mut session, "edit.selectAll", json!({})).unwrap();
    exec(&mut session, "text.color", json!({ "color": "#FF0000" })).unwrap();
    exec(&mut session, "text.underline", json!({ "value": "single" })).unwrap();
    exec(
        &mut session,
        "paragraph.align",
        json!({ "align": "center" }),
    )
    .unwrap();
    let pre_loss = session.inspect_markdown_save_loss();
    assert!(pre_loss.has_unsupported_formatting());
    assert!(
        pre_loss
            .categories
            .contains(&crate::MarkdownLossCategory::ColorsAndHighlighting)
    );
    assert!(
        pre_loss
            .categories
            .contains(&crate::MarkdownLossCategory::CharacterFormatting)
    );
    assert!(
        pre_loss
            .categories
            .contains(&crate::MarkdownLossCategory::ParagraphFormatting)
    );

    // Saving strips unsupported formatting on disk and syncs session so subsequent saves are clean.
    let lossy_save = exec(&mut session, "file.save", json!({})).unwrap();
    assert!(!lossy_save.snapshot.dirty);
    assert_eq!(lossy_save.data["syncedFromMarkdown"], true);
    assert!(
        !lossy_save.data["strippedCategories"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    assert_eq!(lossy_save.snapshot.source_path, Some(md_path.clone()));
    assert!(
        !session
            .inspect_markdown_save_loss()
            .has_unsupported_formatting()
    );
    let disk_stripped = std::fs::read_to_string(&md_path).unwrap();
    assert!(disk_stripped.contains("Edited Title"), "{disk_stripped}");

    verify_save_as_markdown_from_styled_docx(dir.path());
}

#[test]
fn native_odt_open_edit_save_syncs_lossy_and_preserves_keep_standard_docx() {
    let dir = TempDirGuard::new("native_odt_save");
    let odt_path = dir.path().join("notes.odt");
    seed_clean_odt_file(&odt_path);

    let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    let open_out = exec(
        &mut session,
        "file.open",
        json!({ "path": odt_path.to_string_lossy() }),
    )
    .unwrap();
    assert!(!open_out.snapshot.lossy_source);
    assert!(!open_out.snapshot.requires_save_as);
    assert_eq!(open_out.snapshot.source_path, Some(odt_path.clone()));
    assert_eq!(session.lifecycle().opened_format, FormatId::Odt);
    assert!(!session.inspect_odt_save_loss().has_unsupported_formatting());

    // Clean edit + direct file.save writes ODT without stripping or re-importing.
    exec(
        &mut session,
        "edit.insertText",
        json!({ "text": "Edited " }),
    )
    .unwrap();
    let clean_save = exec(&mut session, "file.save", json!({})).unwrap();
    assert!(!clean_save.snapshot.dirty);
    assert_eq!(clean_save.data["syncedFromOdt"], false);
    assert_eq!(clean_save.data["syncedFromMarkdown"], false);
    assert_eq!(clean_save.data["strippedCategories"], json!([]));

    let disk_clean = std::fs::read(&odt_path).unwrap();
    let clean_reimported = FormatRegistry::with_builtin_codecs()
        .import_bytes(&FormatId::Odt, &disk_clean, &ImportOptions::default())
        .unwrap();
    let clean_p0 = clean_reimported
        .package
        .main_part()
        .root
        .children
        .iter()
        .filter_map(|n| n.as_element())
        .find(|e| e.is_wml("body"))
        .unwrap()
        .children
        .iter()
        .filter_map(|n| n.as_element())
        .find(|e| e.is_wml("p"))
        .unwrap();
    assert!(project_final_paragraph_text(clean_p0).contains("Edited Title line"));

    // Adding an unsupported equation marks ODT save lossy and triggers post-save re-import sync.
    exec(
        &mut session,
        "insert.equation",
        json!({ "linearText": "x^2+y^2=z^2" }),
    )
    .unwrap();
    assert!(
        session
            .inspect_odt_save_loss()
            .categories
            .contains(&crate::OdtLossCategory::MathEquations)
    );
    let lossy_save = exec(&mut session, "file.save", json!({})).unwrap();
    assert!(!lossy_save.snapshot.dirty);
    assert_eq!(lossy_save.data["syncedFromOdt"], true);
    assert_eq!(lossy_save.data["syncedFromMarkdown"], false);
    assert_eq!(
        lossy_save.data["strippedCategories"],
        json!(["mathEquations"])
    );
    assert_eq!(lossy_save.snapshot.source_path, Some(odt_path.clone()));
    assert_eq!(session.lifecycle().opened_format, FormatId::Odt);
    assert!(!session.inspect_odt_save_loss().has_unsupported_formatting());

    // Subsequent clean save after sync reports empty strippedCategories and syncedFromOdt == false.
    let post_sync_save = exec(&mut session, "file.save", json!({})).unwrap();
    assert_eq!(post_sync_save.data["syncedFromOdt"], false);
    assert_eq!(post_sync_save.data["strippedCategories"], json!([]));

    // Keep-Standard .docx Save As from an open .odt contains zero ODF entries.
    let keep_docx = dir.path().join("kept.docx");
    assert_keep_standard_docx_from_odt(&mut session, &keep_docx);

    // Non-destructive file.export ODT keeps source_path bound to kept.docx.
    let exported_odt = dir.path().join("exported.odt");
    exec(
        &mut session,
        "file.export",
        json!({ "path": exported_odt.to_string_lossy() }),
    )
    .unwrap();
    assert_eq!(session.lifecycle().source_path, Some(keep_docx));
    assert_eq!(session.lifecycle().opened_format, FormatId::Docx);
    let exp_zip = rocx_store::read_zip_bounded(
        &std::fs::read(&exported_odt).unwrap(),
        &ResourceLimits::DEFAULT,
    )
    .unwrap();
    assert!(exp_zip.get("mimetype").is_some());
    assert!(exp_zip.get("content.xml").is_some());

    verify_save_as_odt_from_lossy_docx(dir.path());
}

#[test]
fn command_panic_rolls_back_package_revision_and_selection_atomically() {
    let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    let part_id = session.package().main_part_id().clone();
    let p0 = session.store().body().index().paragraphs()[0];

    exec(&mut session, "edit.insertText", json!({ "text": "Stable" })).unwrap();
    let hash_before = canonical_ooxml_hash(
        session
            .package()
            .part(session.package().main_part_id())
            .unwrap(),
    );
    let rev_before = session.snapshot().revision;
    let sel_before = session.selection().clone();
    let can_undo_before = session.store().can_undo();
    let can_redo_before = session.store().can_redo();

    let err = session
        .run_protected_mutation(cmd("test.panic"), |s| {
            s.transact_story(
                StoryScope::Body,
                [rocx_store::TreeDocOp::InsertText {
                    paragraph_id: p0,
                    offset: 6,
                    text: " CORRUPT".to_owned(),
                }],
                TransactionOptions::interactive(),
            )?;
            s.set_selection(DocumentSelection::collapsed(
                StoryScope::Body,
                CaretPosition {
                    part_id: part_id.clone(),
                    paragraph_id: p0,
                    utf16_offset: 2,
                },
            ))?;
            s.set_chrome_mode(ChromeMode::ClassicMenus);
            panic!("simulated command handler panic");
        })
        .expect_err("panic must return CommandError::InternalError");

    assert_eq!(err.control_error_code(), ControlErrorCode::InternalError);
    assert_eq!(
        canonical_ooxml_hash(
            session
                .package()
                .part(session.package().main_part_id())
                .unwrap()
        ),
        hash_before
    );
    assert_eq!(session.snapshot().revision, rev_before);
    assert_eq!(session.selection(), &sel_before);
    assert_eq!(session.store().can_undo(), can_undo_before);
    assert_eq!(session.store().can_redo(), can_redo_before);
    assert_eq!(session.chrome_mode(), ChromeMode::ModernRibbon);

    // Prior undo history still works cleanly after caught panic.
    assert!(session.undo().is_some());
    assert_eq!(session.snapshot().word_count, 0);
}

#[test]
fn params_depth_limit_and_hyperlink_and_template_trust_guards_enforce_security() {
    let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    exec(&mut session, "edit.insertText", json!({ "text": "Click" })).unwrap();

    // Deeply nested JSON (> 32) rejected as BadRequest.
    let mut deep = json!(1);
    for _ in 0..=MAX_COMMAND_PARAMS_DEPTH {
        deep = json!({ "nested": deep });
    }
    let depth_err = exec(&mut session, "view.zoom_in", deep).expect_err("depth > 32 fails");
    assert_eq!(depth_err.control_error_code(), ControlErrorCode::BadRequest);

    // Hostile hyperlink URLs rejected cleanly.
    let part_id = session.package().main_part_id().clone();
    let p0 = session.store().body().index().paragraphs()[0];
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
    let js_err = exec(
        &mut session,
        "insert.hyperlink",
        json!({ "url": "java\tscript:alert(1)" }),
    )
    .expect_err("javascript: hyperlink must be rejected");
    assert_eq!(js_err.control_error_code(), ControlErrorCode::Rejected);

    // Safe hyperlink succeeds.
    exec(
        &mut session,
        "insert.hyperlink",
        json!({ "url": "https://example.com/docs" }),
    )
    .unwrap();

    // R9 + R10 proofing: proof.setRunLanguage and proof.ignoreWord / addCustomWord.
    exec(&mut session, "edit.insertText", json!({ "text": " Hllo" })).unwrap();
    let spans_before = exec(&mut session, "proof.checkDocument", json!({})).unwrap();
    assert_eq!(spans_before.data["spans"].as_array().unwrap().len(), 1);
    exec(&mut session, "proof.ignoreWord", json!({ "word": "Hllo" })).unwrap();
    assert!(session.proof().ignored_words().contains("hllo"));
    assert!(session.proof().custom_dictionary().is_empty());
    let spans_after_ignore = exec(&mut session, "proof.checkDocument", json!({})).unwrap();
    assert_eq!(
        spans_after_ignore.data["spans"].as_array().unwrap().len(),
        0
    );

    exec(
        &mut session,
        "proof.setRunLanguage",
        json!({
            "paragraphId": p0.0,
            "start": 0,
            "end": 5,
            "lang": "de-DE",
            "noProof": true
        }),
    )
    .unwrap();
}

#[test]
fn attached_template_call2_trust_policy_enforced_across_open_and_update() {
    let root = TempDirGuard::new("call2");
    let trusted_dir = root.path().join("Templates");
    let untrusted_dir = root.path().join("Untrusted");
    std::fs::create_dir_all(&trusted_dir).unwrap();
    std::fs::create_dir_all(&untrusted_dir).unwrap();

    // Build two distinct templates with distinct styles.
    let mut tpl_store = rocx_store::TreePackageStore::new(embedded_default_normal_dotx());
    let mut tpl_style = StyleDefinition::new(StyleKind::Paragraph, "TplStyle", "TplStyle");
    tpl_style.based_on = Some("Normal".to_owned());
    tpl_store
        .apply_style_op(StyleOp::CreateStyle(tpl_style))
        .unwrap();
    let trusted_tpl = trusted_dir.join("Corp.dotx");
    let untrusted_tpl = untrusted_dir.join("Local.dotx");
    std::fs::write(&trusted_tpl, tpl_store.package().to_bytes().unwrap()).unwrap();
    std::fs::write(&untrusted_tpl, tpl_store.package().to_bytes().unwrap()).unwrap();

    let reg = FormatRegistry::with_builtin_codecs();
    // 1) Document linked to trusted template with updateStylesOnOpen -> AllowAutoUpdate
    let trusted_import = reg
        .import_bytes(
            &FormatId::Dotx,
            &std::fs::read(&trusted_tpl).unwrap(),
            &ImportOptions {
                source_path: Some(trusted_tpl.clone()),
                ..ImportOptions::default()
            },
        )
        .unwrap();
    let mut doc_pkg = trusted_import.package;
    // Remove TplStyle from doc_pkg so auto-update re-imports it on open.
    let mut doc_store = rocx_store::TreePackageStore::new(doc_pkg);
    let _ = doc_store.apply_style_op(StyleOp::DeleteStyle {
        style_id: "TplStyle".to_owned(),
    });
    doc_pkg = doc_store.snapshot();
    // Enable updateStylesOnOpen in settings.xml.
    let mut alloc = rocx_store::NodeIdAllocator::new();
    let upd_elem = rocx_store::OoxmlElement {
        id: alloc.alloc(),
        kind: rocx_store::NodeKind::Generic,
        prefix_tag: rocx_store::PrefixTag::W,
        namespace: rocx_store::XmlNamespace::Wml,
        local_name: std::sync::Arc::from("updateStylesOnOpen"),
        meta: None,
        attributes: Box::new([]),
        children: Box::new([]),
    };
    rocx_store::upsert_settings_element(&mut doc_pkg, "updateStylesOnOpen", Some(upd_elem))
        .unwrap();

    let trusted_doc_path = root.path().join("trusted_doc.docx");
    std::fs::write(&trusted_doc_path, doc_pkg.to_bytes().unwrap()).unwrap();

    let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    let open_trusted = exec(
        &mut session,
        "file.open",
        json!({
            "path": trusted_doc_path.to_string_lossy(),
            "templatesDir": trusted_dir.to_string_lossy()
        }),
    )
    .unwrap();
    assert_eq!(open_trusted.data["templateUpdate"]["status"], "updated");
    assert!(get_style(session.package(), "TplStyle").is_some());

    // 2) Document linked to untrusted local template -> PromptUserLocal (requires confirm)
    let untrusted_import = reg
        .import_bytes(
            &FormatId::Dotx,
            &std::fs::read(&untrusted_tpl).unwrap(),
            &ImportOptions {
                source_path: Some(untrusted_tpl.clone()),
                ..ImportOptions::default()
            },
        )
        .unwrap();
    let mut u_store = rocx_store::TreePackageStore::new(untrusted_import.package);
    let _ = u_store.apply_style_op(StyleOp::DeleteStyle {
        style_id: "TplStyle".to_owned(),
    });
    let mut u_pkg = u_store.snapshot();
    let upd_elem2 = rocx_store::OoxmlElement {
        id: alloc.alloc(),
        kind: rocx_store::NodeKind::Generic,
        prefix_tag: rocx_store::PrefixTag::W,
        namespace: rocx_store::XmlNamespace::Wml,
        local_name: std::sync::Arc::from("updateStylesOnOpen"),
        meta: None,
        attributes: Box::new([]),
        children: Box::new([]),
    };
    rocx_store::upsert_settings_element(&mut u_pkg, "updateStylesOnOpen", Some(upd_elem2)).unwrap();
    let untrusted_doc_path = root.path().join("untrusted_doc.docx");
    std::fs::write(&untrusted_doc_path, u_pkg.to_bytes().unwrap()).unwrap();

    let open_untrusted = exec(
        &mut session,
        "file.open",
        json!({
            "path": untrusted_doc_path.to_string_lossy(),
            "templatesDir": trusted_dir.to_string_lossy()
        }),
    )
    .unwrap();
    assert_eq!(
        open_untrusted.data["templateUpdate"]["status"],
        "requiresConsent"
    );
    assert!(get_style(session.package(), "TplStyle").is_none());

    // Explicit confirm=true imports styles from local template.
    let confirm_out = exec(
        &mut session,
        "file.updateAttachedTemplate",
        json!({
            "templatesDir": trusted_dir.to_string_lossy(),
            "confirm": true
        }),
    )
    .unwrap();
    assert!(confirm_out.changed);
    assert!(get_style(session.package(), "TplStyle").is_some());

    // 3) UNC / remote template targets blocked cleanly even if confirm=true.
    let mut unc_pkg = OoxmlPackage::new_blank();
    let settings_id = rocx_store::ensure_settings_part(&mut unc_pkg).unwrap();
    let rel_id = rocx_store::add_relationship(
        &mut unc_pkg,
        Some(&settings_id),
        rocx_store::REL_TYPE_ATTACHED_TEMPLATE,
        r"\\evil-smb\share\evil.dotx",
        rocx_store::TargetMode::External,
    )
    .unwrap();
    let att_elem = rocx_store::OoxmlElement {
        id: alloc.alloc(),
        kind: rocx_store::NodeKind::Generic,
        prefix_tag: rocx_store::PrefixTag::W,
        namespace: rocx_store::XmlNamespace::Wml,
        local_name: std::sync::Arc::from("attachedTemplate"),
        meta: None,
        attributes: Box::new([rocx_store::OoxmlAttribute::new(
            rocx_store::XmlNamespace::Rels,
            "id",
            Some(std::sync::Arc::from("r")),
            rel_id,
        )]),
        children: Box::new([]),
    };
    let upd_elem3 = rocx_store::OoxmlElement {
        id: alloc.alloc(),
        kind: rocx_store::NodeKind::Generic,
        prefix_tag: rocx_store::PrefixTag::W,
        namespace: rocx_store::XmlNamespace::Wml,
        local_name: std::sync::Arc::from("updateStylesOnOpen"),
        meta: None,
        attributes: Box::new([]),
        children: Box::new([]),
    };
    rocx_store::upsert_settings_element(&mut unc_pkg, "attachedTemplate", Some(att_elem)).unwrap();
    rocx_store::upsert_settings_element(&mut unc_pkg, "updateStylesOnOpen", Some(upd_elem3))
        .unwrap();

    let mut unc_session =
        EditorSession::from_package(unc_pkg, None, SessionConfig::default()).unwrap();
    let unc_err = exec(
        &mut unc_session,
        "file.updateAttachedTemplate",
        json!({
            "templatesDir": trusted_dir.to_string_lossy(),
            "confirm": true
        }),
    )
    .expect_err("UNC template must be blocked");
    assert_eq!(unc_err.control_error_code(), ControlErrorCode::Rejected);
}
